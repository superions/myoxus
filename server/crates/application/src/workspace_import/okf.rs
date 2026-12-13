// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pure Open Knowledge Format (OKF) v0.3 bundle planning shared by preview and
//! apply for both Mode (a) existing-workspace and Mode (c) new-workspace
//! imports.
//!
//! Archive container parsing stays strictly in `myoxus-workspace-import` (which
//! has no `myoxus-okf` dependency); this module owns OKF v0.3 conformance
//! validation, `index.md` overview extraction, `log.md` exclusion, footnote
//! synthesis, OKF path-field rewriting, native metadata hint extraction, and
//! deterministic Yjs snapshot preparation.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use myoxus_domain::entities::DocKind;
use myoxus_domain::workspace_import::{WorkspaceImportPlacementMode, WorkspaceImportRecord, WorkspaceImportTargetMode};
use myoxus_okf::{
  OkfBundleFile, OkfBundleInput, OkfValidationReport, Severity, is_external_uri, parse_index_md,
  parse_markdown_frontmatter, resolve_relative_path, rewrite_okf_path_fields, validate_bundle,
};
use myoxus_workspace_import::{
  DecodedDocumentContent, DecodedWorkspace, DecodedWorkspaceTag, WorkspaceImportDiagnostic,
  WorkspaceImportDiagnosticCode,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map as JsonMap, Value as JsonValue};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::document_metadata::okf::synthesize_okf_footnote_definitions;
use crate::markdown::{
  AuthorizedMarkdownBatchDocument, AuthorizedMarkdownDocument, MarkdownBatchReferenceInventory, markdown_image_sources,
  prepare_markdown_batch_import, rewrite_markdown_image_sources,
};
use crate::workspace_export::{OkfBundleValidationFinding, OkfBundleValidationSummary};

/// Hard live-transaction safety caps for Mode (a) single-TX commits into an
/// active workspace.
pub const MAX_EXISTING_WORKSPACE_IMPORT_DOCS: usize = 2_000;
pub const MAX_EXISTING_WORKSPACE_IMPORT_BYTES: u64 = 512 * 1024 * 1024;

const MAX_PREVIEW_VALIDATION_FINDINGS: usize = 100;

/// Best-effort native Myoxus metadata hints extracted from standard OKF v0.3
/// fields and `x-myoxus-*` vendor extension keys during import.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OkfNativeMetadataHints {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub document_type_key: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub native_status_key: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub okf_status: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub document_number: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub classification_key: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub retention_policy_key: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub language_key: Option<String>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub audience_keys: Vec<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub review_due_at: Option<DateTime<Utc>>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub journal_date: Option<NaiveDate>,
}

/// Planned concept (`doc_kind = 'content'`) or overview (`doc_kind = 'overview'`)
/// document materialized by an OKF v0.3 bundle import.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OkfDocumentPlan {
  pub source_path: String,
  pub target_document_id: Uuid,
  pub doc_kind: DocKind,
  pub display_title: String,
  /// Organizer folder ID receiving the `type = 'doc'` link for `content` docs,
  /// or `None` when placed unfiled at workspace root (never set on `overview`).
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub organizer_folder_id: Option<String>,
  /// Organizer folder ID bound in `workspace_overview_documents` for `overview`
  /// docs (`None` means workspace-root overview `folder_id IS NULL`).
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub overview_folder_id: Option<String>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub tags: Vec<String>,
  #[serde(default)]
  pub native_metadata: OkfNativeMetadataHints,
  /// Structured OKF v0.3 declarations stored exclusively under `docs.meta.okf`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub okf_meta: Option<JsonValue>,
  pub prepared_content_hash: String,
  /// Prepared Yjs document bytes; omitted from durable preview JSON and rebuilt
  /// identically during Apply from the immutable staged source.
  #[serde(skip)]
  pub(crate) prepared_yjs: Vec<u8>,
}

impl PartialEq for OkfDocumentPlan {
  fn eq(&self, other: &Self) -> bool {
    self.source_path == other.source_path
      && self.target_document_id == other.target_document_id
      && self.doc_kind == other.doc_kind
      && self.display_title == other.display_title
      && self.organizer_folder_id == other.organizer_folder_id
      && self.overview_folder_id == other.overview_folder_id
      && self.tags == other.tags
      && self.native_metadata == other.native_metadata
      && self.okf_meta == other.okf_meta
      && self.prepared_content_hash == other.prepared_content_hash
  }
}

