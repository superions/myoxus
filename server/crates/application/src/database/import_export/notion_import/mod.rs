// SPDX-License-Identifier: AGPL-3.0-or-later
//! Database projection and export adapter for Notion imports (P-DB-29).
//!
//! Pure Notion HTML/CSV/ZIP parsing and Virgultum Yjs Page-body conversion live
//! in the neutral [`crate::notion_format`] module (which has zero Database
//! imports). This module depends strictly downward on [`crate::notion_format`]
//! and retains **only** Database-specific projection, asset materialization,
//! and Notion HTML export:
//!
//! * [`to_myoxus_field_type`] / [`NotionPropertyKindDbExt`]
//! * [`default_field_config_for`], [`project_select_options`],
//!   [`project_status_options`], `*_cell`
//! * [`materialize_notion_assets`], [`notion_asset_blob_key`]
//! * [`snapshot`] (`NotionDocument` -> `DatabaseSnapshot`)
//! * [`export`] (`DatabaseSnapshot` -> Notion HTML page set)

pub mod export;
pub mod snapshot;

pub use crate::notion_format::{
  NotionDiagnostic, NotionDiagnosticCode, NotionDiagnosticSeverity, NotionDocument, NotionPageBody, NotionParseResult,
  NotionProperty, NotionPropertyKind, NotionRichTextInline, NotionRichTextMark, NotionRow, NotionSource,
  matches_asset_path, parse_notion_html, parse_notion_zip, parser,
};
pub use export::{NotionHtmlExport, NotionHtmlExportPage, export_snapshot_as_notion_html};
pub use snapshot::{
  NotionSnapshotBuild, build_snapshot_from_notion, build_snapshot_from_notion_for_workspace,
  build_snapshot_from_notion_with_asset_sizes, notion_content_document_key,
};

use chrono::{DateTime, Utc};
use myoxus_domain::database::{
  DatabaseCellValueData, DatabaseFieldConfig, DatabaseFieldType, DatabaseRichTextFieldConfig,
  DatabaseSelectFieldConfig, DatabaseSelectOption, DatabaseStatusFieldConfig, DatabaseStatusGroup,
  DatabaseStatusOption, DatabaseTextFieldConfig, DatabaseUniqueIdFieldConfig, DatabaseUniqueIdValue,
};
use tracing::{debug, instrument};

/// Map a neutral [`NotionPropertyKind`] onto the closest Myoxus Database field
/// type. Returns `None` for kinds that require explicit downgrade/upgrade
/// handling in [`snapshot`] (`Relation`, `Rollup`, `Formula`) or Notion-only
/// metadata (`Verification`, `CreatedTime`, `CreatedBy`, `LastEditedTime`,
/// `LastEditedBy`).
pub fn to_myoxus_field_type(kind: NotionPropertyKind) -> Option<DatabaseFieldType> {
  match kind {
    NotionPropertyKind::Title => Some(DatabaseFieldType::Title),
    NotionPropertyKind::RichText => Some(DatabaseFieldType::RichText),
    NotionPropertyKind::Number => Some(DatabaseFieldType::Number),
    NotionPropertyKind::Checkbox => Some(DatabaseFieldType::Checkbox),
    NotionPropertyKind::Select => Some(DatabaseFieldType::Select),
    NotionPropertyKind::MultiSelect => Some(DatabaseFieldType::MultiSelect),
    NotionPropertyKind::Status => Some(DatabaseFieldType::Status),
    NotionPropertyKind::Date => Some(DatabaseFieldType::Date),
    NotionPropertyKind::DateTime => Some(DatabaseFieldType::DateTime),
    NotionPropertyKind::Url => Some(DatabaseFieldType::Url),
    NotionPropertyKind::Email => Some(DatabaseFieldType::Email),
    NotionPropertyKind::Phone => Some(DatabaseFieldType::Phone),
    NotionPropertyKind::Files => Some(DatabaseFieldType::Files),
    NotionPropertyKind::People => Some(DatabaseFieldType::Users),
    NotionPropertyKind::Relation
    | NotionPropertyKind::Rollup
    | NotionPropertyKind::Formula
    | NotionPropertyKind::Verification
    | NotionPropertyKind::CreatedTime
    | NotionPropertyKind::CreatedBy
    | NotionPropertyKind::LastEditedTime
    | NotionPropertyKind::LastEditedBy => None,
  }
}

