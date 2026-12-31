// SPDX-License-Identifier: AGPL-3.0-or-later
//! Application port contracts, DTOs, and pure OKF/cursor helpers for MCP Phase 4:
//! - `MCP-FC-14`: hybrid semantic & operator search, metadata index queries, RAG context matching,
//!   and unlinked mentions.
//! - `MCP-FC-15`: workspace metadata taxonomy catalog, custom properties/aliases/OKF declarations,
//!   and document review planning.
//! - `MCP-FC-16`: OKF v0.3 bundle validation, export, dry-run/apply import, workspace changelog
//!   projection, and structured verification attestation recording.
//!
//! `myoxus-mcp` consumes these traits without depending on SQLx or infrastructure crates.

use async_trait::async_trait;
use base64::Engine as _;
use chrono::{DateTime, NaiveDate, Utc};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::Sha256;
use uuid::Uuid;

use crate::doc::custom_properties::{DocumentCustomProperty, read_imported_okf_declarations};
use crate::document_metadata::review::ReviewPlanningView;
use crate::workspace_export::{ExportScope, OkfBundleValidationSummary};
use myoxus_domain::entities::{
  DocEditorKind, DocKind, DocumentMetadataFieldDefinition, DocumentMetadataValueDefinition, DocumentStatusSchema,
  DocumentStatusTransition, DocumentStatusValue, DocumentTypeDefinition, DocumentVersionKind,
  DocumentWorkspaceSettings, SearchDocument,
};
use myoxus_domain::workspace_import::WorkspaceImportPlacementMode;

/// Maximum inline base64 bytes for MCP binary bundle exports (2 MiB).
pub const MCP_INLINE_BASE64_MAX_BYTES: usize = 2 * 1024 * 1024;

/// Maximum serialized byte size for one `docs.meta.okf` declaration object.
pub const MAX_OKF_DECLARATIONS_BYTES: usize = 64 * 1024;

/// Maximum JSON nesting depth allowed inside `docs.meta.okf`.
pub const MAX_OKF_DECLARATIONS_DEPTH: usize = 8;

/// Maximum keys allowed inside one `docs.meta.okf` declaration map.
pub const MAX_OKF_DECLARATIONS_KEYS: usize = 64;

/// Standard OKF v0.3 concept frontmatter keys accepted in `docs.meta.okf`.
pub const STANDARD_OKF_CONCEPT_KEYS: &[&str] = &[
  "type",
  "title",
  "description",
  "status",
  "tags",
  "resource",
  "stale_after",
  "superseded_by",
  "generated",
  "verified",
  "sources",
  "computation",
  "runtime",
  "parameters",
  "executor",
  "attester",
];

/// Server-projected `x-myoxus-*` vendor keys derived exclusively from native governance metadata
/// at export time. Direct overrides inside `docs.meta.okf` are rejected to avoid stale shadowing.
pub const SERVER_PROJECTED_MYOXUS_OKF_KEYS: &[&str] = &[
  "x-myoxus-doc-id",
  "x-myoxus-workspace-id",
  "x-myoxus-document-number",
  "x-myoxus-classification",
  "x-myoxus-retention-policy",
  "x-myoxus-language",
  "x-myoxus-audience",
  "x-myoxus-version",
  "x-myoxus-native-status",
  "x-myoxus-journal-date",
];

/// Structured error boundary returned by [`McpPhase4Services`].
#[derive(Debug, thiserror::Error)]
pub enum McpPhase4Error {
  #[error("{0}")]
  Forbidden(String),
  #[error("{0}")]
  NotFound(String),
  #[error("{0}")]
  InvalidInput(String),
  #[error("{0}")]
  Conflict(String),
  #[error("RESULT_TOO_LARGE: {0}")]
  TooLarge(String),
  #[error("{0}")]
  Unavailable(String),
  #[error("{0}")]
  Internal(String),
}

pub type McpPhase4Result<T> = Result<T, McpPhase4Error>;

