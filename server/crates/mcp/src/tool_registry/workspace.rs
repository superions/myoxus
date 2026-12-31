// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP workspace, user, organization, and base catalog tool schema definitions.

use serde_json::{Map, Value, json};

use super::comments::{comment_create_definition, comment_lifecycle_definitions, comment_tool_definitions};
use super::document::{
  document_image_insert_tool_definition, document_import_tool_definition, document_patch_tool_definition,
  document_publication_tool_definitions, document_reference_insert_tool_definition, document_template_tool_definitions,
  document_version_read_tool_definition, document_version_restore_tool_definition,
};
use super::folder::folder_workflow_tool_definitions;
use super::pdf_export::pdf_export_tool_definitions;
use super::tag::{workspace_tag_read_tool_definitions, workspace_tag_write_tool_definitions};
use super::{automation, database};

pub(super) fn user_tool_definitions() -> Vec<Value> {
  json!([
      {"name": "user_list", "description": "Lists public account details in deterministic bounded offset pages. Requires an active global administrator.", "inputSchema": {"type": "object", "required": [], "additionalProperties": false, "properties": {"offset": {"type": "integer", "minimum": 0, "maximum": (i64::MAX - 100), "default": 0}, "limit": {"type": "integer", "minimum": 1, "maximum": 100, "default": 20}, "keyword": {"type": ["string", "null"], "maxLength": 255}}}},
      {"name": "user_get", "description": "Returns public account details by one UUID or exact normalized email. Requires an active global administrator.", "inputSchema": {"type": "object", "required": ["id_or_email"], "additionalProperties": false, "properties": {"id_or_email": {"type": "string", "minLength": 1, "maxLength": 255}}}},
      {"name": "user_create", "description": "Creates a passwordless account and canonical personal workspace. Partial failure is fail-closed; do not retry with a new key or automatically repair.", "inputSchema": {"type": "object", "required": ["email", "idempotency_key"], "additionalProperties": false, "properties": {"email": {"type": "string", "maxLength": 255}, "name": {"type": ["string", "null"], "maxLength": 255}, "idempotency_key": {"type": "string", "minLength": 1, "maxLength": 160}}}},
      {"name": "user_update", "description": "Patches email/name through the shared owner; omitted or null fields retain their values.", "inputSchema": {"type": "object", "required": ["user_id", "idempotency_key"], "additionalProperties": false, "properties": {"user_id": {"type": "string", "format": "uuid"}, "email": {"type": ["string", "null"], "maxLength": 255}, "name": {"type": ["string", "null"], "maxLength": 255}, "idempotency_key": {"type": "string", "minLength": 1, "maxLength": 160}}}},
      {"name": "user_suspend", "description": "Atomically suspends the account and revokes sessions and MCP keys. Self-suspension returns its commit and invalidates the caller key.", "inputSchema": {"type": "object", "required": ["user_id", "idempotency_key"], "additionalProperties": false, "properties": {"user_id": {"type": "string", "format": "uuid"}, "idempotency_key": {"type": "string", "minLength": 1, "maxLength": 160}}}},
      {"name": "user_enable", "description": "Enables fresh authentication without restoring revoked sessions or keys.", "inputSchema": {"type": "object", "required": ["user_id", "idempotency_key"], "additionalProperties": false, "properties": {"user_id": {"type": "string", "format": "uuid"}, "idempotency_key": {"type": "string", "minLength": 1, "maxLength": 160}}}},
      {"name":"user_delete","description":"Permanently deletes the explicit operational account, its credentials and sole-owner workspaces/content; its UUID/display name remain only for historical attribution. Shared workspaces and author/creator references remain with surviving members under the existing ownerless principal. Requires confirmed_user_id equal to user_id, a current active global administrator and a replay key. Self-deletion returns the committed result without recreating its key or receipt; later bearer requests are denied.","inputSchema":{"type":"object","additionalProperties":false,"required":["user_id","confirmed_user_id","idempotency_key"],"properties":{"user_id":{"type":"string","format":"uuid"},"confirmed_user_id":{"type":"string","format":"uuid"},"idempotency_key":{"type":"string","minLength":1,"maxLength":160}}}},
      {"name":"user_set_admin","description":"Sets the existing Admin flag through the shared auth transaction and snapshot refresh, retaining sessions and keys. Requires a current active global administrator and a replay key; self-demotion completes but denies later privileged calls and replays.","inputSchema":{"type":"object","additionalProperties":false,"required":["user_id","is_admin","idempotency_key"],"properties":{"user_id":{"type":"string","format":"uuid"},"is_admin":{"type":"boolean"},"idempotency_key":{"type":"string","minLength":1,"maxLength":160}}}},
      {"name": "user_reset_link", "description": "Returns an authorized one-time reset link and its persisted expiry. Replay returns that same secret result without refreshing expired or consumed links.", "inputSchema": {"type": "object", "required": ["user_id", "idempotency_key"], "additionalProperties": false, "properties": {"user_id": {"type": "string", "format": "uuid"}, "idempotency_key": {"type": "string", "minLength": 1, "maxLength": 160}}}}
  ]).as_array().expect("user definitions").clone()
}

