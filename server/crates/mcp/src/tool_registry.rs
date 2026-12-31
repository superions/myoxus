// SPDX-License-Identifier: AGPL-3.0-or-later
//! Authoritative MCP tool discovery registry.
//!
//! Handlers remain in `tools.rs` and its domain modules; every discovery and
//! policy attribute lives here. The registry is the only source used for
//! listing, scope visibility, optional-service visibility, observability and
//! audit classification.

use std::sync::LazyLock;

use base64::Engine;
use rmcp::model::{ListToolsResult, Tool, ToolAnnotations};
use serde_json::{Value, json};

use crate::auth::McpAuthContext;
use crate::protocol::McpToolError;

mod automation;
mod calendar;
mod comments;
mod core;
mod database;
mod database_phase6;
mod document;
mod folder;
mod organization;
mod pdf_export;
mod phase4;
mod phase5;
mod phase6_ops;
mod policies;
mod presentation;
mod tag;
mod word_doc;
mod workbook;
mod workspace;

#[cfg(test)]
mod tests;

pub(crate) use document::patch_operation_fields;
#[cfg(test)]
use policies::NATURALLY_IDEMPOTENT_WRITE_TOOLS;

use document::{bind_patch_operation_schema, document_fragment_schema, document_output_schema};
use policies::{OPTIONAL_IDEMPOTENCY_TOOLS, policy};
use workspace::raw_tool_definitions;

const TOOL_PAGE_SIZE: usize = 25;

const CURSOR_PREFIX: &str = "myoxus:mcp-tools:v1:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolService {
  Comments,
  Search,
  Database,
  AssistantPackages,
  Calendar,
  Organization,
  OrganizationReads,
  OrganizationMemberships,
  Users,
  WorkspacePublication,
  WorkspaceSettings,
  WorkspaceOverview,
  DocumentPublication,
  WorkspaceTags,
  DocumentGraph,
  TemplateRegistry,
  DocumentTemplates,
  TemplateSuggestions,
  WorkspaceAutomation,
  PdfTemplates,
  PdfExport,
  DocumentPersistence,
  Idempotency,
  Blob,
  BlobUpload,
  Presentations,
  WordDocs,
  Workbooks,
  Phase4,
  Phase5,
  Phase6Database,
  Phase6CalAuto,
  Phase6Ops,
  Transcription,
}

/// Snapshot of optional services wired into the running MCP adapter.
#[derive(Clone, Copy, Debug, Default)]
pub struct ToolAvailability {
  pub comments: bool,
  pub search: bool,
  pub database: bool,
  pub assistant_packages: bool,
  pub calendar: bool,
  pub organization: bool,
  pub organization_reads: bool,
  pub organization_memberships: bool,
  pub users: bool,
  pub workspace_publication: bool,
  pub workspace_settings: bool,
  pub workspace_overview: bool,
  pub document_publication: bool,
  pub workspace_tags: bool,
  pub document_graph: bool,
  pub template_registry: bool,
  pub document_templates: bool,
  pub template_suggestions: bool,
  pub workspace_automation: bool,
  pub pdf_templates: bool,
  pub pdf_export: bool,
  pub document_persistence: bool,
  pub idempotency: bool,
  pub blob: bool,
  pub blob_upload: bool,
  pub presentations: bool,
  pub word_docs: bool,
  pub workbooks: bool,
  pub phase4: bool,
  pub phase5: bool,
  pub phase6_database: bool,
  pub phase6_cal_auto: bool,
  pub phase6_ops: bool,
  pub transcription: bool,
}

