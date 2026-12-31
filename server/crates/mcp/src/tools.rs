// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP tool handlers.
//!
//! Each tool maps onto one or more application-layer service calls.
//! Tools enforce scope checks and workspace ACL before performing operations.
//!
//! Tools implemented:
//! - `list_workspaces` — scope `read:workspaces`
//! - `list_pages`      — scope `read:docs`
//! - `read_doc`        — scope `read:docs`
//! - `search_docs`     — scope `read:docs`
//! - `create_page`     — scope `write:docs`
//! - `update_doc`      — scope `write:docs`
//! - `doc_patch`       — scope `write:docs`
//! - `delete_page`     — scope `write:docs`
//! - `restore_page`    — scope `write:docs`
//! - `page_projection_*` — bounded projection inspection and exact repair
//! - `folder_*`        — scope `read:docs` / `write:docs`
//! - `folder_entry_*`  — scope `read:docs` / `write:docs`
//! - Workspace Labels (`workspace_tag_*`, `document_tags_get/set`) use canonical
//!   Tag UUIDs, workspace-local document keys, and `read:docs` / `write:docs`.
//!   Set replaces the full ordered assignment; its retry key replays one result.
//! - `blob_*`          — scope `read:docs` / `write:docs`
//! - `doc_version_*`   — scope `read:docs` / `write:docs`
//! - `doc_metadata_*`  — scope `read:docs` / `write:docs`
//! - template/PDF tools — scope `read:workspaces`

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::Instant;

use futures_util::future::BoxFuture;

use myoxus_application::audit::AuditRecorder;
use myoxus_application::calendar::{CalendarService, NativeEventService};
use myoxus_application::database::DatabaseServices;
use myoxus_application::doc::DocService;
use myoxus_application::document_graph::DocumentGraphService;
use myoxus_application::document_template::DocumentTemplateService;
use myoxus_application::mcp::{McpDocumentOperations, McpIdempotencyRepository, McpMimePolicyReader};
use myoxus_application::metrics::MetricsService;
use myoxus_application::permission::PermissionService;
use myoxus_application::ports::blob_service::BlobService;
use myoxus_application::public::PublicRepository;
use myoxus_application::search::SearchIndexerService;
use myoxus_application::template_registry::{TemplateRegistryService, suggestions::TemplateSuggestionService};
use myoxus_application::workspace::WorkspaceService;
use myoxus_application::workspace_automation::WorkspaceAutomationService;
use myoxus_application::workspace_tags::WorkspaceTagService;
use rmcp::handler::server::tool::{ToolRoute, ToolRouter};
use rmcp::{RoleServer, service::RequestContext};
use serde_json::{Value, json};
use tracing::{debug, instrument};
use uuid::Uuid;

use crate::auth::McpAuthContext;
use crate::idempotency::{
  BeginOutcome as IdempotencyBeginOutcome, Guard as McpIdempotencyGuard, Requirement as IdempotencyRequirement,
};
use crate::protocol::{
  CallToolResult, McpToolError, tool_success, tool_success_with_summary, tool_success_with_summary_and_images,
};
use crate::tool_registry::{ToolAvailability, ToolDescriptor, find_tool};

#[path = "tools/activity.rs"]
mod activity;
#[path = "tools/automation.rs"]
mod automation;
#[path = "tools/branding.rs"]
mod branding;
#[path = "tools/calendar.rs"]
mod calendar;
#[path = "tools/database.rs"]
mod database;
#[path = "tools/database_assistants.rs"]
mod database_assistants;
#[path = "tools/database_phase6.rs"]
mod database_phase6;
#[path = "tools/database_search.rs"]
mod database_search;
#[path = "tools/diagrams.rs"]
mod diagrams;
#[path = "tools/doc_governance.rs"]
mod doc_governance;
#[path = "tools/document.rs"]
mod document;
pub(crate) use document::project_authorized_document;
#[path = "tools/comments.rs"]
mod comments;
#[path = "tools/document_image.rs"]
mod document_image;
#[path = "tools/document_import.rs"]
mod document_import;
#[path = "tools/document_reference.rs"]
mod document_reference;
#[path = "tools/document_semantics.rs"]
mod document_semantics;
#[path = "tools/document_template.rs"]
mod document_template;
pub(crate) use document_template::{DocumentTemplateGetRequest, DocumentTemplateListRequest};
#[path = "tools/folder.rs"]
mod folder;
pub(crate) use folder::{FolderPathEnsureRequest, FolderTreeRequest};
#[path = "tools/git_sync.rs"]
mod git_sync;
#[path = "tools/office_hub.rs"]
mod office_hub;
#[path = "tools/okf.rs"]
mod okf;
#[path = "tools/organization.rs"]
mod organization;
mod pdf_export;
#[path = "tools/presentation.rs"]
mod presentation;
#[path = "tools/tag.rs"]
mod tag;
#[path = "tools/transcription.rs"]
mod transcription;
#[path = "tools/word_doc.rs"]
mod word_doc;
#[path = "tools/workbook.rs"]
mod workbook;
#[path = "tools/xws.rs"]
mod xws;
pub(crate) use tag::{
  DocumentTagsGetRequest, WorkspaceTagGetRequest, WorkspaceTagLifecycleRequest, WorkspaceTagListRequest,
};
#[path = "tools/user.rs"]
mod user;
#[path = "tools/workspace.rs"]
pub(crate) mod workspace;

mod blobs;
mod doc_metadata;
mod doc_version;
mod pages;
mod shared;
mod templates;

#[cfg(test)]
mod tests;

