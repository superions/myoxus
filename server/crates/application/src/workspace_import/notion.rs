// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pure Notion workspace ZIP planning shared by Preview and Apply.
//!
//! Converts a decoded [`DecodedWorkspace`] (`WorkspaceImportFormat::NotionZip`)
//! into deterministic UUIDv5 target identities, Organizer folder trees,
//! reference-only `myoxus:database` host embeds, and a multi-database
//! [`DatabaseSnapshot`] (supporting same-DB, cross-DB, and cyclic `A <-> B`
//! relations) using metadata-only asset byte sizes — zero raw binary assets are
//! buffered in RAM.
//!
//! Persisted previews are strictly redacted: source filenames, page/database/
//! folder titles, raw row slugs, cell values, and Yjs bytes are `#[serde(skip)]`
//! and represented solely through deterministic SHA-256 plan hashes and target
//! UUIDs.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use myoxus_domain::database::{DatabaseSnapshotDatabase, DatabaseSnapshotWorkspaceTag};
use myoxus_domain::workspace_import::WorkspaceImportRecord;
use myoxus_workspace_import::{
  DecodedDocument, DecodedDocumentContent, DecodedWorkspace, WorkspaceImportDiagnostic, WorkspaceImportDiagnosticCode,
  WorkspaceImportLimits,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::database::import_export::content::{snapshot_asset_uri, snapshot_document_uri};
use crate::database::notion_import::build_snapshot_from_notion_for_workspace;
use crate::notion_format::body::{
  NotionUriResolver, PageBodyContext, convert_page_body_with_database_embeds, extract_page_title_and_body_with_options,
};
use crate::notion_format::csv::{NotionCsvParseLimits, NotionCsvRowBody, parse_notion_csv_with_bodies};
use crate::notion_format::parser::{derive_page_id_from_path, parse_notion_html_page};
use crate::notion_format::{
  NotionDiagnostic, NotionDiagnosticCode, NotionDiagnosticSeverity, NotionDocument, NotionPageBody, NotionSource,
};

use super::{percent_decode_safe, target_id};

const MAX_NOTION_FOLDER_NAME_CHARS: usize = 120;

struct WorkspaceSnapshotUriResolver;

impl NotionUriResolver for WorkspaceSnapshotUriResolver {
  fn document_uri(&self, document_key: &str) -> String {
    snapshot_document_uri(document_key)
  }

  fn asset_uri(&self, asset_key: &str) -> String {
    snapshot_asset_uri(asset_key)
  }
}

/// Deterministic, redacted plan for one standalone Notion page or database host
/// page. Raw `source_path`, `display_title`, and `prepared_yjs` are omitted
/// from persisted preview JSON and covered by `prepared_content_hash`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotionDocumentPlan {
  #[serde(skip)]
  pub(crate) source_path: String,
  pub target_document_id: Uuid,
  #[serde(skip)]
  pub(crate) display_title: String,
  pub parent_document_id: Option<Uuid>,
  pub organizer_folder_ids: Vec<Uuid>,
  #[serde(default)]
  pub hosted_database_ids: Vec<Uuid>,
  pub prepared_content_hash: String,
  /// Rebuilt deterministically during Apply; omitted from persisted previews.
  #[serde(skip)]
  pub(crate) prepared_yjs: Vec<u8>,
}

impl PartialEq for NotionDocumentPlan {
  fn eq(&self, other: &Self) -> bool {
    self.target_document_id == other.target_document_id
      && self.parent_document_id == other.parent_document_id
      && self.organizer_folder_ids == other.organizer_folder_ids
      && self.hosted_database_ids == other.hosted_database_ids
      && self.prepared_content_hash == other.prepared_content_hash
  }
}

impl Eq for NotionDocumentPlan {}

/// Deterministic, redacted plan for one Notion database materialized through
/// two-pass `DatabaseImportExportService` persistence. Raw paths, titles, and
/// slug-keyed row document keys stay out of persisted preview JSON and are
/// covered by `schema_hash`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotionDatabasePlan {
  #[serde(skip)]
  pub(crate) source_path: String,
  pub database_local_id: String,
  pub host_document_id: Uuid,
  pub target_database_id: Uuid,
  pub field_ids: BTreeMap<String, Uuid>,
  pub view_ids: BTreeMap<String, Uuid>,
  pub fallback_view_id: Uuid,
  pub row_ids: BTreeMap<String, Uuid>,
  /// Redacted deterministic target UUIDs of owned `DocKind::DatabaseRow` docs.
  pub row_content_doc_target_ids: Vec<Uuid>,
  #[serde(skip)]
  pub(crate) row_content_doc_ids: BTreeMap<String, Uuid>,
  pub field_count: usize,
  pub view_count: usize,
  pub row_count: usize,
  pub cell_count: usize,
  /// Content-free SHA-256 fingerprint of source path, title, schema, and row keys.
  pub schema_hash: String,
  /// Rebuilt during Apply for post-publish People resolution.
  #[serde(skip)]
  pub(crate) parsed_document: Option<NotionDocument>,
  /// Rebuilt during Apply for Pass 1 / Pass 2 materialization.
  #[serde(skip)]
  pub(crate) snapshot_database: Option<DatabaseSnapshotDatabase>,
}

impl PartialEq for NotionDatabasePlan {
  fn eq(&self, other: &Self) -> bool {
    self.database_local_id == other.database_local_id
      && self.host_document_id == other.host_document_id
      && self.target_database_id == other.target_database_id
      && self.field_ids == other.field_ids
      && self.view_ids == other.view_ids
      && self.fallback_view_id == other.fallback_view_id
      && self.row_ids == other.row_ids
      && self.row_content_doc_target_ids == other.row_content_doc_target_ids
      && self.field_count == other.field_count
      && self.view_count == other.view_count
      && self.row_count == other.row_count
      && self.cell_count == other.cell_count
      && self.schema_hash == other.schema_hash
  }
}

impl Eq for NotionDatabasePlan {}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotionAssetPlan {
  #[serde(skip)]
  pub(crate) source_path: String,
  pub target_asset_id: Uuid,
  pub size_bytes: u64,
  pub content_hash: String,
  pub source_path_hash: String,
}

