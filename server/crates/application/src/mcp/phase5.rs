// SPDX-License-Identifier: AGPL-3.0-or-later
//! Application port and DTO contracts for Phase 5 MCP capabilities:
//! document governance (ACL, version diffs/lifecycle, trash & permanent delete,
//! standalone attachment pages), diagram validation & templates, and Office Hub
//! / blob text extraction / PDF history & cancel / workspace bundle exports.
//!
//! `myoxus-mcp` consumes [`McpPhase5Services`] exclusively as an application
//! port, keeping zero SQLx or infrastructure dependencies in the MCP crate.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use uuid::Uuid;
use zeroize::Zeroizing;

use myoxus_domain::entities::{DocDefaultRole, DocKind, DocRole, DocumentVersion};

/// Maximum decoded binary payload allowed to be returned inline as base64
/// for Office and workspace bundle exports (2 MiB). Larger artifacts still
/// succeed with `inline_base64_omitted = true` and authenticated download URLs.
pub const MAX_INLINE_PHASE5_BASE64_BYTES: usize = 2 * 1024 * 1024;

/// Maximum serialized Mermaid SVG size returned inline by `diagram_mermaid_validate` (512 KiB).
pub const MAX_MERMAID_SVG_BYTES: usize = 512 * 1024;

/// Typed application error returned by [`McpPhase5Services`].
#[derive(Debug, Error)]
pub enum McpPhase5Error {
  #[error("{0}")]
  InvalidInput(String),
  #[error("{0}")]
  Forbidden(String),
  #[error("{0}")]
  NotFound(String),
  #[error("{0}")]
  Conflict(String),
  #[error("{0}")]
  TooLarge(String),
  #[error("{0}")]
  Unavailable(String),
  #[error("{0}")]
  Internal(String),
}

pub type McpPhase5Result<T> = Result<T, McpPhase5Error>;

// ─── Document Governance (MCP-FC-17) ─────────────────────────────────────────

/// Effective per-document capability flags aligned with GraphQL `DocPermissionsType`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocPermissionFlags {
  pub doc_read: bool,
  pub doc_update: bool,
  pub doc_delete: bool,
  pub doc_trash: bool,
  pub doc_restore: bool,
  pub doc_publish: bool,
  pub doc_copy: bool,
  pub doc_duplicate: bool,
  pub doc_properties_read: bool,
  pub doc_properties_update: bool,
  pub doc_users_read: bool,
  pub doc_users_manage: bool,
  pub doc_transfer_owner: bool,
  pub doc_comments_read: bool,
  pub doc_comments_create: bool,
  pub doc_comments_delete: bool,
  pub doc_comments_resolve: bool,
}

/// Explicit user grant row returned when caller holds `DocAction::UsersRead`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocGrantedUserEntry {
  pub user_id: Uuid,
  pub name: String,
  pub email: String,
  pub role: String,
}

/// Output of `doc_permissions_get` and post-mutation readback of `doc_access_update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocPermissionsOutput {
  pub workspace_id: Uuid,
  pub external_id: String,
  pub effective_role: String,
  pub default_role: String,
  pub permissions: DocPermissionFlags,
  pub granted_users_visible: bool,
  pub granted_users: Vec<DocGrantedUserEntry>,
}

/// Single per-user grant change for `doc_access_update`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocAccessGrantChange {
  pub user_id: Uuid,
  pub role: DocRole,
}

/// Input for `doc_access_update`.
#[derive(Debug, Clone, Default)]
pub struct DocAccessUpdateInput {
  pub default_role: Option<DocDefaultRole>,
  pub grants: Vec<DocAccessGrantChange>,
  pub revoke_user_ids: Vec<Uuid>,
}

/// Output of `doc_access_update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocAccessUpdateOutput {
  pub permissions: DocPermissionsOutput,
  pub default_role_updated: bool,
  pub granted_count: usize,
  pub revoked_count: usize,
}

/// Diff run item for structured text comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocVersionDiffRun {
  pub kind: String,
  pub text: String,
}

