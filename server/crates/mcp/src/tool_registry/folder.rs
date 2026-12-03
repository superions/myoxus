// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP folder workflow tool definitions.

use serde_json::{Value, json};

pub(super) fn folder_workflow_tool_definitions() -> Vec<Value> {
  vec![
    json!({
      "name": "folder_path_ensure",
      "description": "Resolves an exact workspace folder path and creates only its missing suffix. Duplicate sibling names fail with candidate folder IDs.",
      "inputSchema": rmcp::handler::server::common::schema_for_input::<crate::tools::FolderPathEnsureRequest>()
        .expect("Folder path input is an object").as_ref()
    }),
    json!({
      "name": "folder_entry_place",
      "description": "Places one existing document in a workspace folder by ID or exact path, creating, retaining or moving its unique folder entry.",
      "inputSchema": {
        "type": "object",
        "required": ["workspace_id", "external_id", "idempotency_key"],
        "additionalProperties": false,
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "folder_id": { "type": "string", "minLength": 1 },
          "folder_path": {
            "type": "array", "minItems": 1,
            "items": { "type": "string", "minLength": 1, "maxLength": 256 }
          },
          "external_id": { "type": "string", "minLength": 1 },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
        },
        "oneOf": [
          { "required": ["folder_id"], "not": { "required": ["folder_path"] } },
          { "required": ["folder_path"], "not": { "required": ["folder_id"] } }
        ]
      }
    }),
  ]
}