impl ToolAvailability {
  fn has(self, service: ToolService) -> bool {
    match service {
      ToolService::Comments => self.comments,
      ToolService::Search => self.search,
      ToolService::Database => self.database,
      ToolService::AssistantPackages => self.assistant_packages,
      ToolService::Calendar => self.calendar,
      ToolService::Organization => self.organization,
      ToolService::OrganizationReads => self.organization_reads,
      ToolService::OrganizationMemberships => self.organization_memberships,
      ToolService::Users => self.users,
      ToolService::WorkspacePublication => self.workspace_publication,
      ToolService::WorkspaceSettings => self.workspace_settings,
      ToolService::WorkspaceOverview => self.workspace_overview,
      ToolService::DocumentPublication => self.document_publication,
      ToolService::WorkspaceTags => self.workspace_tags,
      ToolService::DocumentGraph => self.document_graph,
      ToolService::TemplateRegistry => self.template_registry,
      ToolService::DocumentTemplates => self.document_templates,
      ToolService::TemplateSuggestions => self.template_suggestions,
      ToolService::WorkspaceAutomation => self.workspace_automation,
      ToolService::PdfTemplates => self.pdf_templates,
      ToolService::PdfExport => self.pdf_export,
      ToolService::DocumentPersistence => self.document_persistence,
      ToolService::Idempotency => self.idempotency,
      ToolService::Blob => self.blob,
      ToolService::BlobUpload => self.blob_upload,
      ToolService::Presentations => self.presentations,
      ToolService::WordDocs => self.word_docs,
      ToolService::Workbooks => self.workbooks,
      ToolService::Phase4 => self.phase4,
      ToolService::Phase5 => self.phase5,
      ToolService::Phase6Database => self.phase6_database,
      ToolService::Phase6CalAuto => self.phase6_cal_auto,
      ToolService::Phase6Ops => self.phase6_ops,
      ToolService::Transcription => self.transcription,
    }
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolAccess {
  Read,
  Write,
}

impl ToolAccess {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::Read => "read",
      Self::Write => "write",
    }
  }
}

/// One complete registry entry. Internal authorization/audit fields are not
/// serialized by `tools/list`; the public projection is deliberately narrow.
#[derive(Clone, Debug)]
pub struct ToolDescriptor {
  pub name: String,
  pub title: String,
  pub description: String,
  pub input_schema: Value,
  pub output_schema: Value,
  pub required_scope: &'static str,
  pub required_services: &'static [ToolService],
  pub target_type: &'static str,
  pub audit_event: Option<&'static str>,
  pub access: ToolAccess,
  pub annotations: ToolAnnotations,
  pub(crate) handler: crate::tools::ToolHandler,
  pub(crate) native_read: Option<crate::tools::NativeReadHandler>,
}

impl ToolDescriptor {
  pub fn services_available(&self, availability: ToolAvailability) -> bool {
    self
      .required_services
      .iter()
      .copied()
      .all(|service| availability.has(service))
  }

  pub fn visible_to(&self, auth: &McpAuthContext, availability: ToolAvailability) -> bool {
    auth.has_scope(self.required_scope) && self.services_available(availability)
  }

  /// Project the existing catalog without exposing authorization/audit policy.
  pub fn public_tool(&self) -> Tool {
    let mut tool = Tool::new(
      self.name.clone(),
      self.description.clone(),
      self
        .input_schema
        .as_object()
        .expect("registered input schema is an object")
        .clone(),
    );
    tool.title = Some(self.title.clone());
    tool.output_schema = Some(
      self
        .output_schema
        .as_object()
        .expect("registered output schema is an object")
        .clone()
        .into(),
    );
    tool.annotations = Some(self.annotations.clone());
    tool
  }
}

fn title(name: &str) -> String {
  name
    .split('_')
    .map(|word| {
      if let Some(acronym) = match word {
        "bpmn" => Some("BPMN"),
        "csv" => Some("CSV"),
        "doc" => Some("Document"),
        "ics" => Some("ICS"),
        "id" => Some("ID"),
        "json" => Some("JSON"),
        "okf" => Some("OKF"),
        "pdf" => Some("PDF"),
        "pptx" => Some("PPTX"),
        "rag" => Some("RAG"),
        "rsvp" => Some("RSVP"),
        _ => None,
      } {
        return acronym.to_string();
      }
      let mut chars = word.chars();
      match chars.next() {
        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
        None => String::new(),
      }
    })
    .collect::<Vec<_>>()
    .join(" ")
}