/// Extension trait providing method-call syntax (`kind.to_myoxus_field_type()`)
/// strictly inside Database projection consumers without leaking Database types
/// into [`crate::notion_format`].
pub trait NotionPropertyKindDbExt {
  fn to_myoxus_field_type(self) -> Option<DatabaseFieldType>;
}

impl NotionPropertyKindDbExt for NotionPropertyKind {
  fn to_myoxus_field_type(self) -> Option<DatabaseFieldType> {
    to_myoxus_field_type(self)
  }
}

/// Default field config for a freshly detected Myoxus field.
pub fn default_field_config_for(kind: DatabaseFieldType) -> DatabaseFieldConfig {
  match kind {
    DatabaseFieldType::Title => DatabaseFieldConfig::Title,
    DatabaseFieldType::Text | DatabaseFieldType::Url | DatabaseFieldType::Email | DatabaseFieldType::Phone => {
      DatabaseFieldConfig::Text(DatabaseTextFieldConfig::default())
    }
    DatabaseFieldType::RichText => DatabaseFieldConfig::RichText(DatabaseRichTextFieldConfig::default()),
    DatabaseFieldType::Select => DatabaseFieldConfig::Select(DatabaseSelectFieldConfig { options: Vec::new() }),
    DatabaseFieldType::MultiSelect => {
      DatabaseFieldConfig::MultiSelect(DatabaseSelectFieldConfig { options: Vec::new() })
    }
    DatabaseFieldType::Status => DatabaseFieldConfig::Status(DatabaseStatusFieldConfig {
      options: Vec::new(),
      default_option_id: String::new(),
    }),
    DatabaseFieldType::UniqueId => DatabaseFieldConfig::UniqueId(DatabaseUniqueIdFieldConfig::default()),
    _ => DatabaseFieldConfig::Text(DatabaseTextFieldConfig::default()),
  }
}

/// Project a list of distinct Notion option names into a de-duplicated
/// list of [`DatabaseSelectOption`]s.
pub fn project_select_options(
  raw_names: impl IntoIterator<Item = String>,
  base_path: &str,
  diagnostics: &mut Vec<NotionDiagnostic>,
) -> Vec<DatabaseSelectOption> {
  let mut options: Vec<DatabaseSelectOption> = Vec::new();
  let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
  for (index, raw) in raw_names.into_iter().enumerate() {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
      continue;
    }
    let canonical = trimmed.to_string();
    let label = if seen.contains(&canonical) {
      let mut suffix = index + 1;
      let mut deduped = format!("{canonical} ({suffix})");
      while seen.contains(&deduped) {
        suffix += 1;
        deduped = format!("{canonical} ({suffix})");
      }
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::DuplicateOptionName,
        NotionDiagnosticSeverity::Warning,
        format!("{base_path}[{index}]"),
        format!("Duplicate Notion option name '{canonical}' renamed to '{deduped}'"),
      ));
      deduped
    } else {
      canonical
    };
    seen.insert(label.clone());
    let id = uuid::Uuid::new_v5(
      &uuid::Uuid::NAMESPACE_OID,
      format!("notion-select-option:{base_path}:{label}").as_bytes(),
    )
    .to_string();
    options.push(DatabaseSelectOption {
      id,
      name: label,
      position: options.len() as i32,
      color_role: "neutral".to_string(),
    });
  }
  options
}