pub(super) fn organization_read_definitions() -> Vec<Value> {
  ["organization_get", "organization_unit_type_list", "organization_unit_member_list", "user_organization_memberships"].into_iter().map(|name| {
    let mut properties=Map::new();
    let mut required=Vec::new();
    if name!="organization_get" {
      properties.insert("offset".into(),json!({"type":"integer","minimum":0,"maximum":(i64::MAX-101),"default":0}));
      properties.insert("limit".into(),json!({"type":"integer","minimum":1,"maximum":100,"default":20}));
      properties.insert("include_inactive".into(),json!({"type":"boolean","default":false}));
    }
    if name=="organization_unit_member_list" {
      required.push("unit_id");properties.insert("unit_id".into(),json!({"type":"string","format":"uuid"}));
      properties.insert("role".into(),json!({"type":["string","null"],"enum":["reader","member","manager",null]}));
    }
    if name=="user_organization_memberships" {required.push("user_id");properties.insert("user_id".into(),json!({"type":"string","format":"uuid"}));}
    json!({"name":name,"description":"Discovers persisted organization data through the shared read owner. Requires a current active global administrator; pages default to 20 and allow at most 100 items, with explicit inactive diagnostics.","inputSchema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}})
  }).collect()
}

pub(super) fn organization_membership_definitions() -> Vec<Value> {
  ["organization_unit_member_add", "organization_unit_member_set_role", "organization_unit_member_remove"].into_iter().map(|name| {
    let mut properties = Map::from_iter([
      ("unit_id".into(), json!({"type":"string","format":"uuid"})),
      ("user_id".into(), json!({"type":"string","format":"uuid"})),
      ("idempotency_key".into(), json!({"type":"string","minLength":1,"maxLength":160})),
    ]);
    if name != "organization_unit_member_remove" { properties.insert("role".into(), json!({"type":"string","enum":["reader","member","manager"]})); }
    let required = properties.keys().cloned().collect::<Vec<_>>();
    json!({"name":name,"description":"Changes one manual OU membership through the shared transactional owner. Add requires absence; set-role/remove require an existing membership. Derived Manager capability and cache effects follow the commit. Requires a current active global administrator and replay key; creates no user or workspace membership.","inputSchema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}})
  }).collect()
}

pub(super) fn raw_tool_definitions() -> Value {
  let mut definitions = json!({
    "tools": [
      {
        "name": "organization_unit_list",
        "description": "Lists organization units for the default organization. Active units are returned unless an explicit diagnostic status filter is supplied.",
        "inputSchema": {
          "type": "object", "additionalProperties": false,
          "properties": { "status": { "type": "string", "enum": ["active", "disabled", "archived", "all"], "default": "active" } }
        }
      },
      {
        "name": "organization_unit_get",
        "description": "Returns one organization unit by ID.",
        "inputSchema": {
          "type": "object", "required": ["unit_id"], "additionalProperties": false,
          "properties": { "unit_id": { "type": "string", "format": "uuid" } }
        }
      },
      {
        "name": "organization_unit_delete_preview",
        "description": "Returns the revision-bound permanent-deletion preview and all structured blockers for one organization unit.",
        "inputSchema": {
          "type": "object", "required": ["unit_id"], "additionalProperties": false,
          "properties": { "unit_id": { "type": "string", "format": "uuid" } }
        }
      },
      {
        "name": "organization_unit_create",
        "description": "Creates an organization unit through the guarded lifecycle service.",
        "inputSchema": {
          "type": "object", "required": ["unit_type_id", "name", "slug", "idempotency_key"], "additionalProperties": false,
          "properties": {
            "unit_id": { "type": "string", "format": "uuid" },
            "parent_unit_id": { "type": ["string", "null"], "format": "uuid" },
            "unit_type_id": { "type": "string", "format": "uuid" },
            "name": { "type": "string", "minLength": 1, "maxLength": 512 },
            "slug": { "type": "string", "minLength": 1, "maxLength": 256 },
            "description": { "type": ["string", "null"], "maxLength": 4096 },
            "status": { "type": "string", "enum": ["active", "disabled", "archived"], "default": "active" },
            "metadata": { "type": "object" },
            "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
          }
        }
      },
      {
        "name": "organization_unit_update",
        "description": "Updates organization-unit fields atomically through the guarded lifecycle service.",
        "inputSchema": {
          "type": "object", "required": ["unit_id", "idempotency_key"], "additionalProperties": false,
          "anyOf": [
            { "required": ["name"] }, { "required": ["slug"] }, { "required": ["description"] },
            { "required": ["unit_type_id"] }, { "required": ["parent_unit_id"] },
            { "required": ["status"] }, { "required": ["metadata"] }
          ],
          "properties": {
            "unit_id": { "type": "string", "format": "uuid" },
            "parent_unit_id": { "type": ["string", "null"], "format": "uuid" },
            "unit_type_id": { "type": "string", "format": "uuid" },
            "name": { "type": "string", "minLength": 1, "maxLength": 512 },
            "slug": { "type": "string", "minLength": 1, "maxLength": 256 },
            "description": { "type": ["string", "null"], "maxLength": 4096 },
            "status": { "type": "string", "enum": ["active", "disabled", "archived"] },
            "metadata": { "type": "object" },
            "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
          }
        }
      },
      {
        "name": "organization_unit_move",
        "description": "Moves an organization unit under an active parent or to an allowed root position.",
        "inputSchema": {
          "type": "object", "required": ["unit_id", "parent_unit_id", "idempotency_key"], "additionalProperties": false,
          "properties": {
            "unit_id": { "type": "string", "format": "uuid" },
            "parent_unit_id": { "type": ["string", "null"], "format": "uuid" },
            "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
          }
        }
      },
      {
        "name": "organization_unit_set_status",
        "description": "Transitions an organization unit through the guarded active, disabled and archived lifecycle.",
        "inputSchema": {
          "type": "object", "required": ["unit_id", "status", "idempotency_key"], "additionalProperties": false,
          "properties": {
            "unit_id": { "type": "string", "format": "uuid" },
            "status": { "type": "string", "enum": ["active", "disabled", "archived"] },
            "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
          }
        }
      },
      {
        "name": "organization_unit_delete_permanent",
        "description": "Permanently deletes an inactive, unreferenced organization unit after exact name and preview-revision confirmation.",
        "inputSchema": {
          "type": "object", "required": ["unit_id", "confirmed_name", "preview_revision", "idempotency_key"], "additionalProperties": false,
          "properties": {
            "unit_id": { "type": "string", "format": "uuid" },
            "confirmed_name": { "type": "string", "minLength": 1 },
            "preview_revision": { "type": "string", "format": "date-time" },
            "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
          }
        }
      },
      {
        "name": "calendar_events_list",
        "description": "Lists calendar events that overlap a bounded workspace time window. Windows may span at most 93 days and result sets above 500 events must be narrowed.",
        "inputSchema": {
          "type": "object", "required": ["workspace_id", "from", "to"], "additionalProperties": false,
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "from": { "type": "string", "format": "date-time", "description": "Inclusive RFC 3339 timestamp with offset." },
            "to": { "type": "string", "format": "date-time", "description": "Exclusive RFC 3339 timestamp with offset." }
          }
        }
      },
      {
        "name": "calendar_conflicts_check",
        "description": "Returns native and external events that overlap a proposed bounded time window, optionally excluding one event.",
        "inputSchema": {
          "type": "object", "required": ["workspace_id", "from", "to"], "additionalProperties": false,
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "from": { "type": "string", "format": "date-time" },
            "to": { "type": "string", "format": "date-time" },
            "exclude_event_id": { "type": ["string", "null"], "format": "uuid" }
          }
        }
      },
      {
        "name": "calendar_event_create",
        "description": "Creates a workspace-native calendar event (single or recurring) through NativeEventService. Timestamps must be RFC 3339 values with an explicit offset.",
        "inputSchema": {
          "type": "object", "required": ["workspace_id", "starts_at", "ends_at", "idempotency_key"], "additionalProperties": false,
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "title": { "type": ["string", "null"], "maxLength": 1024 },
            "description_delta": { "type": ["object", "array", "null"] },
            "starts_at": { "type": "string", "format": "date-time" },
            "ends_at": { "type": "string", "format": "date-time" },
            "all_day": { "type": "boolean", "default": false },
            "all_members": { "type": "boolean", "default": false },
            "tag_id": { "type": ["string", "null"], "format": "uuid" },
            "source_external_id": { "type": ["string", "null"] },
            "recurrence": super::calendar::recurrence_input_schema(),
            "reminders": {
              "type": "array", "maxItems": 20,
              "items": {
                "type": "object", "required": ["minutes_before"], "additionalProperties": false,
                "properties": {
                  "minutes_before": { "type": "integer", "minimum": 0 },
                  "channel": { "type": "string", "enum": ["in_app", "email", "push"], "default": "in_app" }
                }
              }
            },
            "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
          }
        }
      },
      {
        "name": "calendar_event_update",
        "description": "Updates a native event or one recurring occurrence through NativeEventService. External events are read-only.",
        "inputSchema": {
          "type": "object", "required": ["workspace_id", "event_id", "idempotency_key"], "additionalProperties": false,
          "anyOf": [
            { "required": ["title"] }, { "required": ["description_delta"] },
            { "required": ["starts_at"] }, { "required": ["ends_at"] },
            { "required": ["all_day"] }, { "required": ["all_members"] },
            { "required": ["tag_id"] }, { "required": ["source_external_id"] },
            { "required": ["reminders"] }
          ],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "event_id": { "type": "string", "format": "uuid" },
            "scope": { "type": "string", "enum": ["all", "this"], "default": "all" },
            "instance_start": { "type": ["string", "null"], "format": "date-time" },
            "title": { "type": ["string", "null"], "maxLength": 1024 },
            "description_delta": { "type": ["object", "array", "null"] },
            "starts_at": { "type": "string", "format": "date-time" },
            "ends_at": { "type": "string", "format": "date-time" },
            "all_day": { "type": "boolean" },
            "all_members": { "type": "boolean" },
            "tag_id": { "type": ["string", "null"], "format": "uuid" },
            "source_external_id": { "type": ["string", "null"] },
            "reminders": {
              "type": ["array", "null"], "maxItems": 20,
              "items": {
                "type": "object", "required": ["minutes_before"], "additionalProperties": false,
                "properties": {
                  "minutes_before": { "type": "integer", "minimum": 0 },
                  "channel": { "type": "string", "enum": ["in_app", "email", "push"], "default": "in_app" }
                }
              }
            },
            "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
          }
        }
      },
      {
        "name": "calendar_event_delete",
        "description": "Deletes a native event series or excludes one recurring occurrence through NativeEventService. External events are read-only.",
        "inputSchema": {
          "type": "object", "required": ["workspace_id", "event_id", "idempotency_key"], "additionalProperties": false,
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "event_id": { "type": "string", "format": "uuid" },
            "scope": { "type": "string", "enum": ["all", "this"], "default": "all" },
            "instance_start": { "type": ["string", "null"], "format": "date-time" },
            "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
          }
        }
      },
      {
        "name": "list_workspaces",
        "description": "Returns all workspaces the authenticated user is a member of.",
        "inputSchema": {
          "type": "object",
          "properties": {
            "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 }
          }
        }
      },
      {
        "name": "list_pages",
        "description": "Lists documents in a workspace with multi-format metadata (`docKind`, `editorKind`, `primaryMode`). Defaults to ordinary content documents and supports cursor-based pagination plus optional `doc_kind`, `editor_kind`, and `primary_mode` filters.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "cursor":       { "type": "string", "description": "Opaque pagination cursor from a previous response" },
            "limit":        { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 },
            "doc_kind":     { "type": "string", "enum": ["content", "overview", "database_row", "template", "guide"], "default": "content", "description": "Optional document kind filter. Defaults to ordinary content documents; internal/system documents are never exposed." },
            "editor_kind":  { "type": "string", "enum": ["standard", "workbook", "word_document"], "description": "Optional editor surface filter (`standard` for Virgultum pages/edgeless/presentations, `workbook` for GridCraft spreadsheets, `word_document` for WordCraft Text documents)." },
            "primary_mode": { "type": "string", "enum": ["page", "edgeless", "presentation"], "description": "Optional authoritative primary view mode filter." }
          }
        }
      },
      {
        "name": "read_doc",
        "description": "Reads canonical Yjs as structured content by default or an explicit export. Start with an outline/selected section and doc_metadata_get; inspect completeness and follow structured cursors. Markdown can opt into runtime OKF frontmatter. Use the observed content revision for doc_patch; never replace a whole document from partial output.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "external_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "external_id":  { "type": "string" },
            "representation": { "type": "string", "enum": ["structured", "html", "markdown", "plain_text", "raw_yjs"], "default": "structured" },
            "include_okf_frontmatter": { "type": "boolean", "default": false, "description": "Markdown only: generate OKF metadata from current native facts and retained imports; no metadata or analytics writes. Content and metadata revisions are independent." },
            "format":       { "type": "string", "enum": ["markdown", "plain_text", "raw_yjs"], "description": "Deprecated compatibility alias. Do not combine with representation." },
            "cursor":       { "type": "string", "description": "Opaque nextCursor returned by a previous structured page." },
            "block_id": { "type": "string", "minLength": 1, "description": "Native content block and descendants; mutually exclusive with heading_block_id and outline. Structured only." },
            "heading_block_id": { "type": "string", "minLength": 1, "description": "Section from this heading through the next heading of equal or higher level. Structured only." },
            "outline": { "type": "boolean", "const": true, "description": "Headings only, in document order. Structured only." },
            "neighbor_context": { "type": "integer", "minimum": 0, "maximum": 10, "description": "Optional preceding/following content blocks for block or section selections." },
            "limit":        { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 }
          },
          "allOf": [
            { "if": { "required": ["include_okf_frontmatter"] }, "then": { "required": ["representation"], "properties": { "representation": { "const": "markdown" } } } },
            { "not": { "required": ["block_id", "heading_block_id"] } },
            { "not": { "required": ["block_id", "outline"] } },
            { "not": { "required": ["heading_block_id", "outline"] } },
            { "if": { "anyOf": [{ "required": ["block_id"] }, { "required": ["heading_block_id"] }, { "required": ["outline"] }] },
              "then": { "not": { "required": ["format"] }, "properties": { "representation": { "const": "structured" } } } },
            { "if": { "required": ["neighbor_context"] }, "then": { "oneOf": [{ "required": ["block_id"] }, { "required": ["heading_block_id"] }] } }
          ]
        }
      },
      {
        "name": "search_docs",
        "description": "Full-text and optional hybrid semantic search across a workspace's indexed documents, with structured query operators (`tag:`, `type:`, `status:`, `doc:`), metadata/format filters, sorting, and current available native type, tags and modification facts. Description is separate from query snippets; indexed summaries carry their index timestamp. updated_at is the index timestamp, never verification. total_count counts returned results; follow next_cursor until exhausted.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "query"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "query":        { "type": "string", "maxLength": 500, "description": "Search query (may be empty only when structured filters are supplied). Supports `tag:`, `type:`, `status:`, and `doc:` operators." },
            "limit":        { "type": "integer", "minimum": 1, "maximum": 50, "default": 10 },
            "language":     { "type": "string", "description": "BCP-47 language tag" },
            "cursor":       { "type": "string", "description": "Opaque next_cursor from the same query, language, filters, workspace and user." },
            "use_semantic_search": { "type": "boolean", "default": false, "description": "Attempt hybrid semantic pgvector ranking when workspace embeddings are available; degrades explicitly to full-text search otherwise." },
            "tags": { "type": "array", "maxItems": 20, "items": { "type": "string", "minLength": 1 } },
            "folder_id": { "type": ["string", "null"] },
            "status_ids": { "type": "array", "maxItems": 20, "items": { "type": "string", "format": "uuid" } },
            "document_type_ids": { "type": "array", "maxItems": 20, "items": { "type": "string", "format": "uuid" } },
            "doc_kinds": { "type": "array", "maxItems": 10, "items": { "type": "string", "enum": ["content", "overview", "database_row", "template", "guide"] } },
            "editor_kind": { "type": ["string", "null"], "enum": ["standard", "workbook", "word_document", null] },
            "primary_mode": { "type": ["string", "null"], "enum": ["page", "edgeless", "presentation", null] },
            "sort_by": { "type": "string", "enum": ["relevance", "updated_at"], "default": "relevance" },
            "sort_direction": { "type": "string", "enum": ["desc", "asc"], "default": "desc" }
          }
        }
      },
      {
        "name": "create_page",
        "description": "Creates a native page atomically with optional typed content. Select a workspace and search_docs before creating. Use an idempotency key and strict_loss=true for conversion; an opening summary and explicit citation footnotes supply projected description/sources. Frontmatter is generated on reads, not a body prefix. Requires write:docs and current workspace CreateDoc.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "title"],
          "allOf": [{ "not": { "required": ["fragment", "content_markdown"] } }],
          "properties": {
            "workspace_id":       { "type": "string", "format": "uuid" },
            "title":              { "type": "string", "minLength": 1, "maxLength": 1024 },
            "fragment":           { "$ref": "#/$defs/documentFragment" },
            "content_markdown":   { "type": "string", "maxLength": 1048576 }
          },
          "$defs": {
            "documentFragment": {
              "type": "object",
              "required": ["blocks"],
              "properties": { "blocks": { "type": "array", "items": { "type": "object" } } }
            }
          }
        }
      },
      {
        "name": "update_doc",
        "description": "Destructively replaces all document blocks through the canonical semantic mutation service. Requires `write:docs`, document Update permission, an idempotency key and explicit replace-all confirmation. A recovery history point is created atomically before the write.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "external_id", "idempotency_key", "confirm_replace_all"],
          "oneOf": [{ "required": ["fragment"] }, { "required": ["content_markdown"] }],
          "properties": {
            "workspace_id":     { "type": "string", "format": "uuid" },
            "external_id":      { "type": "string" },
            "fragment":         { "$ref": "#/$defs/documentFragment" },
            "content_markdown": { "type": "string", "maxLength": 1048576, "description": "Deprecated input boundary normalized into DocumentFragment before mutation." },
            "confirm_replace_all": { "const": true, "description": "Required destructive-operation confirmation." },
            "expected_revision": { "type": "integer", "minimum": 0, "description": "Optional current document revision from read_doc; stale writes fail with a conflict." },
            "idempotency_key":  { "type": "string", "minLength": 1, "maxLength": 160 }
          },
          "$defs": {
            "documentFragment": {
              "type": "object",
              "required": ["blocks"],
              "properties": {
                "blocks": { "type": "array", "items": { "type": "object", "required": ["type"] } }
              }
            }
          }
        }
      },
      document_patch_tool_definition(),
      {
        "name": "delete_page",
        "description": "Soft-deletes a page. Requires `write:docs` scope and document Trash permission.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "external_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "external_id":  { "type": "string" }
          }
        }
      },
      {
        "name": "restore_page",
        "description": "Restores a soft-deleted page through the atomic page lifecycle. Requires `write:docs` scope and document Restore permission.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "external_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "external_id":  { "type": "string" }
          }
        }
      },
      {
        "name": "page_projection_scan",
        "description": "Scans one bounded page of SQL, root-only, or leaf-only projection presence without decoding page content. Requires read:docs scope and workspace membership.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id"],
          "additionalProperties": false,
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "cursor": { "type": "string", "minLength": 1 },
            "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 }
          }
        }
      },
      {
        "name": "page_projection_inspect",
        "description": "Inspects exactly one workspace-local external document key and decodes at most its one selected leaf. Requires read:docs scope and workspace membership.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "external_doc_id"],
          "additionalProperties": false,
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "external_doc_id": { "type": "string", "minLength": 1 }
          }
        }
      },
      {
        "name": "page_projection_repair",
        "description": "Previews or atomically repairs exactly one fingerprinted external document projection. Defaults to dry_run and never scans or repairs a batch.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "external_doc_id", "fingerprint", "idempotency_key"],
          "additionalProperties": false,
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "external_doc_id": { "type": "string", "minLength": 1 },
            "fingerprint": { "type": "string", "minLength": 1 },
            "mode": { "type": "string", "enum": ["dry_run", "apply"], "default": "dry_run" },
            "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
          }
        }
      },
      {
        "name": "folder_tree",
        "description": "Returns the ordered workspace folder tree and permission-filtered folder entries in one compact call. Document entries use workspace-local external IDs.",
        "inputSchema": rmcp::handler::server::common::schema_for_input::<crate::tools::FolderTreeRequest>()
          .expect("Folder tree input is an object").as_ref()
      },
      {
        "name": "folder_list",
        "description": "Lists workspace folders, optionally below one parent folder. Requires `read:docs` scope and workspace membership.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "parent_id": { "type": ["string", "null"], "description": "Optional parent folder id. Use null for root folders." }
          }
        }
      },
      {
        "name": "folder_create",
        "description": "Creates a workspace folder at the root or below one parent folder. Requires `write:docs` scope and workspace CreateDoc permission.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "name"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "name": { "type": "string", "minLength": 1, "maxLength": 256 },
            "parent_id": { "type": ["string", "null"], "description": "Parent folder id, or null/omitted to create at root." },
            "index": { "type": "string", "description": "Validated fractional ordering key. Omit to append with a server-generated key." }
          }
        }
      },
      {
        "name": "folder_update",
        "description": "Renames and/or moves a workspace folder. Requires `write:docs` scope and workspace CreateDoc permission.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "folder_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "folder_id": { "type": "string", "minLength": 1 },
            "name": { "type": "string", "minLength": 1, "maxLength": 256 },
            "parent_id": { "type": ["string", "null"], "description": "New parent folder id. Null moves to root." },
            "index": { "type": "string", "description": "New lexicographic ordering key." }
          }
        }
      },
      {
        "name": "folder_delete",
        "description": "Deletes a workspace folder subtree and atomically soft-deletes bound subtree overview documents without deleting linked regular documents. Requires `write:docs` scope and workspace OrganizeUpdate permission (Manager/Admin/Owner).",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "folder_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "folder_id": { "type": "string", "minLength": 1 }
          }
        }
      },
      {
        "name": "folder_entry_list",
        "description": "Lists document, database, collection, tag, workspace and linked-folder entries in folders. Requires `read:docs` scope and workspace membership.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "parent_id": { "type": "string", "description": "Optional containing folder id." },
            "target_type": { "type": "string", "enum": ["doc", "database", "collection", "tag", "workspace", "folder_link"], "description": "Optional entry target type filter." }
          }
        }
      },
      {
        "name": "folder_entry_create",
        "description": "Creates a document, database, collection, tag, workspace or linked-folder entry inside a folder. Requires `write:docs` scope and workspace CreateDoc permission.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "parent_id", "target_type", "target_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "parent_id": { "type": "string", "minLength": 1 },
            "target_type": { "type": "string", "enum": ["doc", "database", "collection", "tag", "workspace", "folder_link"] },
            "target_id": { "type": "string", "minLength": 1 },
            "target_workspace_id": { "type": "string", "format": "uuid", "description": "Required for workspace links, folder links and cross-workspace targets; omitted for local legacy-compatible links." },
            "index": { "type": "string", "description": "Validated fractional ordering key. Omit to append with a server-generated key." }
          }
        }
      },
      {
        "name": "folder_entry_update",
        "description": "Moves or retargets a folder entry. Requires `write:docs` scope and workspace CreateDoc permission.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "entry_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "entry_id": { "type": "string", "minLength": 1 },
            "parent_id": { "type": "string", "minLength": 1 },
            "target_type": { "type": "string", "enum": ["doc", "database", "collection", "tag", "workspace", "folder_link"] },
            "target_id": { "type": "string", "minLength": 1 },
            "target_workspace_id": { "type": ["string", "null"], "format": "uuid", "description": "Explicit target workspace, or null to restore local legacy-compatible semantics." },
            "index": { "type": "string", "description": "New lexicographic ordering key." }
          }
        }
      },
      {
        "name": "folder_entry_delete",
        "description": "Deletes a folder entry without deleting its linked resource. Requires `write:docs` scope and workspace CreateDoc permission.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "entry_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "entry_id": { "type": "string", "minLength": 1 }
          }
        }
      },
      {
        "name": "blob_list",
        "description": "Lists workspace blob metadata without returning blob bytes. Requires `read:docs` scope and workspace BlobsList permission.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 },
            "offset": { "type": "integer", "minimum": 0, "default": 0 },
            "include_deleted": { "type": "boolean", "default": false }
          }
        }
      },
      {
        "name": "blob_get_metadata",
        "description": "Returns metadata for one workspace blob. Requires `read:docs` scope and workspace BlobsRead permission.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "key"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "key": { "type": "string", "minLength": 1 }
          }
        }
      },
      {
        "name": "blob_read",
        "description": "Reads a small completed workspace blob as base64. Requires `read:docs` scope and workspace BlobsRead permission.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "key"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "key": { "type": "string", "minLength": 1 },
            "max_bytes": { "type": "integer", "minimum": 1, "maximum": 5242880, "default": 1048576 }
          }
        }
      },
      {
        "name": "blob_upload",
        "description": "Uploads one small workspace blob from base64 data through the existing blob service and MIME policy. Requires `write:docs` scope and workspace BlobsWrite permission.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "key", "mime", "dataBase64"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "key": { "type": "string", "minLength": 1 },
            "mime": { "type": "string", "minLength": 1 },
            "dataBase64": { "type": "string", "minLength": 1 }
          }
        }
      },
      {
        "name": "document_asset_upload_prepare",
        "description": "Prepares a direct signed upload for one content-addressed document asset without transporting bytes through MCP. Matching retries retain the same asset reference and receive a fresh URL until upload completes.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "filename", "mime", "byte_size", "sha256"],
          "additionalProperties": false,
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "filename": { "type": "string", "minLength": 1, "maxLength": 255 },
            "mime": { "type": "string", "minLength": 1 },
            "byte_size": { "type": "integer", "minimum": 1 },
            "sha256": { "type": "string", "pattern": "^[A-Fa-f0-9]{64}$" }
          }
        }
      },
      {
        "name": "blob_delete",
        "description": "Deletes a workspace blob by key. Defaults to soft-delete; `permanently` performs the same hard-delete path as the existing blob service. Requires `write:docs` scope and workspace BlobsWrite permission.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "key"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "key": { "type": "string", "minLength": 1 },
            "permanently": { "type": "boolean", "default": false }
          }
        }
      },
      {
        "name": "template_list_for_workspace",
        "description": "Read-only builtin provisioning diagnostic for a workspace, including whether each builtin instance is missing or stale. It does not list user document templates.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "locale": { "type": "string", "default": "en", "description": "BCP-47 locale key for hash computation" }
          }
        }
      },
      {
        "name": "template_request_reconcile",
        "description": "Read-only builtin reconcile diagnostic. Reports missing or stale builtin instances but never marks, enqueues or rebuilds anything.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "locale": { "type": "string", "default": "en" }
          }
        }
      },
      {
        "name": "pdf_template_list",
        "description": "Lists the PDF-Export templates available to a workspace (only those explicitly assigned via admin GraphQL). Read-only; requires workspace membership and `read:workspaces` scope.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" }
          }
        }
      },
      {
        "name": "database_list",
        "description": "Lists server-backed Databases in a workspace. Requires `read:databases` scope and workspace read permission.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 },
            "offset": { "type": "integer", "minimum": 0, "default": 0 }
          }
        }
      },
      {
        "name": "database_query",
        "description": "Reads one Database with fields, views and a bounded page of ACL-redacted rows. An optional saved view supplies server-owned filters and sorting; search and opaque cursor pagination use the same DatabaseRowsQuery contract. Requires `read:databases` scope.",
        "inputSchema": {
          "type": "object", "additionalProperties": false,
          "required": ["database_id"],
          "properties": {
            "database_id": { "type": "string", "format": "uuid" },
            "view_id": { "type": "string", "format": "uuid" },
            "search": { "type": "string" },
            "cursor": { "type": "string", "description": "Opaque nextCursor returned by a previous database_query call." },
            "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 },
            "offset": { "type": "integer", "minimum": 0, "default": 0, "description": "Compatibility pagination used only when cursor is absent." }
          }
        }
      },
      {
        "name": "database_csv_export",
        "description": "Exports a Database as CSV through the server-owned CSV contract. Requires `read:databases` scope.",
        "inputSchema": {
          "type": "object",
          "required": ["database_id"],
          "properties": {
            "database_id": { "type": "string", "format": "uuid" },
            "view_id": { "type": "string", "format": "uuid" }
          }
        }
      },
      {
        "name": "database_json_export",
        "description": "Exports a Database as a Myoxus JSON snapshot. Requires `read:databases` scope.",
        "inputSchema": {
          "type": "object",
          "required": ["database_id"],
          "properties": {
            "database_id": { "type": "string", "format": "uuid" }
          }
        }
      },
      {
        "name": "database_json_import_preview",
        "description": "Previews a Myoxus JSON snapshot import without writing data. Returns field / view / row / template counts plus diagnostics. Requires `read:databases` scope and workspace CreateDoc permission.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id"],
          "anyOf": [
            { "required": ["content_base64"] },
            { "required": ["content_text"] }
          ],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "content_base64": {
              "type": "string",
              "description": "Snapshot bytes encoded as base64. Required when `content_text` is not provided."
            },
            "content_text": {
              "type": "string",
              "description": "Snapshot payload as UTF-8 text. Required when `content_base64` is not provided."
            },
            "mode": { "type": "string", "enum": ["create", "replace", "merge"], "default": "create" },
            "conflict_strategy": { "type": "string", "enum": ["abort", "rename", "overwrite"], "default": "abort" },
            "target_database_id": { "type": "string", "format": "uuid" },
            "target_workspace_id": { "type": "string", "format": "uuid" },
            "dry_run": { "type": "boolean", "default": false }
          }
        }
      },
      {
        "name": "database_json_import",
        "description": "Imports a Myoxus JSON snapshot. Honours mode, conflict strategy, dry-run and confirm_destructive. Requires `write:databases` scope and workspace CreateDoc permission.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id"],
          "anyOf": [
            { "required": ["content_base64"] },
            { "required": ["content_text"] }
          ],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "content_base64": { "type": "string" },
            "content_text": { "type": "string" },
            "mode": { "type": "string", "enum": ["create", "replace", "merge"], "default": "create" },
            "conflict_strategy": { "type": "string", "enum": ["abort", "rename", "overwrite"], "default": "abort" },
            "target_database_id": { "type": "string", "format": "uuid" },
            "target_workspace_id": { "type": "string", "format": "uuid" },
            "dry_run": { "type": "boolean", "default": false },
            "confirm_destructive": { "type": "boolean", "default": false }
          }
        }
      },
      {
        "name": "database_notion_export",
        "description": "Exports a Database as Notion-oriented HTML pages through the server-owned Notion adapter. Requires `read:databases` scope.",
        "inputSchema": {
          "type": "object",
          "required": ["database_id"],
          "properties": {
            "database_id": { "type": "string", "format": "uuid" }
          }
        }
      },
      {
        "name": "database_notion_import_preview",
        "description": "Previews a Notion HTML / ZIP archive import without writing data. Merges Notion diagnostics with the JSON preview surface. Requires `read:databases` scope.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id"],
          "anyOf": [
            { "required": ["content_base64"] },
            { "required": ["content_text"] }
          ],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "content_base64": { "type": "string" },
            "content_text": { "type": "string" }
          }
        }
      },
      {
        "name": "database_notion_import",
        "description": "Imports a Notion HTML / ZIP archive. Materialises assets and rolls back blob uploads on failure. Requires `write:databases` scope.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id"],
          "anyOf": [
            { "required": ["content_base64"] },
            { "required": ["content_text"] }
          ],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "content_base64": { "type": "string" },
            "content_text": { "type": "string" },
            "mode": { "type": "string", "enum": ["create", "replace", "merge"], "default": "create" },
            "conflict_strategy": { "type": "string", "enum": ["abort", "rename", "overwrite"], "default": "abort" },
            "target_database_id": { "type": "string", "format": "uuid" },
            "dry_run": { "type": "boolean", "default": false },
            "confirm_destructive": { "type": "boolean", "default": false }
          }
        }
      },
      {
        "name": "database_row_create",
        "description": "Creates a Database row through the server-owned row service. Requires `write:databases` scope, workspace CreateDoc permission and `idempotency_key`.",
        "inputSchema": {
          "type": "object",
          "required": ["database_id", "idempotency_key"],
          "properties": {
            "database_id": { "type": "string", "format": "uuid" },
            "title": { "type": ["string", "null"], "maxLength": 1024 },
            "initial_cells": {
              "type": "array",
              "items": {
                "type": "object",
                "required": ["field_id", "value"],
                "properties": {
                  "field_id": { "type": "string", "format": "uuid" },
                  "value": { "type": "object", "description": "DatabaseCellValueData JSON: { kind, value }." }
                }
              }
            },
            "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
          }
        }
      },
      {
        "name": "database_cell_update",
        "description": "Updates one Database cell. Requires `write:databases` scope, row update permission and `idempotency_key`.",
        "inputSchema": {
          "type": "object",
          "required": ["database_id", "row_id", "field_id", "value", "idempotency_key"],
          "properties": {
            "database_id": { "type": "string", "format": "uuid" },
            "row_id": { "type": "string", "format": "uuid" },
            "field_id": { "type": "string", "format": "uuid" },
            "value": { "type": "object", "description": "DatabaseCellValueData JSON: { kind, value }." },
            "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
          }
        }
      },
      {
        "name": "database_row_get",
        "description": "Reads one live Database row through the authoritative row projection and current workspace ACL. Requires `read:databases` scope.",
        "inputSchema": {
          "type": "object", "required": ["database_id", "row_id"], "additionalProperties": false,
          "properties": {
            "database_id": { "type": "string", "format": "uuid" },
            "row_id": { "type": "string", "format": "uuid" }
          }
        }
      },
      {
        "name": "database_row_update",
        "description": "Atomically applies up to 200 field/value patches to one live Database row. The server validates the current row and field state and exposes no revision or force-write bypass. Requires `write:databases` scope and `idempotency_key`.",
        "inputSchema": {
          "type": "object", "required": ["database_id", "row_id", "patches", "idempotency_key"], "additionalProperties": false,
          "properties": {
            "database_id": { "type": "string", "format": "uuid" },
            "row_id": { "type": "string", "format": "uuid" },
            "patches": {
              "type": "array", "minItems": 1, "maxItems": 200,
              "items": {
                "type": "object", "required": ["field_id", "value"], "additionalProperties": false,
                "properties": {
                  "field_id": { "type": "string", "format": "uuid" },
                  "value": { "type": "object", "description": "DatabaseCellValueData JSON: { kind, value }." }
                }
              }
            },
            "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
          }
        }
      },
      {
        "name": "database_row_delete",
        "description": "Soft-deletes one Database row through the locked server transaction. It never permanently deletes row data. Requires `write:databases` scope and `idempotency_key`.",
        "inputSchema": {
          "type": "object", "required": ["database_id", "row_id", "idempotency_key"], "additionalProperties": false,
          "properties": {
            "database_id": { "type": "string", "format": "uuid" },
            "row_id": { "type": "string", "format": "uuid" },
            "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
          }
        }
      },
      {
        "name": "database_row_restore",
        "description": "Restores one soft-deleted Database row through the locked server transaction. Requires `write:databases` scope and `idempotency_key`.",
        "inputSchema": {
          "type": "object", "required": ["database_id", "row_id", "idempotency_key"], "additionalProperties": false,
          "properties": {
            "database_id": { "type": "string", "format": "uuid" },
            "row_id": { "type": "string", "format": "uuid" },
            "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
          }
        }
      },
      {
        "name": "database_row_from_template",
        "description": "Creates a Database row from a row-template binding. Requires `write:databases` scope and `idempotency_key`.",
        "inputSchema": {
          "type": "object",
          "required": ["database_id", "row_template_id", "idempotency_key"],
          "properties": {
            "database_id": { "type": "string", "format": "uuid" },
            "row_template_id": { "type": "string", "format": "uuid" },
            "title": { "type": ["string", "null"], "maxLength": 1024 },
            "body_inputs": { "type": "object", "maxProperties": 100, "additionalProperties": { "type": "string", "maxLength": 8192 }, "description": "Literal input.<name> values for the Row document body; separate from Cells and title." },
            "source_revision": { "type": "string", "description": "Optional captured native source revision." },
            "override_cell_values": {
              "type": "object",
              "additionalProperties": { "type": "object", "description": "DatabaseCellValueData JSON: { kind, value }." }
            },
            "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
          }
        }
      },
      {
        "name": "document_graph_read",
        "description": "Reads the ACL-redacted server Document Graph for a workspace or focused document, with optional traversal depth, orphan inclusion, metadata filters, and graph index readiness status. Requires `read:document_graph` scope.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "external_id": { "type": "string" },
            "direction": { "type": "string", "enum": ["incoming", "outgoing", "both"], "default": "both" },
            "include_occurrences": { "type": "boolean", "default": false },
            "depth": { "type": "integer", "minimum": 1, "maximum": 3, "default": 1 },
            "include_orphans": { "type": "boolean", "default": false },
            "metadata_filter": {
              "type": ["object", "null"],
              "additionalProperties": false,
              "properties": {
                "statuses": { "type": "array", "maxItems": 32, "items": { "type": "string", "minLength": 1 } },
                "document_types": { "type": "array", "maxItems": 32, "items": { "type": "string", "minLength": 1 } },
                "classifications": { "type": "array", "maxItems": 32, "items": { "type": "string", "minLength": 1 } }
              }
            },
            "include_index_status": { "type": "boolean", "default": false },
            "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 },
            "offset": { "type": "integer", "minimum": 0, "default": 0 }
          }
        }
      },
      {
        "name": "template_suggestions",
        "description": "Runs the contextual Template Suggestions dry-run service. Requires `read:templates` scope and workspace read permission.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "surface"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "surface": { "type": "string" },
            "locale": { "type": "string", "default": "en" },
            "client_version": { "type": "integer", "minimum": 0, "default": 1 },
            "first": { "type": "integer", "minimum": 1, "maximum": 20, "default": 8 },
            "document_type_id": { "type": "string", "format": "uuid" },
            "status_id": { "type": "string", "format": "uuid" },
            "classification_id": { "type": "string", "format": "uuid" },
            "mode": { "type": "string" },
            "collection_id": { "type": "string", "format": "uuid" },
            "current_external_id": { "type": "string" }
          }
        }
      },
      {
        "name": "database_row_templates_list",
        "description": "Lists row-template bindings for one Database. Requires `read:templates` scope and database read permission.",
        "inputSchema": {
          "type": "object",
          "required": ["database_id"],
          "properties": {
            "database_id": { "type": "string", "format": "uuid" }
          }
        }
      },
      {
        "name": "automation_run_retry",
        "description": "Retries one failed or dead-lettered Workspace Automation run. Requires `write:automations` scope, current native run-control authority and `idempotency_key`.",
        "inputSchema": {
          "type": "object",
          "required": ["run_id", "idempotency_key"],
          "properties": {
            "run_id": { "type": "string", "format": "uuid" },
            "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
          }
        }
      },
      {
        "name": "automation_run_stop",
        "description": "Stops uncommitted effects of a native workflow run, retaining completed work. Requires write:automations, current native run-control authority and idempotency_key.",
        "inputSchema": {
          "type": "object",
          "additionalProperties": false,
          "required": ["run_id", "idempotency_key"],
          "properties": {
            "run_id": {"type": "string", "format": "uuid"},
            "idempotency_key": {"type": "string", "minLength": 1, "maxLength": 160}
          }
        }
      },
      {
        "name": "doc_version_list",
        "description": "Lists named versions for a document. Read-only; requires workspace membership and `read:docs` scope.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "external_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "external_id": { "type": "string" }
          }
        }
      },
      {
        "name": "doc_version_create",
        "description": "Captures the current document state as a named version. Requires `write:docs` scope and document Update permission.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "external_id", "label"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "external_id": { "type": "string" },
            "label":       { "type": "string", "minLength": 1, "maxLength": 160 },
            "description": { "type": "string", "maxLength": 2048 }
          }
        }
      },
      {
        "name": "doc_metadata_get",
        "description": "Returns canonical document metadata for a document. Read-only; requires workspace membership and `read:docs` scope.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "external_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "external_id": { "type": "string" }
          }
        }
      },
      {
        "name": "doc_metadata_validate",
        "description": "Validates canonical document metadata for a document. Read-only; requires workspace membership and `read:docs` scope.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "external_id"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "external_id": { "type": "string" }
          }
        }
      },
      {
        "name": "doc_metadata_transition",
        "description": "Transitions native workflow status through server-side rules discovered by doc_metadata_get. The persisted status definition mapping affects runtime OKF status; a transition alone is not source verification. Use an idempotency key. Requires write:docs and current document Properties.Update.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "external_id", "to"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "external_id": { "type": "string" },
            "to": { "type": "string", "description": "Target status key or UUID in the active status schema." },
            "create_version": { "type": "boolean", "default": false }
          }
        }
      },
      {
        "name": "doc_metadata_update",
        "description": "Updates native type/deadlines and other editable fields through the GraphQL metadata patch owner. Discover fields/revision with doc_metadata_get, then pass expectedMetadataRevision and an idempotency key. Explicit type and the earlier review/validity deadline affect runtime OKF frontmatter; this does not edit YAML or arbitrary import extensions. Requires write:docs and current document Properties.Update.",
        "inputSchema": {
          "type": "object",
          "required": ["workspace_id", "external_id", "patch"],
          "properties": {
            "workspace_id": { "type": "string", "format": "uuid" },
            "external_id": { "type": "string" },
            "patch": {
              "type": "object",
              "properties": {
                "expectedMetadataRevision": { "type": "integer" },
                "documentTypeId": { "type": ["string", "null"], "format": "uuid" },
                "classificationId": { "type": ["string", "null"], "format": "uuid" },
                "retentionPolicyId": { "type": ["string", "null"], "format": "uuid" },
                "languageId": { "type": ["string", "null"], "format": "uuid" },
                "responsibleUserId": { "type": ["string", "null"], "format": "uuid" },
                "documentNumber": { "type": ["string", "null"] },
                "reviewDueAt": { "type": ["string", "null"], "format": "date-time" },
                "validFrom": { "type": ["string", "null"], "format": "date-time" },
                "validUntil": { "type": ["string", "null"], "format": "date-time" },
                "journalDate": { "type": ["string", "null"], "format": "date" },
                "audienceIds": { "type": "array", "items": { "type": "string", "format": "uuid" } },
                "templateState": { "type": ["string", "null"] },
                "templateId": { "type": ["string", "null"], "format": "uuid" },
                "templateRevisionId": { "type": ["string", "null"], "format": "uuid" },
                "templateInstanceId": { "type": ["string", "null"], "format": "uuid" },
                "primaryMode": { "type": ["string", "null"] },
                "pageWidth": { "type": ["string", "null"] },
                "edgelessColorTheme": { "type": ["string", "null"] },
                "integrationType": { "type": ["string", "null"] }
              }
            }
          }
        }
      }
    ]
  });
  let tools = definitions["tools"]
    .as_array_mut()
    .expect("raw MCP registry tools must be an array");
  tools.splice(0..0, user_tool_definitions());
  tools.splice(0..0, organization_read_definitions());
  tools.splice(0..0, organization_membership_definitions());
  let workspace_at = tools
    .iter()
    .position(|tool| tool["name"] == "list_workspaces")
    .expect("list_workspaces registry anchor")
    + 1;
  tools.splice(workspace_at..workspace_at, workspace_tool_definitions());
  let version_read_at = tools
    .iter()
    .position(|tool| tool["name"] == "doc_version_list")
    .expect("doc_version_list registry anchor")
    + 1;
  tools.insert(version_read_at, document_version_read_tool_definition());
  tools.insert(version_read_at + 1, document_version_restore_tool_definition());
  tools.push(comment_create_definition());
  tools.extend(automation::definitions());
  tools.extend(database::assistant_definitions());
  tools.extend(database::schema_definitions());
  tools.extend(database::field_definitions());
  tools.extend(database::view_definitions());
  tools.extend(comment_lifecycle_definitions());
  tools.extend(comment_tool_definitions());
  tools.extend(pdf_export_tool_definitions());
  tools.extend(super::presentation::tools());
  tools.extend(super::word_doc::tools());
  tools.extend(super::workbook::tools());
  tools.extend(super::phase4::tools());
  tools.extend(super::phase5::tools());
  tools.extend(super::database_phase6::tools());
  tools.extend(super::calendar::tools());
  tools.extend(super::phase6_ops::tools());
  let publication_at = tools
    .iter()
    .position(|tool| tool["name"] == "read_doc")
    .expect("read_doc registry anchor")
    + 1;
  tools.splice(publication_at..publication_at, document_publication_tool_definitions());
  let insert_at = tools
    .iter()
    .position(|tool| tool["name"] == "folder_tree")
    .expect("folder_tree registry anchor")
    + 1;
  tools.splice(insert_at..insert_at, folder_workflow_tool_definitions());
  let folder_overview_at = tools
    .iter()
    .position(|tool| tool["name"] == "folder_delete")
    .expect("folder_delete registry anchor")
    + 1;
  tools.splice(
    folder_overview_at..folder_overview_at,
    folder_overview_tool_definitions(),
  );
  let tag_at = tools
    .iter()
    .position(|tool| tool["name"] == "folder_entry_place")
    .expect("folder_entry_place registry anchor")
    + 1;
  tools.splice(tag_at..tag_at, workspace_tag_read_tool_definitions());
  let tag_write_at = tools
    .iter()
    .position(|tool| tool["name"] == "document_tags_get")
    .expect("document_tags_get registry anchor")
    + 1;
  tools.splice(tag_write_at..tag_write_at, workspace_tag_write_tool_definitions());
  let document_template_at = tools
    .iter()
    .position(|tool| tool["name"] == "template_request_reconcile")
    .expect("template_request_reconcile registry anchor")
    + 1;
  tools.splice(
    document_template_at..document_template_at,
    document_template_tool_definitions(),
  );
  let import_at = tools
    .iter()
    .position(|tool| tool["name"] == "create_page")
    .expect("create_page registry anchor")
    + 1;
  tools.insert(import_at, document_import_tool_definition());
  let image_at = tools
    .iter()
    .position(|tool| tool["name"] == "document_import")
    .expect("document_import registry anchor")
    + 1;
  tools.insert(image_at, document_image_insert_tool_definition());
  let reference_at = tools
    .iter()
    .position(|tool| tool["name"] == "document_import")
    .expect("document_import registry anchor")
    + 1;
  tools.insert(reference_at, document_reference_insert_tool_definition());
  definitions
}