/// Per-block diff summary in `doc_version_diff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocVersionBlockDiffItem {
  pub block_id: String,
  pub kind: String,
  pub from_flavour: Option<String>,
  pub to_flavour: Option<String>,
  pub from_text: Option<String>,
  pub to_text: Option<String>,
  pub from_children: Vec<String>,
  pub to_children: Vec<String>,
}

/// Per-block text diff entry in `doc_version_diff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocVersionTextDiffItem {
  pub block_id: String,
  pub from_text: String,
  pub to_text: String,
  pub removed_lines: Vec<String>,
  pub added_lines: Vec<String>,
  pub removed_words: Vec<String>,
  pub added_words: Vec<String>,
  pub runs: Vec<DocVersionDiffRun>,
}

/// Structured comparison notice in `doc_version_diff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocVersionDiffNotice {
  pub kind: String,
  pub block_id: Option<String>,
}

/// Output of `doc_version_diff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocVersionDiffOutput {
  pub workspace_id: Uuid,
  pub external_id: String,
  pub from_version_id: Uuid,
  pub to_version_id: Option<Uuid>,
  pub compared_against_current: bool,
  pub changed: bool,
  pub from_state_vector_sha256: String,
  pub to_state_vector_sha256: String,
  pub from_block_count: i32,
  pub to_block_count: i32,
  pub extraction_partial: bool,
  pub total_block_diffs: usize,
  pub returned_block_diffs: usize,
  pub truncated: bool,
  pub block_diffs: Vec<DocVersionBlockDiffItem>,
  pub text_diffs: Vec<DocVersionTextDiffItem>,
  pub notices: Vec<DocVersionDiffNotice>,
}

/// Input for `doc_version_update`.
#[derive(Debug, Clone, Default)]
pub struct DocVersionUpdateInput {
  pub label: Option<String>,
  /// `None` = unchanged, `Some(None)` = clear description, `Some(Some(val))` = update description.
  pub description: Option<Option<String>>,
  pub pinned: Option<bool>,
}

/// Output of `doc_history_capture`.
#[derive(Debug, Clone)]
pub struct DocHistoryCaptureOutput {
  pub history_id: i64,
  pub replayed: bool,
  pub version: Option<DocumentVersion>,
}

/// Trashed document entry returned by `trash_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashedDocItem {
  pub external_id: String,
  pub title: String,
  pub doc_kind: String,
  pub deleted_at: Option<DateTime<Utc>>,
}

/// Trashed database entry optionally returned by `trash_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashedDatabaseItem {
  pub id: Uuid,
  pub title: String,
  pub deleted_at: Option<DateTime<Utc>>,
  pub row_count: i64,
  pub field_count: i64,
  pub view_count: i64,
}

/// Output of `trash_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashListOutput {
  pub workspace_id: Uuid,
  pub documents: Vec<TrashedDocItem>,
  pub databases: Vec<TrashedDatabaseItem>,
  pub include_databases: bool,
}

/// Output of `doc_delete_permanently`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocPermanentDeleteOutput {
  pub workspace_id: Uuid,
  pub external_id: String,
  pub internal_doc_id: Option<Uuid>,
  pub status: String,
  pub deleted: bool,
  pub root_meta_removed: usize,
  pub reason: Option<String>,
}

/// Helper converting [`DocKind`] to stable snake_case API representation.
pub fn doc_kind_label(kind: DocKind) -> &'static str {
  match kind {
    DocKind::Content => "content",
    DocKind::Template => "template",
    DocKind::System => "system",
    DocKind::DatabaseRow => "database_row",
    DocKind::Overview => "overview",
    DocKind::Guide => "guide",
    DocKind::Internal => "internal",
  }
}

/// Helper converting [`DocRole`] to stable PascalCase GraphQL/ACL representation.
pub fn doc_role_label(role: DocRole) -> &'static str {
  match role {
    DocRole::Owner => "Owner",
    DocRole::Manager => "Manager",
    DocRole::Editor => "Editor",
    DocRole::Commenter => "Commenter",
    DocRole::Reader => "Reader",
    DocRole::External => "External",
    DocRole::None => "None",
  }
}