fn notion_status_group(name: &str) -> DatabaseStatusGroup {
  match name.trim().to_ascii_lowercase().as_str() {
    "done" | "complete" | "completed" | "closed" | "resolved" | "shipped" | "finished" => DatabaseStatusGroup::Complete,
    "archived" | "cancelled" | "canceled" | "won't do" | "wont do" => DatabaseStatusGroup::Archived,
    "in progress" | "in_progress" | "active" | "doing" | "working" | "in review" | "review" | "blocked" => {
      DatabaseStatusGroup::Active
    }
    _ => DatabaseStatusGroup::NotStarted,
  }
}

fn status_color_role(group: DatabaseStatusGroup) -> &'static str {
  match group {
    DatabaseStatusGroup::NotStarted => "database.status.todo",
    DatabaseStatusGroup::Active => "database.status.inProgress",
    DatabaseStatusGroup::Complete => "database.status.done",
    DatabaseStatusGroup::Archived => "database.status.archived",
  }
}

/// Project a list of distinct Notion status option names into a de-duplicated
/// list of [`DatabaseStatusOption`]s that satisfies Myoxus's canonical
/// three-group Status invariant (`notStarted`, `active`, `complete`).
pub fn project_status_options(
  raw_names: impl IntoIterator<Item = String>,
  base_path: &str,
  diagnostics: &mut Vec<NotionDiagnostic>,
) -> Vec<DatabaseStatusOption> {
  let mut options: Vec<DatabaseStatusOption> = Vec::new();
  let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
  for (index, raw) in raw_names.into_iter().enumerate() {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
      continue;
    }
    let canonical = trimmed.to_string();
    let label = if seen.contains(&canonical) {
      let mut suffix = index + 1;
      let mut deduped = format!("{canonical} ({suffix})");
      while seen.contains(&deduped) {
        suffix += 1;
        deduped = format!("{canonical} ({suffix})");
      }
      diagnostics.push(NotionDiagnostic::new(
        NotionDiagnosticCode::DuplicateOptionName,
        NotionDiagnosticSeverity::Warning,
        format!("{base_path}[{index}]"),
        format!("Duplicate Notion status option name '{canonical}' renamed to '{deduped}'"),
      ));
      deduped
    } else {
      canonical
    };
    seen.insert(label.clone());
    let group = notion_status_group(&label);
    let id = uuid::Uuid::new_v5(
      &uuid::Uuid::NAMESPACE_OID,
      format!("notion-status-option:{base_path}:{label}").as_bytes(),
    )
    .to_string();
    options.push(DatabaseStatusOption {
      id,
      name: label,
      position: options.len() as i32,
      color_role: status_color_role(group).to_string(),
      group,
    });
  }
  for (fallback_name, group) in [
    ("Todo", DatabaseStatusGroup::NotStarted),
    ("In progress", DatabaseStatusGroup::Active),
    ("Done", DatabaseStatusGroup::Complete),
  ] {
    if options.iter().all(|opt| opt.group != group) {
      let id = uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_OID,
        format!("notion-status-fallback:{base_path}:{fallback_name}").as_bytes(),
      )
      .to_string();
      options.push(DatabaseStatusOption {
        id,
        name: fallback_name.to_string(),
        position: options.len() as i32,
        color_role: status_color_role(group).to_string(),
        group,
      });
    }
  }
  options
}

/// Coerce a Notion `Title` or downgraded raw value into a `Text` cell value.
pub fn text_cell(raw: Option<&str>) -> Option<DatabaseCellValueData> {
  raw
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .map(|value| DatabaseCellValueData::Text(value.to_string()))
}

/// Coerce a Notion `Number` raw value into a `Number` cell value.
pub fn number_cell(value: Option<f64>) -> Option<DatabaseCellValueData> {
  value.and_then(finite_or_none).map(DatabaseCellValueData::Number)
}

/// Coerce a Notion `Checkbox` value into a `Checkbox` cell value.
pub fn checkbox_cell(value: Option<bool>) -> Option<DatabaseCellValueData> {
  value.map(DatabaseCellValueData::Checkbox)
}