use blobs::{
  blob_delete, blob_get_metadata, blob_list, blob_read, blob_upload, document_asset_upload_prepare, load_blob_metadata,
  require_completed_image_asset, sha256_hex,
};
use doc_metadata::{
  doc_custom_properties_get, doc_custom_properties_update, doc_metadata_get, doc_metadata_transition,
  doc_metadata_update, doc_metadata_validate, doc_review_planning_configure, doc_review_planning_get,
  document_metadata_catalog_get, load_document_metadata, parse_optional_string_patch,
};
use doc_version::{doc_version_create, doc_version_list};
pub(super) use pages::map_page_lifecycle_error;
use pages::{
  create_page, delete_page, document_graph_read, document_metadata_index_query, document_unlinked_mentions,
  folder_create, folder_delete, folder_entry_create, folder_entry_delete, folder_entry_list, folder_entry_update,
  folder_list, folder_overview_create, folder_overview_delete, folder_overview_get, folder_update, list_pages,
  list_workspaces, map_organizer_error, map_workspace_content_link_error, organizer_service, page_projection_inspect,
  page_projection_repair, page_projection_scan, rag_context_match, restore_page, search_docs, search_docs_for_user,
};
pub(crate) use pages::{readable_document_page, workspace_content_link_service};
pub(crate) use shared::document_replay_response;
pub(super) use shared::{
  ResolvedExternalDocument, resolve_external_document_for_mcp, resolve_external_document_ids_for_mcp,
  with_internal_document_identity,
};
use shared::{
  assert_doc_permission, assert_workspace_permission, authorized_markdown_references, begin_mcp_idempotency,
  begin_mcp_idempotency_with_payload, begin_optional_mcp_idempotency_with_payload, bounded_integer,
  build_mcp_import_options, check_workspace_membership, database_services, finish_or_abort_mcp_write,
  mcp_database_error, mcp_json_response, mcp_page, mcp_result_nested_string, mcp_result_payload, mcp_result_string,
  parse_mcp_cell_value, parse_mcp_cell_value_map, parse_mcp_import_content, parse_mcp_initial_cells,
  parse_optional_i64, parse_optional_string, parse_optional_uuid, parse_uuid, preflight_database_write,
  record_tool_observability, require_active_global_admin, require_mcp_database_scope, require_mcp_scope,
  required_string, resolve_doc_in_workspace,
};
use templates::{
  automation_run_retry, automation_run_stop, pdf_template_list, template_list_for_workspace,
  template_request_reconcile, template_suggestions,
};

const MCP_BLOB_READ_MAX_BYTES: u64 = 5 * 1024 * 1024;

const DOCUMENT_ASSET_PREFIX: &str = "assets/";

const DATABASE_READ_SCOPE: &str = "read:databases";

const DATABASE_WRITE_SCOPE: &str = "write:databases";

/// Optional shared global-organization owners for lifecycle, reads and memberships.
/// Reduced MCP runtimes omit the aggregate and therefore omit the tools
/// from discovery rather than exposing handlers that cannot enforce policy.
#[derive(Clone)]
pub struct McpOrganizationServices {
  pub lifecycle: Arc<myoxus_application::organization::OrganizationUnitLifecycleService>,
  pub reads: Option<myoxus_application::organization::OrganizationReadService>,
  pub memberships: Option<myoxus_application::organization::OrganizationMembershipService>,
  pub organizations: Arc<dyn myoxus_domain::repositories::OrganizationRepository>,
  pub units: Arc<dyn myoxus_domain::repositories::OrganizationUnitRepository>,
  pub auth: myoxus_application::auth::AuthService,
}

/// Optional shared user owner and fresh administrator authorization source.
#[derive(Clone)]
pub struct McpUserServices {
  pub users: myoxus_application::admin::AdminUserService,
  pub auth: myoxus_application::auth::AuthService,
}

/// Existing calendar application boundaries required by the five MCP calendar
/// adapters. Keeping them as one optional capability makes discovery fail
/// closed when either read or native-write behavior is unavailable.
#[derive(Clone)]
pub struct McpCalendarServices {
  pub calendar: Arc<CalendarService>,
  pub native_events: Arc<NativeEventService>,
}

/// Upload policy supplied by the API layer from existing server config.
#[derive(Clone)]
pub struct McpUploadPolicy {
  /// Maximum decoded blob payload accepted by MCP uploads.
  ///
  /// This is derived from the existing `storage.maxUploadMb` configuration so
  /// MCP cannot accept larger uploads than REST/GraphQL paths.
  pub max_upload_bytes: u64,
  /// Existing server-configured lifetime for signed storage URLs.
  pub signed_url_ttl_seconds: u64,
  /// Startup MIME allowlist fallback. Live `app_configs` values override it
  /// when a PostgreSQL pool is available.
  pub mime_allowlist: Vec<String>,
  /// Startup MIME blocklist fallback. Live `app_configs` values override it
  /// when a PostgreSQL pool is available.
  pub mime_blocklist: Vec<String>,
  /// Startup MIME validation mode fallback (`warn` or `strict`).
  pub mime_validation_mode: String,
  /// Live server-owned policy projection. Reduced tests must supply an explicit
  /// static implementation rather than relying on a transport fallback.
  pub mime_policy_reader: Arc<dyn McpMimePolicyReader>,
}