impl PartialEq for NotionAssetPlan {
  fn eq(&self, other: &Self) -> bool {
    self.target_asset_id == other.target_asset_id
      && self.size_bytes == other.size_bytes
      && self.content_hash == other.content_hash
      && self.source_path_hash == other.source_path_hash
  }
}

impl Eq for NotionAssetPlan {}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotionFolderPlan {
  pub target_folder_id: Uuid,
  pub parent_folder_id: Option<Uuid>,
  #[serde(skip)]
  pub(crate) name: String,
  pub name_hash: String,
}

impl PartialEq for NotionFolderPlan {
  fn eq(&self, other: &Self) -> bool {
    self.target_folder_id == other.target_folder_id
      && self.parent_folder_id == other.parent_folder_id
      && self.name_hash == other.name_hash
  }
}

impl Eq for NotionFolderPlan {}

/// Complete redacted target plan for a Notion workspace ZIP import.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotionWorkspacePlan {
  pub documents: Vec<NotionDocumentPlan>,
  pub databases: Vec<NotionDatabasePlan>,
  pub assets: Vec<NotionAssetPlan>,
  pub folders: Vec<NotionFolderPlan>,
  #[serde(default)]
  pub diagnostics: Vec<WorkspaceImportDiagnostic>,
  #[serde(skip)]
  pub(crate) workspace_tags_manifest: Vec<DatabaseSnapshotWorkspaceTag>,
  #[serde(skip)]
  pub(crate) document_uri_replacements: BTreeMap<String, String>,
}

impl PartialEq for NotionWorkspacePlan {
  fn eq(&self, other: &Self) -> bool {
    self.documents == other.documents
      && self.databases == other.databases
      && self.assets == other.assets
      && self.folders == other.folders
      && self.diagnostics == other.diagnostics
  }
}

impl Eq for NotionWorkspacePlan {}

impl NotionWorkspacePlan {
  pub fn total_document_count(&self) -> usize {
    self.documents.len()
      + self
        .databases
        .iter()
        .map(|db| db.row_content_doc_target_ids.len())
        .sum::<usize>()
  }

  pub fn all_document_ids(&self) -> Vec<Uuid> {
    let mut ids = Vec::with_capacity(self.total_document_count());
    ids.extend(self.documents.iter().map(|doc| doc.target_document_id));
    for db in &self.databases {
      ids.extend(db.row_content_doc_target_ids.iter().copied());
    }
    ids
  }

  pub fn field_count(&self) -> usize {
    self.databases.iter().map(|db| db.field_count).sum()
  }

  pub fn view_count(&self) -> usize {
    self.databases.iter().map(|db| db.view_count).sum()
  }

  pub fn row_count(&self) -> usize {
    self.databases.iter().map(|db| db.row_count).sum()
  }

  pub fn cell_count(&self) -> usize {
    self.databases.iter().map(|db| db.cell_count).sum()
  }
}

struct DiscoveredDatabase {
  host_source_path: String,
  document: NotionDocument,
}