// ─── MCP-FC-14: Hybrid Search, Metadata Index, RAG, Unlinked Mentions ────────

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpSearchSortBy {
  #[default]
  Relevance,
  UpdatedAt,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpSortDirection {
  #[default]
  Desc,
  Asc,
}

/// Request for hybrid semantic/operator/metadata-filtered workspace document search.
#[derive(Debug, Clone)]
pub struct McpAdvancedSearchRequest {
  pub user_id: Uuid,
  pub workspace_id: Uuid,
  pub query: String,
  pub language: Option<String>,
  pub use_semantic_search: bool,
  pub tags: Vec<String>,
  pub folder_id: Option<String>,
  pub status_ids: Vec<Uuid>,
  pub document_type_ids: Vec<Uuid>,
  pub doc_kinds: Vec<DocKind>,
  pub editor_kind: Option<DocEditorKind>,
  pub primary_mode: Option<String>,
  pub sort_by: McpSearchSortBy,
  pub sort_direction: McpSortDirection,
  pub limit: usize,
  pub cursor: Option<String>,
}

/// One authorized hit returned by [`McpPhase4Services::advanced_search`].
#[derive(Debug, Clone)]
pub struct McpAdvancedSearchHit {
  pub doc: SearchDocument,
  pub external_id: String,
  pub snippet: String,
}

/// Result envelope for [`McpPhase4Services::advanced_search`].
#[derive(Debug, Clone)]
pub struct McpAdvancedSearchResult {
  pub hits: Vec<McpAdvancedSearchHit>,
  pub next_cursor: Option<String>,
  pub exhausted: bool,
  pub search_mode: &'static str,
  pub semantic_applied: bool,
  pub semantic_fallback_reason: Option<String>,
}

/// Request for structured cursor-paginated queries over `document_metadata_index`.
#[derive(Debug, Clone, Default)]
pub struct McpMetadataIndexQueryRequest {
  pub user_id: Uuid,
  pub workspace_id: Uuid,
  pub doc_kinds: Vec<DocKind>,
  pub editor_kind: Option<DocEditorKind>,
  pub is_workbook: Option<bool>,
  pub is_template: Option<bool>,
  pub primary_mode: Option<String>,
  pub document_type_ids: Vec<Uuid>,
  pub status_ids: Vec<Uuid>,
  pub classification_ids: Vec<Uuid>,
  pub tag_ids: Vec<Uuid>,
  pub review_due_before: Option<DateTime<Utc>>,
  pub review_due_after: Option<DateTime<Utc>>,
  pub valid_until_before: Option<DateTime<Utc>>,
  pub valid_until_after: Option<DateTime<Utc>>,
  pub limit: usize,
  pub cursor: Option<String>,
}

/// One ACL-authorized row projected from `document_metadata_index`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpMetadataIndexEntry {
  pub external_id: String,
  pub title: String,
  pub doc_kind: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub editor_kind: Option<String>,
  pub is_workbook: bool,
  pub is_template: bool,
  pub primary_mode: Option<String>,
  pub document_type_id: Option<Uuid>,
  pub document_type_label: Option<String>,
  pub status_id: Option<Uuid>,
  pub status_label: Option<String>,
  pub classification_id: Option<Uuid>,
  pub classification_label: Option<String>,
  pub responsible_user_id: Option<Uuid>,
  pub responsible_name: Option<String>,
  pub review_due_at: Option<DateTime<Utc>>,
  pub valid_until: Option<DateTime<Utc>>,
  pub journal_date: Option<NaiveDate>,
  pub current_version_id: Option<Uuid>,
  pub version_label: Option<String>,
  pub dirty_since_current_version: bool,
  pub tag_ids: Vec<Uuid>,
  pub can_publish: bool,
}

/// Paginated response for `document_metadata_index_query`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpMetadataIndexQueryResult {
  pub workspace_id: Uuid,
  pub items: Vec<McpMetadataIndexEntry>,
  pub total_matched: usize,
  pub next_cursor: Option<String>,
  pub exhausted: bool,
}

/// Request for semantic chunk retrieval (`rag_context_match`).
#[derive(Debug, Clone)]
pub struct McpRagContextMatchRequest {
  pub user_id: Uuid,
  pub workspace_id: Uuid,
  pub query: String,
  pub include_docs: bool,
  pub include_files: bool,
  pub doc_external_ids: Vec<String>,
  pub file_ids: Vec<String>,
  pub limit: i32,
  pub threshold: Option<f64>,
}

/// Embedding readiness summary for a workspace.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpRagEmbeddingStatus {
  pub configured: bool,
  pub model: String,
  pub dimensions: u32,
  pub total_docs: i64,
  pub embedded_docs: i64,
  pub processing: bool,
  pub failed: bool,
  pub available: bool,
  pub unavailable_reason: Option<String>,
}

/// One ACL-authorized semantic document chunk hit.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpRagDocMatch {
  pub external_id: String,
  pub title: String,
  pub chunk: i32,
  pub content: String,
  pub score: f64,
}

/// One workspace file embedding chunk hit.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpRagFileMatch {
  pub file_id: String,
  pub blob_id: Option<String>,
  pub name: String,
  pub mime_type: String,
  pub chunk: i32,
  pub content: String,
  pub score: f64,
}

/// Result envelope for `rag_context_match`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpRagContextMatchResult {
  pub workspace_id: Uuid,
  pub embedding_status: McpRagEmbeddingStatus,
  pub docs: Vec<McpRagDocMatch>,
  pub files: Vec<McpRagFileMatch>,
}

/// One ACL-authorized unlinked mention of a target document.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpUnlinkedMentionItem {
  pub source_external_id: String,
  pub source_title: String,
  pub matched_term: String,
  pub snippet: String,
  pub match_count: i32,
  pub updated_at: DateTime<Utc>,
}

/// Result envelope for `document_unlinked_mentions`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpUnlinkedMentionsResult {
  pub workspace_id: Uuid,
  pub target_external_id: String,
  pub terms_searched: Vec<String>,
  pub mentions: Vec<McpUnlinkedMentionItem>,
}

// ─── MCP-FC-15: Taxonomy Catalog, Custom Properties & Review Planning ────────

/// Document type entry projected in `document_metadata_catalog_get`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpCatalogDocumentType {
  pub id: Uuid,
  pub key: String,
  pub label: String,
  pub description: Option<String>,
  pub icon: Option<String>,
  pub color: Option<String>,
  pub is_active: bool,
  pub is_suggested: bool,
}

impl From<DocumentTypeDefinition> for McpCatalogDocumentType {
  fn from(value: DocumentTypeDefinition) -> Self {
    Self {
      id: value.id,
      key: value.key,
      label: value.label,
      description: value.description,
      icon: value.icon,
      color: value.color,
      is_active: value.is_active,
      is_suggested: value.is_suggested,
    }
  }
}

/// Status schema entry projected in `document_metadata_catalog_get`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpCatalogStatusSchema {
  pub id: Uuid,
  pub key: String,
  pub label: String,
  pub description: Option<String>,
  pub complexity: String,
  pub is_preset: bool,
  pub is_active: bool,
}

impl From<DocumentStatusSchema> for McpCatalogStatusSchema {
  fn from(value: DocumentStatusSchema) -> Self {
    Self {
      id: value.id,
      key: value.key,
      label: value.label,
      description: value.description,
      complexity: value.complexity,
      is_preset: value.is_preset,
      is_active: value.is_active,
    }
  }
}