impl Eq for OkfDocumentPlan {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OkfFolderPlan {
  pub source_path: String,
  pub target_folder_id: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub parent_folder_id: Option<String>,
  pub name: String,
  /// Bound `overview` document external ID (UUID string) when this folder has
  /// prose in its `index.md`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub overview_doc_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OkfAssetPlan {
  pub source_path: String,
  pub target_asset_id: Uuid,
  pub size_bytes: u64,
  pub content_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OkfBundlePlan {
  pub bundle_title: String,
  pub target_workspace_id: Uuid,
  pub target_mode: WorkspaceImportTargetMode,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub target_folder_id: Option<String>,
  pub placement_mode: WorkspaceImportPlacementMode,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub root_overview_doc_id: Option<Uuid>,
  /// When `placement_mode == Direct` targeting an existing folder without a
  /// pre-existing overview, records `(existing_folder_id, new_overview_doc_id)`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub existing_folder_overview: Option<(String, Uuid)>,
  /// True when `placement_mode == Direct` skipped root `index.md` prose to
  /// avoid overwriting an already-present target overview.
  #[serde(default)]
  pub target_overview_preserved_existing: bool,
  pub concept_count: usize,
  pub overview_count: usize,
  pub skipped_log_count: usize,
  pub documents: Vec<OkfDocumentPlan>,
  pub folders: Vec<OkfFolderPlan>,
  pub assets: Vec<OkfAssetPlan>,
  pub labels: Vec<DecodedWorkspaceTag>,
  pub validation: OkfBundleValidationSummary,
  #[serde(default)]
  pub diagnostics: Vec<WorkspaceImportDiagnostic>,
}

/// Optional live-workspace context supplied when planning Mode (a) imports into
/// an existing workspace.
#[derive(Debug, Clone, Default)]
pub struct OkfPlanningContext {
  /// Authorized existing documents in `target_workspace_id` so same-workspace
  /// `myoxus://{target_ws}/{external_id}` links resolve natively.
  pub existing_authorized_docs: Vec<AuthorizedMarkdownDocument>,
  /// Whether the direct target overview slot (`folder_id = target_folder_id` or
  /// root `NULL`) already has a live overview document.
  pub target_slot_has_existing_overview: bool,
}

fn is_log_md_path(path: &str) -> bool {
  path
    .rsplit('/')
    .next()
    .is_some_and(|name| name.eq_ignore_ascii_case("log.md"))
}

fn is_index_md_path(path: &str) -> bool {
  path
    .rsplit('/')
    .next()
    .is_some_and(|name| name.eq_ignore_ascii_case("index.md"))
}

fn parent_dir(path: &str) -> Option<&str> {
  path.rsplit_once('/').map(|(dir, _)| dir)
}

fn target_id(namespace: Uuid, kind: &str, source_id: &str) -> Uuid {
  Uuid::new_v5(&namespace, format!("{kind}:{source_id}").as_bytes())
}

fn sanitize_folder_name(raw: &str, fallback: &str) -> String {
  let clean: String = raw
    .chars()
    .filter(|ch| !ch.is_control() && *ch != '/')
    .take(120)
    .collect();
  let trimmed = clean.trim();
  if trimmed.is_empty() {
    fallback.to_string()
  } else {
    trimmed.to_string()
  }
}

fn sanitize_doc_title(raw: &str, fallback: &str) -> String {
  let clean: String = raw.chars().filter(|ch| !ch.is_control()).take(256).collect();
  let trimmed = clean.trim();
  if trimmed.is_empty() {
    fallback.to_string()
  } else {
    trimmed.to_string()
  }
}

fn summarize_okf_validation(report: &OkfValidationReport) -> OkfBundleValidationSummary {
  OkfBundleValidationSummary {
    error_count: report.error_count,
    warning_count: report.warning_count,
    info_count: report.info_count,
    findings: report
      .findings
      .iter()
      .take(MAX_PREVIEW_VALIDATION_FINDINGS)
      .map(|finding| OkfBundleValidationFinding {
        code: finding.code.clone(),
        severity: match finding.severity {
          Severity::Error => "error".to_string(),
          Severity::Warning => "warning".to_string(),
          Severity::Info => "info".to_string(),
        },
        path: finding.path.clone(),
        line: finding.line,
        message: finding.message.clone(),
      })
      .collect(),
  }
}

/// Build the complete deterministic OKF v0.3 import plan for both Preview and
/// Apply. Pure over `record`, `decoded`, and `context` (zero I/O).
pub(super) fn plan_okf_bundle(
  record: &WorkspaceImportRecord,
  decoded: &DecodedWorkspace,
  context: &OkfPlanningContext,
) -> Result<OkfBundlePlan, WorkspaceImportDiagnostic> {
  let target_workspace_id = match record.target_mode {
    WorkspaceImportTargetMode::NewWorkspace => target_id(record.id, "workspace", "target"),
    WorkspaceImportTargetMode::ExistingWorkspace => record.target_workspace_id.ok_or_else(|| {
      WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportApplyBlocked,
        "existing-workspace OKF import requires targetWorkspaceId",
      )
    })?,
  };