pub(super) fn workspace_tool_definitions() -> [Value; 15] {
  [
    json!({
      "name":"workspace_owner_transfer","description":"Transfers a non-personal Workspace through its canonical atomic owner. Explicit member mode uses current TransferOwner and the GraphQL current-owner transaction; principal mode requires a fresh global administrator and accepts an active user or owning OU. Current authority precedes durable replay; management and OU roles remain separate.",
      "inputSchema":{"type":"object","additionalProperties":false,"required":["workspace_id","mode","idempotency_key"],"properties":{
        "workspace_id":{"type":"string","format":"uuid"},"mode":{"type":"string","enum":["member","principal"]},
        "user_id":{"type":"string","format":"uuid"},"owner_unit_id":{"type":"string","format":"uuid"},
        "idempotency_key":{"type":"string","minLength":1,"maxLength":160}},
        "oneOf":[{"required":["user_id"],"properties":{"mode":{"const":"member"}},"not":{"required":["owner_unit_id"]}},
          {"required":["user_id"],"properties":{"mode":{"const":"principal"}},"not":{"required":["owner_unit_id"]}},
          {"required":["owner_unit_id"],"properties":{"mode":{"const":"principal"}},"not":{"required":["user_id"]}}]}
    }),
    json!({
      "name":"workspace_management_unit_set","description":"Sets or explicitly clears (unit_id: null) operational Workspace management through the existing scalar/relationship transaction. Requires a fresh global administrator before execution/replay. Preserves the owner principal and OU/workspace role separation.",
      "inputSchema":{"type":"object","additionalProperties":false,"required":["workspace_id","unit_id","idempotency_key"],"properties":{
        "workspace_id":{"type":"string","format":"uuid"},"unit_id":{"type":["string","null"],"format":"uuid"},
        "idempotency_key":{"type":"string","minLength":1,"maxLength":160}}}
    }),
    json!({
      "name":"workspace_member_invite","description":"Invites an exact active user as Pending/Collaborator through the canonical owner and outbox. Requires current UsersManage; recipient acceptance remains separate. Durable replay does not enqueue another invitation.",
      "inputSchema":{"type":"object","additionalProperties":false,"required":["workspace_id","user_id","idempotency_key"],"properties":{
        "workspace_id":{"type":"string","format":"uuid"},"user_id":{"type":"string","format":"uuid"},
        "idempotency_key":{"type":"string","minLength":1,"maxLength":160}}}
    }),
    json!({
      "name":"workspace_invite_link_get","description":"Reads active invitation state and expiry through the canonical owner using current UsersManage. Returns no token, token-derived ID or join URL. Revoked/expired links are inactive.",
      "inputSchema":{"type":"object","additionalProperties":false,"required":["workspace_id"],"properties":{"workspace_id":{"type":"string","format":"uuid"}}}
    }),
    json!({
      "name":"workspace_invite_link_create","description":"Creates an invitation link using current UsersManage and the same server-owned duration/URL projection as GraphQL. Creation may return the secret join URL; retain it privately. Authorized durable replay never rotates the link or duplicates its outbox intent, including after expiry/revocation.",
      "inputSchema":{"type":"object","additionalProperties":false,"required":["workspace_id","expire_time","idempotency_key"],"properties":{
        "workspace_id":{"type":"string","format":"uuid"},"expire_time":{"type":"string","enum":["OneDay","ThreeDays","OneWeek","OneMonth"]},
        "idempotency_key":{"type":"string","minLength":1,"maxLength":160}}}
    }),
    json!({
      "name":"workspace_invite_link_revoke","description":"Revokes the Workspace's current invitation links through the canonical owner using current UsersManage. Durable replay remains authorized against the active Workspace and never recreates a link.",
      "inputSchema":{"type":"object","additionalProperties":false,"required":["workspace_id","idempotency_key"],"properties":{
        "workspace_id":{"type":"string","format":"uuid"},"idempotency_key":{"type":"string","minLength":1,"maxLength":160}}}
    }),
    json!({
      "name":"workspace_member_list", "description":"Lists accepted Workspace members using current UsersRead authority. Bounded offset pagination reports next_offset; OU-manager effective authority applies.",
      "inputSchema":{"type":"object","additionalProperties":false,"required":["workspace_id"],"properties":{
        "workspace_id":{"type":"string","format":"uuid"},"offset":{"type":"integer","minimum":0,"maximum":2147483647,"default":0},
        "limit":{"type":"integer","minimum":1,"maximum":200,"default":50},"query":{"type":"string","maxLength":200}}}
    }),
    json!({
      "name":"workspace_member_add", "description":"Adds an exact active user as an accepted member through the existing direct-add owner. Requires a fresh global administrator; Owner transfer remains separate.",
      "inputSchema":{"type":"object","additionalProperties":false,"required":["workspace_id","user_id","idempotency_key"],"properties":{
        "workspace_id":{"type":"string","format":"uuid"},"user_id":{"type":"string","format":"uuid"},
        "role":{"type":"string","enum":["Admin","Manager","Collaborator","Commenter","Reader"],"default":"Collaborator"},
        "idempotency_key":{"type":"string","minLength":1,"maxLength":160}}}
    }),
    json!({
      "name":"workspace_member_set_role", "description":"Changes an existing active member's role using current effective permissions. Admin changes require AdministratorsManage; Owner changes require the separate transfer owner. Legacy OU workspaces retain the last-active-admin guard.",
      "inputSchema":{"type":"object","additionalProperties":false,"required":["workspace_id","user_id","role","idempotency_key"],"properties":{
        "workspace_id":{"type":"string","format":"uuid"},"user_id":{"type":"string","format":"uuid"},
        "role":{"type":"string","enum":["Admin","Manager","Collaborator","Commenter","Reader","External"]},
        "idempotency_key":{"type":"string","minLength":1,"maxLength":160}}}
    }),
    json!({
      "name":"workspace_member_remove", "description":"Removes an existing active member with current target-role authority. Self-revoke and Owner removal are refused. OU workspaces using the legacy policy protect the last active admin. Missing or removed targets cannot authorize a replay.",
      "inputSchema":{"type":"object","additionalProperties":false,"required":["workspace_id","user_id","idempotency_key"],"properties":{
        "workspace_id":{"type":"string","format":"uuid"},"user_id":{"type":"string","format":"uuid"},
        "idempotency_key":{"type":"string","minLength":1,"maxLength":160}}}
    }),
    json!({
      "name":"workspace_delete", "description":"Soft-deletes a Workspace using current Delete authority. Requires explicit confirmation and a durable key. Content and history are retained; trash removes ordinary access, including Delete replay authority.",
      "inputSchema":{"type":"object","additionalProperties":false,"required":["workspace_id","confirm","idempotency_key"],
        "properties":{"workspace_id":{"type":"string","format":"uuid"},"confirm":{"type":"boolean","const":true},"idempotency_key":{"type":"string","minLength":1,"maxLength":160}}}
    }),
    json!({
      "name":"workspace_restore", "description":"Restores the same trashed Workspace idempotently through lifecycle recovery. Requires a fresh global administrator and revalidates original ownership, membership and name invariants. Does not permanently purge content.",
      "inputSchema":{"type":"object","additionalProperties":false,"required":["workspace_id","idempotency_key"],
        "properties":{"workspace_id":{"type":"string","format":"uuid"},"idempotency_key":{"type":"string","minLength":1,"maxLength":160}}}
    }),
    json!({
      "name": "workspace_create",
      "description": "Creates an initialized Workspace owned by the key owner, or an active organization unit when a current global administrator supplies owner_unit_id. Provisioning failures require inspection; uncertain outcomes must not be repeated with a new key.",
      "inputSchema": {
        "type": "object", "required": ["idempotency_key"], "additionalProperties": false,
        "properties": {
          "name": { "type": "string", "minLength": 1, "maxLength": 120 },
          "owner_unit_id": { "type": "string", "format": "uuid" },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
        }
      }
    }),
    json!({
      "name": "workspace_get",
      "description": "Returns the authorized workspace overview, retained publication selection count and effective public URL.",
      "inputSchema": {
        "type": "object", "required": ["workspace_id"], "additionalProperties": false,
        "properties": { "workspace_id": { "type": "string", "format": "uuid" } }
      }
    }),
    json!({
      "name": "workspace_update",
      "description": "Updates user-editable workspace overview and publication settings. Requires write:workspaces plus read:workspaces for authoritative metadata readback; workspace ACLs still apply.",
      "inputSchema": {
        "type": "object", "required": ["workspace_id", "idempotency_key"], "additionalProperties": false,
        "anyOf": [
          { "required": ["name"] }, { "required": ["description"] },
          { "required": ["public"] }, { "required": ["enable_sharing"] }, { "required": ["ou_member_role"] }
        ],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "name": { "type": "string", "minLength": 1, "maxLength": 120 },
          "description": { "type": "string", "maxLength": 2000 },
          "public": { "type": "boolean" },
          "enable_sharing": { "type": "boolean" },
          "ou_member_role": { "type": "string", "enum": ["Reader", "Collaborator", "Manager"] },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
        }
      }
    }),
  ]
}