/// Status value paired with its owning schema key for unambiguous discovery.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpMetadataCatalogStatusValue {
  pub id: Uuid,
  pub schema_id: Uuid,
  pub schema_key: String,
  pub key: String,
  pub label: String,
  pub description: Option<String>,
  pub color: Option<String>,
  pub icon: Option<String>,
  pub sort_order: i32,
  pub terminal: bool,
  pub is_active: bool,
  pub okf_status: String,
}

impl McpMetadataCatalogStatusValue {
  pub fn from_domain(schema_key: String, value: DocumentStatusValue) -> Self {
    Self {
      id: value.id,
      schema_id: value.schema_id,
      schema_key,
      key: value.key,
      label: value.label,
      description: value.description,
      color: value.color,
      icon: value.icon,
      sort_order: value.sort_order,
      terminal: value.terminal,
      is_active: value.is_active,
      okf_status: value.okf_status.as_str().to_string(),
    }
  }
}

/// Allowed status transition rule projected in `document_metadata_catalog_get`.
///
/// Surfaces both the native status keys/UUIDs and their mapped OKF v0.3 status
/// tiers (`draft`, `stable`, `deprecated`) together with prerequisite fields,
/// role gates, version creation mode, and date enforcement policy so callers
/// can plan `doc_metadata_update` + `doc_metadata_transition` without trial-and-error.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpMetadataCatalogStatusTransition {
  pub schema_id: Uuid,
  pub schema_key: String,
  pub from_status_id: Uuid,
  pub from_status_key: String,
  pub from_okf_status: String,
  pub to_status_id: Uuid,
  pub to_status_key: String,
  pub to_okf_status: String,
  pub required_roles: Vec<String>,
  pub required_metadata_fields: Vec<String>,
  pub creates_version: String,
  pub sets_version_kind: Option<String>,
  pub date_enforcement: String,
}

impl McpMetadataCatalogStatusTransition {
  pub fn from_domain(
    from_status: &McpMetadataCatalogStatusValue,
    to_status: &McpMetadataCatalogStatusValue,
    transition: DocumentStatusTransition,
  ) -> Self {
    Self {
      schema_id: from_status.schema_id,
      schema_key: from_status.schema_key.clone(),
      from_status_id: transition.from_status_id,
      from_status_key: from_status.key.clone(),
      from_okf_status: from_status.okf_status.clone(),
      to_status_id: transition.to_status_id,
      to_status_key: to_status.key.clone(),
      to_okf_status: to_status.okf_status.clone(),
      required_roles: transition.required_roles,
      required_metadata_fields: transition.required_metadata_fields,
      creates_version: transition.creates_version,
      sets_version_kind: transition
        .sets_version_kind
        .as_ref()
        .map(|kind| DocumentVersionKind::as_str(kind).to_string()),
      date_enforcement: transition.date_enforcement,
    }
  }
}

/// Metadata field definition projected in `document_metadata_catalog_get`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpCatalogFieldDefinition {
  pub key: String,
  pub label: String,
  pub enabled: bool,
  pub required_mode: String,
  pub editable_by: String,
  pub visible_in_header: bool,
  pub visible_in_properties: bool,
  pub visible_in_lists: bool,
  pub export_mode: String,
}

impl From<DocumentMetadataFieldDefinition> for McpCatalogFieldDefinition {
  fn from(value: DocumentMetadataFieldDefinition) -> Self {
    Self {
      key: value.key,
      label: value.label,
      enabled: value.enabled,
      required_mode: value.required_mode,
      editable_by: value.editable_by,
      visible_in_header: value.visible_in_header,
      visible_in_properties: value.visible_in_properties,
      visible_in_lists: value.visible_in_lists,
      export_mode: value.export_mode,
    }
  }
}

/// Metadata value definition projected in `document_metadata_catalog_get`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpCatalogValueDefinition {
  pub id: Uuid,
  pub field_key: String,
  pub key: String,
  pub label: String,
  pub description: Option<String>,
  pub color: Option<String>,
  pub icon: Option<String>,
  pub sort_order: i32,
  pub is_active: bool,
}

impl From<DocumentMetadataValueDefinition> for McpCatalogValueDefinition {
  fn from(value: DocumentMetadataValueDefinition) -> Self {
    Self {
      id: value.id,
      field_key: value.field_key,
      key: value.key,
      label: value.label,
      description: value.description,
      color: value.color,
      icon: value.icon,
      sort_order: value.sort_order,
      is_active: value.is_active,
    }
  }
}

/// Workspace document metadata default settings projected in `document_metadata_catalog_get`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpCatalogWorkspaceDocumentSettings {
  pub workspace_id: Uuid,
  pub status_schema_id: Option<Uuid>,
  pub default_status_id: Option<Uuid>,
  pub version_policy_id: Option<Uuid>,
  pub default_document_type_id: Option<Uuid>,
  pub default_classification_id: Option<Uuid>,
  pub default_retention_policy_id: Option<Uuid>,
  pub updated_at: DateTime<Utc>,
}

impl From<DocumentWorkspaceSettings> for McpCatalogWorkspaceDocumentSettings {
  fn from(value: DocumentWorkspaceSettings) -> Self {
    Self {
      workspace_id: value.workspace_id,
      status_schema_id: value.status_schema_id,
      default_status_id: value.default_status_id,
      version_policy_id: value.version_policy_id,
      default_document_type_id: value.default_document_type_id,
      default_classification_id: value.default_classification_id,
      default_retention_policy_id: value.default_retention_policy_id,
      updated_at: value.updated_at,
    }
  }
}

