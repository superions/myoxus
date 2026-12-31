// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! MCP WordCraft Text Document (`word_doc_*`) tool definitions and strict output schemas (`WD-13`).

use serde_json::{Value, json};

fn edit_operation_schema() -> Value {
  json!({
    "oneOf": [
      {
        "type": "object",
        "additionalProperties": false,
        "required": ["action", "text"],
        "properties": {
          "action": { "const": "insert_paragraph" },
          "text": { "type": "string", "maxLength": 262144 },
          "after_block_id": { "type": ["string", "null"], "minLength": 1, "maxLength": 256 }
        }
      },
      {
        "type": "object",
        "additionalProperties": false,
        "required": ["action", "block_id", "text"],
        "properties": {
          "action": { "const": "append_text" },
          "block_id": { "type": "string", "minLength": 1, "maxLength": 256 },
          "text": { "type": "string", "maxLength": 262144 }
        }
      },
      {
        "type": "object",
        "additionalProperties": false,
        "required": ["action", "block_id", "text"],
        "properties": {
          "action": { "const": "replace_paragraph_text" },
          "block_id": { "type": "string", "minLength": 1, "maxLength": 256 },
          "text": { "type": "string", "maxLength": 262144 }
        }
      },
      {
        "type": "object",
        "additionalProperties": false,
        "required": ["action", "block_id"],
        "properties": {
          "action": { "const": "delete_paragraph" },
          "block_id": { "type": "string", "minLength": 1, "maxLength": 256 }
        }
      },
      {
        "type": "object",
        "additionalProperties": false,
        "required": ["action", "block_id", "level"],
        "properties": {
          "action": { "const": "set_heading_level" },
          "block_id": { "type": "string", "minLength": 1, "maxLength": 256 },
          "level": { "type": ["integer", "null"], "minimum": 1, "maximum": 6 }
        }
      }
    ]
  })
}

pub(super) fn tools() -> Vec<Value> {
  vec![
    // 1. word_doc_create
    json!({
      "name": "word_doc_create",
      "description": "Creates a new native WordCraft Text document (`.docx`) in a workspace. Optionally seeds initial body paragraphs atomically after creation and requires `idempotency_key`.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "title", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "title": { "type": "string", "minLength": 1, "maxLength": 255 },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 },
          "folder_id": { "type": ["string", "null"], "minLength": 1, "maxLength": 256 },
          "locale": { "type": ["string", "null"], "minLength": 2, "maxLength": 32 },
          "paragraphs": {
            "type": ["array", "null"],
            "maxItems": 200,
            "items": { "type": "string", "maxLength": 262144 }
          }
        }
      }
    }),
    // 2. word_doc_get
    json!({
      "name": "word_doc_get",
      "description": "Reads authoritative metadata for a native WordCraft Text document: external ID, title, canonical Yjs revision, package flavor/size, edit state, protection flags, block/story counts, and word count. Requires `read:docs` scope and live document Read access.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 }
        }
      }
    }),
    // 3. word_doc_read
    json!({
      "name": "word_doc_read",
      "description": "Reads content from a native WordCraft Text document directly from its canonical `myoxus:word-doc` Yjs state as bounded paginated blocks (default), Markdown, or plain text, along with extracted headings, canonical revision, and word count.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "format": { "type": "string", "enum": ["blocks", "markdown", "plain_text"], "default": "blocks" },
          "offset": { "type": "integer", "minimum": 0, "default": 0 },
          "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 }
        }
      }
    }),
    // 4. word_doc_edit
    json!({
      "name": "word_doc_edit",
      "description": "Applies 1..=50 live collaborative body mutations atomically to a native WordCraft Text document via `WordDocWriteMode::BodyMutate` with optimistic `expected_revision` checking, protection-lock enforcement, WebSocket peer wakeup, and required `idempotency_key`.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "expected_revision", "idempotency_key", "operations"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "expected_revision": { "type": "string", "minLength": 1, "maxLength": 256 },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 },
          "operations": {
            "type": "array",
            "minItems": 1,
            "maxItems": 50,
            "items": edit_operation_schema()
          }
        }
      }
    }),
    // 5. word_doc_export
    json!({
      "name": "word_doc_export",
      "description": "Exports a native WordCraft Text document as `.docx` (or its native package flavor) or as an audited WordCraft PDF (reusing server metadata-policy validation and approved fonts). Returns SHA-256, Bearer download path/URL, and optional `inlineBase64` capped at 2 MiB.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "format"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "format": { "type": "string", "enum": ["docx", "pdf"] },
          "selection": { "type": ["string", "null"], "enum": ["current", "original", "history", null] },
          "history_id": { "type": ["integer", "null"], "minimum": 1 },
          "markup_mode": { "type": ["string", "null"], "enum": ["all_markup", "no_markup", "original", null], "default": "all_markup" },
          "show_comments": { "type": ["boolean", "null"], "default": false },
          "inline_base64": { "type": ["boolean", "null"], "default": false }
        }
      }
    }),
  ]
}