/// Shared state for MCP tool dispatch.
#[derive(Clone)]
pub struct McpToolState {
  pub assistant_packages: Option<Arc<myoxus_application::workspace::assistant_packages::AssistantPackageService>>,
  pub html_catalog: Option<Arc<dyn myoxus_public_render::HtmlRendererProvider>>,
  pub workspace_service: WorkspaceService,
  /// Shared authorized workspace-settings operation. Production always wires
  /// it; reduced tests that never expose workspace mutations may omit it.
  pub workspace_settings_service: Option<Arc<myoxus_application::workspace::WorkspaceSettingsService>>,
  /// Shared authorized overview lifecycle and cascading folder-delete owner.
  pub workspace_overview_lifecycle:
    Option<Arc<myoxus_application::workspace_overview::WorkspaceOverviewLifecycleService>>,
  /// Anonymous-publication state reader used for effective availability.
  pub public_repository: Option<Arc<dyn PublicRepository>>,
  /// Existing global publication and dynamic-route switches combined.
  pub public_delivery_enabled: bool,
  /// Shared document publication mutation owner.
  pub document_publication_service: Option<Arc<myoxus_application::public::DocumentPublicationService>>,
  pub doc_service: DocService,
  /// Shared GraphQL comment owner; absent reduced runtimes hide comment tools.
  pub comment_service: Option<Arc<myoxus_application::comment::CommentService>>,
  /// Configured public server origin used to recognize canonical document URLs.
  pub server_origin: Arc<str>,
  /// Authoritative ACL service used after MCP scope checks.
  ///
  /// MCP scopes say what a key may attempt globally; this service decides
  /// whether the key owner may perform that action in the target workspace/doc.
  pub permission_service: Arc<PermissionService>,
  pub search_indexer: Option<std::sync::Arc<SearchIndexerService>>,
  pub search_repository: Option<std::sync::Arc<dyn myoxus_domain::repositories::SearchRepository>>,
  pub database_services: Option<Arc<DatabaseServices>>,
  pub calendar: Option<Arc<McpCalendarServices>>,
  pub organization: Option<Arc<McpOrganizationServices>>,
  pub users: Option<Arc<McpUserServices>>,
  /// Authoritative workspace Tag catalog and document-assignment owner.
  ///
  /// Adapters deliberately call this service instead of repeating ACL or
  /// repository logic in MCP. `WorkspaceAction::Read` owns catalog reads and
  /// `WorkspaceAction::CreateDoc` owns Tag lifecycle edits because Tags are
  /// workspace-visible document metadata, not organizer administration. MCP
  /// `read:docs`/`write:docs` scopes remain the independent key boundary.
  pub workspace_tag_service: Option<Arc<WorkspaceTagService>>,
  pub document_graph_service: Option<Arc<DocumentGraphService>>,
  /// User-visible canonical document-template owner. This is deliberately
  /// separate from the global registry diagnostics and Database row templates.
  pub document_template_service: Option<Arc<DocumentTemplateService>>,
  pub template_registry: Option<TemplateRegistryService>,
  pub template_suggestions: Option<TemplateSuggestionService>,
  pub workspace_automation_service: Option<Arc<WorkspaceAutomationService>>,
  /// Shared authenticated PDF create/get owner; production requires durable receipts.
  pub pdf_export_service: Option<Arc<myoxus_application::pdf_export::service::PdfExportService>>,
  /// PDF-Export V2 template repository — used by `pdf_template_list`.
  pub pdf_template_repo: Option<std::sync::Arc<dyn myoxus_domain::repositories::PdfTemplateRepository>>,
  /// PDF-Export V2 workspace ↔ template assignment repository — used
  /// by `pdf_template_list` to filter to only the templates the
  /// workspace can actually use.
  pub pdf_assignment_repo:
    Option<std::sync::Arc<dyn myoxus_domain::repositories::PdfWorkspaceTemplateAssignmentRepository>>,
  /// Existing document metadata/version application capabilities.
  pub document_services: Arc<dyn McpDocumentOperations>,
  /// Authoritative presentation lifecycle, CRDT patching, WebP preview, and PPTX owner.
  pub presentation_service: Option<Arc<myoxus_application::pptx::PresentationService>>,
  /// Optional live WebSocket publisher for committed MCP workbook lifecycle & edit signals.
  pub workbook_publisher: Option<Arc<dyn myoxus_application::xlsx::WorkbookLivePublisher>>,
  /// Authoritative native Word document service (pre-wired in `WD-04b` for `WD-13`).
  pub word_doc_service: Option<Arc<myoxus_application::word_doc::WordDocService>>,
  /// Optional live WebSocket publisher for committed MCP Word document lifecycle & edit signals.
  pub word_doc_publisher: Option<Arc<dyn myoxus_application::word_doc::WordDocLivePublisher>>,
  /// Phase 4 search, metadata taxonomy/custom properties/review planning, and OKF v0.3 services.
  pub phase4_services: Option<Arc<dyn myoxus_application::mcp::phase4::McpPhase4Services>>,
  /// Phase 5 document governance, version diff/lifecycle, diagrams, and Office Hub services.
  pub phase5_services: Option<Arc<dyn myoxus_application::mcp::phase5::McpPhase5Services>>,
  /// Phase 6 database row content doc sync, task recurrence, and task-container assistant services.
  pub phase6_database_services: Option<Arc<dyn myoxus_application::mcp::phase6_database::McpPhase6DatabaseServices>>,
  /// Phase 6 calendar ICS/account metadata and workspace automation detail/mutation services.
  pub phase6_cal_auto_services:
    Option<Arc<dyn myoxus_application::mcp::phase6_calendar_automation::McpPhase6CalendarAutomationServices>>,
  /// Phase 6 XWS, Git Sync, inbox/activity/audit, and branding/PDF settings services.
  pub phase6_ops_services: Option<Arc<dyn myoxus_application::mcp::phase6_ops::McpPhase6OpsServices>>,
  /// Optional STT transcription service (`None` when STT is disabled or unconfigured, hiding tools from `tools/list`).
  pub transcription_services: Option<Arc<dyn myoxus_application::mcp::phase6_ops::McpTranscriptionServices>>,
  /// Durable MCP write replay boundary. Production injects PostgreSQL while
  /// reduced tests use the explicit in-memory repository.
  pub idempotency: Arc<dyn McpIdempotencyRepository>,
  /// Existing workspace blob service. Optional in reduced tests; blob tools
  /// fail closed with `-32002` when it is not wired.
  pub blob_service: Option<Arc<BlobService>>,
  /// Existing upload constraints used by MCP blob writes. Optional in reduced
  /// tests; mutating blob tools fail closed unless production wiring supplies it.
  pub upload_policy: Option<McpUploadPolicy>,
  /// Durable evidence recorder for low-volume MCP write and security events.
  pub audit_recorder: AuditRecorder,
  /// Existing business-metrics pipeline used for low-cardinality MCP counters.
  pub metrics_service: Arc<MetricsService>,
  /// Stable server secret used only to authenticate opaque document cursors.
  /// It must never be derived from a public API-key identifier.
  pub document_cursor_signing_key: Arc<[u8]>,
  /// Complete serialized document projection/export ceiling from server config.
  pub document_export_max_bytes: usize,
}