/// Build the deterministic Notion workspace plan shared by Preview and Apply.
pub(super) fn plan_notion_workspace(
  record: &WorkspaceImportRecord,
  decoded: &DecodedWorkspace,
  limits: WorkspaceImportLimits,
) -> Result<NotionWorkspacePlan, WorkspaceImportDiagnostic> {
  // 1. Metadata-only asset sizes (zero raw asset bytes in RAM).
  let asset_sizes = decoded
    .assets
    .iter()
    .map(|asset| (asset.source_key.clone(), asset.size_bytes))
    .collect::<BTreeMap<_, _>>();
  let assets = decoded
    .assets
    .iter()
    .map(|asset| NotionAssetPlan {
      source_path: asset.source_key.clone(),
      target_asset_id: target_id(record.id, "asset-blob", &asset.content_hash),
      size_bytes: asset.size_bytes,
      content_hash: asset.content_hash.clone(),
      source_path_hash: sha256_hex(asset.source_key.as_bytes()),
    })
    .collect::<Vec<_>>();

  // 2. Decode UTF-8 texts for HTML/Markdown/CSV docs and pre-index page titles.
  let mut utf8_texts: HashMap<&str, &str> = HashMap::with_capacity(decoded.documents.len());
  let mut page_titles: BTreeMap<String, String> = BTreeMap::new();
  for doc in &decoded.documents {
    match &doc.content {
      DecodedDocumentContent::HtmlUtf8(bytes) => {
        let html = std::str::from_utf8(bytes).map_err(|_| blocking_doc("Notion HTML document is not valid UTF-8"))?;
        utf8_texts.insert(doc.source_id.as_str(), html);
        let page_id = derive_page_id_from_path(&doc.source_id);
        page_titles.entry(page_id).or_insert_with(|| doc.title.clone());
      }
      DecodedDocumentContent::MarkdownUtf8(bytes) => {
        let md = std::str::from_utf8(bytes).map_err(|_| blocking_doc("Notion Markdown document is not valid UTF-8"))?;
        utf8_texts.insert(doc.source_id.as_str(), md);
        let page_id = derive_page_id_from_path(&doc.source_id);
        page_titles.entry(page_id).or_insert_with(|| doc.title.clone());
      }
      DecodedDocumentContent::CsvUtf8(bytes) => {
        let csv_str = std::str::from_utf8(bytes).map_err(|_| blocking_doc("Notion CSV database is not valid UTF-8"))?;
        utf8_texts.insert(doc.source_id.as_str(), csv_str);
        let page_id = derive_page_id_from_path(&doc.source_id);
        page_titles.entry(page_id).or_insert_with(|| doc.title.clone());
      }
      _ => {
        return Err(blocking_doc(
          "Notion workspace archive contained an unexpected document content type",
        ));
      }
    }
  }

  let mut notion_diagnostics: Vec<NotionDiagnostic> = Vec::new();
  let mut workspace_diagnostics: Vec<WorkspaceImportDiagnostic> = Vec::new();
  let mut discovered_databases: Vec<DiscoveredDatabase> = Vec::new();
  let mut consumed_row_body_paths: HashSet<String> = HashSet::new();
  let mut html_database_host_paths: HashSet<String> = HashSet::new();

  // 3a. Parse CSV databases with their companion Markdown/HTML row bodies.
  // Allow `max_rows_per_database + 1` in the CSV parser so oversized CSV tables
  // reliably breach `row_count > limits.max_rows_per_database` and block apply
  // instead of silently truncating at the exact limit.
  let csv_limits = NotionCsvParseLimits {
    max_bytes: usize::try_from(limits.max_document_bytes).unwrap_or(16 * 1024 * 1024),
    max_columns: limits.max_fields_per_database,
    max_rows: limits.max_rows_per_database.saturating_add(1),
  };
  // Pre-index direct children by parent source_id in O(N) so CSV database
  // discovery never scans all documents per CSV file.
  let mut children_by_parent: HashMap<&str, Vec<&myoxus_workspace_import::DecodedDocument>> = HashMap::new();
  for candidate in &decoded.documents {
    if let Some(parent_id) = candidate.parent_source_id.as_deref() {
      children_by_parent.entry(parent_id).or_default().push(candidate);
    }
  }

  for doc in &decoded.documents {
    let DecodedDocumentContent::CsvUtf8(bytes) = &doc.content else {
      continue;
    };
    let db_page_id = derive_page_id_from_path(&doc.source_id);
    let mut row_bodies = Vec::new();
    if let Some(children) = children_by_parent.get(doc.source_id.as_str()) {
      for &candidate in children {
        let Some(&text) = utf8_texts.get(candidate.source_id.as_str()) else {
          continue;
        };
        let body = match &candidate.content {
          DecodedDocumentContent::MarkdownUtf8(_) => NotionPageBody::markdown(&candidate.source_id, text),
          DecodedDocumentContent::HtmlUtf8(_) => {
            extract_page_title_and_body_with_options(&candidate.source_id, text, true).1
          }
          _ => continue,
        };
        row_bodies.push(NotionCsvRowBody {
          entry_path: candidate.source_id.clone(),
          page_id: derive_page_id_from_path(&candidate.source_id),
          display_title: candidate.title.clone(),
          body,
        });
      }
    }
    let outcome = parse_notion_csv_with_bodies(&db_page_id, &doc.title, bytes, &row_bodies, csv_limits);
    notion_diagnostics.extend(outcome.diagnostics);
    consumed_row_body_paths.extend(outcome.matched_body_paths);
    if let Some(parsed_db) = outcome.document {
      discovered_databases.push(DiscoveredDatabase {
        host_source_path: doc.source_id.clone(),
        document: parsed_db,
      });
    }
  }

  // 3b. Parse HTML database tables (`<table class="collection-content">`).
  let html_databases_start = discovered_databases.len();
  for doc in &decoded.documents {
    if consumed_row_body_paths.contains(&doc.source_id) {
      continue;
    }
    let DecodedDocumentContent::HtmlUtf8(_) = &doc.content else {
      continue;
    };
    let Some(&html) = utf8_texts.get(doc.source_id.as_str()) else {
      continue;
    };
    if !html.to_ascii_lowercase().contains("collection-content") {
      continue;
    }
    let page_id = derive_page_id_from_path(&doc.source_id);
    let (page_dbs, _html_title) = parse_notion_html_page(html, &page_id, &page_titles, &mut notion_diagnostics);
    if !page_dbs.is_empty() {
      html_database_host_paths.insert(doc.source_id.clone());
      for mut parsed_db in page_dbs {
        if parsed_db.title.trim().is_empty() {
          parsed_db.title = doc.title.clone();
        }
        discovered_databases.push(DiscoveredDatabase {
          host_source_path: doc.source_id.clone(),
          document: parsed_db,
        });
      }
    }
  }

  // 3c. Attach unambiguous HTML/Markdown row bodies to HTML databases.
  // Index references first and parse DOM strictly for uniquely matched row docs
  // so standalone HTML pages are never parsed twice.
  if html_databases_start < discovered_databases.len() {
    let mut candidate_docs_by_page_id: BTreeMap<String, Vec<&DecodedDocument>> = BTreeMap::new();
    for doc in &decoded.documents {
      if consumed_row_body_paths.contains(&doc.source_id) || html_database_host_paths.contains(&doc.source_id) {
        continue;
      }
      if !matches!(
        doc.content,
        DecodedDocumentContent::HtmlUtf8(_) | DecodedDocumentContent::MarkdownUtf8(_)
      ) {
        continue;
      }
      let key = derive_page_id_from_path(&doc.source_id).to_ascii_lowercase();
      candidate_docs_by_page_id.entry(key).or_default().push(doc);
    }

    for discovered in &mut discovered_databases[html_databases_start..] {
      for (row_index, row) in discovered.document.rows.iter_mut().enumerate() {
        let lookup_key = row.page_id.to_ascii_lowercase();
        let path = format!(
          "$.database[{}].rows[{row_index}].pageBody",
          discovered.document.database_id
        );
        match candidate_docs_by_page_id.get(&lookup_key).map(Vec::as_slice) {
          Some([candidate_doc]) => {
            if consumed_row_body_paths.insert(candidate_doc.source_id.clone()) {
              let Some(&text) = utf8_texts.get(candidate_doc.source_id.as_str()) else {
                continue;
              };
              let body = match &candidate_doc.content {
                DecodedDocumentContent::HtmlUtf8(_) => {
                  extract_page_title_and_body_with_options(&candidate_doc.source_id, text, true).1
                }
                DecodedDocumentContent::MarkdownUtf8(_) => NotionPageBody::markdown(&candidate_doc.source_id, text),
                _ => continue,
              };
              row.page_body = Some(body);
            } else {
              notion_diagnostics.push(NotionDiagnostic::new(
                NotionDiagnosticCode::PageBodyAmbiguous,
                NotionDiagnosticSeverity::Warning,
                path,
                "Notion row page body matched multiple rows and was attached once",
              ));
            }
          }
          Some(entries) if entries.len() > 1 => {
            notion_diagnostics.push(NotionDiagnostic::new(
              NotionDiagnosticCode::PageBodyAmbiguous,
              NotionDiagnosticSeverity::Warning,
              path,
              "Multiple archive entries resolve to the same Notion row page id; no body was attached",
            ));
          }
          _ => {}
        }
      }
    }
  }

  // 4. Identify workspace documents (standalone pages + database host pages),
  //    excluding files consumed as owned DatabaseRow bodies.
  let workspace_docs: Vec<&DecodedDocument> = decoded
    .documents
    .iter()
    .filter(|doc| !consumed_row_body_paths.contains(&doc.source_id))
    .collect();

  let workspace_doc_ids: HashMap<&str, Uuid> = workspace_docs
    .iter()
    .map(|doc| (doc.source_id.as_str(), target_id(record.id, "document", &doc.source_id)))
    .collect();

  // Map unambiguous workspace page_id -> portable document_key so row bodies
  // and workspace pages can rewrite links to one another cleanly.
  let mut workspace_page_id_counts: BTreeMap<String, usize> = BTreeMap::new();
  for doc in &workspace_docs {
    let page_id = derive_page_id_from_path(&doc.source_id);
    *workspace_page_id_counts.entry(page_id).or_default() += 1;
  }
  let mut extra_document_keys_by_page_id: BTreeMap<String, String> = BTreeMap::new();
  let mut document_uri_replacements: BTreeMap<String, String> = BTreeMap::new();
  for doc in &workspace_docs {
    let page_id = derive_page_id_from_path(&doc.source_id);
    if workspace_page_id_counts.get(&page_id) == Some(&1) {
      let key = workspace_page_document_key(&doc.source_id);
      let target_doc_id = workspace_doc_ids[doc.source_id.as_str()];
      document_uri_replacements.insert(snapshot_document_uri(&key), target_doc_id.to_string());
      extra_document_keys_by_page_id.insert(page_id, key);
    }
  }

  // 5. Project all discovered Notion databases together into one multi-DB
  //    snapshot (upgrading same-DB, cross-DB, and cyclic A <-> B relations).
  let parsed_docs_vec: Vec<NotionDocument> = discovered_databases.iter().map(|item| item.document.clone()).collect();
  let snapshot_build = if parsed_docs_vec.is_empty() {
    None
  } else {
    Some(build_snapshot_from_notion_for_workspace(
      &parsed_docs_vec,
      &notion_diagnostics,
      NotionSource::Zip,
      &asset_sizes,
      &extra_document_keys_by_page_id,
      Some("notion-workspace.zip"),
    ))
  };

  let mut all_notion_diagnostics;
  let mut planned_databases = Vec::new();
  let mut workspace_tags_manifest = Vec::new();
  let mut embeds_by_host_path: HashMap<&str, Vec<(Uuid, Option<Uuid>)>> = HashMap::new();
  let mut combined_document_keys_by_page_id = extra_document_keys_by_page_id.clone();
  let mut total_blocks = 0_usize;

  if let Some(build) = snapshot_build {
    total_blocks = total_blocks.saturating_add(usize::try_from(build.body_block_count).unwrap_or(usize::MAX));
    all_notion_diagnostics = build.diagnostics;
    workspace_tags_manifest = build.snapshot.workspace_tags_manifest;

    if build.snapshot.databases.len() > limits.max_databases {
      workspace_diagnostics.push(WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportDatabaseUnsupported,
        "Notion workspace import exceeds the configured Database limit",
      ));
    }

    // Collect unambiguous row content document keys for workspace-page links.
    let mut row_page_id_counts: BTreeMap<String, usize> = BTreeMap::new();
    for db_doc in &parsed_docs_vec {
      for row in &db_doc.rows {
        if row.page_body.is_some() {
          *row_page_id_counts.entry(row.page_id.clone()).or_default() += 1;
        }
      }
    }

    // Resolve each snapshot back to its originating discovered database by its
    // explicit `database_<idx>` local ID so an earlier failed database never
    // misaligns subsequent databases.
    for db_snapshot in build.snapshot.databases {
      let Some(db_idx) = db_snapshot
        .id
        .strip_prefix("database_")
        .and_then(|raw| raw.parse::<usize>().ok())
      else {
        continue;
      };
      let Some(discovered) = discovered_databases.get(db_idx) else {
        continue;
      };

      let field_count = db_snapshot.fields.len();
      let view_count = db_snapshot.views.len();
      let row_count = db_snapshot.rows.len();
      let cell_count: usize = db_snapshot.rows.iter().map(|row| row.cells.len()).sum();

      if field_count > limits.max_fields_per_database
        || view_count > limits.max_views_per_database
        || row_count > limits.max_rows_per_database
        || cell_count > limits.max_cells_per_database
      {
        workspace_diagnostics.push(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportDatabaseUnsupported,
          "Notion database exceeds configured field, view, row, or cell limits",
        ));
      }

      let db_source_key = format!("{}#db:{db_idx}", discovered.host_source_path);
      let target_database_id = target_id(record.id, "notion-database", &db_source_key);
      let host_document_id = *workspace_doc_ids
        .get(discovered.host_source_path.as_str())
        .ok_or_else(|| blocking_doc("Notion database host page is missing"))?;

      let field_ids = db_snapshot
        .fields
        .iter()
        .map(|field| {
          (
            field.id.clone(),
            target_id(record.id, "notion-field", &format!("{db_source_key}:{}", field.id)),
          )
        })
        .collect::<BTreeMap<_, _>>();
      let view_ids = db_snapshot
        .views
        .iter()
        .map(|view| {
          (
            view.id.clone(),
            target_id(record.id, "notion-view", &format!("{db_source_key}:{}", view.id)),
          )
        })
        .collect::<BTreeMap<_, _>>();
      let fallback_view_id = target_id(record.id, "notion-view", &format!("{db_source_key}:fallback"));
      let default_view_id = db_snapshot
        .views
        .first()
        .and_then(|view| view_ids.get(&view.id).copied())
        .or(Some(fallback_view_id));

      let row_ids = db_snapshot
        .rows
        .iter()
        .map(|row| {
          (
            row.id.clone(),
            target_id(record.id, "notion-row", &format!("{db_source_key}:{}", row.id)),
          )
        })
        .collect::<BTreeMap<_, _>>();

      let mut row_content_doc_ids = BTreeMap::new();
      let mut row_content_doc_target_ids = Vec::new();
      for (row_idx, snapshot_row) in db_snapshot.rows.iter().enumerate() {
        if let Some(content) = &snapshot_row.content_document {
          let row_doc_id = target_id(
            record.id,
            "notion-row-doc",
            &format!("{db_source_key}:{}", content.document_key),
          );
          document_uri_replacements.insert(snapshot_document_uri(&content.document_key), row_doc_id.to_string());
          if let Some(notion_row) = discovered.document.rows.get(row_idx)
            && row_page_id_counts.get(&notion_row.page_id) == Some(&1)
            && !workspace_page_id_counts.contains_key(&notion_row.page_id)
          {
            combined_document_keys_by_page_id.insert(notion_row.page_id.clone(), content.document_key.clone());
          }
          row_content_doc_ids.insert(content.document_key.clone(), row_doc_id);
          row_content_doc_target_ids.push(row_doc_id);
        }
      }

      let schema_hash =
        deterministic_database_schema_hash(&discovered.host_source_path, &db_snapshot, &row_content_doc_ids);

      embeds_by_host_path
        .entry(discovered.host_source_path.as_str())
        .or_default()
        .push((target_database_id, default_view_id));

      planned_databases.push(NotionDatabasePlan {
        source_path: discovered.host_source_path.clone(),
        database_local_id: db_snapshot.id.clone(),
        host_document_id,
        target_database_id,
        field_ids,
        view_ids,
        fallback_view_id,
        row_ids,
        row_content_doc_target_ids,
        row_content_doc_ids,
        field_count,
        view_count,
        row_count,
        cell_count,
        schema_hash,
        parsed_document: Some(discovered.document.clone()),
        snapshot_database: Some(db_snapshot),
      });
    }
  } else {
    all_notion_diagnostics = notion_diagnostics;
  }

  // 6. Build Organizer folder hierarchy strictly for materialized workspace docs.
  let folder_paths = collect_notion_folder_paths(&workspace_docs);
  let folder_ids = folder_paths
    .iter()
    .map(|path| (path.clone(), target_id(record.id, "folder", path)))
    .collect::<BTreeMap<_, _>>();
  let folders = folder_paths
    .iter()
    .map(|path| {
      let (parent, leaf) = path
        .rsplit_once('/')
        .map_or((None, path.as_str()), |(parent, leaf)| (Some(parent), leaf));
      let name = clean_notion_folder_name(leaf);
      let mut hasher = Sha256::new();
      hasher.update(path.as_bytes());
      hasher.update([0]);
      hasher.update(name.as_bytes());
      NotionFolderPlan {
        target_folder_id: folder_ids[path],
        parent_folder_id: parent.and_then(|parent| folder_ids.get(parent).copied()),
        name,
        name_hash: hex::encode(hasher.finalize()),
      }
    })
    .collect::<Vec<_>>();

  // 7. Convert every standalone page and database host page into Virgultum Yjs
  //    (embedding reference-only `myoxus:database` blocks on host pages).
  let mut documents = Vec::with_capacity(workspace_docs.len());
  for doc in &workspace_docs {
    let target_document_id = workspace_doc_ids[doc.source_id.as_str()];
    let hosted = embeds_by_host_path
      .get(doc.source_id.as_str())
      .cloned()
      .unwrap_or_default();
    let hosted_database_ids = hosted.iter().map(|(db_id, _)| *db_id).collect::<Vec<_>>();
    let database_embeds = hosted
      .iter()
      .map(|(db_id, view_id)| (db_id.to_string(), view_id.map(|id| id.to_string())))
      .collect::<Vec<_>>();

    let (display_title, page_body) = match &doc.content {
      DecodedDocumentContent::HtmlUtf8(_) => {
        let html = utf8_texts[doc.source_id.as_str()];
        let suppress_inline_db = !hosted.is_empty();
        let (extracted_title, body) =
          extract_page_title_and_body_with_options(&doc.source_id, html, !suppress_inline_db);
        let title = extracted_title
          .filter(|t| !t.trim().is_empty())
          .unwrap_or_else(|| doc.title.clone());
        (title, body)
      }
      DecodedDocumentContent::MarkdownUtf8(_) => {
        let md = utf8_texts[doc.source_id.as_str()];
        (doc.title.clone(), NotionPageBody::markdown(&doc.source_id, md))
      }
      DecodedDocumentContent::CsvUtf8(_) => (doc.title.clone(), NotionPageBody::html(&doc.source_id, "")),
      _ => unreachable!("filtered non-Notion document variants above"),
    };

    let conversion = convert_page_body_with_database_embeds(
      &display_title,
      &page_body,
      PageBodyContext {
        document_keys_by_page_id: &combined_document_keys_by_page_id,
        asset_sizes: &asset_sizes,
        uri_resolver: &WorkspaceSnapshotUriResolver,
      },
      &database_embeds,
    );
    total_blocks = total_blocks.saturating_add(conversion.block_count);
    all_notion_diagnostics.extend(conversion.diagnostics);

    let parent_document_id = doc
      .parent_source_id
      .as_deref()
      .and_then(|parent_path| workspace_doc_ids.get(parent_path).copied());
    let organizer_folder_ids = ancestor_paths(&doc.source_id)
      .into_iter()
      .filter_map(|path| folder_ids.get(&path).copied())
      .collect::<Vec<_>>();

    let prepared_content_hash = deterministic_page_hash(
      &doc.source_id,
      &display_title,
      utf8_texts[doc.source_id.as_str()].as_bytes(),
      &database_embeds,
      &conversion.asset_keys,
      conversion.rewritten_internal_links,
      conversion.block_count,
    );

    documents.push(NotionDocumentPlan {
      source_path: doc.source_id.clone(),
      target_document_id,
      display_title,
      parent_document_id,
      organizer_folder_ids,
      hosted_database_ids,
      prepared_content_hash,
      prepared_yjs: conversion.update,
    });
  }

  if total_blocks > limits.max_blocks {
    workspace_diagnostics.push(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
      "Notion workspace import exceeds the configured total block limit",
    ));
  }

  // 8. Project redacted, content-free diagnostics for the durable preview.
  workspace_diagnostics.extend(summarize_notion_diagnostics(&all_notion_diagnostics));

  Ok(NotionWorkspacePlan {
    documents,
    databases: planned_databases,
    assets,
    folders,
    diagnostics: workspace_diagnostics,
    workspace_tags_manifest,
    document_uri_replacements,
  })
}