/// Complete workspace metadata taxonomy catalog (`document_metadata_catalog_get`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpMetadataCatalogResult {
  pub workspace_id: Uuid,
  pub document_types: Vec<McpCatalogDocumentType>,
  pub status_schemas: Vec<McpCatalogStatusSchema>,
  pub status_values: Vec<McpMetadataCatalogStatusValue>,
  pub status_transitions: Vec<McpMetadataCatalogStatusTransition>,
  pub field_definitions: Vec<McpCatalogFieldDefinition>,
  pub value_definitions: Vec<McpCatalogValueDefinition>,
  pub workspace_document_settings: Option<McpCatalogWorkspaceDocumentSettings>,
}

/// Current custom properties, aliases, and structured `docs.meta.okf` declarations.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpCustomPropertiesResult {
  pub external_id: String,
  pub aliases: Vec<String>,
  pub properties: Vec<DocumentCustomProperty>,
  pub okf_declarations: Map<String, Value>,
  pub updated_at: DateTime<Utc>,
}

/// Patch input for `doc_custom_properties_update`.
#[derive(Debug, Clone)]
pub struct McpCustomPropertiesUpdateRequest {
  pub user_id: Uuid,
  pub workspace_id: Uuid,
  pub doc_id: Uuid,
  pub aliases: Option<Vec<String>>,
  pub properties: Option<Vec<DocumentCustomProperty>>,
  pub okf_declarations: Option<Map<String, Value>>,
  pub replace_okf_declarations: bool,
}

// ─── MCP-FC-16: Full OKF v0.3 Bundle & Verification Operations ───────────────

/// Inventory item describing a stale, deprecated, or unverified OKF concept document.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpOkfConceptInventoryEntry {
  pub external_id: String,
  pub title: String,
  pub status: String,
  pub stale_after: Option<String>,
  pub last_verified_at: Option<String>,
}

/// Bounded inventory summary of stale, deprecated, and unverified concepts.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpOkfConceptInventory {
  pub reference_date: String,
  pub total_concepts: usize,
  pub stale_count: usize,
  pub deprecated_count: usize,
  pub unverified_count: usize,
  pub truncated: bool,
  pub stale: Vec<McpOkfConceptInventoryEntry>,
  pub deprecated: Vec<McpOkfConceptInventoryEntry>,
  pub unverified: Vec<McpOkfConceptInventoryEntry>,
}

/// Request for `okf_bundle_validate`.
#[derive(Debug, Clone)]
pub struct McpOkfBundleValidateRequest {
  pub user_id: Uuid,
  pub workspace_id: Uuid,
  pub scope: ExportScope,
  pub include_log: bool,
  pub include_lifecycle_fallback: bool,
  pub reference_date: NaiveDate,
}

/// Result for `okf_bundle_validate`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpOkfBundleValidateResult {
  pub workspace_id: Uuid,
  pub scope: ExportScope,
  pub scope_title: String,
  pub filename: String,
  pub conformance_status: String,
  pub valid: bool,
  pub clean: bool,
  pub document_count: usize,
  pub overview_count: usize,
  pub folder_count: usize,
  pub asset_count: usize,
  pub external_link_count: usize,
  pub estimated_uncompressed_bytes: usize,
  pub validation: OkfBundleValidationSummary,
  pub concept_inventory: McpOkfConceptInventory,
}

/// Request for `okf_bundle_export`.
#[derive(Debug, Clone)]
pub struct McpOkfBundleExportRequest {
  pub user_id: Uuid,
  pub workspace_id: Uuid,
  pub scope: ExportScope,
  pub include_log: bool,
  pub include_lifecycle_fallback: bool,
  pub license: Option<String>,
  pub description: Option<String>,
  pub inline_base64: bool,
  pub max_inline_bytes: usize,
}

/// Result for `okf_bundle_export`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpOkfBundleExportResult {
  pub workspace_id: Uuid,
  pub scope: ExportScope,
  pub filename: String,
  pub mime_type: String,
  pub size_bytes: u64,
  pub sha256: String,
  pub document_count: usize,
  pub overview_count: usize,
  pub folder_count: usize,
  pub asset_count: usize,
  pub include_log: bool,
  pub validation: OkfBundleValidationSummary,
  pub download_path: String,
  pub download_method: String,
  pub download_request_body: Value,
  pub data_base64: Option<String>,
  pub inline_base64_omitted: bool,
}

/// Request for `okf_bundle_import` (dry-run preview or applied Mode (a) import).
#[derive(Debug, Clone)]
pub struct McpOkfBundleImportRequest {
  pub user_id: Uuid,
  pub workspace_id: Uuid,
  pub blob_key: String,
  pub dry_run: bool,
  pub target_folder_id: Option<String>,
  pub placement_mode: WorkspaceImportPlacementMode,
}

/// Compact diagnostic entry returned by `okf_bundle_import`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpOkfImportDiagnostic {
  pub code: String,
  pub severity: String,
  pub message: String,
  pub source_path: Option<String>,
}

/// Result for `okf_bundle_import`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpOkfBundleImportResult {
  pub workspace_id: Uuid,
  pub dry_run: bool,
  pub applied: bool,
  pub apply_allowed: bool,
  pub import_id: Option<Uuid>,
  pub bundle_title: String,
  pub target_folder_id: Option<String>,
  pub placement_mode: String,
  pub concept_count: usize,
  pub overview_count: usize,
  pub folder_count: usize,
  pub asset_count: usize,
  pub skipped_log_count: usize,
  pub target_overview_preserved_existing: bool,
  pub validation: OkfBundleValidationSummary,
  pub diagnostics: Vec<McpOkfImportDiagnostic>,
  pub imported_document_external_ids: Vec<String>,
}

/// Request for `okf_log_read`.
#[derive(Debug, Clone)]
pub struct McpOkfLogReadRequest {
  pub user_id: Uuid,
  pub workspace_id: Uuid,
  pub scope: ExportScope,
  pub include_lifecycle_fallback: bool,
  pub limit: usize,
}