pub(super) fn workspace_member_output_schema(status: &str) -> Value {
  json!({"type":"object","additionalProperties":false,"required":["userId","name","email","disabled","role","status","inviteId","directRole","ouRole","ouNames"],
    "properties":{"userId":{"type":"string","format":"uuid"},"name":{"type":"string"},"email":{"type":"string"},
      "disabled":{"type":"boolean"},"role":{"type":"string","enum":["Owner","Admin","Manager","Collaborator","Commenter","Reader","External"]},
      "status":{"type":"string","const":status},"inviteId":{"type":["string","null"],"format":"uuid"},
      "directRole":{"enum":[null,"Owner","Admin","Manager","Collaborator","Commenter","Reader","External"]},
      "ouRole":{"enum":[null,"Admin","Manager","Collaborator","Reader"]},
      "ouNames":{"type":"array","items":{"type":"string"}}}})
}

pub(super) fn user_output_schema(detail: bool) -> Value {
  let mut schema = json!({
    "type": "object", "additionalProperties": false,
    "required": ["id", "email", "name", "avatar_url", "is_admin", "disabled", "has_password", "email_verified_at"],
    "properties": {
      "id": {"type": "string", "format": "uuid"}, "email": {"type": "string"},
      "name": {"type": ["string", "null"]}, "avatar_url": {"type": ["string", "null"]},
      "is_admin": {"type": "boolean"}, "disabled": {"type": "boolean"}, "has_password": {"type": "boolean"},
      "email_verified_at": {"type": ["string", "null"], "format": "date-time"}
    }
  });
  if detail {
    schema["required"]
      .as_array_mut()
      .expect("required fields")
      .extend(["avatar_key", "status", "registered", "created_at", "updated_at"].map(|name| json!(name)));
    schema["properties"]["avatar_key"] = json!({"type": ["string", "null"]});
    schema["properties"]["status"] = json!({"type": "string", "enum": ["Active", "Disabled"]});
    schema["properties"]["registered"] = json!({"type": "boolean"});
    schema["properties"]["created_at"] = json!({"type": "string", "format": "date-time"});
    schema["properties"]["updated_at"] = json!({"type": "string", "format": "date-time"});
  }
  schema
}