fn sha256_hex(bytes: &[u8]) -> String {
  hex::encode(Sha256::digest(bytes))
}

fn workspace_page_document_key(source_path: &str) -> String {
  let digest = sha256_hex(source_path.as_bytes());
  format!("notion-ws-page-{}", &digest[..24])
}

fn deterministic_database_schema_hash(
  source_path: &str,
  db_snapshot: &DatabaseSnapshotDatabase,
  row_content_doc_ids: &BTreeMap<String, Uuid>,
) -> String {
  let mut hasher = Sha256::new();
  hasher.update(source_path.as_bytes());
  hasher.update([0]);
  hasher.update(db_snapshot.id.as_bytes());
  hasher.update([0]);
  hasher.update(db_snapshot.title.as_bytes());
  for field in &db_snapshot.fields {
    hasher.update([1]);
    hasher.update(field.id.as_bytes());
    hasher.update([0]);
    hasher.update(field.name.as_bytes());
    hasher.update([0]);
    hasher.update(field.field_type.as_str().as_bytes());
    hasher.update(field.position.to_le_bytes());
  }
  for view in &db_snapshot.views {
    hasher.update([2]);
    hasher.update(view.id.as_bytes());
    hasher.update([0]);
    hasher.update(view.name.as_bytes());
  }
  for row in &db_snapshot.rows {
    hasher.update([3]);
    hasher.update(row.id.as_bytes());
    hasher.update([0]);
    hasher.update(row.title.as_bytes());
    hasher.update((row.cells.len() as u64).to_le_bytes());
  }
  for (key, doc_id) in row_content_doc_ids {
    hasher.update([4]);
    hasher.update(key.as_bytes());
    hasher.update(doc_id.as_bytes());
  }
  hex::encode(hasher.finalize())
}