fn build_registry() -> Vec<ToolDescriptor> {
  let mut handlers = crate::tools::handler_bindings();
  let mut raw = raw_tool_definitions();
  let tools = raw
    .get_mut("tools")
    .and_then(Value::as_array_mut)
    .expect("MCP raw tool definitions must contain a tools array");
  let registry = tools
    .drain(..)
    .map(|tool| {
      let mut object = tool
        .as_object()
        .cloned()
        .expect("MCP raw tool definition must be an object");
      let name = object
        .remove("name")
        .and_then(|value| value.as_str().map(ToOwned::to_owned))
        .expect("MCP tool definition requires a name");
      let policy = policy(&name).unwrap_or_else(|| panic!("MCP tool {name} has no registry policy"));
      let handler = handlers.remove(name.as_str()).unwrap_or_else(|| panic!("MCP tool {name} has no handler binding"));
      let optional_idempotency = OPTIONAL_IDEMPOTENCY_TOOLS.contains(&name.as_str());
      let mut input_schema = object
        .remove("inputSchema")
        .expect("MCP tool definition requires an inputSchema");
      // MCP defaults to Draft 2020-12; omit its redundant declaration to preserve
      // the discovery contract. Keep explicitly selected other dialects.
      if input_schema.get("$schema").and_then(Value::as_str)
        == Some("https://json-schema.org/draft/2020-12/schema")
      {
        input_schema
          .as_object_mut()
          .expect("MCP input schema is an object")
          .remove("$schema");
      }
      if matches!(name.as_str(), "create_page" | "document_import" | "update_doc" | "doc_patch") {
        input_schema["properties"]["strict_loss"] = json!({
          "type": "boolean", "default": false,
          "description": "Reject any Markdown/parser or native-fragment normalization finding before writing. Default acceptance reports bounded warnings. Applies only to fragment/content_markdown operations."
        });
      }
      if name == "doc_patch" {
        bind_patch_operation_schema(&mut input_schema);
      }
      if name == "database_query" {
        database::bind_database_query_schema(&mut input_schema);
      }
      if optional_idempotency {
        input_schema["properties"]["idempotency_key"] = json!({
          "type": "string",
          "minLength": 1,
          "maxLength": 160,
          "description": "Optional durable retry key. Reuse only with the semantically identical payload."
        });
      }
      if matches!(
        name.as_str(),
        "create_page" | "document_import" | "document_template_create" | "update_doc" | "doc_patch"
      ) {
        let min_items = usize::from(name == "doc_patch");
        input_schema["$defs"]["documentFragment"] = document_fragment_schema(min_items, true, name != "document_import");
      }
      let mut output_schema = document_output_schema(&name)
        .unwrap_or_else(|| panic!("Missing output contract for registered tool {name}"));
      if matches!(name.as_str(), "create_page" | "document_import" | "update_doc" | "doc_patch") {
        output_schema["properties"]["normalizationDiagnostics"] = json!({
          "type": "array", "maxItems": 100,
          "items": { "type": "object", "additionalProperties": false,
            "required": ["code", "sourcePath", "sourceKind"],
            "properties": { "code": {"type": "string"}, "sourcePath": {"type": "string"}, "sourceKind": {"type": "string"} }
          }
        });
        output_schema["properties"]["normalizationDiagnosticCount"] = json!({"type": "integer", "minimum": 0});
        output_schema["properties"]["normalizationDiagnosticsTruncated"] = json!({"type": "boolean"});
      }
      ToolDescriptor {
        handler: handler.key,
        native_read: handler.native_read,
        title: title(&name),
        name,
        description: {
          let description = object
            .remove("description")
            .and_then(|value| value.as_str().map(ToOwned::to_owned))
            .expect("MCP tool definition requires a description");
          if optional_idempotency {
            format!("{description} Accepts optional `idempotency_key` for durable replay protection.")
          } else {
            description
          }
        },
        input_schema,
        output_schema,
        required_scope: policy.scope,
        required_services: policy.services,
        target_type: policy.target,
        audit_event: policy.audit_event,
        access: policy.access,
        // All hints are explicit policy, never inferred from the tool name.
        annotations: ToolAnnotations::new()
          .read_only(policy.access == ToolAccess::Read)
          .destructive(policy.destructive)
          .idempotent(policy.idempotent)
          .open_world(false),
      }
    })
    .collect();
  assert!(
    handlers.is_empty(),
    "MCP handler bindings must have registry descriptors"
  );
  registry
}

static TOOL_REGISTRY: LazyLock<Vec<ToolDescriptor>> = LazyLock::new(build_registry);

pub fn tools() -> &'static [ToolDescriptor] {
  &TOOL_REGISTRY
}