pub(super) fn organization_read_output_schema(name: &str) -> Value {
  let mut properties = Map::new();
  let mut field = |name: &str, schema: Value| {
    properties.insert(name.to_string(), schema);
  };
  let text = json!({"type":"string"});
  let nullable = json!({"type":["string","null"]});
  let id = json!({"type":"string","format":"uuid"});
  let time = json!({"type":"string","format":"date-time"});
  match name {
    "organization_get" => {
      field("id", id);
      for key in ["key", "name", "slug"] {
        field(key, text.clone());
      }
    }
    "organization_unit_type_list" => {
      for key in ["id", "organization_id"] {
        field(key, id.clone());
      }
      for key in ["key", "label"] {
        field(key, text.clone());
      }
      for key in ["description", "icon", "color"] {
        field(key, nullable.clone());
      }
      for key in [
        "is_preset",
        "is_active",
        "is_structural",
        "can_have_children",
        "can_be_root_level",
        "can_be_manager_created",
        "can_have_cross_unit_members",
        "can_own_workspaces",
        "can_manage_workspaces",
        "is_staff_unit",
        "requires_admin_approval",
      ] {
        field(key, json!({"type":"boolean"}));
      }
      field("metadata", json!({}));
      for key in ["created_at", "updated_at"] {
        field(key, time.clone());
      }
    }
    "organization_unit_member_list" => {
      for key in ["unit_id", "user_id"] {
        field(key, id.clone());
      }
      for key in ["role", "source"] {
        field(key, text.clone());
      }
      for key in ["email", "name", "avatar_url"] {
        field(key, nullable.clone());
      }
      field("metadata", json!({}));
      for key in ["created_at", "updated_at"] {
        field(key, time.clone());
      }
    }
    _ => {
      field("unit_id", id);
      for key in ["unit_name", "unit_slug", "unit_status", "role", "source"] {
        field(key, text.clone());
      }
      field("metadata", json!({}));
      field("joined_at", time);
    }
  }
  let required = properties.keys().cloned().collect::<Vec<_>>();
  let item = json!({"type":"object","additionalProperties":false,"required":required,"properties":properties});
  if name == "organization_get" {
    return item;
  }
  json!({"type":"object","additionalProperties":false,"required":["items","offset","limit","next_offset"],"properties":{"items":{"type":"array","maxItems":100,"items":item},"offset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":100},"next_offset":{"type":["integer","null"],"minimum":0}}})
}