fn deterministic_page_hash(
  source_path: &str,
  display_title: &str,
  source_bytes: &[u8],
  database_embeds: &[(String, Option<String>)],
  asset_keys: &[String],
  rewritten_internal_links: usize,
  block_count: usize,
) -> String {
  let mut hasher = Sha256::new();
  hasher.update(source_path.as_bytes());
  hasher.update([0]);
  hasher.update(display_title.as_bytes());
  hasher.update([0]);
  hasher.update(source_bytes);
  hasher.update([0]);
  hasher.update((rewritten_internal_links as u64).to_le_bytes());
  hasher.update((block_count as u64).to_le_bytes());
  for (db_id, view_id) in database_embeds {
    hasher.update([1]);
    hasher.update(db_id.as_bytes());
    if let Some(view) = view_id {
      hasher.update([2]);
      hasher.update(view.as_bytes());
    }
  }
  for key in asset_keys {
    hasher.update([3]);
    hasher.update(key.as_bytes());
  }
  hex::encode(hasher.finalize())
}

fn collect_notion_folder_paths(documents: &[&DecodedDocument]) -> BTreeSet<String> {
  let mut paths = BTreeSet::new();
  for doc in documents {
    for ancestor in ancestor_paths(&doc.source_id) {
      paths.insert(ancestor);
    }
  }
  paths
}