fn canonicalize_json(value: &Value) -> Value {
  match value {
    Value::Object(map) => {
      let mut entries: Vec<(&String, &Value)> = map.iter().collect();
      entries.sort_by_key(|(a, _)| *a);
      let mut out = serde_json::Map::with_capacity(entries.len());
      for (k, v) in entries {
        out.insert(k.clone(), canonicalize_json(v));
      }
      Value::Object(out)
    }
    Value::Array(items) => Value::Array(items.iter().map(canonicalize_json).collect()),
    other => other.clone(),
  }
}

/// Export the deterministic, alphabetically sorted MCP tool contract catalog
/// for `server/crates/contracts/inventory/mcp_tools.json` and generated docs.
pub fn export_tool_catalog_json() -> Value {
  let mut sorted: Vec<&ToolDescriptor> = tools().iter().collect();
  sorted.sort_by(|left, right| left.name.cmp(&right.name));

  let mut scopes: Vec<&str> = sorted.iter().map(|tool| tool.required_scope).collect();
  scopes.sort_unstable();
  scopes.dedup();

  let exported_tools: Vec<Value> = sorted
    .into_iter()
    .map(|tool| {
      canonicalize_json(&json!({
        "name": tool.name,
        "title": tool.title,
        "description": tool.description,
        "access": tool.access.as_str(),
        "requiredScope": tool.required_scope,
        "targetType": tool.target_type,
        "annotations": {
          "readOnlyHint": tool.annotations.read_only_hint.unwrap_or(false),
          "destructiveHint": tool.annotations.destructive_hint.unwrap_or(false),
          "idempotentHint": tool.annotations.idempotent_hint.unwrap_or(false),
          "openWorldHint": tool.annotations.open_world_hint.unwrap_or(false),
        },
        "inputSchema": tool.input_schema,
        "outputSchema": tool.output_schema,
      }))
    })
    .collect();

  canonicalize_json(&json!({
    "schemaVersion": 1,
    "protocolVersions": ["2024-11-05", "2025-06-18", "2025-11-25"],
    "scopes": scopes,
    "tools": exported_tools,
  }))
}

pub fn find_tool(name: &str) -> Option<&'static ToolDescriptor> {
  tools().iter().find(|tool| tool.name == name)
}

/// Produce one scope- and service-filtered page for `tools/list`.
pub fn list_tools(
  params: &Value,
  auth: &McpAuthContext,
  availability: ToolAvailability,
) -> Result<ListToolsResult, McpToolError> {
  if !params.is_object() {
    return Err(McpToolError::protocol(
      -32602,
      "tools/list parameters must be an object",
    ));
  }
  let start = match params.get("cursor") {
    Some(Value::String(cursor)) => decode_cursor(cursor)?,
    Some(Value::Null) | None => 0,
    Some(_) => return Err(McpToolError::protocol(-32602, "tools/list cursor must be a string")),
  };
  let visible = tools()
    .iter()
    .filter(|tool| tool.visible_to(auth, availability))
    .collect::<Vec<_>>();
  if start > visible.len() {
    return Err(McpToolError::protocol(
      -32602,
      "tools/list cursor is outside the result set",
    ));
  }
  let end = (start + TOOL_PAGE_SIZE).min(visible.len());
  let mut result = ListToolsResult::with_all_items(
    visible[start..end]
      .iter()
      .map(|tool| {
        crate::tools::tool_router()
          .get(&tool.name)
          .expect("registered catalog tool has an SDK route")
          .clone()
      })
      .collect(),
  );
  if end < visible.len() {
    result.next_cursor = Some(encode_cursor(end));
  }
  Ok(result)
}

fn encode_cursor(offset: usize) -> String {
  base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(format!("{CURSOR_PREFIX}{offset}"))
}

fn decode_cursor(cursor: &str) -> Result<usize, McpToolError> {
  let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
    .decode(cursor)
    .ok()
    .and_then(|bytes| String::from_utf8(bytes).ok())
    .and_then(|value| value.strip_prefix(CURSOR_PREFIX).map(ToOwned::to_owned))
    .and_then(|offset| offset.parse::<usize>().ok())
    .ok_or_else(|| McpToolError::protocol(-32602, "Invalid tools/list cursor"))?;
  Ok(decoded)
}