/// Helper converting [`DocDefaultRole`] to stable PascalCase representation.
pub fn doc_default_role_label(role: DocDefaultRole) -> &'static str {
  match role {
    DocDefaultRole::Editor => "Editor",
    DocDefaultRole::Viewer => "Reader",
  }
}

// ─── Rich Blocks & Diagrams (MCP-FC-18) ──────────────────────────────────────

/// Input for `attachment_page_create`.
#[derive(Debug, Clone)]
pub struct AttachmentPageCreateInput {
  pub blob_key: String,
  pub title: Option<String>,
  pub name: Option<String>,
  pub embed: bool,
  pub style: Option<String>,
}

/// Output of `attachment_page_create`.
#[derive(Debug, Clone)]
pub struct AttachmentPageCreateOutput {
  pub doc_id: Uuid,
  pub external_id: String,
  pub title: String,
  pub blob_key: String,
  pub filename: String,
  pub mime_type: String,
  pub size_bytes: i64,
}

/// Output of `diagram_mermaid_validate`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MermaidValidateOutput {
  pub valid: bool,
  pub diagram_type: Option<String>,
  pub diagnostics: Vec<String>,
  pub width: Option<f64>,
  pub height: Option<f64>,
  pub svg: Option<String>,
  pub svg_omitted: bool,
}

/// Filter parameters for `diagram_template_list`.
#[derive(Debug, Clone, Default)]
pub struct DiagramTemplateListFilter {
  pub format: Option<String>,
  pub diagram_type: Option<String>,
  pub category: Option<String>,
  pub complexity: Option<String>,
  pub locale: Option<String>,
}

/// Single curated diagram template entry inside a bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagramTemplateEntryOutput {
  pub id: String,
  pub diagram_type: String,
  pub category: String,
  pub complexity: String,
  pub title: String,
  pub description: String,
  pub tags: Vec<String>,
  pub has_preview: bool,
}

/// Workspace-enabled diagram template bundle summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagramTemplateBundleOutput {
  pub template_id: Uuid,
  pub revision_id: Uuid,
  pub slug: String,
  pub title: String,
  pub description: String,
  pub format: String,
  pub templates: Vec<DiagramTemplateEntryOutput>,
}

/// Output of `diagram_template_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagramTemplateListOutput {
  pub workspace_id: Uuid,
  pub locale: String,
  pub total_templates: usize,
  pub bundles: Vec<DiagramTemplateBundleOutput>,
}

/// Input for `diagram_template_get`.
#[derive(Debug, Clone)]
pub struct DiagramTemplateGetInput {
  pub revision_id: Uuid,
  pub template_id: String,
  pub locale: Option<String>,
  pub include_preview_svg: bool,
}

/// Output of `diagram_template_get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagramTemplateDetailOutput {
  pub workspace_id: Uuid,
  pub revision_id: Uuid,
  pub template_id: String,
  pub format: String,
  pub diagram_type: String,
  pub category: String,
  pub complexity: String,
  pub title: String,
  pub description: String,
  pub tags: Vec<String>,
  pub filename: String,
  pub content_type: String,
  pub source: String,
  pub preview_svg: Option<String>,
}

// ─── Office Hub, Blob Extraction, PDF Lifecycle & Bundles (MCP-FC-19) ────────

/// Conversion warning entry aligned with `myoxus_application::docx::ConversionWarning`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeConversionWarning {
  pub code: String,
  pub count: usize,
}

/// Input for `document_import_office`. Password is zeroized on drop and redacted from `Debug`.
#[derive(Clone)]
pub struct OfficeImportInput {
  pub blob_key: String,
  pub filename: Option<String>,
  pub title: Option<String>,
  pub password: Option<Zeroizing<String>>,
}