impl McpToolState {
  /// Capture optional service wiring once for discovery and call admission.
  pub fn tool_availability(&self) -> ToolAvailability {
    ToolAvailability {
      search: self.search_repository.is_some(),
      database: self.database_services.is_some(),
      assistant_packages: self.assistant_packages.is_some(),
      calendar: self.calendar.is_some(),
      organization: self.organization.is_some(),
      organization_reads: self.organization.as_ref().is_some_and(|o| o.reads.is_some()),
      organization_memberships: self.organization.as_ref().is_some_and(|o| o.memberships.is_some()),
      users: self.users.is_some(),
      comments: self.comment_service.is_some(),
      workspace_publication: self.public_repository.is_some(),
      workspace_settings: self.workspace_settings_service.is_some(),
      workspace_overview: self.workspace_overview_lifecycle.is_some(),
      document_publication: self.document_publication_service.is_some(),
      workspace_tags: self.workspace_tag_service.is_some(),
      document_graph: self.document_graph_service.is_some(),
      document_templates: self.document_template_service.is_some(),
      template_registry: self.template_registry.is_some(),
      template_suggestions: self.template_suggestions.is_some(),
      workspace_automation: self.workspace_automation_service.is_some(),
      pdf_export: self.pdf_export_service.is_some() && self.idempotency.document_transaction_recovery(),
      pdf_templates: self.pdf_template_repo.is_some() && self.pdf_assignment_repo.is_some(),
      document_persistence: true,
      idempotency: true,
      blob: self.blob_service.is_some(),
      blob_upload: self.upload_policy.is_some(),
      presentations: self.presentation_service.is_some(),
      word_docs: self.word_doc_service.is_some(),
      workbooks: self.workbook_publisher.is_some(),
      phase4: self.phase4_services.is_some(),
      phase5: self.phase5_services.is_some(),
      phase6_database: self.phase6_database_services.is_some(),
      phase6_cal_auto: self.phase6_cal_auto_services.is_some(),
      phase6_ops: self.phase6_ops_services.is_some(),
      transcription: self.transcription_services.is_some(),
    }
  }
}

// ─── Tool dispatch ────────────────────────────────────────────────────────────

/// Execute a `tools/call` request and project its handler response onto the
/// standard MCP result envelope.
#[instrument(skip(state, auth, params))]
pub async fn call_tool(
  tool_name: &str,
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<CallToolResult, McpToolError> {
  let descriptor =
    find_tool(tool_name).ok_or_else(|| McpToolError::protocol(-32601, format!("Unknown tool: {tool_name}")))?;
  call_known_tool(descriptor, params, auth, state, None).await
}

async fn call_known_tool(
  descriptor: &ToolDescriptor,
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
  context: Option<&RequestContext<RoleServer>>,
) -> Result<CallToolResult, McpToolError> {
  let result = execute_known_tool(descriptor, params, auth, state, context).await;
  match result {
    Ok(value) => {
      let mcp_images: Vec<(String, String)> = value
        .get("_mcpImages")
        .and_then(Value::as_array)
        .map(|items| {
          items
            .iter()
            .filter_map(|item| {
              let data = item.get("dataBase64").and_then(Value::as_str)?;
              let mime = item.get("mimeType").and_then(Value::as_str)?;
              Some((data.to_string(), mime.to_string()))
            })
            .collect()
        })
        .unwrap_or_default();
      let value = normalize_legacy_tool_result(value);
      if descriptor.name == "document_import" {
        let summary = document_import::summary(&value);
        Ok(tool_success_with_summary(value, summary))
      } else if matches!(
        descriptor.name.as_str(),
        "folder_tree" | "folder_path_ensure" | "folder_entry_place"
      ) {
        let summary = folder::summary(&descriptor.name, &value);
        Ok(tool_success_with_summary(value, summary))
      } else if descriptor.name == "presentation_preview" {
        let summary = presentation::summary(&descriptor.name, &value);
        Ok(tool_success_with_summary_and_images(value, summary, mcp_images))
      } else if matches!(descriptor.name.as_str(), "presentation_get" | "presentation_slide_get") {
        let summary = presentation::summary(&descriptor.name, &value);
        Ok(tool_success_with_summary(value, summary))
      } else if descriptor.name == "workbook_read_range" {
        let summary = workbook::summary(&descriptor.name, &value);
        Ok(tool_success_with_summary(value, summary))
      } else if matches!(
        descriptor.name.as_str(),
        "document_metadata_catalog_get" | "document_metadata_index_query" | "okf_bundle_validate"
      ) {
        let summary = okf::summary(&descriptor.name, &value);
        Ok(tool_success_with_summary(value, summary))
      } else {
        Ok(tool_success(value))
      }
    }
    Err((code, message)) => McpToolError::from_handler(code, message).into_tool_result(),
  }
}

/// Direct handler adapter retained for focused domain and integration tests.
/// It shares the SDK routes' bound handler and execution owner, but returns the
/// raw domain projection rather than an MCP tool-result envelope.
#[instrument(skip(state, auth, params))]
pub async fn dispatch_tool(
  tool_name: &str,
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  let descriptor = find_tool(tool_name).ok_or_else(|| (-32601, format!("Unknown tool: {tool_name}")))?;
  execute_known_tool(descriptor, params, auth, state, None).await
}

async fn execute_known_tool(
  descriptor: &ToolDescriptor,
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
  context: Option<&RequestContext<RoleServer>>,
) -> Result<Value, (i32, String)> {
  let started = Instant::now();
  debug!(tool = descriptor.name, "MCP tool dispatch started");
  let mut result = if !params.is_object() {
    Err((-32602, "Tool arguments must be an object".to_string()))
  } else if !auth.has_scope(descriptor.required_scope) {
    Err((-32003, format!("Scope '{}' required", descriptor.required_scope)))
  } else {
    (descriptor.handler)(params, auth, state, context).await
  };
  record_tool_observability(descriptor, params, auth, state, started, &result).await;
  if let Ok(value) = &mut result {
    value
      .as_object_mut()
      .map(|object| object.remove("_mcpInternalDocumentId"));
    crate::idempotency::strip_replay_marker(value);
  }
  result
}

fn normalize_legacy_tool_result(result: Value) -> Value {
  if let Some(structured) = result.get("structuredContent") {
    return structured.clone();
  }
  let Some(text) = result
    .get("content")
    .and_then(Value::as_array)
    .and_then(|content| content.first())
    .and_then(|item| item.get("text"))
    .and_then(Value::as_str)
  else {
    return result;
  };
  serde_json::from_str(text).unwrap_or_else(|_| json!({ "message": text }))
}

pub(crate) type ToolHandler = for<'a> fn(
  &'a Value,
  &'a McpAuthContext,
  &'a McpToolState,
  Option<&'a RequestContext<RoleServer>>,
) -> BoxFuture<'a, Result<Value, (i32, String)>>;