/// Structured entry in an OKF v0.3 changelog projection.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpOkfLogEntry {
  pub date: String,
  pub timestamp: Option<DateTime<Utc>>,
  pub kind: String,
  pub title: String,
  pub external_id: String,
  pub rel_path: String,
  pub summary: Option<String>,
  pub actor: Option<String>,
}

/// Result for `okf_log_read`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpOkfLogReadResult {
  pub workspace_id: Uuid,
  pub scope: ExportScope,
  pub entry_count: usize,
  pub markdown: String,
  pub entries: Vec<McpOkfLogEntry>,
}

/// Validated OKF v0.3 verification attestation written to `docs.meta.okf.verified`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OkfVerificationAttestation {
  pub verified_by: String,
  pub verified_at: String,
  pub method: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub evidence: Option<String>,
}

impl OkfVerificationAttestation {
  /// Project into canonical OKF v0.3 `verified[]` frontmatter entry JSON (`by`, `at`, `method`, optional `evidence`).
  pub fn to_frontmatter_json(&self) -> Value {
    let mut obj = Map::new();
    obj.insert("by".to_string(), json!(self.verified_by));
    obj.insert("at".to_string(), json!(self.verified_at));
    obj.insert("method".to_string(), json!(self.method));
    if let Some(evidence) = &self.evidence {
      obj.insert("evidence".to_string(), json!(evidence));
    }
    Value::Object(obj)
  }
}

/// Request for `okf_verification_record`.
#[derive(Debug, Clone)]
pub struct McpOkfVerificationRecordRequest {
  pub user_id: Uuid,
  pub workspace_id: Uuid,
  pub doc_id: Uuid,
  pub attestation: OkfVerificationAttestation,
  pub next_review_at: Option<DateTime<Utc>>,
}

/// Result for `okf_verification_record`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpOkfVerificationRecordResult {
  pub external_id: String,
  pub recorded: OkfVerificationAttestation,
  pub verified_count: usize,
  pub next_review_at: Option<DateTime<Utc>>,
  pub updated_at: DateTime<Utc>,
}

// ─── Authoritative Phase 4 Application Port Trait ────────────────────────────

/// Narrow application boundary exposing server-owned search, metadata taxonomy,
/// review planning, and OKF v0.3 services to `myoxus-mcp`.
#[async_trait]
pub trait McpPhase4Services: Send + Sync {
  async fn advanced_search(&self, req: McpAdvancedSearchRequest) -> McpPhase4Result<McpAdvancedSearchResult>;

  async fn query_metadata_index(
    &self,
    req: McpMetadataIndexQueryRequest,
  ) -> McpPhase4Result<McpMetadataIndexQueryResult>;

  async fn rag_context_match(&self, req: McpRagContextMatchRequest) -> McpPhase4Result<McpRagContextMatchResult>;

  async fn unlinked_mentions(
    &self,
    user_id: Uuid,
    workspace_id: Uuid,
    target_doc_id: Uuid,
    limit: usize,
  ) -> McpPhase4Result<McpUnlinkedMentionsResult>;

  async fn metadata_catalog(&self, user_id: Uuid, workspace_id: Uuid) -> McpPhase4Result<McpMetadataCatalogResult>;