impl std::fmt::Debug for OfficeImportInput {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("OfficeImportInput")
      .field("blob_key", &self.blob_key)
      .field("filename", &self.filename)
      .field("title", &self.title)
      .field("has_password", &self.password.is_some())
      .finish()
  }
}

/// Output of `document_import_office`.
#[derive(Debug, Clone)]
pub struct OfficeImportOutput {
  pub doc_id: Uuid,
  pub external_id: String,
  pub title: String,
  pub format: String,
  pub warnings: Vec<OfficeConversionWarning>,
  pub best_effort: bool,
}

/// Supported Office export formats for `document_export_office`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OfficeExportKind {
  Docx,
  Odt,
}

impl OfficeExportKind {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::Docx => "docx",
      Self::Odt => "odt",
    }
  }
}

/// Output of `document_export_office`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeExportOutput {
  pub workspace_id: Uuid,
  pub external_id: String,
  pub format: String,
  pub filename: String,
  pub mime_type: String,
  pub size_bytes: usize,
  pub sha256: String,
  pub warnings: Vec<OfficeConversionWarning>,
  pub download_path: String,
  pub data_base64: Option<String>,
  pub inline_base64_omitted: bool,
}

/// Input for `blob_extract_text`.
#[derive(Debug, Clone)]
pub struct BlobExtractTextInput {
  pub key: String,
  pub filename: Option<String>,
  pub chunk_offset: usize,
  pub chunk_limit: usize,
  pub max_chars: usize,
}

/// One extracted text chunk returned by `blob_extract_text`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedTextChunkOutput {
  pub index: usize,
  pub chunk_type: String,
  pub start_offset: Option<usize>,
  pub end_offset: Option<usize>,
  pub content: String,
}

/// Output of `blob_extract_text`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlobExtractTextOutput {
  pub workspace_id: Uuid,
  pub key: String,
  pub format: String,
  pub title: Option<String>,
  pub language: Option<String>,
  pub page_count: Option<usize>,
  pub total_chunks: usize,
  pub returned_chunks: usize,
  pub chunk_offset: usize,
  pub next_chunk_offset: Option<usize>,
  pub truncated: bool,
  pub text: String,
  pub chunks: Vec<ExtractedTextChunkOutput>,
}

/// Delivery descriptor for a PDF export history entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfExportDeliveryOutput {
  pub available: bool,
  pub url: Option<String>,
  pub authentication: String,
  pub api_key_scope: String,
}

/// One history entry returned by `pdf_export_history_list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfExportHistoryItem {
  pub job_id: Uuid,
  pub workspace_id: Uuid,
  pub external_id: String,
  pub template_id: String,
  pub status: String,
  pub execution: String,
  pub created_at: DateTime<Utc>,
  pub started_at: Option<DateTime<Utc>>,
  pub finished_at: Option<DateTime<Utc>>,
  pub artifact_expires_at: Option<DateTime<Utc>>,
  pub page_count: Option<i32>,
  pub error_class: Option<String>,
  pub delivery: PdfExportDeliveryOutput,
}

/// Output of `pdf_export_cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfExportCancelOutput {
  pub job_id: Uuid,
  pub workspace_id: Uuid,
  pub external_id: String,
  pub status: String,
  pub cancelled: bool,
}

/// Bundle export format for `workspace_export_bundle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceBundleFormat {
  ObsidianVault,
  Selection,
}

impl WorkspaceBundleFormat {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::ObsidianVault => "obsidian_vault",
      Self::Selection => "selection",
    }
  }
}

/// Page serialization format for `workspace_export_bundle(format = "selection")`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SelectionPageFormat {
  #[default]
  Docx,
  Markdown,
  Pdf,
}

impl SelectionPageFormat {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::Docx => "docx",
      Self::Markdown => "markdown",
      Self::Pdf => "pdf",
    }
  }
}

/// Input for `workspace_export_bundle`.
#[derive(Debug, Clone)]
pub struct WorkspaceExportBundleInput {
  pub format: WorkspaceBundleFormat,
  pub external_ids: Vec<String>,
  pub page_format: SelectionPageFormat,
  pub inline_base64: bool,
}