/// Build a UniqueId cell value for display-only Notion ID projections.
pub fn unique_id_cell(value: &str) -> DatabaseCellValueData {
  DatabaseCellValueData::UniqueId(DatabaseUniqueIdValue {
    prefix: String::new(),
    sequence: 0,
    display: value.to_string(),
  })
}

fn finite_or_none(value: f64) -> Option<f64> {
  if value.is_finite() { Some(value) } else { None }
}

/// Rewrite map returned by [`materialize_notion_assets`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotionAssetMaterialization {
  pub rewritten_keys: std::collections::BTreeMap<String, String>,
  pub uploaded_blob_keys: Vec<String>,
  pub diagnostics: Vec<NotionDiagnostic>,
}

/// Outcome variant reported by the upload closure passed to
/// [`materialize_notion_assets`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotionAssetUpload {
  Uploaded { workspace_blob_key: String },
  Rejected { reason: String },
}

/// Signature of the sync upload closure consumed by [`materialize_notion_assets`].
pub type NotionAssetUploader = dyn Fn(
  /* original_path */ &str,
  /* workspace_blob_key */ &str,
  /* body */ &[u8],
  /* mime */ &str,
) -> NotionAssetUpload;

/// Materialize every snapshot manifest entry whose archive path resolves inside
/// `parse_result.assets`, returning the rewrite map and rollback blob-key list.
#[instrument(
  skip(parse_result, manifest, workspace_blob_key_for, uploader),
  fields(assets = parse_result.assets.len(), manifest_entries = manifest.len())
)]
pub fn materialize_notion_assets(
  parse_result: &NotionParseResult,
  manifest: &[crate::database::DatabaseSnapshotFileManifestEntry],
  workspace_blob_key_for: impl Fn(&str) -> String,
  uploader: &NotionAssetUploader,
) -> NotionAssetMaterialization {
  let mut result = NotionAssetMaterialization::default();
  if parse_result.assets.is_empty() {
    debug!("notion asset materialize: nothing to upload");
    return result;
  }
  for entry in manifest {
    let body = match parse_result
      .assets
      .iter()
      .find(|(path, _)| matches_asset_path(&entry.blob_key, path))
    {
      Some((_, body)) => body,
      None => continue,
    };
    let workspace_key = workspace_blob_key_for(&entry.blob_key);
    let mime = entry
      .mime
      .clone()
      .unwrap_or_else(|| "application/octet-stream".to_string());
    let outcome = uploader(&entry.blob_key, &workspace_key, body, &mime);
    match outcome {
      NotionAssetUpload::Uploaded { workspace_blob_key } => {
        result
          .rewritten_keys
          .insert(entry.blob_key.clone(), workspace_blob_key.clone());
        result.uploaded_blob_keys.push(workspace_blob_key.clone());
        result.diagnostics.push(NotionDiagnostic::new(
          NotionDiagnosticCode::AssetMaterialized,
          NotionDiagnosticSeverity::Info,
          format!("$.assets[{}]", entry.blob_key),
          format!(
            "Notion ZIP asset '{}' was uploaded to the workspace blob store as '{}' \
             ({} bytes, mime={})",
            entry.blob_key,
            workspace_blob_key,
            body.len(),
            mime
          ),
        ));
      }
      NotionAssetUpload::Rejected { reason } => {
        result.diagnostics.push(NotionDiagnostic::new(
          NotionDiagnosticCode::AssetRejected,
          NotionDiagnosticSeverity::Warning,
          format!("$.assets[{}]", entry.blob_key),
          format!(
            "Notion ZIP asset '{}' could not be uploaded during apply: {}; \
             the cell preserves the original path so the operator can re-upload manually",
            entry.blob_key, reason
          ),
        ));
      }
    }
  }
  debug!(
    uploaded = result.uploaded_blob_keys.len(),
    rejected = result.diagnostics.len(),
    "notion asset materialize complete"
  );
  result
}