fn ancestor_paths(path: &str) -> Vec<String> {
  let mut result = Vec::new();
  let mut current = String::new();
  let parts = path.trim_end_matches('/').split('/').collect::<Vec<_>>();
  for part in parts.iter().take(parts.len().saturating_sub(1)) {
    if part.is_empty() {
      continue;
    }
    if !current.is_empty() {
      current.push('/');
    }
    current.push_str(part);
    result.push(current.clone());
  }
  result
}

/// Strip Notion's trailing 32-hex / 36-char UUID suffix, decode safe UTF-8
/// percent escapes, filter control characters and slashes, and bound length so
/// folder display names always satisfy `OrganizerService::validate_folder_name`.
fn clean_notion_folder_name(raw_leaf: &str) -> String {
  let decoded = percent_decode_safe(raw_leaf);
  let stripped = strip_notion_id_suffix(decoded.trim());
  let sanitized: String = stripped
    .chars()
    .filter(|ch| !ch.is_control() && *ch != '/')
    .take(MAX_NOTION_FOLDER_NAME_CHARS)
    .collect();
  let final_name = sanitized.trim();
  if final_name.is_empty() {
    "Folder".to_string()
  } else {
    final_name.to_string()
  }
}

fn strip_notion_id_suffix(stem: &str) -> &str {
  let trimmed = stem.trim_end();
  for id_len in [32_usize, 36_usize] {
    if trimmed.len() <= id_len {
      continue;
    }
    let split_at = trimmed.len() - id_len;
    if !trimmed.is_char_boundary(split_at) {
      continue;
    }
    let candidate = &trimmed[split_at..];
    let valid_id = if id_len == 32 {
      candidate.bytes().all(|b| b.is_ascii_hexdigit())
    } else {
      is_hyphenated_uuid(candidate)
    };
    if !valid_id {
      continue;
    }
    let before = &trimmed[..split_at];
    let stripped_before = if let Some(prefix) = before.strip_suffix(' ') {
      Some(prefix.trim_end())
    } else if before.len() >= 3 && before.as_bytes()[before.len() - 3..].eq_ignore_ascii_case(b"%20") {
      Some(before[..before.len() - 3].trim_end())
    } else {
      None
    };
    if let Some(clean) = stripped_before
      && !clean.is_empty()
    {
      return clean;
    }
  }
  trimmed
}

fn is_hyphenated_uuid(value: &str) -> bool {
  let bytes = value.as_bytes();
  if bytes.len() != 36 {
    return false;
  }
  for (idx, &b) in bytes.iter().enumerate() {
    if matches!(idx, 8 | 13 | 18 | 23) {
      if b != b'-' {
        return false;
      }
    } else if !b.is_ascii_hexdigit() {
      return false;
    }
  }
  true
}