/// Output of `workspace_export_bundle`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceExportBundleOutput {
  pub workspace_id: Uuid,
  pub format: String,
  pub filename: String,
  pub mime_type: String,
  pub size_bytes: usize,
  pub sha256: String,
  pub warning_count: usize,
  pub document_count: usize,
  pub download_path: String,
  pub download_method: String,
  pub download_body: Option<Value>,
  pub data_base64: Option<String>,
  pub inline_base64_omitted: bool,
}

// ─── Application Service Port ────────────────────────────────────────────────

/// Authoritative server capability port backing Phase 5 MCP tools.
///
/// Implemented in `myoxus-api` (`mcp_phase5.rs`) directly on top of the
/// existing GraphQL/REST application owners so no business logic is duplicated
/// and `myoxus-mcp` remains free of SQLx/infrastructure dependencies.
#[async_trait]
pub trait McpPhase5Services: Send + Sync {
  async fn doc_permissions_get(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    external_id: &str,
  ) -> McpPhase5Result<DocPermissionsOutput>;

  async fn doc_access_update(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    external_id: &str,
    input: DocAccessUpdateInput,
  ) -> McpPhase5Result<DocAccessUpdateOutput>;

  #[allow(clippy::too_many_arguments)]
  async fn doc_version_diff(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    external_id: &str,
    from_version_id: Uuid,
    to_version_id: Option<Uuid>,
    max_blocks: usize,
  ) -> McpPhase5Result<DocVersionDiffOutput>;

  async fn doc_version_update(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    version_id: Uuid,
    input: DocVersionUpdateInput,
  ) -> McpPhase5Result<DocumentVersion>;

  async fn doc_version_delete(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    version_id: Uuid,
  ) -> McpPhase5Result<bool>;

  async fn doc_history_capture(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    request_key: Uuid,
    name: Option<String>,
    description: Option<String>,
  ) -> McpPhase5Result<DocHistoryCaptureOutput>;

  async fn trash_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    limit: usize,
    include_databases: bool,
  ) -> McpPhase5Result<TrashListOutput>;

  async fn doc_delete_permanently(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    external_id: &str,
  ) -> McpPhase5Result<DocPermanentDeleteOutput>;

  async fn attachment_page_create(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    input: AttachmentPageCreateInput,
  ) -> McpPhase5Result<AttachmentPageCreateOutput>;

  async fn mermaid_validate(
    &self,
    source: &str,
    diagram_id: Option<&str>,
    include_svg: bool,
  ) -> McpPhase5Result<MermaidValidateOutput>;

  async fn diagram_template_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    filter: DiagramTemplateListFilter,
  ) -> McpPhase5Result<DiagramTemplateListOutput>;

  async fn diagram_template_get(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    input: DiagramTemplateGetInput,
  ) -> McpPhase5Result<DiagramTemplateDetailOutput>;

  async fn document_import_office(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    input: OfficeImportInput,
  ) -> McpPhase5Result<OfficeImportOutput>;

  async fn document_export_office(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    external_id: &str,
    format: OfficeExportKind,
    inline_base64: bool,
  ) -> McpPhase5Result<OfficeExportOutput>;

  async fn blob_extract_text(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    input: BlobExtractTextInput,
  ) -> McpPhase5Result<BlobExtractTextOutput>;

  async fn pdf_export_history_list(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    doc_id: Uuid,
    external_id: &str,
    limit: usize,
  ) -> McpPhase5Result<Vec<PdfExportHistoryItem>>;

  async fn pdf_export_cancel(
    &self,
    actor_id: Uuid,
    api_key_id: Uuid,
    job_id: Uuid,
  ) -> McpPhase5Result<PdfExportCancelOutput>;

  async fn workspace_export_bundle(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    input: WorkspaceExportBundleInput,
  ) -> McpPhase5Result<WorkspaceExportBundleOutput>;
}