  async fn custom_properties_get(
    &self,
    user_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> McpPhase4Result<McpCustomPropertiesResult>;

  async fn custom_properties_update(
    &self,
    req: McpCustomPropertiesUpdateRequest,
  ) -> McpPhase4Result<McpCustomPropertiesResult>;

  async fn review_planning_get(
    &self,
    user_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
  ) -> McpPhase4Result<ReviewPlanningView>;

  async fn review_planning_configure(
    &self,
    user_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    enabled: bool,
    expected_metadata_revision: i64,
    options: crate::document_metadata::review::ReviewPlanningConfigInput,
  ) -> McpPhase4Result<ReviewPlanningView>;

  async fn okf_bundle_validate(&self, req: McpOkfBundleValidateRequest) -> McpPhase4Result<McpOkfBundleValidateResult>;

  async fn okf_bundle_export(&self, req: McpOkfBundleExportRequest) -> McpPhase4Result<McpOkfBundleExportResult>;

  async fn okf_bundle_import(&self, req: McpOkfBundleImportRequest) -> McpPhase4Result<McpOkfBundleImportResult>;

  async fn okf_log_read(&self, req: McpOkfLogReadRequest) -> McpPhase4Result<McpOkfLogReadResult>;

  async fn okf_verification_record(
    &self,
    req: McpOkfVerificationRecordRequest,
  ) -> McpPhase4Result<McpOkfVerificationRecordResult>;
}

// ─── Pure Validation, Projection & Cursor Helpers ────────────────────────────

/// Validate an OKF v0.3 declarations patch destined for `docs.meta.okf`.
///
/// Enforces key hygiene, disallows direct overrides of server-projected `x-myoxus-*`
/// vendor keys, checks JSON nesting/size bounds, and validates structured OKF fields
/// (`status`, `stale_after`, `generated`, `verified`, `sources`).
pub fn validate_okf_declarations_patch(declarations: &Map<String, Value>) -> McpPhase4Result<()> {
  if declarations.len() > MAX_OKF_DECLARATIONS_KEYS {
    return Err(McpPhase4Error::InvalidInput(format!(
      "okf_declarations cannot contain more than {MAX_OKF_DECLARATIONS_KEYS} keys"
    )));
  }
  let serialized = serde_json::to_vec(declarations)
    .map_err(|_| McpPhase4Error::InvalidInput("okf_declarations must be valid JSON".to_string()))?;
  if serialized.len() > MAX_OKF_DECLARATIONS_BYTES {
    return Err(McpPhase4Error::InvalidInput(format!(
      "okf_declarations exceeds maximum size of {MAX_OKF_DECLARATIONS_BYTES} bytes"
    )));
  }

  for (key, value) in declarations {
    let trimmed = key.trim();
    if trimmed.is_empty() || trimmed != key || trimmed.chars().count() > 64 {
      return Err(McpPhase4Error::InvalidInput(format!(
        "invalid OKF declaration key: '{key}'"
      )));
    }
    if trimmed.chars().any(char::is_control) {
      return Err(McpPhase4Error::InvalidInput(format!(
        "OKF declaration key '{key}' must not contain control characters"
      )));
    }
    if SERVER_PROJECTED_MYOXUS_OKF_KEYS.contains(&trimmed) {
      return Err(McpPhase4Error::InvalidInput(format!(
        "OKF key '{trimmed}' is server-projected from native metadata and cannot be edited directly"
      )));
    }
    if !STANDARD_OKF_CONCEPT_KEYS.contains(&trimmed) && !myoxus_okf::is_vendor_key(trimmed) {
      return Err(McpPhase4Error::InvalidInput(format!(
        "unsupported OKF declaration key '{trimmed}'; use standard OKF v0.3 concept keys or x-* vendor extension keys"
      )));
    }
    check_json_depth(value, 0)?;
    if value.is_null() {
      continue;
    }
    match trimmed {
      "status" => {
        let valid = value
          .as_str()
          .is_some_and(|s| matches!(s, "draft" | "stable" | "deprecated"));
        if !valid {
          return Err(McpPhase4Error::InvalidInput(
            "OKF status must be one of: draft, stable, deprecated".to_string(),
          ));
        }
      }
      "stale_after" => {
        let valid = value.as_str().is_some_and(myoxus_okf::is_valid_okf_date_or_datetime);
        if !valid {
          return Err(McpPhase4Error::InvalidInput(
            "OKF stale_after must be YYYY-MM-DD or RFC 3339 date-time".to_string(),
          ));
        }
      }
      "generated" => {
        let obj = value
          .as_object()
          .ok_or_else(|| McpPhase4Error::InvalidInput("OKF generated must be an object".to_string()))?;
        let by = obj
          .get("by")
          .and_then(Value::as_str)
          .ok_or_else(|| McpPhase4Error::InvalidInput("OKF generated.by is required".to_string()))?;
        if !myoxus_okf::is_valid_actor(by) {
          return Err(McpPhase4Error::InvalidInput(
            "OKF generated.by must match actor format <human|agent|system|org|tool>:<id>".to_string(),
          ));
        }
        if let Some(at) = obj.get("at")
          && at
            .as_str()
            .is_none_or(|raw| !myoxus_okf::is_valid_okf_date_or_datetime(raw))
        {
          return Err(McpPhase4Error::InvalidInput(
            "OKF generated.at must be YYYY-MM-DD or RFC 3339 date-time".to_string(),
          ));
        }
      }
      "verified" => {
        let entries: Vec<&Value> = match value {
          Value::Array(items) => items.iter().collect(),
          Value::Object(_) => vec![value],
          _ => {
            return Err(McpPhase4Error::InvalidInput(
              "OKF verified must be an object or array of verification objects".to_string(),
            ));
          }
        };
        for entry in entries {
          let obj = entry
            .as_object()
            .ok_or_else(|| McpPhase4Error::InvalidInput("OKF verified entries must be objects".to_string()))?;
          let by = obj
            .get("by")
            .and_then(Value::as_str)
            .ok_or_else(|| McpPhase4Error::InvalidInput("OKF verified[].by is required".to_string()))?;
          if !myoxus_okf::is_valid_actor(by) {
            return Err(McpPhase4Error::InvalidInput(
              "OKF verified[].by must match actor format <human|agent|system|org|tool>:<id>".to_string(),
            ));
          }
          let at = obj
            .get("at")
            .and_then(Value::as_str)
            .ok_or_else(|| McpPhase4Error::InvalidInput("OKF verified[].at is required".to_string()))?;
          if !myoxus_okf::is_valid_okf_date_or_datetime(at) {
            return Err(McpPhase4Error::InvalidInput(
              "OKF verified[].at must be YYYY-MM-DD or RFC 3339 date-time".to_string(),
            ));
          }
        }
      }
      "sources" => {
        let items = value
          .as_array()
          .ok_or_else(|| McpPhase4Error::InvalidInput("OKF sources must be an array".to_string()))?;
        for entry in items {
          let obj = entry
            .as_object()
            .ok_or_else(|| McpPhase4Error::InvalidInput("OKF sources entries must be objects".to_string()))?;
          let resource = obj
            .get("resource")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
          if resource.is_none() {
            return Err(McpPhase4Error::InvalidInput(
              "each OKF sources entry requires a non-empty resource string".to_string(),
            ));
          }
        }
      }
      _ => {}
    }
  }
  Ok(())
}

fn check_json_depth(value: &Value, depth: usize) -> McpPhase4Result<()> {
  if depth > MAX_OKF_DECLARATIONS_DEPTH {
    return Err(McpPhase4Error::InvalidInput(format!(
      "okf_declarations exceeds maximum nesting depth of {MAX_OKF_DECLARATIONS_DEPTH}"
    )));
  }
  match value {
    Value::Array(items) => {
      for item in items {
        check_json_depth(item, depth + 1)?;
      }
    }
    Value::Object(map) => {
      for child in map.values() {
        check_json_depth(child, depth + 1)?;
      }
    }
    _ => {}
  }
  Ok(())
}

/// Validate and normalize one OKF v0.3 verification attestation.
pub fn validate_okf_verification_input(
  verified_at: Option<&str>,
  verified_by: Option<&str>,
  fallback_actor_id: Uuid,
  method: &str,
  evidence: Option<&str>,
) -> McpPhase4Result<OkfVerificationAttestation> {
  let at = match verified_at.map(str::trim).filter(|s| !s.is_empty()) {
    Some(raw) => {
      if !myoxus_okf::is_valid_okf_date_or_datetime(raw) {
        return Err(McpPhase4Error::InvalidInput(
          "verified_at must be a valid YYYY-MM-DD date or RFC 3339 timestamp".to_string(),
        ));
      }
      raw.to_string()
    }
    None => Utc::now().to_rfc3339(),
  };

  let by = match verified_by.map(str::trim).filter(|s| !s.is_empty()) {
    Some(raw) => {
      if !myoxus_okf::is_valid_actor(raw) {
        return Err(McpPhase4Error::InvalidInput(
          "verified_by must match OKF actor format <human|agent|system|org|tool>:<id>".to_string(),
        ));
      }
      raw.to_string()
    }
    None => format!("human:{fallback_actor_id}"),
  };

  let method_trimmed = method.trim();
  if method_trimmed.is_empty() || method_trimmed.chars().count() > 128 {
    return Err(McpPhase4Error::InvalidInput(
      "method must be 1..=128 characters".to_string(),
    ));
  }
  if method_trimmed.chars().any(char::is_control) {
    return Err(McpPhase4Error::InvalidInput(
      "method must not contain control characters".to_string(),
    ));
  }

  let evidence_clean = match evidence.map(str::trim).filter(|s| !s.is_empty()) {
    Some(raw) => {
      if raw.chars().count() > 2048 {
        return Err(McpPhase4Error::InvalidInput(
          "evidence exceeds maximum length of 2048 characters".to_string(),
        ));
      }
      if raw
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
      {
        return Err(McpPhase4Error::InvalidInput(
          "evidence must not contain non-whitespace control characters".to_string(),
        ));
      }
      Some(raw.to_string())
    }
    None => None,
  };

  Ok(OkfVerificationAttestation {
    verified_by: by,
    verified_at: at,
    method: method_trimmed.to_string(),
    evidence: evidence_clean,
  })
}

/// Merge or replace structured OKF v0.3 declarations into `docs.meta.okf`,
/// preserving unrelated keys and seeding from legacy `docs.meta.obsidian.properties`
/// when `docs.meta.okf` was not yet initialized.
pub fn merge_okf_declarations_into_meta(
  existing_meta: &Value,
  patch: &Map<String, Value>,
  replace: bool,
) -> McpPhase4Result<Value> {
  let mut root = existing_meta.as_object().cloned().unwrap_or_default();
  let mut okf_map = if replace {
    Map::new()
  } else {
    read_imported_okf_declarations(existing_meta)
  };
  for (key, value) in patch {
    if value.is_null() {
      okf_map.remove(key);
    } else {
      okf_map.insert(key.clone(), value.clone());
    }
  }
  if okf_map.len() > MAX_OKF_DECLARATIONS_KEYS {
    return Err(McpPhase4Error::InvalidInput(format!(
      "resulting okf_declarations exceeds {MAX_OKF_DECLARATIONS_KEYS} keys"
    )));
  }
  let size = serde_json::to_vec(&okf_map)
    .map_err(|_| McpPhase4Error::InvalidInput("okf_declarations serialization failed".to_string()))?
    .len();
  if size > MAX_OKF_DECLARATIONS_BYTES {
    return Err(McpPhase4Error::InvalidInput(format!(
      "resulting okf_declarations exceeds {MAX_OKF_DECLARATIONS_BYTES} bytes"
    )));
  }
  root.insert("okf".to_string(), Value::Object(okf_map));
  Ok(Value::Object(root))
}

/// Append one canonical OKF v0.3 verification attestation into `docs.meta.okf.verified`,
/// normalizing any legacy single-object `verified` entry into an array and preserving
/// all other OKF declarations.
pub fn append_okf_verification_to_meta(
  existing_meta: &Value,
  attestation: &OkfVerificationAttestation,
) -> McpPhase4Result<(Value, usize)> {
  let mut root = existing_meta.as_object().cloned().unwrap_or_default();
  let mut okf_map = read_imported_okf_declarations(existing_meta);
  let mut entries: Vec<Value> = match okf_map.remove("verified") {
    Some(Value::Array(items)) => items,
    Some(item @ Value::Object(_)) => vec![item],
    _ => Vec::new(),
  };
  entries.push(attestation.to_frontmatter_json());
  let count = entries.len();
  okf_map.insert("verified".to_string(), Value::Array(entries));
  let size = serde_json::to_vec(&okf_map)
    .map_err(|_| McpPhase4Error::InvalidInput("okf_declarations serialization failed".to_string()))?
    .len();
  if size > MAX_OKF_DECLARATIONS_BYTES {
    return Err(McpPhase4Error::InvalidInput(format!(
      "resulting okf_declarations exceeds {MAX_OKF_DECLARATIONS_BYTES} bytes"
    )));
  }
  root.insert("okf".to_string(), Value::Object(okf_map));
  Ok((Value::Object(root), count))
}

/// Parse an OKF `stale_after` string (`YYYY-MM-DD` or RFC 3339) into a calendar date.
pub fn parse_okf_stale_after_date(raw: &str) -> Option<NaiveDate> {
  if myoxus_okf::is_valid_okf_date(raw) {
    return NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok();
  }
  DateTime::parse_from_rfc3339(raw)
    .ok()
    .map(|dt| dt.with_timezone(&Utc).date_naive())
}

/// Extract the latest valid verification timestamp from an OKF declaration map, if any.
pub fn latest_valid_okf_verification(okf_map: &Map<String, Value>) -> Option<String> {
  let entries: Vec<&Value> = match okf_map.get("verified") {
    Some(Value::Array(items)) => items.iter().collect(),
    Some(item @ Value::Object(_)) => vec![item],
    _ => return None,
  };
  entries
    .into_iter()
    .filter_map(|entry| {
      let obj = entry.as_object()?;
      let by = obj.get("by").and_then(Value::as_str)?;
      let at = obj.get("at").and_then(Value::as_str)?;
      (myoxus_okf::is_valid_actor(by) && myoxus_okf::is_valid_okf_date_or_datetime(at)).then(|| at.to_string())
    })
    .max()
}

/// Render an OKF v0.3 `log.md` body from prebuilt [`myoxus_okf::OkfLogEntry`] rows.
pub fn render_okf_log_markdown(entries: &[myoxus_okf::OkfLogEntry]) -> String {
  myoxus_okf::render_log_md(entries)
}

/// Produce an HMAC-SHA256 authenticated offset cursor bound to `(domain, user_id, workspace_id, filter_fingerprint)`.
pub fn sign_phase4_cursor(
  domain: &[u8],
  user_id: Uuid,
  workspace_id: Uuid,
  filter_fingerprint: &[u8],
  offset: usize,
  signing_key: &[u8],
) -> String {
  let offset_u64 = offset as u64;
  let mut mac = Hmac::<Sha256>::new_from_slice(signing_key).expect("HMAC accepts arbitrary key lengths");
  mac.update(domain);
  mac.update(user_id.as_bytes());
  mac.update(workspace_id.as_bytes());
  mac.update(&offset_u64.to_be_bytes());
  mac.update(filter_fingerprint);
  let mut bytes = offset_u64.to_be_bytes().to_vec();
  bytes.extend_from_slice(&mac.finalize().into_bytes());
  base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Verify and decode an HMAC-SHA256 authenticated offset cursor.
pub fn verify_phase4_cursor(
  domain: &[u8],
  user_id: Uuid,
  workspace_id: Uuid,
  filter_fingerprint: &[u8],
  cursor: &str,
  signing_key: &[u8],
) -> McpPhase4Result<usize> {
  let invalid = || McpPhase4Error::InvalidInput("cursor is invalid or does not match query parameters".to_string());
  if cursor.len() > 256 {
    return Err(invalid());
  }
  let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
    .decode(cursor)
    .map_err(|_| invalid())?;
  if bytes.len() != 40 {
    return Err(invalid());
  }
  let offset_u64 = u64::from_be_bytes(bytes[..8].try_into().map_err(|_| invalid())?);
  let mut mac = Hmac::<Sha256>::new_from_slice(signing_key).expect("HMAC accepts arbitrary key lengths");
  mac.update(domain);
  mac.update(user_id.as_bytes());
  mac.update(workspace_id.as_bytes());
  mac.update(&offset_u64.to_be_bytes());
  mac.update(filter_fingerprint);
  mac.verify_slice(&bytes[8..]).map_err(|_| invalid())?;
  usize::try_from(offset_u64).map_err(|_| invalid())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn validates_okf_declarations_and_rejects_server_projected_myoxus_keys() {
    let mut valid = Map::new();
    valid.insert("description".into(), json!("System architecture overview"));
    valid.insert("resource".into(), json!("https://example.org/arch"));
    valid.insert("stale_after".into(), json!("2027-01-15"));
    valid.insert("x-custom-owner".into(), json!("team-core"));
    assert!(validate_okf_declarations_patch(&valid).is_ok());

    let mut invalid_vendor = Map::new();
    invalid_vendor.insert("x-myoxus-doc-id".into(), json!("spoofed"));
    assert!(validate_okf_declarations_patch(&invalid_vendor).is_err());

    let mut unknown_key = Map::new();
    unknown_key.insert("non_standard_key".into(), json!("nope"));
    assert!(validate_okf_declarations_patch(&unknown_key).is_err());
  }

  #[test]
  fn append_verification_preserves_legacy_obsidian_properties_and_normalizes_verified_array() {
    let existing = json!({
      "headerImage": "blob-1",
      "obsidian": {
        "properties": {
          "resource": "postgres://warehouse/orders",
          "verified": { "by": "human:alice", "at": "2026-09-01" }
        }
      }
    });
    let attestation = validate_okf_verification_input(
      Some("2026-12-20T10:00:00Z"),
      Some("agent:reviewer-1"),
      Uuid::new_v4(),
      "peer_review",
      Some("Cross-checked against production schema"),
    )
    .expect("valid attestation");

    let (updated, count) = append_okf_verification_to_meta(&existing, &attestation).expect("append verification");
    assert_eq!(count, 2);
    assert_eq!(updated["headerImage"], "blob-1");
    assert_eq!(updated["okf"]["resource"], "postgres://warehouse/orders");
    assert_eq!(updated["okf"]["verified"].as_array().unwrap().len(), 2);
    assert_eq!(updated["okf"]["verified"][1]["by"], "agent:reviewer-1");
    assert_eq!(updated["okf"]["verified"][1]["method"], "peer_review");
    assert_eq!(
      latest_valid_okf_verification(updated["okf"].as_object().unwrap()).as_deref(),
      Some("2026-12-20T10:00:00Z")
    );
  }

  #[test]
  fn phase4_cursor_binds_user_workspace_and_fingerprint() {
    let key = b"test-signing-key";
    let user = Uuid::new_v4();
    let workspace = Uuid::new_v4();
    let cursor = sign_phase4_cursor(b"phase4.test", user, workspace, b"filter-a", 42, key);
    assert_eq!(
      verify_phase4_cursor(b"phase4.test", user, workspace, b"filter-a", &cursor, key).unwrap(),
      42
    );
    assert!(verify_phase4_cursor(b"phase4.test", user, workspace, b"filter-b", &cursor, key).is_err());
    assert!(verify_phase4_cursor(b"phase4.test", Uuid::new_v4(), workspace, b"filter-a", &cursor, key).is_err());
  }
}