/// Convert detailed Notion parser/projection diagnostics into bounded,
/// content-free `WorkspaceImportDiagnostic` summaries so persisted previews
/// never leak source filenames, row titles, or cell values.
fn summarize_notion_diagnostics(diagnostics: &[NotionDiagnostic]) -> Vec<WorkspaceImportDiagnostic> {
  let mut counts: BTreeMap<(&'static str, bool), usize> = BTreeMap::new();
  for diag in diagnostics {
    if diag.severity == NotionDiagnosticSeverity::Error {
      let bucket = match diag.code.as_str() {
        "MIX_DATABASE_NOTION_HTML_PARSE_FAILED" | "MIX_DATABASE_NOTION_HTML_INVALID" => "parse_error",
        _ => "unsupported_error",
      };
      *counts.entry((bucket, true)).or_default() += 1;
      continue;
    }
    // Fail closed if CSV or HTML database parsing had to truncate rows against
    // configured safety limits so oversized tables never silently drop rows.
    if diag.code == NotionDiagnosticCode::Unsupported.as_str() && diag.path.starts_with("$.database[") {
      *counts.entry(("unsupported_error", true)).or_default() += 1;
      continue;
    }
    // Skip noisy per-database/per-asset info echoes; keep meaningful warnings
    // and normalization summaries.
    if diag.severity == NotionDiagnosticSeverity::Info
      && matches!(
        diag.code.as_str(),
        "MIX_DATABASE_NOTION_ASSET_MATERIALIZED"
          | "MIX_DATABASE_NOTION_MISSING_FILE"
          | "MIX_DATABASE_NOTION_VIEW_UNSUPPORTED"
          | "MIX_DATABASE_NOTION_TEMPLATE_UNSUPPORTED"
          | "MIX_DATABASE_NOTION_PAGE_BODY_MISSING"
          | "MIX_DATABASE_NOTION_ROLLUP_IMPORTED"
          | "MIX_DATABASE_NOTION_EMPTY_TITLE_FALLBACK"
          | "MIX_DATABASE_NOTION_DROPPED_PAGE_ICONOGRAPHY"
          | "MIX_DATABASE_NOTION_RELATION_TARGET_UNRESOLVED"
      )
    {
      continue;
    }
    let bucket = match diag.code.as_str() {
      "MIX_DATABASE_NOTION_ASSET_MISSING" => "missing_asset",
      "MIX_DATABASE_NOTION_DROPPED_PAGE_MENTION" => "unresolved_page_link",
      "MIX_DATABASE_NOTION_RELATION_CROSS_DATABASE" => "degraded_relation",
      "MIX_DATABASE_NOTION_ROLLUP_DEGRADED" => "degraded_rollup",
      "MIX_DATABASE_NOTION_FORMULA_DEGRADED" => "degraded_formula",
      "MIX_DATABASE_NOTION_PEOPLE_DEGRADED" => "degraded_people",
      "MIX_DATABASE_NOTION_PAGE_BODY_UNSUPPORTED"
      | "MIX_DATABASE_NOTION_DROPPED_SYNCED_BLOCK"
      | "MIX_DATABASE_NOTION_DROPPED_INLINE_DATABASE" => "normalized_body",
      "MIX_DATABASE_NOTION_PAGE_BODY_AMBIGUOUS" => "ambiguous_row_body",
      "MIX_DATABASE_NOTION_PROPERTY_DOWNGRADED" | "MIX_DATABASE_NOTION_DATETIME_INVALID" => "degraded_property",
      _ => continue,
    };
    *counts.entry((bucket, false)).or_default() += 1;
  }

  let mut out = Vec::new();
  for ((bucket, is_blocking), count) in counts {
    if is_blocking {
      let (code, message) = match bucket {
        "parse_error" => (
          WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
          format!("{count} Notion HTML or CSV database entry could not be parsed"),
        ),
        _ => (
          WorkspaceImportDiagnosticCode::MixWorkspaceImportDatabaseUnsupported,
          format!("{count} Notion entry exceeded parser or import safety bounds"),
        ),
      };
      out.push(WorkspaceImportDiagnostic::blocking(code, message));
    } else {
      let message = match bucket {
        "missing_asset" => format!("{count} Notion asset reference was not present in the archive"),
        "unresolved_page_link" => format!("{count} internal Notion page link targeted a page outside the export"),
        "degraded_relation" => {
          format!("{count} Notion relation column targeted pages outside the archive and was imported as Text")
        }
        "degraded_rollup" => {
          format!("{count} Notion rollup column had no same-database relation and was imported as Text")
        }
        "degraded_formula" => format!("{count} Notion formula column was imported as Text"),
        "degraded_people" => format!("{count} Notion people column was imported as Text"),
        "ambiguous_row_body" => format!("{count} Notion row page body match was ambiguous and skipped"),
        "degraded_property" => format!("{count} Notion property column was downgraded to Text"),
        _ => format!("{count} Notion page element was normalized for canonical Virgultum editing"),
      };
      out.push(WorkspaceImportDiagnostic::informational(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultContentNormalized,
        message,
      ));
    }
  }
  out
}

fn blocking_doc(message: &str) -> WorkspaceImportDiagnostic {
  WorkspaceImportDiagnostic::blocking(
    WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
    message,
  )
}

#[cfg(test)]
mod tests {
  use std::path::{Path, PathBuf};

  use chrono::Utc;
  use myoxus_domain::workspace_import::{
    WorkspaceImportPlacementMode, WorkspaceImportRecord, WorkspaceImportStatus, WorkspaceImportTargetMode,
  };
  use myoxus_workspace_import::{WorkspaceDecoder, WorkspaceImportFormat, WorkspaceImportLimits};
  use uuid::Uuid;

  use super::{clean_notion_folder_name, plan_notion_workspace};

  fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("../workspace_import/tests/fixtures")
      .join(name)
  }

  fn staged_record(import_id: Uuid) -> WorkspaceImportRecord {
    let now = Utc::now();
    WorkspaceImportRecord {
      id: import_id,
      actor_id: Uuid::new_v4(),
      status: WorkspaceImportStatus::Staged,
      selected_format: "notion_zip".to_string(),
      target_mode: WorkspaceImportTargetMode::NewWorkspace,
      target_folder_id: None,
      placement_mode: WorkspaceImportPlacementMode::NewSubfolder,
      staging_object_key: format!("workspace-import/test/{import_id}"),
      source_hash: "a".repeat(64),
      source_size_bytes: 1024,
      config_fingerprint: "b".repeat(64),
      preview: None,
      target_workspace_id: None,
      queued_operation: None,
      progress_stage: None,
      progress_current: 0,
      progress_total: 0,
      cancel_requested: false,
      error_code: None,
      error_message: None,
      created_at: now,
      updated_at: now,
      expires_at: now + chrono::Duration::hours(24),
    }
  }

  #[test]
  fn html_and_markdown_csv_notion_plans_are_deterministic_and_strictly_redacted() {
    let limits = WorkspaceImportLimits::default();
    let decoder = WorkspaceDecoder::new(limits);
    let record = staged_record(Uuid::new_v4());

    let html_decoded = decoder
      .decode_path_as(
        fixture("notion-workspace-html-valid.zip"),
        Some(WorkspaceImportFormat::NotionZip),
      )
      .expect("decode html fixture");
    let html_plan_a = plan_notion_workspace(&record, &html_decoded, limits).expect("plan html a");
    let html_plan_b = plan_notion_workspace(&record, &html_decoded, limits).expect("plan html b");
    assert_eq!(html_plan_a, html_plan_b, "Notion workspace plan must be deterministic");
    assert_eq!(html_plan_a.documents.len(), 4, "2 standalone pages + 2 DB host pages");
    assert_eq!(html_plan_a.databases.len(), 2);
    assert_eq!(html_plan_a.total_document_count(), 6, "4 pages + 2 row bodies");
    assert_eq!(html_plan_a.assets.len(), 2);
    assert_eq!(html_plan_a.folders.len(), 1, "Product Handbook folder only");
    assert_eq!(html_plan_a.folders[0].name, "Product Handbook");

    // Verify persisted preview JSON leaks ZERO raw filenames, titles, folders, or body content.
    let serialized = serde_json::to_string(&html_plan_a).expect("serialize redacted plan");
    for forbidden in [
      "Product Handbook",
      "Architecture Overview",
      "Roadmap Tasks",
      "Teams",
      "diagram.png",
      "spec.pdf",
      "Ship Importer",
      "Platform",
      "Keep streaming asset bounds strict",
      "11111111111111111111111111111111",
    ] {
      assert!(
        !serialized.contains(forbidden),
        "persisted Notion preview JSON must not leak '{forbidden}': {serialized}"
      );
    }

    let md_decoded = decoder
      .decode_path_as(
        fixture("notion-workspace-markdown-csv-valid.zip"),
        Some(WorkspaceImportFormat::NotionZip),
      )
      .expect("decode md+csv fixture");
    let md_plan = plan_notion_workspace(&record, &md_decoded, limits).expect("plan md+csv");
    assert_eq!(md_plan.documents.len(), 4, "2 markdown pages + 2 CSV DB host pages");
    assert_eq!(md_plan.databases.len(), 2);
    assert_eq!(md_plan.total_document_count(), 6, "4 pages + 2 row bodies");
    assert_eq!(md_plan.assets.len(), 1);
    assert_eq!(md_plan.folders.len(), 1);
    assert_eq!(md_plan.folders[0].name, "Engineering Wiki");
    let md_serialized = serde_json::to_string(&md_plan).expect("serialize redacted md plan");
    for forbidden in [
      "Engineering Wiki",
      "Onboarding Guide",
      "Sprint Tracker",
      "Migrate Docs",
      "Core Team",
      "diagram.png",
    ] {
      assert!(
        !md_serialized.contains(forbidden),
        "persisted Markdown+CSV Notion preview JSON must not leak '{forbidden}'"
      );
    }
  }

  #[test]
  fn enforces_database_count_and_csv_row_limits_without_silent_truncation() {
    let decoder = WorkspaceDecoder::new(WorkspaceImportLimits::default());
    let record = staged_record(Uuid::new_v4());

    let html_decoded = decoder
      .decode_path_as(
        fixture("notion-workspace-html-valid.zip"),
        Some(WorkspaceImportFormat::NotionZip),
      )
      .expect("decode html fixture");
    let tight_db = WorkspaceImportLimits {
      max_databases: 1,
      ..WorkspaceImportLimits::default()
    };
    let db_plan = plan_notion_workspace(&record, &html_decoded, tight_db).expect("plan with tight db limit");
    assert!(db_plan.diagnostics.iter().any(|d| {
      d.severity == myoxus_workspace_import::WorkspaceImportDiagnosticSeverity::Blocking
        && d.code == myoxus_workspace_import::WorkspaceImportDiagnosticCode::MixWorkspaceImportDatabaseUnsupported
    }));

    // CSV fixture has 2 rows per DB; `max_rows_per_database: 1` MUST block rather than truncate!
    let md_decoded = decoder
      .decode_path_as(
        fixture("notion-workspace-markdown-csv-valid.zip"),
        Some(WorkspaceImportFormat::NotionZip),
      )
      .expect("decode md+csv fixture");
    let tight_rows = WorkspaceImportLimits {
      max_rows_per_database: 1,
      ..WorkspaceImportLimits::default()
    };
    let row_plan = plan_notion_workspace(&record, &md_decoded, tight_rows).expect("plan with tight row limit");
    assert!(
      row_plan.diagnostics.iter().any(|d| {
        d.severity == myoxus_workspace_import::WorkspaceImportDiagnosticSeverity::Blocking
          && d.code == myoxus_workspace_import::WorkspaceImportDiagnosticCode::MixWorkspaceImportDatabaseUnsupported
      }),
      "oversized CSV database must emit blocking diagnostic instead of silently truncating"
    );

    // `max_blocks` limit must also block oversized Notion workspaces cleanly.
    let tight_blocks = WorkspaceImportLimits {
      max_blocks: 1,
      ..WorkspaceImportLimits::default()
    };
    let block_plan = plan_notion_workspace(&record, &html_decoded, tight_blocks).expect("plan with tight block limit");
    assert!(
      block_plan.diagnostics.iter().any(|d| {
        d.severity == myoxus_workspace_import::WorkspaceImportDiagnosticSeverity::Blocking
          && d.code == myoxus_workspace_import::WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit
      }),
      "oversized Notion block count must emit blocking MixWorkspaceImportUploadLimit"
    );
  }

  #[test]
  fn folder_name_sanitization_bounds_length_strips_controls_slashes_and_percent20_ids() {
    let long_name = "a".repeat(300);
    assert_eq!(clean_notion_folder_name(&long_name).chars().count(), 120);
    assert_eq!(
      clean_notion_folder_name("100% Plan%2011111111111111111111111111111111"),
      "100% Plan"
    );
    assert_eq!(clean_notion_folder_name("Sub%2FDir\x07Name"), "SubDirName");
    assert_eq!(clean_notion_folder_name("\x00\x07///"), "Folder");
  }
}