/// Native callers reuse the same read owner without impersonating an API key.
pub(crate) type NativeReadHandler =
  for<'a> fn(&'a Value, Uuid, &'a McpToolState) -> BoxFuture<'a, Result<Value, (i32, String)>>;

pub(crate) struct ToolHandlerBinding {
  pub key: ToolHandler,
  pub native_read: Option<NativeReadHandler>,
}

/// The canonical registry selects the handler; its existing owner checks target ACLs.
#[instrument(skip_all, fields(tool = tool_name, %user_id))]
pub async fn call_user_read_tool(
  tool_name: &str,
  params: &Value,
  user_id: Uuid,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  let descriptor = find_tool(tool_name).ok_or_else(|| (-32601, "Unknown tool".into()))?;
  let handler = descriptor
    .native_read
    .filter(|_| descriptor.services_available(state.tool_availability()))
    .ok_or_else(|| (-32002, "Native read tool is unavailable".into()))?;
  if !params.is_object() {
    return Err((-32602, "Tool arguments must be an object".into()));
  }
  let mut value = handler(params, user_id, state).await?;
  value
    .as_object_mut()
    .map(|object| object.remove("_mcpInternalDocumentId"));
  let value = normalize_legacy_tool_result(value);
  if serde_json::to_vec(&value)
    .map_err(|_| (-32002, "Tool output serialization failed".into()))?
    .len()
    > state.document_export_max_bytes
  {
    return Err((-32002, "Tool result exceeds the configured output bound".into()));
  }
  Ok(value)
}

/// Routes bind a fixed descriptor/handler pair before accepting requests. The
/// shared router is never disabled or rewritten for an individual caller.
pub(crate) fn tool_router() -> &'static ToolRouter<McpToolState> {
  static ROUTER: LazyLock<ToolRouter<McpToolState>> = LazyLock::new(|| {
    let mut router = ToolRouter::new();
    for descriptor in crate::tool_registry::tools() {
      router.add_route(ToolRoute::new_dyn(descriptor.public_tool(), move |context| {
        Box::pin(async move {
          let auth = crate::router::request_auth(&context.request_context)?;
          let params = Value::Object(context.arguments.unwrap_or_default());
          let operation = async {
            call_known_tool(
              descriptor,
              &params,
              auth,
              context.service,
              Some(&context.request_context),
            )
            .await
            .map(Into::into)
            .map_err(crate::router::tool_error)
          };
          if descriptor.access == crate::tool_registry::ToolAccess::Read {
            crate::router::cancellable_read(&context.request_context, operation).await
          } else {
            // Never drop an admitted write because a caller stops listening.
            // Its transaction/receipt owner still decides commit and recovery.
            operation.await
          }
        })
      }));
    }
    router
  });
  &ROUTER
}