  let mut diagnostics = Vec::new();
  let mut markdown_by_path: BTreeMap<String, &str> = BTreeMap::new();
  let mut total_payload_bytes = 0_u64;
  for doc in &decoded.documents {
    let DecodedDocumentContent::MarkdownUtf8(bytes) = &doc.content else {
      return Err(
        WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
          "OKF bundle entry is not UTF-8 Markdown",
        )
        .with_source_path(&doc.source_id),
      );
    };
    total_payload_bytes = total_payload_bytes.saturating_add(bytes.len() as u64);
    let text = std::str::from_utf8(bytes).map_err(|_| {
      WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
        "OKF bundle Markdown document is not valid UTF-8",
      )
      .with_source_path(&doc.source_id)
    })?;
    markdown_by_path.insert(doc.source_id.clone(), text);
  }
  for asset in &decoded.assets {
    total_payload_bytes = total_payload_bytes.saturating_add(asset.size_bytes);
  }

  // 1. Run canonical OKF v0.3 specification validation across the entire bundle.
  let bundle_input = OkfBundleInput {
    markdown_files: markdown_by_path
      .iter()
      .map(|(path, content)| OkfBundleFile {
        path: path.clone(),
        content: (*content).to_string(),
      })
      .collect(),
    asset_paths: decoded.assets.iter().map(|asset| asset.source_key.clone()).collect(),
  };
  let report = validate_bundle(&bundle_input);
  let validation = summarize_okf_validation(&report);

  for finding in report.findings.iter().take(MAX_PREVIEW_VALIDATION_FINDINGS) {
    let diag = match finding.severity {
      Severity::Error => {
        let code = if finding.code == "E007" {
          WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultYamlInvalid
        } else {
          WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid
        };
        WorkspaceImportDiagnostic::blocking(code, format!("[{}] {}", finding.code, finding.message))
      }
      Severity::Warning | Severity::Info => WorkspaceImportDiagnostic::informational(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultContentNormalized,
        format!("[{}] {}", finding.code, finding.message),
      ),
    };
    diagnostics.push(if finding.path.is_empty() {
      diag
    } else {
      diag.with_source_path(&finding.path)
    });
  }
  if report.error_count > MAX_PREVIEW_VALIDATION_FINDINGS {
    diagnostics.push(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
      format!(
        "OKF v0.3 validation reported {} total errors (display capped at {MAX_PREVIEW_VALIDATION_FINDINGS})",
        report.error_count
      ),
    ));
  }

  // 2. Classify archive Markdown files: skip `log.md` at every level, parse
  //    root and subfolder `index.md`, and collect concept `.md` files.
  let mut skipped_log_count = 0_usize;
  let mut root_index_title: Option<String> = None;
  let mut root_index_prose: Option<String> = None;
  let mut folder_titles: HashMap<String, String> = HashMap::new();
  let mut folder_overview_prose: BTreeMap<String, String> = BTreeMap::new();
  let mut concept_sources: Vec<(String, String, &str)> = Vec::new();

  for doc in &decoded.documents {
    let path = &doc.source_id;
    let source = markdown_by_path[path.as_str()];
    if is_log_md_path(path) {
      skipped_log_count += 1;
      continue;
    }
    if is_index_md_path(path) {
      let is_root = !path.contains('/');
      match parse_index_md(source, is_root) {
        Ok(parsed) => {
          // Recover human-readable child folder titles from index child links.
          for (label, target) in extract_index_folder_link_titles(source) {
            if let Some(resolved) = resolve_relative_path(path, &target)
              && let Some(child_dir) = parent_dir(&resolved)
              && !label.trim().is_empty()
            {
              folder_titles
                .entry(child_dir.to_string())
                .or_insert_with(|| label.trim().to_string());
            }
          }
          if is_root {
            root_index_title = parsed.title.filter(|t| !t.trim().is_empty());
            root_index_prose = parsed.overview_prose;
          } else if let Some(dir) = parent_dir(path) {
            if let Some(title) = parsed.title.filter(|t| !t.trim().is_empty()) {
              folder_titles.insert(dir.to_string(), title);
            }
            if let Some(prose) = parsed.overview_prose {
              folder_overview_prose.insert(dir.to_string(), prose);
            }
          }
        }
        Err(err) => {
          diagnostics.push(
            WorkspaceImportDiagnostic::blocking(
              WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
              format!("OKF index.md cannot be parsed: {err}"),
            )
            .with_source_path(path),
          );
        }
      }
      continue;
    }
    concept_sources.push((path.clone(), doc.title.clone(), source));
  }

  let bundle_title = sanitize_doc_title(
    root_index_title
      .as_deref()
      .or(decoded.unwrapped_root_dir.as_deref())
      .unwrap_or(&decoded.title),
    "OKF Bundle",
  );

  // 3. Deduplicate and reserve deterministic target asset IDs by content hash.
  let assets: Vec<OkfAssetPlan> = decoded
    .assets
    .iter()
    .map(|asset| OkfAssetPlan {
      source_path: asset.source_key.clone(),
      target_asset_id: target_id(record.id, "asset-content", &asset.content_hash),
      size_bytes: asset.size_bytes,
      content_hash: asset.content_hash.clone(),
    })
    .collect();
  let asset_id_by_path: HashMap<&str, Uuid> = assets
    .iter()
    .map(|asset| (asset.source_path.as_str(), asset.target_asset_id))
    .collect();
  let assets_size_by_path: BTreeMap<String, u64> = assets
    .iter()
    .map(|asset| (asset.source_path.clone(), asset.size_bytes))
    .collect();

  // 4. Plan Organizer folder hierarchy (parents strictly before children).
  let mut bundle_dir_paths = BTreeSet::<String>::new();
  for dir in &decoded.directories {
    if !dir.is_empty() && !dir.eq_ignore_ascii_case("assets") && !dir.starts_with("assets/") {
      insert_dir_and_ancestors(&mut bundle_dir_paths, dir);
    }
  }
  for (path, _, _) in &concept_sources {
    if let Some(dir) = parent_dir(path) {
      insert_dir_and_ancestors(&mut bundle_dir_paths, dir);
    }
  }
  for dir in folder_overview_prose.keys() {
    insert_dir_and_ancestors(&mut bundle_dir_paths, dir);
  }
  for dir in folder_titles.keys() {
    insert_dir_and_ancestors(&mut bundle_dir_paths, dir);
  }

  let use_wrapper_subfolder = record.target_mode == WorkspaceImportTargetMode::ExistingWorkspace
    && record.placement_mode == WorkspaceImportPlacementMode::NewSubfolder;

  let mut folders = Vec::<OkfFolderPlan>::new();
  let wrapper_folder_id = if use_wrapper_subfolder {
    let id = target_id(record.id, "folder", "__import_root__").to_string();
    folders.push(OkfFolderPlan {
      source_path: String::new(),
      target_folder_id: id.clone(),
      parent_folder_id: record.target_folder_id.clone(),
      name: sanitize_folder_name(&bundle_title, "OKF Import"),
      overview_doc_id: None,
    });
    Some(id)
  } else {
    None
  };

  let mut dir_to_folder_id: HashMap<String, String> = HashMap::new();
  // Sort by depth first so parent folders are always materialized before children.
  let mut sorted_dirs: Vec<String> = bundle_dir_paths.into_iter().collect();
  sorted_dirs.sort_by(|left, right| {
    left
      .matches('/')
      .count()
      .cmp(&right.matches('/').count())
      .then_with(|| left.cmp(right))
  });
  for dir in sorted_dirs {
    let folder_id = target_id(record.id, "folder", &dir).to_string();
    let parent_folder_id = match parent_dir(&dir) {
      Some(parent) => dir_to_folder_id.get(parent).cloned(),
      None => wrapper_folder_id.clone().or_else(|| record.target_folder_id.clone()),
    };
    let segment_fallback = dir.rsplit('/').next().unwrap_or(&dir);
    let name = folder_titles
      .get(&dir)
      .map(|title| sanitize_folder_name(title, segment_fallback))
      .unwrap_or_else(|| sanitize_folder_name(segment_fallback, "Folder"));
    dir_to_folder_id.insert(dir.clone(), folder_id.clone());
    folders.push(OkfFolderPlan {
      source_path: dir,
      target_folder_id: folder_id,
      parent_folder_id,
      name,
      overview_doc_id: None,
    });
  }

  // 5. Parse all concept frontmatter & reserve target IDs for concepts + overviews.
  struct ParsedConcept {
    source_path: String,
    target_doc_id: Uuid,
    display_title: String,
    frontmatter: JsonMap<String, JsonValue>,
    body_markdown: String,
    tags: Vec<String>,
    native_metadata: OkfNativeMetadataHints,
    yaml_error: Option<WorkspaceImportDiagnostic>,
  }

  let mut parsed_concepts: Vec<ParsedConcept> = Vec::with_capacity(concept_sources.len());
  let mut concept_id_by_path: HashMap<String, Uuid> = HashMap::with_capacity(concept_sources.len());
  for (path, fallback_title, source) in &concept_sources {
    let doc_id = target_id(record.id, "document", path);
    concept_id_by_path.insert(path.clone(), doc_id);
    match parse_markdown_frontmatter(source) {
      Ok((frontmatter, body)) => {
        let fm = frontmatter.unwrap_or_default();
        let display_title = fm
          .get("title")
          .and_then(JsonValue::as_str)
          .map(|s| sanitize_doc_title(s, fallback_title))
          .unwrap_or_else(|| sanitize_doc_title(fallback_title, "Untitled"));
        let tags = extract_okf_tags(&fm);
        let native_metadata = extract_native_metadata_hints(&fm);
        parsed_concepts.push(ParsedConcept {
          source_path: path.clone(),
          target_doc_id: doc_id,
          display_title,
          frontmatter: fm,
          body_markdown: body.to_string(),
          tags,
          native_metadata,
          yaml_error: None,
        });
      }
      Err(err) => {
        let diag = WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultYamlInvalid,
          format!("OKF YAML frontmatter is invalid: {err}"),
        )
        .with_source_path(path);
        parsed_concepts.push(ParsedConcept {
          source_path: path.clone(),
          target_doc_id: doc_id,
          display_title: sanitize_doc_title(fallback_title, "Untitled"),
          frontmatter: JsonMap::new(),
          body_markdown: String::new(),
          tags: Vec::new(),
          native_metadata: OkfNativeMetadataHints::default(),
          yaml_error: Some(diag),
        });
      }
    }
  }

  // Reserve overview doc IDs (`index.md` with remaining prose after stripping
  // generated index lists), honoring the Mode (a) Direct non-overwrite guard.
  struct PlannedOverviewSource {
    source_path: String,
    target_doc_id: Uuid,
    display_title: String,
    overview_folder_id: Option<String>,
    prose_markdown: String,
    is_existing_folder_direct: bool,
  }

  let mut planned_overviews: Vec<PlannedOverviewSource> = Vec::new();
  let mut root_overview_doc_id: Option<Uuid> = None;
  let mut existing_folder_overview: Option<(String, Uuid)> = None;
  let mut target_overview_preserved_existing = false;

  if let Some(prose) = root_index_prose {
    let direct_into_existing = record.target_mode == WorkspaceImportTargetMode::ExistingWorkspace
      && record.placement_mode == WorkspaceImportPlacementMode::Direct;
    if direct_into_existing && context.target_slot_has_existing_overview {
      target_overview_preserved_existing = true;
      diagnostics.push(
        WorkspaceImportDiagnostic::informational(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultContentNormalized,
          "Target already has an overview document; root index.md prose was skipped to avoid overwriting it",
        )
        .with_source_path("index.md"),
      );
    } else {
      let overview_id = target_id(record.id, "overview", "index.md");
      let overview_folder_id = if let Some(ref wrapper_id) = wrapper_folder_id {
        if let Some(folder) = folders.iter_mut().find(|f| f.target_folder_id == *wrapper_id) {
          folder.overview_doc_id = Some(overview_id);
        }
        Some(wrapper_id.clone())
      } else if let Some(ref existing_fid) = record.target_folder_id {
        existing_folder_overview = Some((existing_fid.clone(), overview_id));
        Some(existing_fid.clone())
      } else {
        root_overview_doc_id = Some(overview_id);
        None
      };
      planned_overviews.push(PlannedOverviewSource {
        source_path: "index.md".to_string(),
        target_doc_id: overview_id,
        display_title: bundle_title.clone(),
        overview_folder_id,
        prose_markdown: prose,
        is_existing_folder_direct: direct_into_existing && record.target_folder_id.is_some(),
      });
    }
  }

  for (dir, prose) in folder_overview_prose {
    let index_path = format!("{dir}/index.md");
    let Some(folder_id) = dir_to_folder_id.get(&dir).cloned() else {
      continue;
    };
    let overview_id = target_id(record.id, "overview", &index_path);
    if let Some(folder) = folders.iter_mut().find(|f| f.target_folder_id == folder_id) {
      folder.overview_doc_id = Some(overview_id);
    }
    let display_title = folder_titles
      .get(&dir)
      .cloned()
      .unwrap_or_else(|| dir.rsplit('/').next().unwrap_or(&dir).to_string());
    planned_overviews.push(PlannedOverviewSource {
      source_path: index_path,
      target_doc_id: overview_id,
      display_title: sanitize_doc_title(&display_title, "Overview"),
      overview_folder_id: Some(folder_id),
      prose_markdown: prose,
      is_existing_folder_direct: false,
    });
  }

  // Enforce Mode (a) bounded live-TX caps before heavy Markdown->Yjs conversion.
  let total_planned_docs = parsed_concepts.len() + planned_overviews.len();
  if record.target_mode == WorkspaceImportTargetMode::ExistingWorkspace {
    if total_planned_docs > MAX_EXISTING_WORKSPACE_IMPORT_DOCS {
      diagnostics.push(WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
        format!(
          "existing-workspace OKF import exceeds the live transaction cap ({total_planned_docs} > {MAX_EXISTING_WORKSPACE_IMPORT_DOCS} documents)"
        ),
      ));
    }
    if total_payload_bytes > MAX_EXISTING_WORKSPACE_IMPORT_BYTES {
      diagnostics.push(WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
        format!(
          "existing-workspace OKF import exceeds the live transaction cap ({total_payload_bytes} > {MAX_EXISTING_WORKSPACE_IMPORT_BYTES} bytes)"
        ),
      ));
    }
  }

  // 6. Prepare Markdown bodies (image URL normalization + OKF footnote
  //    synthesis) and build `MarkdownBatchReferenceInventory::new_myoxus_uri`
  //    so bundle-relative links AND same-workspace `myoxus://` links resolve.
  let mut prepared_concept_bodies: Vec<String> = Vec::with_capacity(parsed_concepts.len());
  for concept in &parsed_concepts {
    if concept.yaml_error.is_some() {
      prepared_concept_bodies.push(String::new());
      continue;
    }
    let with_footnotes = synthesize_okf_footnote_definitions(&concept.body_markdown, &concept.frontmatter);
    let normalized = rewrite_okf_markdown_images(&with_footnotes, &concept.source_path, &assets_size_by_path)
      .unwrap_or(with_footnotes);
    prepared_concept_bodies.push(normalized);
  }
  let mut prepared_overview_bodies: Vec<String> = Vec::with_capacity(planned_overviews.len());
  for overview in &planned_overviews {
    let normalized = rewrite_okf_markdown_images(&overview.prose_markdown, &overview.source_path, &assets_size_by_path)
      .unwrap_or_else(|_| overview.prose_markdown.clone());
    prepared_overview_bodies.push(normalized);
  }

  let mut batch_docs: Vec<AuthorizedMarkdownBatchDocument> = Vec::with_capacity(total_planned_docs);
  for concept in &parsed_concepts {
    batch_docs.push(AuthorizedMarkdownBatchDocument {
      external_id: concept.target_doc_id.to_string(),
      title: concept.display_title.clone(),
      path: concept.source_path.clone(),
    });
  }
  for overview in &planned_overviews {
    batch_docs.push(AuthorizedMarkdownBatchDocument {
      external_id: overview.target_doc_id.to_string(),
      title: overview.display_title.clone(),
      path: overview.source_path.clone(),
    });
  }

  let mut vault_sources: Vec<(&str, &str)> = Vec::with_capacity(total_planned_docs);
  for (concept, body) in parsed_concepts.iter().zip(&prepared_concept_bodies) {
    if concept.yaml_error.is_none() {
      vault_sources.push((concept.source_path.as_str(), body.as_str()));
    }
  }
  for (overview, body) in planned_overviews.iter().zip(&prepared_overview_bodies) {
    vault_sources.push((overview.source_path.as_str(), body.as_str()));
  }

  let inventory = MarkdownBatchReferenceInventory::new_myoxus_uri(
    target_workspace_id,
    context.existing_authorized_docs.iter().cloned(),
    batch_docs,
  )
  .and_then(|inv| inv.with_import_sources(vault_sources))
  .map_err(|_| {
    WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
      "OKF Markdown reference inventory cannot be constructed",
    )
  })?;

  let overview_id_by_path: HashMap<&str, Uuid> = planned_overviews
    .iter()
    .map(|ov| (ov.source_path.as_str(), ov.target_doc_id))
    .collect();

  // Map original `x-myoxus-doc-id` -> new target doc ID for rewriting internal
  // `myoxus://` frontmatter fields if any still reference exported IDs.
  let mut documents = Vec::<OkfDocumentPlan>::with_capacity(total_planned_docs);

  for (concept, body) in parsed_concepts.into_iter().zip(prepared_concept_bodies) {
    let organizer_folder_id = match parent_dir(&concept.source_path) {
      Some(dir) => dir_to_folder_id.get(dir).cloned(),
      None => wrapper_folder_id.clone().or_else(|| record.target_folder_id.clone()),
    };
    if let Some(err_diag) = concept.yaml_error {
      diagnostics.push(err_diag);
      documents.push(OkfDocumentPlan {
        source_path: concept.source_path,
        target_document_id: concept.target_doc_id,
        doc_kind: DocKind::Content,
        display_title: concept.display_title,
        organizer_folder_id,
        overview_folder_id: None,
        tags: Vec::new(),
        native_metadata: OkfNativeMetadataHints::default(),
        okf_meta: None,
        prepared_content_hash: String::new(),
        prepared_yjs: Vec::new(),
      });
      continue;
    }

    let lookup = inventory.for_source(&concept.source_path).map_err(|_| {
      WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
        "OKF concept document path cannot be resolved",
      )
      .with_source_path(&concept.source_path)
    })?;

    let prepared_yjs = match prepare_markdown_batch_import(&concept.display_title, &body, &lookup) {
      Ok(prepared) => prepared.yjs_binary,
      Err(error) => {
        diagnostics.push(
          WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
            format!("OKF concept document cannot be converted to native document: {error}"),
          )
          .with_source_path(&concept.source_path),
        );
        Vec::new()
      }
    };

    // Rewrite all 6 OKF path fields (`resource`, `sources[].resource`,
    // `superseded_by`, `computation`, `executor.resource`, `attester.resource`)
    // so bundle-relative targets become durable `myoxus://` URIs stored under
    // `docs.meta.okf`.
    let mut retained_okf = concept.frontmatter;
    let source_path_ref = concept.source_path.as_str();
    rewrite_okf_path_fields(&mut retained_okf, |_field, target| {
      if is_external_uri(target) {
        return None;
      }
      let resolved = resolve_relative_path(source_path_ref, target)?;
      if let Some(&target_doc_id) = concept_id_by_path.get(&resolved) {
        return Some(format!("myoxus://{target_workspace_id}/{target_doc_id}"));
      }
      if let Some(&target_asset_id) = asset_id_by_path.get(resolved.as_str()) {
        return Some(format!("myoxus://{target_workspace_id}/blob/{target_asset_id}"));
      }
      if let Some(&target_ov_id) = overview_id_by_path.get(resolved.as_str()) {
        return Some(format!("myoxus://{target_workspace_id}/{target_ov_id}"));
      }
      None
    });

    let prepared_content_hash = hash_prepared(&concept.display_title, &body);
    documents.push(OkfDocumentPlan {
      source_path: concept.source_path,
      target_document_id: concept.target_doc_id,
      doc_kind: DocKind::Content,
      display_title: concept.display_title,
      organizer_folder_id,
      overview_folder_id: None,
      tags: concept.tags,
      native_metadata: concept.native_metadata,
      okf_meta: (!retained_okf.is_empty()).then_some(JsonValue::Object(retained_okf)),
      prepared_content_hash,
      prepared_yjs,
    });
  }

  for (overview, body) in planned_overviews.into_iter().zip(prepared_overview_bodies) {
    let _ = overview.is_existing_folder_direct;
    let lookup = inventory.for_source(&overview.source_path).map_err(|_| {
      WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
        "OKF overview path cannot be resolved",
      )
      .with_source_path(&overview.source_path)
    })?;
    let prepared_yjs = match prepare_markdown_batch_import(&overview.display_title, &body, &lookup) {
      Ok(prepared) => prepared.yjs_binary,
      Err(error) => {
        diagnostics.push(
          WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
            format!("OKF overview prose cannot be converted to native document: {error}"),
          )
          .with_source_path(&overview.source_path),
        );
        Vec::new()
      }
    };
    let prepared_content_hash = hash_prepared(&overview.display_title, &body);
    documents.push(OkfDocumentPlan {
      source_path: overview.source_path,
      target_document_id: overview.target_doc_id,
      doc_kind: DocKind::Overview,
      display_title: overview.display_title,
      organizer_folder_id: None,
      overview_folder_id: overview.overview_folder_id,
      tags: Vec::new(),
      native_metadata: OkfNativeMetadataHints::default(),
      okf_meta: None,
      prepared_content_hash,
      prepared_yjs,
    });
  }

  let concept_count = documents.iter().filter(|d| d.doc_kind == DocKind::Content).count();
  let overview_count = documents.iter().filter(|d| d.doc_kind == DocKind::Overview).count();

  // Deduplicate tags across concept docs (case-insensitive, preserving first
  // display casing) and canonicalize per-doc tags to match label IDs so both
  // Mode (c) `plan_import` and Mode (a) name-merge stay consistent on mixed-case
  // tags across documents.
  let mut canonical_tag_by_lower: HashMap<String, String> = HashMap::new();
  let mut labels = Vec::new();
  for doc in &mut documents {
    let mut normalized_doc_tags = Vec::with_capacity(doc.tags.len());
    let mut doc_seen = BTreeSet::new();
    for raw_tag in &doc.tags {
      let Ok(normalized) = myoxus_domain::workspace_tags::WorkspaceTag::normalize_name(raw_tag) else {
        continue;
      };
      let lower = normalized.to_lowercase();
      let canonical = canonical_tag_by_lower
        .entry(lower.clone())
        .or_insert_with(|| {
          labels.push(DecodedWorkspaceTag {
            id: normalized.clone(),
            name: normalized.clone(),
            color_role: myoxus_domain::workspace_tags::WorkspaceTagColorRole::Grey
              .as_str()
              .to_string(),
            description: None,
            archived: false,
            archived_at: None,
          });
          normalized
        })
        .clone();
      if doc_seen.insert(lower) {
        normalized_doc_tags.push(canonical);
      }
    }
    doc.tags = normalized_doc_tags;
  }
  labels.sort_by(|left, right| left.name.cmp(&right.name));

  if skipped_log_count > 0 {
    diagnostics.push(WorkspaceImportDiagnostic::informational(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportActivityHistoryOmitted,
      format!(
        "{skipped_log_count} OKF log.md changelog file(s) were skipped during import (not imported as concept documents)"
      ),
    ));
  }

  Ok(OkfBundlePlan {
    bundle_title,
    target_workspace_id,
    target_mode: record.target_mode,
    target_folder_id: record.target_folder_id.clone(),
    placement_mode: record.placement_mode,
    root_overview_doc_id,
    existing_folder_overview,
    target_overview_preserved_existing,
    concept_count,
    overview_count,
    skipped_log_count,
    documents,
    folders,
    assets,
    labels,
    validation,
    diagnostics,
  })
}