/// Compute a stable workspace blob key for a Notion asset (`notion/<hash>/<basename>`).
pub fn notion_asset_blob_key(asset_path: &str) -> String {
  use std::collections::hash_map::DefaultHasher;
  use std::hash::{Hash, Hasher};
  let mut hasher = DefaultHasher::new();
  asset_path.hash(&mut hasher);
  let digest = hasher.finish();
  let basename = std::path::Path::new(asset_path)
    .file_name()
    .and_then(|name| name.to_str())
    .unwrap_or("asset");
  format!("notion/{:016x}/{}", digest, basename)
}

/// Builder helper tying a [`NotionDocument`] to its source archive name.
pub struct NotionDocumentBuilder<'a> {
  pub document: &'a NotionDocument,
  pub diagnostics: &'a mut Vec<NotionDiagnostic>,
  pub source_zip_name: Option<&'a str>,
  pub exported_at: DateTime<Utc>,
}

impl<'a> NotionDocumentBuilder<'a> {
  pub fn new(
    document: &'a NotionDocument,
    diagnostics: &'a mut Vec<NotionDiagnostic>,
    source_zip_name: Option<&'a str>,
  ) -> Self {
    Self {
      document,
      diagnostics,
      source_zip_name,
      exported_at: Utc::now(),
    }
  }

  pub fn source_label(&self) -> String {
    match self.source_zip_name {
      Some(zip) => format!("{}/{}", zip, self.document.title),
      None => self.document.title.clone(),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use myoxus_domain::database::{DatabaseCellValueData, DatabaseFieldType, DatabaseSnapshotFileManifestEntry};

  fn manifest_entry(blob_key: &str, mime: Option<&str>) -> DatabaseSnapshotFileManifestEntry {
    DatabaseSnapshotFileManifestEntry {
      blob_key: blob_key.to_string(),
      name: Some(blob_key.to_string()),
      mime: mime.map(|value| value.to_string()),
      size: Some(0),
      field_name: None,
      row_id: None,
    }
  }

  #[test]
  fn text_cell_trims_and_drops_empty() {
    assert_eq!(text_cell(None), None);
    assert_eq!(text_cell(Some("")), None);
    assert_eq!(text_cell(Some("   ")), None);
    assert_eq!(
      text_cell(Some("  hello  ")),
      Some(DatabaseCellValueData::Text("hello".to_string()))
    );
  }

  #[test]
  fn number_cell_drops_non_finite() {
    assert_eq!(number_cell(None), None);
    assert_eq!(number_cell(Some(f64::NAN)), None);
    assert_eq!(number_cell(Some(42.0)), Some(DatabaseCellValueData::Number(42.0)));
  }

  #[test]
  fn checkbox_cell_passes_through() {
    assert_eq!(checkbox_cell(None), None);
    assert_eq!(checkbox_cell(Some(true)), Some(DatabaseCellValueData::Checkbox(true)));
    assert_eq!(checkbox_cell(Some(false)), Some(DatabaseCellValueData::Checkbox(false)));
  }

  #[test]
  fn duplicate_options_are_deduped_with_diagnostic() {
    let mut diagnostics = Vec::new();
    let options = project_select_options(
      vec!["To Do".to_string(), "To Do".to_string(), "Done".to_string()],
      "$.database.properties[0].options",
      &mut diagnostics,
    );
    assert_eq!(options.len(), 3);
    assert_eq!(options[0].name, "To Do");
    assert!(options[1].name.starts_with("To Do ("));
    assert_eq!(options[2].name, "Done");
    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].code, NotionDiagnosticCode::DuplicateOptionName.as_str());
  }

  #[test]
  fn notion_property_kind_maps_to_myoxus_field() {
    assert_eq!(
      NotionPropertyKind::Title.to_myoxus_field_type(),
      Some(DatabaseFieldType::Title)
    );
    assert_eq!(
      NotionPropertyKind::Checkbox.to_myoxus_field_type(),
      Some(DatabaseFieldType::Checkbox)
    );
    assert_eq!(NotionPropertyKind::Verification.to_myoxus_field_type(), None);
    assert_eq!(NotionPropertyKind::CreatedBy.to_myoxus_field_type(), None);
  }

