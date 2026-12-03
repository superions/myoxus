// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP workspace tag tool definitions and compact/color-role output schemas.

use serde_json::{Value, json};

pub(super) fn workspace_tag_read_tool_definitions() -> Vec<Value> {
  vec![
    json!({
      "name": "workspace_tag_list",
      "description": "Lists workspace Labels (API name: Tags) from the canonical SQL catalog in stable server order. Follow nextOffset for every page; active Tags are returned unless include_archived is true. Use returned canonical UUIDs for document_tags_set, never names or legacy Yjs IDs. Read document_tags_get before editing an assignment so its existing order and archived references can be retained. Create a missing Label explicitly with workspace_tag_create; set never creates Tags.",
      "inputSchema": rmcp::handler::server::common::schema_for_input::<crate::tools::WorkspaceTagListRequest>()
        .expect("Workspace Tag list input is an object").as_ref()
    }),
    json!({
      "name": "workspace_tag_get",
      "description": "Returns one workspace Tag by its canonical Tag ID.",
      "inputSchema": rmcp::handler::server::common::schema_for_input::<crate::tools::WorkspaceTagGetRequest>()
        .expect("Workspace Tag get input is an object").as_ref()
    }),
    json!({
      "name": "document_tags_get",
      "description": "Reads the complete ordered canonical Labels (Tags) assigned to a document. external_id is the workspace-local external document key, not an internal document UUID. The returned tags contain canonical Tag UUIDs and include retained archived Tags; [] confirms no assignment. Read this before editing, use workspace_tag_list or workspace_tag_create for additional active IDs, then send the entire desired ordered list to document_tags_set. Missing or forbidden documents fail rather than returning an empty assignment.",
      "inputSchema": rmcp::handler::server::common::schema_for_input::<crate::tools::DocumentTagsGetRequest>()
        .expect("Document Tags get input is an object").as_ref()
    }),
  ]
}

pub(super) fn workspace_tag_write_tool_definitions() -> Vec<Value> {
  let idempotency_key = json!({ "type": "string", "minLength": 1, "maxLength": 160, "description": "Retry identical arguments with the same key to replay the saved result without another write; changed arguments require a new key." });
  let color_role = workspace_tag_color_role_output_schema();
  vec![
    json!({
      "name": "workspace_tag_create",
      "description": "Creates one workspace Label (API name: Tag) in the canonical SQL catalog and returns its canonical UUID. List existing Labels with workspace_tag_list first; names are not assignment IDs and creation does not assign a document. Supply a supported color_role and optional description; the server allocates the slug. Use the returned id in document_tags_set. idempotency_key is required: retry identical arguments with the same key to replay the original result without creating another Tag; changed arguments require a new key.",
      "inputSchema": {
        "type": "object", "required": ["workspace_id", "name", "color_role", "idempotency_key"],
        "additionalProperties": false,
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "name": { "type": "string", "minLength": 1 },
          "color_role": color_role.clone(),
          "description": { "type": ["string", "null"] },
          "idempotency_key": idempotency_key.clone()
        }
      }
    }),
    json!({
      "name": "workspace_tag_rename",
      "description": "Renames one workspace Tag while the server preserves collision-safe slug allocation.",
      "inputSchema": tag_field_write_schema("name", json!({ "type": "string", "minLength": 1 }))
    }),
    json!({
      "name": "workspace_tag_recolor",
      "description": "Changes one workspace Tag to an approved theme color role.",
      "inputSchema": tag_field_write_schema("color_role", color_role)
    }),
    json!({
      "name": "workspace_tag_description_update",
      "description": "Updates or clears one workspace Tag description. Pass null or blank text to clear it.",
      "inputSchema": tag_field_write_schema("description", json!({ "type": ["string", "null"] }))
    }),
    json!({
      "name": "workspace_tag_archive",
      "description": "Archives one workspace Tag without removing historical assignments.",
      "inputSchema": rmcp::handler::server::common::schema_for_input::<crate::tools::WorkspaceTagLifecycleRequest>()
        .expect("Workspace Tag lifecycle input is an object").as_ref()
    }),
    json!({
      "name": "workspace_tag_restore",
      "description": "Restores one archived workspace Tag when its server-owned slug is available.",
      "inputSchema": rmcp::handler::server::common::schema_for_input::<crate::tools::WorkspaceTagLifecycleRequest>()
        .expect("Workspace Tag lifecycle input is an object").as_ref()
    }),
    json!({
      "name": "workspace_tag_delete_permanently",
      "description": "Permanently deletes one archived workspace Tag and all persisted references after explicit confirmation.",
      "inputSchema": {
        "type": "object",
        "required": ["workspace_id", "tag_id", "confirm_permanent_delete", "idempotency_key"],
        "additionalProperties": false,
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "tag_id": { "type": "string", "format": "uuid" },
          "confirm_permanent_delete": { "const": true },
          "idempotency_key": idempotency_key.clone()
        }
      }
    }),
    json!({
      "name": "document_tags_set",
      "description": "Replaces a document's entire ordered Label (Tag) assignment with canonical UUIDs from this workspace. external_id is the workspace-local external document key, not an internal document UUID. Read document_tags_get and list/create Tags first, then send every desired ID in order: omitted IDs are removed and [] clears all assignments. Names, duplicate IDs and foreign IDs are rejected; no Tags are created implicitly. Already assigned archived Tags may be retained or removed, but not newly added. idempotency_key is required: identical arguments with the same key replay the original result without reapplying it; use a new key for a changed request and get to read current state.",
      "inputSchema": {
        "type": "object",
        "required": ["workspace_id", "external_id", "tag_ids", "idempotency_key"],
        "additionalProperties": false,
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1, "description": "External document key within workspace_id; never an internal document UUID." },
          "tag_ids": {
            "type": "array", "uniqueItems": true,
            "description": "Complete ordered canonical workspace Tag UUIDs. Omitted IDs are removed; [] clears the assignment.",
            "items": { "type": "string", "format": "uuid" }
          },
          "idempotency_key": idempotency_key.clone()
        }
      }
    }),
  ]
}

pub(super) fn tag_field_write_schema(field: &str, field_schema: Value) -> Value {
  let mut properties = serde_json::Map::from_iter([
    (
      "workspace_id".to_string(),
      json!({ "type": "string", "format": "uuid" }),
    ),
    ("tag_id".to_string(), json!({ "type": "string", "format": "uuid" })),
    (
      "idempotency_key".to_string(),
      json!({ "type": "string", "minLength": 1, "maxLength": 160 }),
    ),
  ]);
  properties.insert(field.to_string(), field_schema);
  json!({
    "type": "object",
    "required": ["workspace_id", "tag_id", field, "idempotency_key"],
    "additionalProperties": false,
    "properties": properties
  })
}

pub(super) fn workspace_tag_compact_output_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["id", "name", "colorRole", "archived"],
    "properties": {
      "id": { "type": "string", "format": "uuid" },
      "name": { "type": "string" },
      "colorRole": workspace_tag_color_role_output_schema(),
      "archived": { "type": "boolean" }
    }
  })
}

pub(super) fn workspace_tag_color_role_output_schema() -> Value {
  json!({
    "type": "string",
    "enum": [
      "tag.red", "tag.magenta", "tag.orange", "tag.yellow", "tag.green",
      "tag.teal", "tag.blue", "tag.purple", "tag.grey"
    ]
  })
}