fn protected_flags_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["signed", "writeProtected", "editRestriction", "protectFormatting", "hasPasswordHash", "blocksEditing"],
    "properties": {
      "signed": { "type": "boolean" },
      "writeProtected": { "type": "boolean" },
      "editRestriction": { "type": ["string", "null"] },
      "protectFormatting": { "type": "boolean" },
      "hasPasswordHash": { "type": "boolean" },
      "blocksEditing": { "type": "boolean" }
    }
  })
}

pub(super) fn output_schema(name: &str) -> Option<Value> {
  Some(match name {
    "word_doc_create" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "externalId", "title", "editorKind", "revision", "packageId", "packageFlavor"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "title": { "type": "string" },
        "editorKind": { "const": "word_document" },
        "revision": { "type": "string" },
        "packageId": { "type": "string", "format": "uuid" },
        "packageFlavor": { "type": "string" },
        "replayed": { "type": "boolean" }
      }
    }),
    "word_doc_get" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId",
        "externalId",
        "title",
        "editorKind",
        "revision",
        "edited",
        "sourceFormat",
        "packageFlavor",
        "packageBytes",
        "protectedFlags",
        "blocksCount",
        "storyCount",
        "wordCount"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "title": { "type": "string" },
        "editorKind": { "const": "word_document" },
        "revision": { "type": "string" },
        "edited": { "type": "boolean" },
        "sourceFormat": { "type": "string" },
        "packageFlavor": { "type": "string" },
        "packageBytes": { "type": "integer", "minimum": 0 },
        "protectedFlags": protected_flags_schema(),
        "blocksCount": { "type": "integer", "minimum": 0 },
        "storyCount": { "type": "integer", "minimum": 0 },
        "wordCount": { "type": "integer", "minimum": 0 }
      }
    }),
    "word_doc_read" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "externalId", "title", "revision", "format", "headings", "totalBlocks", "nextOffset", "truncated", "partial", "wordCount"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "title": { "type": "string" },
        "revision": { "type": "string" },
        "format": { "type": "string", "enum": ["blocks", "markdown", "plain_text"] },
        "blocks": {
          "type": "array",
          "maxItems": 200,
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["blockId", "storyId", "order", "kind", "text"],
            "properties": {
              "blockId": { "type": "string" },
              "storyId": { "type": "string" },
              "order": { "type": "string" },
              "kind": { "type": "string", "enum": ["paragraph", "table"] },
              "text": { "type": "string" },
              "headingLevel": { "type": "integer", "minimum": 1, "maximum": 9 }
            }
          }
        },
        "text": { "type": "string" },
        "headings": { "type": "array", "items": { "type": "string" } },
        "totalBlocks": { "type": "integer", "minimum": 0 },
        "nextOffset": { "type": ["integer", "null"], "minimum": 0 },
        "truncated": { "type": "boolean" },
        "partial": { "type": "boolean" },
        "wordCount": { "type": "integer", "minimum": 0 }
      }
    }),
    "word_doc_edit" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "externalId", "revision", "appliedCount", "affectedBlockIds", "noop"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "revision": { "type": "string" },
        "appliedCount": { "type": "integer", "minimum": 0, "maximum": 50 },
        "affectedBlockIds": { "type": "array", "items": { "type": "string" } },
        "noop": { "type": "boolean" },
        "replayed": { "type": "boolean" }
      }
    }),
    "word_doc_export" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "externalId", "format", "filename", "mimeType", "sizeBytes", "sha256", "downloadPath", "downloadUrl"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "format": { "type": "string", "enum": ["docx", "pdf"] },
        "filename": { "type": "string" },
        "mimeType": { "type": "string" },
        "sizeBytes": { "type": "integer", "minimum": 0 },
        "sha256": { "type": "string", "minLength": 64, "maxLength": 64 },
        "downloadPath": { "type": "string" },
        "downloadUrl": { "type": "string" },
        "inlineBase64": { "type": "string" }
      }
    }),
    _ => return None,
  })
}