fn insert_dir_and_ancestors(dirs: &mut BTreeSet<String>, dir: &str) {
  let trimmed = dir.trim_matches('/');
  if trimmed.is_empty() {
    return;
  }
  let mut acc = String::new();
  for segment in trimmed.split('/') {
    if segment.is_empty() {
      continue;
    }
    if !acc.is_empty() {
      acc.push('/');
    }
    acc.push_str(segment);
    dirs.insert(acc.clone());
  }
}

fn rewrite_okf_markdown_images(
  markdown: &str,
  source_path: &str,
  assets: &BTreeMap<String, u64>,
) -> Result<String, crate::markdown::ConversionError> {
  let mut replacements = HashMap::new();
  for source in markdown_image_sources(markdown) {
    if is_external_uri(&source) {
      continue;
    }
    // Pass raw Markdown destination to `resolve_relative_path`, which strips
    // query/fragment suffixes BEFORE percent-decoding once so filenames
    // containing `#`, `?`, or `%` are neither truncated nor double-decoded.
    if let Some(resolved) = resolve_relative_path(source_path, &source)
      && assets.contains_key(&resolved)
    {
      replacements.insert(source, encode_asset_path(&resolved));
    } else {
      let decoded_source = urlencoding::decode(&source)
        .map(|cow| cow.into_owned())
        .unwrap_or_else(|_| source.clone());
      if assets.contains_key(&decoded_source) {
        replacements.insert(source, encode_asset_path(&decoded_source));
      }
    }
  }
  if replacements.is_empty() {
    return Ok(markdown.to_string());
  }
  rewrite_markdown_image_sources(markdown, &replacements)
}