fn folder_overview_tool_definitions() -> Vec<Value> {
  vec![
    json!({
      "name": "folder_overview_get",
      "description": "Returns the exclusive overview document bound to the workspace root (when `folder_id` is omitted) or a workspace folder. Once discovered, read or patch its content via `read_doc` / `doc_patch`. Requires `read:docs` scope and workspace membership.",
      "inputSchema": {
        "type": "object",
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "folder_id": { "type": ["string", "null"], "minLength": 1, "description": "Optional workspace folder id. Omit or pass null for the workspace root overview." }
        }
      }
    }),
    json!({
      "name": "folder_overview_create",
      "description": "Creates an exclusive overview document bound to the workspace root (requires SettingsUpdate) or a workspace folder (requires OrganizeUpdate). Requires `write:docs` scope.",
      "inputSchema": {
        "type": "object",
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "folder_id": { "type": ["string", "null"], "minLength": 1, "description": "Optional workspace folder id. Omit or pass null for the workspace root overview." }
        }
      }
    }),
    json!({
      "name": "folder_overview_delete",
      "description": "Removes the overview binding and immediately hard-deletes the bound overview document for the workspace root (requires SettingsUpdate) or a workspace folder (requires OrganizeUpdate). Requires `write:docs` scope.",
      "inputSchema": {
        "type": "object",
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "folder_id": { "type": ["string", "null"], "minLength": 1, "description": "Optional workspace folder id. Omit or pass null for the workspace root overview." }
        }
      }
    }),
  ]
}