/// Consumed once while building the catalog, not a second request-time router.
/// Domain adapters that own a multi-operation use case receive a bound literal
/// name; ordinary adapters are bound directly to their existing function.
pub(crate) fn handler_bindings() -> HashMap<&'static str, ToolHandlerBinding> {
  let mut bindings = HashMap::new();
  macro_rules! bind {
    ($name:literal, $handler:path, native_read $reader:path) => {
      let key: ToolHandler = |params, auth, state, _context| Box::pin($handler(params, auth, state));
      let native_read: NativeReadHandler = |params, user_id, state| Box::pin($reader(params, user_id, state));
      assert!(
        bindings
          .insert(
            $name,
            ToolHandlerBinding {
              key,
              native_read: Some(native_read)
            }
          )
          .is_none(),
        "duplicate MCP handler binding"
      );
    };
    ($name:literal, $handler:path) => {
      let handler: ToolHandler = |params, auth, state, _context| Box::pin($handler(params, auth, state));
      assert!(
        bindings
          .insert(
            $name,
            ToolHandlerBinding {
              key: handler,
              native_read: None
            }
          )
          .is_none(),
        "duplicate MCP handler binding"
      );
    };
    ($name:literal, named $handler:path) => {
      let handler: ToolHandler = |params, auth, state, _context| Box::pin($handler($name, params, auth, state));
      assert!(
        bindings
          .insert(
            $name,
            ToolHandlerBinding {
              key: handler,
              native_read: None
            }
          )
          .is_none(),
        "duplicate MCP handler binding"
      );
    };
    ($name:literal, $handler:path, $flag:literal) => {
      let handler: ToolHandler = |params, auth, state, _context| Box::pin($handler(params, auth, state, $flag));
      assert!(
        bindings
          .insert(
            $name,
            ToolHandlerBinding {
              key: handler,
              native_read: None
            }
          )
          .is_none(),
        "duplicate MCP handler binding"
      );
    };
    ($name:literal, contextual $handler:path) => {
      let handler: ToolHandler = |params, auth, state, context| Box::pin($handler(params, auth, state, context));
      assert!(
        bindings
          .insert(
            $name,
            ToolHandlerBinding {
              key: handler,
              native_read: None
            }
          )
          .is_none(),
        "duplicate MCP handler binding"
      );
    };
  }
  bind!("calendar_events_list", calendar::list);
  bind!("calendar_conflicts_check", calendar::check_conflicts);
  bind!("calendar_event_create", calendar::create);
  bind!("calendar_event_update", calendar::update);
  bind!("calendar_event_delete", calendar::delete);
  bind!("user_list", named user::call);
  bind!("user_get", named user::call);
  bind!("user_create", named user::call);
  bind!("user_update", named user::call);
  bind!("user_suspend", named user::call);
  bind!("user_enable", named user::call);
  bind!("user_reset_link", named user::call);
  bind!("user_set_admin", named user::call);
  bind!("user_delete", named user::call);
  bind!("organization_get", named organization::discover);
  bind!("organization_unit_type_list", named organization::discover);
  bind!("organization_unit_member_list", named organization::discover);
  bind!("user_organization_memberships", named organization::discover);
  bind!("organization_unit_list", organization::list);
  bind!("organization_unit_get", organization::get);
  bind!("organization_unit_delete_preview", organization::delete_preview);
  bind!("organization_unit_member_add", named organization::mutate_member);
  bind!("organization_unit_member_set_role", named organization::mutate_member);
  bind!("organization_unit_member_remove", named organization::mutate_member);
  bind!("organization_unit_create", organization::create);
  bind!("organization_unit_update", organization::update);
  bind!("organization_unit_move", organization::move_unit);
  bind!("organization_unit_set_status", organization::set_status);
  bind!("organization_unit_delete_permanent", organization::delete_permanent);
  bind!("list_workspaces", list_workspaces);
  bind!("workspace_owner_transfer", workspace::owner_transfer);
  bind!("workspace_management_unit_set", workspace::management_unit_set);
  bind!("workspace_member_invite", workspace::member_invite);
  bind!("workspace_invite_link_get", workspace::invite_link_get);
  bind!("workspace_invite_link_create", workspace::invite_link_create);
  bind!("workspace_invite_link_revoke", workspace::invite_link_revoke);
  bind!("comment_create", comments::create);
  bind!("comment_update", named comments::mutate);
  bind!("comment_set_resolved", named comments::mutate);
  bind!("comment_delete", named comments::mutate);
  bind!("comment_thread_mark_read", named comments::mutate);
  bind!("comment_threads_mark_all_read", named comments::mutate);
  bind!("comment_thread_list", named comments::read);
  bind!("comment_reply_list", named comments::read);
  bind!("comment_history_list", named comments::read);
  bind!("workspace_member_list", workspace::member_list);
  bind!("workspace_member_add", workspace::member_add);
  bind!("workspace_member_set_role", workspace::member_set_role);
  bind!("workspace_member_remove", workspace::member_remove);
  bind!("workspace_delete", workspace::delete);
  bind!("workspace_restore", workspace::restore);
  bind!("workspace_create", workspace::create);
  bind!("workspace_get", workspace::get, native_read workspace::get_for_user);
  bind!("workspace_update", workspace::update);
  bind!("list_pages", list_pages);
  bind!("read_doc", document::read_doc, native_read document::read_doc_for_user);
  bind!("doc_publication_get", document::publication_get);
  bind!("doc_publication_set", document::publication_set);
  bind!("search_docs", search_docs, native_read search_docs_for_user);
  bind!("create_page", create_page);
  bind!("document_import", contextual document_import::import_document);
  bind!("document_image_insert", document_image::insert);
  bind!("document_reference_insert", document_reference::insert);
  bind!("update_doc", document::update_doc);
  bind!("doc_patch", document::doc_patch);
  bind!("delete_page", delete_page);
  bind!("restore_page", restore_page);
  bind!("page_projection_scan", page_projection_scan);
  bind!("page_projection_inspect", page_projection_inspect);
  bind!("page_projection_repair", page_projection_repair);
  bind!("folder_tree", folder::tree);
  bind!("folder_path_ensure", folder::ensure_path);
  bind!("folder_entry_place", folder::place_entry);
  bind!("folder_list", folder_list);
  bind!("folder_create", folder_create);
  bind!("folder_update", folder_update);
  bind!("folder_delete", folder_delete);
  bind!("folder_overview_get", folder_overview_get);
  bind!("folder_overview_create", folder_overview_create);
  bind!("folder_overview_delete", folder_overview_delete);
  bind!("folder_entry_list", folder_entry_list);
  bind!("folder_entry_create", folder_entry_create);
  bind!("folder_entry_update", folder_entry_update);
  bind!("folder_entry_delete", folder_entry_delete);
  bind!("workspace_tag_list", tag::list);
  bind!("workspace_tag_get", tag::get);
  bind!("document_tags_get", tag::document_tags_get);
  bind!("workspace_tag_create", tag::create);
  bind!("workspace_tag_rename", tag::rename);
  bind!("workspace_tag_recolor", tag::recolor);
  bind!("workspace_tag_description_update", tag::description_update);
  bind!("workspace_tag_archive", tag::archive);
  bind!("workspace_tag_restore", tag::restore);
  bind!("workspace_tag_delete_permanently", tag::delete_permanently);
  bind!("document_tags_set", tag::document_tags_set);
  bind!("blob_list", blob_list);
  bind!("blob_get_metadata", blob_get_metadata);
  bind!("blob_read", blob_read);
  bind!("blob_upload", blob_upload);
  bind!("document_asset_upload_prepare", document_asset_upload_prepare);
  bind!("blob_delete", blob_delete);
  bind!("template_list_for_workspace", template_list_for_workspace);
  bind!("template_request_reconcile", template_request_reconcile);
  bind!("document_template_list", document_template::list);
  bind!("document_template_get", document_template::get);
  bind!("document_template_create", document_template::create);
  bind!("document_template_instantiate", document_template::instantiate);
  bind!("document_template_mark", document_template::mark);
  bind!("document_template_unmark", document_template::unmark);
  bind!("pdf_template_list", pdf_template_list);
  bind!("pdf_export_create", pdf_export::create);
  bind!("pdf_export_get", pdf_export::get);
  bind!("database_view_get", database::view_get);
  bind!("database_view_create", named database::view_mutate);
  bind!("database_view_update", named database::view_mutate);
  bind!("database_view_delete", named database::view_mutate);
  bind!("database_view_reorder", named database::view_mutate);
  bind!("database_assistants_list", database_assistants::list);
  bind!("database_assistant_prepare", database_assistants::prepare);
  bind!("database_assistant_status", database_assistants::request_status, false);
  bind!("database_assistant_stop", database_assistants::request_status, true);
  bind!("database_get", database::get, native_read database::get_for_user);
  bind!("database_create", database::schema_create);
  bind!("database_field_create", named database::field_mutate);
  bind!("database_field_update", named database::field_mutate);
  bind!("database_field_delete", named database::field_mutate);
  bind!("database_field_reorder", named database::field_mutate);
  bind!("database_update", named database::schema_mutate);
  bind!("database_trash", named database::schema_mutate);
  bind!("database_restore", named database::schema_mutate);
  bind!("database_delete_permanently", named database::schema_mutate);
  bind!("database_list", database::list, native_read database::list_for_user);
  bind!("database_query", database::query, native_read database::query_for_user);
  bind!("database_csv_export", database::csv_export);
  bind!("database_json_export", database::json_export);
  bind!("database_json_import_preview", database::json_import_preview);
  bind!("database_json_import", database::json_import);
  bind!("database_notion_export", database::notion_export);
  bind!("database_notion_import_preview", database::notion_import_preview);
  bind!("database_notion_import", database::notion_import);
  bind!("database_row_create", database::row_create);
  bind!("database_cell_update", database::cell_update);
  bind!("database_row_get", database::row_get);
  bind!("database_row_update", database::row_update);
  bind!("database_row_delete", database::row_delete);
  bind!("database_row_restore", database::row_restore);
  bind!("database_row_from_template", database::row_from_template);
  bind!("document_graph_read", document_graph_read);
  bind!("template_suggestions", template_suggestions);
  bind!("database_row_templates_list", database::row_templates_list);
  bind!("automation_list", named automation::read);
  bind!("automation_run_list", named automation::read);
  bind!("automation_run_get", named automation::read);
  bind!("automation_dead_letter_list", named automation::read);
  bind!("automation_run_retry", automation_run_retry);
  bind!("automation_run_stop", automation_run_stop);
  bind!("doc_version_list", doc_version_list);
  bind!("doc_version_read", document::version_read);
  bind!("doc_version_restore", document::version_restore);
  bind!("doc_version_create", doc_version_create);
  bind!("doc_metadata_get", doc_metadata_get);
  bind!("doc_metadata_validate", doc_metadata_validate);
  bind!("doc_metadata_transition", doc_metadata_transition);
  bind!("doc_metadata_update", doc_metadata_update);
  bind!("presentation_template_list", presentation::template_list);
  bind!("presentation_create", presentation::create);
  bind!("presentation_get", presentation::get, native_read presentation::get_for_user);
  bind!("presentation_slide_get", presentation::slide_get, native_read presentation::slide_get_for_user);
  bind!("presentation_patch", presentation::patch);
  bind!("presentation_preview", presentation::preview);
  bind!("presentation_import_pptx", presentation::import_pptx);
  bind!("presentation_export_pptx", presentation::export_pptx);
  bind!("word_doc_create", word_doc::create);
  bind!("word_doc_get", word_doc::get);
  bind!("word_doc_read", word_doc::read);
  bind!("word_doc_edit", word_doc::edit);
  bind!("word_doc_export", word_doc::export);
  bind!("workbook_list", workbook::list);
  bind!("workbook_create", workbook::create);
  bind!("workbook_get", workbook::get, native_read workbook::get_for_user);
  bind!("workbook_read_range", workbook::read_range, native_read workbook::read_range_for_user);
  bind!("workbook_formula_get", workbook::formula_get);
  bind!("workbook_find", workbook::find, native_read workbook::find_for_user);
  bind!("workbook_filter_choices", workbook::filter_choices);
  bind!("workbook_functions_list", workbook::functions_list);
  bind!("workbook_edit", workbook::edit);
  bind!("workbook_import", workbook::import);
  bind!("workbook_export", workbook::export);
  bind!("workbook_duplicate", workbook::duplicate);
  bind!("workbook_calc_table_insert", workbook::calc_table_insert);
  bind!("workbook_calc_table_read", workbook::calc_table_read);
  // Phase 4: Search, Metadata Taxonomies & OKF v0.3
  bind!("document_metadata_index_query", document_metadata_index_query);
  bind!("database_search", database_search::search);
  bind!("rag_context_match", rag_context_match);
  bind!("document_unlinked_mentions", document_unlinked_mentions);
  bind!("document_metadata_catalog_get", document_metadata_catalog_get);
  bind!("doc_custom_properties_get", doc_custom_properties_get);
  bind!("doc_custom_properties_update", doc_custom_properties_update);
  bind!("doc_review_planning_get", doc_review_planning_get);
  bind!("doc_review_planning_configure", doc_review_planning_configure);
  bind!("okf_bundle_validate", okf::bundle_validate);
  bind!("okf_bundle_export", okf::bundle_export);
  bind!("okf_bundle_import", okf::bundle_import);
  bind!("okf_log_read", okf::log_read);
  bind!("okf_verification_record", okf::verification_record);
  // Phase 5: Document Governance, Diagrams & Office Hub
  bind!("doc_permissions_get", doc_governance::doc_permissions_get);
  bind!("doc_access_update", doc_governance::doc_access_update);
  bind!("doc_version_diff", doc_governance::doc_version_diff);
  bind!("doc_version_update", doc_governance::doc_version_update);
  bind!("doc_version_delete", doc_governance::doc_version_delete);
  bind!("doc_history_capture", doc_governance::doc_history_capture);
  bind!("trash_list", doc_governance::trash_list);
  bind!("doc_delete_permanently", doc_governance::doc_delete_permanently);
  bind!("attachment_page_create", doc_governance::attachment_page_create);
  bind!("diagram_mermaid_validate", diagrams::mermaid_validate);
  bind!("diagram_template_list", diagrams::template_list);
  bind!("diagram_template_get", diagrams::template_get);
  bind!("document_import_office", office_hub::document_import_office);
  bind!("document_export_office", office_hub::document_export_office);
  bind!("blob_extract_text", office_hub::blob_extract_text);
  bind!("pdf_export_history_list", office_hub::pdf_export_history_list);
  bind!("pdf_export_cancel", office_hub::pdf_export_cancel);
  bind!("workspace_export_bundle", office_hub::workspace_export_bundle);
  // Phase 6 (MCP-FC-20): Databases, Tasks, Recurrence, Reminders & 6 Assistants
  bind!("database_row_groups_list", database_phase6::row_groups_list);
  bind!("database_progress_get", database_phase6::progress_get);
  bind!("database_activity_list", database_phase6::activity_list);
  bind!("database_csv_import_preview", database_phase6::csv_import_preview);
  bind!(
    "database_starter_templates_list",
    database_phase6::starter_templates_list
  );
  bind!("workspace_tasks_list", database_phase6::workspace_tasks_list);
  bind!("task_recurrence_list", database_phase6::task_recurrence_list);
  bind!("database_row_reminder_list", database_phase6::row_reminder_list);
  bind!("database_rows_bulk_update", database_phase6::rows_bulk_update);
  bind!("database_rows_bulk_delete", database_phase6::rows_bulk_delete);
  bind!("database_rows_bulk_restore", database_phase6::rows_bulk_restore);
  bind!("database_row_reorder", database_phase6::row_reorder);
  bind!(
    "database_row_content_doc_manage",
    database_phase6::row_content_doc_manage
  );
  bind!("database_csv_import", database_phase6::csv_import);
  bind!("database_create_from_template", database_phase6::create_from_template);
  bind!("database_row_template_create", database_phase6::row_template_create);
  bind!("database_row_template_update", database_phase6::row_template_update);
  bind!("database_row_template_delete", database_phase6::row_template_delete);
  bind!(
    "workspace_task_create_from_source",
    database_phase6::workspace_task_create_from_source
  );
  bind!("workspace_task_move", database_phase6::workspace_task_move);
  bind!("project_create", database_phase6::project_create);
  bind!("task_recurrence_configure", database_phase6::task_recurrence_configure);
  bind!("task_recurrence_control", database_phase6::task_recurrence_control);
  bind!("database_row_reminder_set", database_phase6::row_reminder_set);
  bind!("database_row_reminder_delete", database_phase6::row_reminder_delete);
  bind!("database_assistant_execute", database_assistants::execute);
  bind!("document_review_list", database_assistants::document_review_list);
  bind!(
    "document_review_preflight",
    database_assistants::document_review_preflight
  );
  // Phase 6 (MCP-FC-21): Calendar & Automations
  bind!("calendar_event_get", calendar::get);
  bind!("calendar_free_busy", calendar::free_busy);
  bind!("calendar_series_list", calendar::series_list);
  bind!("calendar_event_tags_list", calendar::tags_list);
  bind!("calendar_ics_export", calendar::ics_export);
  bind!("calendar_accounts_list", calendar::accounts_list);
  bind!("calendar_event_rsvp_update", calendar::rsvp_update);
  bind!("calendar_recurrence_control", calendar::recurrence_control);
  bind!("calendar_event_tag_manage", calendar::tag_manage);
  bind!("calendar_ics_import", calendar::ics_import);
  bind!("automation_get", automation::get);
  bind!("automation_create", automation::create);
  bind!("automation_disable", automation::disable);
  // Phase 6 (MCP-FC-22 & MCP-FC-23): XWS, Git Sync, Inbox/Activity, Branding & Transcription
  bind!("workspace_content_op_preflight", xws::workspace_content_op_preflight);
  bind!("workspace_content_op_execute", xws::workspace_content_op_execute);
  bind!("workspace_content_op_status", xws::workspace_content_op_status);
  bind!("workspace_content_op_undo", xws::workspace_content_op_undo);
  bind!("git_sync_status", git_sync::git_sync_status);
  bind!("git_sync_runs_list", git_sync::git_sync_runs_list);
  bind!("git_sync_bindings_list", git_sync::git_sync_bindings_list);
  bind!("git_sync_conflicts_list", git_sync::git_sync_conflicts_list);
  bind!("git_sync_trigger", git_sync::git_sync_trigger);
  bind!("git_sync_conflict_resolve", git_sync::git_sync_conflict_resolve);
  bind!("notification_list", activity::notification_list);
  bind!("notification_mark_read", activity::notification_mark_read);
  bind!("notification_mark_all_read", activity::notification_mark_all_read);
  bind!(
    "workspace_recent_activity_list",
    activity::workspace_recent_activity_list
  );
  bind!("doc_audit_list", activity::doc_audit_list);
  bind!("user_preferences_get", activity::user_preferences_get);
  bind!("workspace_branding_get", branding::workspace_branding_get);
  bind!("workspace_theme_catalog_list", branding::workspace_theme_catalog_list);
  bind!("document_branding_get", branding::document_branding_get);
  bind!("document_branding_update", branding::document_branding_update);
  bind!("pdf_export_settings_get", branding::pdf_export_settings_get);
  bind!("pdf_export_settings_update", branding::pdf_export_settings_update);
  bind!("transcription_submit", transcription::transcription_submit);
  bind!("transcription_status_get", transcription::transcription_status_get);
  bindings
}