/// Extract `(label, target)` pairs for child `*/index.md` links inside an
/// `index.md` document so human-readable folder titles can be recovered even
/// when a child directory's own `index.md` omits a leading H1.
fn extract_index_folder_link_titles(markdown: &str) -> Vec<(String, String)> {
  use pulldown_cmark::{Event, Parser, Tag, TagEnd};

  let mut results = Vec::new();
  let mut active_dest: Option<String> = None;
  let mut active_label = String::new();

  for event in Parser::new(markdown) {
    match event {
      Event::Start(Tag::Link { dest_url, .. }) => {
        let dest = dest_url.as_ref();
        let trimmed = dest.split(['#', '?']).next().unwrap_or(dest);
        if trimmed.ends_with("/index.md") || trimmed == "index.md" {
          active_dest = Some(trimmed.to_string());
          active_label.clear();
        }
      }
      Event::Text(text) | Event::Code(text) if active_dest.is_some() => {
        active_label.push_str(&text);
      }
      Event::SoftBreak | Event::HardBreak if active_dest.is_some() => {
        active_label.push(' ');
      }
      Event::End(TagEnd::Link) => {
        if let Some(dest) = active_dest.take() {
          let label = active_label.trim().to_string();
          if !label.is_empty() {
            results.push((label, dest));
          }
          active_label.clear();
        }
      }
      _ => {}
    }
  }

  results
}