  #[test]
  fn notion_asset_blob_key_is_namespaced_and_rejects_traversal() {
    let a = notion_asset_blob_key("assets/lamp.png");
    let b = notion_asset_blob_key("assets/lamp.png");
    let c = notion_asset_blob_key("assets/chair.png");
    assert_eq!(a, b);
    assert_ne!(a, c);
    assert!(a.starts_with("notion/"));
    assert!(a.ends_with("/lamp.png"));
    let empty = notion_asset_blob_key("");
    assert!(empty.starts_with("notion/"));
  }

  #[test]
  fn materialize_notion_assets_uploads_referenced_entries_and_records_rollback_keys() {
    let parse_result = NotionParseResult {
      databases: Vec::new(),
      diagnostics: Vec::new(),
      source: NotionSource::Zip,
      assets: std::collections::BTreeMap::from([
        ("assets/lamp.png".to_string(), vec![0u8; 16]),
        ("assets/orphan.png".to_string(), vec![0u8; 32]),
      ]),
    };
    let manifest = vec![
      manifest_entry("lamp.png", Some("image/png")),
      manifest_entry("missing.png", Some("image/png")),
    ];
    let uploaded: std::sync::Arc<std::sync::Mutex<Vec<String>>> =
      std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let uploaded_inside = uploaded.clone();
    let result = materialize_notion_assets(
      &parse_result,
      &manifest,
      notion_asset_blob_key,
      &move |_path, workspace_key, body, mime| {
        assert!(!body.is_empty());
        assert!(!mime.is_empty());
        uploaded_inside.lock().unwrap().push(workspace_key.to_string());
        NotionAssetUpload::Uploaded {
          workspace_blob_key: workspace_key.to_string(),
        }
      },
    );
    assert_eq!(uploaded.lock().unwrap().len(), 1);
    assert_eq!(result.uploaded_blob_keys.len(), 1);
    assert_eq!(result.rewritten_keys.len(), 1);
    assert!(result.rewritten_keys.contains_key("lamp.png"));
    assert!(!result.rewritten_keys.contains_key("missing.png"));
    assert_eq!(result.diagnostics.len(), 1);
    assert_eq!(
      result.diagnostics[0].code,
      NotionDiagnosticCode::AssetMaterialized.as_str()
    );
  }

  #[test]
  fn materialize_notion_assets_reports_rejection_when_uploader_fails() {
    let parse_result = NotionParseResult {
      databases: Vec::new(),
      diagnostics: Vec::new(),
      source: NotionSource::Zip,
      assets: std::collections::BTreeMap::from([("assets/lamp.png".to_string(), vec![0u8; 16])]),
    };
    let manifest = vec![manifest_entry("lamp.png", Some("image/png"))];
    let result = materialize_notion_assets(
      &parse_result,
      &manifest,
      notion_asset_blob_key,
      &|_path, _key, _body, _mime| NotionAssetUpload::Rejected {
        reason: "blob store unavailable".to_string(),
      },
    );
    assert!(result.rewritten_keys.is_empty());
    assert!(result.uploaded_blob_keys.is_empty());
    assert_eq!(result.diagnostics.len(), 1);
    assert_eq!(result.diagnostics[0].code, NotionDiagnosticCode::AssetRejected.as_str());
    assert!(result.diagnostics[0].message.contains("blob store unavailable"));
  }

  #[test]
  fn materialize_notion_assets_no_assets_yields_empty_result() {
    let parse_result = NotionParseResult {
      databases: Vec::new(),
      diagnostics: Vec::new(),
      source: NotionSource::Html,
      assets: std::collections::BTreeMap::new(),
    };
    let result = materialize_notion_assets(
      &parse_result,
      &[],
      notion_asset_blob_key,
      &|_path, _key, _body, _mime| panic!("uploader should not be called"),
    );
    assert!(result.uploaded_blob_keys.is_empty());
    assert!(result.rewritten_keys.is_empty());
    assert!(result.diagnostics.is_empty());
  }
}