fn encode_asset_path(path: &str) -> String {
  path
    .split('/')
    .map(|segment| urlencoding::encode(segment).into_owned())
    .collect::<Vec<_>>()
    .join("/")
}

fn extract_okf_tags(fm: &JsonMap<String, JsonValue>) -> Vec<String> {
  let Some(raw) = fm.get("tags") else {
    return Vec::new();
  };
  let items: Vec<String> = match raw {
    JsonValue::Array(values) => values
      .iter()
      .filter_map(JsonValue::as_str)
      .map(|s| s.trim().trim_start_matches('#').to_string())
      .filter(|s| !s.is_empty())
      .collect(),
    JsonValue::String(value) => value
      .split(',')
      .map(|s| s.trim().trim_start_matches('#').to_string())
      .filter(|s| !s.is_empty())
      .collect(),
    _ => Vec::new(),
  };
  let mut seen = BTreeSet::new();
  let mut deduped = Vec::new();
  for tag in items {
    if seen.insert(tag.to_lowercase()) {
      deduped.push(tag);
    }
  }
  deduped
}

fn non_empty_str(fm: &JsonMap<String, JsonValue>, key: &str) -> Option<String> {
  fm.get(key)
    .and_then(JsonValue::as_str)
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .map(str::to_owned)
}

fn extract_native_metadata_hints(fm: &JsonMap<String, JsonValue>) -> OkfNativeMetadataHints {
  let audience_keys = match fm.get("x-myoxus-audience") {
    Some(JsonValue::Array(items)) => items
      .iter()
      .filter_map(JsonValue::as_str)
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_owned)
      .collect(),
    Some(JsonValue::String(single)) => single
      .split(',')
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_owned)
      .collect(),
    _ => Vec::new(),
  };

  let review_due_at = non_empty_str(fm, "stale_after").and_then(|raw| parse_okf_timestamp(&raw));
  let journal_date =
    non_empty_str(fm, "x-myoxus-journal-date").and_then(|raw| NaiveDate::parse_from_str(&raw, "%Y-%m-%d").ok());

  let okf_status =
    non_empty_str(fm, "status").filter(|status| matches!(status.as_str(), "draft" | "stable" | "deprecated"));

  OkfNativeMetadataHints {
    document_type_key: non_empty_str(fm, "type"),
    native_status_key: non_empty_str(fm, "x-myoxus-native-status"),
    okf_status,
    document_number: non_empty_str(fm, "x-myoxus-document-number").map(|s| s.chars().take(128).collect()),
    classification_key: non_empty_str(fm, "x-myoxus-classification"),
    retention_policy_key: non_empty_str(fm, "x-myoxus-retention-policy"),
    language_key: non_empty_str(fm, "x-myoxus-language"),
    audience_keys,
    review_due_at,
    journal_date,
  }
}

fn parse_okf_timestamp(value: &str) -> Option<DateTime<Utc>> {
  if let Ok(dt) = DateTime::parse_from_rfc3339(value) {
    return Some(dt.with_timezone(&Utc));
  }
  if let Ok(date) = NaiveDate::parse_from_str(value, "%Y-%m-%d") {
    let naive = date.and_hms_opt(0, 0, 0)?;
    return Some(Utc.from_utc_datetime(&naive));
  }
  None
}

fn hash_prepared(title: &str, body: &str) -> String {
  let mut hasher = Sha256::new();
  hasher.update(title.as_bytes());
  hasher.update([0]);
  hasher.update(body.as_bytes());
  hex::encode(hasher.finalize())
}
