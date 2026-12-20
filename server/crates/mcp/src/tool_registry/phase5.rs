// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP Phase 5 tool definitions and strict output schemas (`MCP-FC-17`,
//! `MCP-FC-18`, `MCP-FC-19`):
//! - Document governance & lifecycle (`doc_permissions_get`, `doc_access_update`,
//!   `doc_version_diff`, `doc_version_update`, `doc_version_delete`,
//!   `doc_history_capture`, `trash_list`, `doc_delete_permanently`,
//!   `attachment_page_create`)
//! - Diagrams (`diagram_mermaid_validate`, `diagram_template_list`,
//!   `diagram_template_get`)
//! - Office Hub & Bundles (`document_import_office`, `document_export_office`,
//!   `blob_extract_text`, `pdf_export_history_list`, `pdf_export_cancel`,
//!   `workspace_export_bundle`)

use serde_json::{Value, json};

fn idempotency_key_schema() -> Value {
  json!({
    "type": "string",
    "minLength": 1,
    "maxLength": 160,
    "description": "Caller-generated idempotency key for safe retries."
  })
}

fn doc_permission_flags_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": [
      "docRead", "docUpdate", "docDelete", "docTrash", "docRestore",
      "docPublish", "docCopy", "docDuplicate", "docPropertiesRead",
      "docPropertiesUpdate", "docUsersRead", "docUsersManage",
      "docTransferOwner", "docCommentsRead", "docCommentsCreate",
      "docCommentsDelete", "docCommentsResolve"
    ],
    "properties": {
      "docRead": { "type": "boolean" },
      "docUpdate": { "type": "boolean" },
      "docDelete": { "type": "boolean" },
      "docTrash": { "type": "boolean" },
      "docRestore": { "type": "boolean" },
      "docPublish": { "type": "boolean" },
      "docCopy": { "type": "boolean" },
      "docDuplicate": { "type": "boolean" },
      "docPropertiesRead": { "type": "boolean" },
      "docPropertiesUpdate": { "type": "boolean" },
      "docUsersRead": { "type": "boolean" },
      "docUsersManage": { "type": "boolean" },
      "docTransferOwner": { "type": "boolean" },
      "docCommentsRead": { "type": "boolean" },
      "docCommentsCreate": { "type": "boolean" },
      "docCommentsDelete": { "type": "boolean" },
      "docCommentsResolve": { "type": "boolean" }
    }
  })
}

fn doc_permissions_output_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": [
      "workspaceId", "externalId", "effectiveRole", "defaultRole",
      "permissions", "grantedUsersVisible", "grantedUsers"
    ],
    "properties": {
      "workspaceId": { "type": "string", "format": "uuid" },
      "externalId": { "type": "string" },
      "effectiveRole": { "type": "string" },
      "defaultRole": { "type": "string" },
      "permissions": doc_permission_flags_schema(),
      "grantedUsersVisible": { "type": "boolean" },
      "grantedUsers": {
        "type": "array",
        "items": {
          "type": "object",
          "additionalProperties": false,
          "required": ["userId", "name", "email", "role"],
          "properties": {
            "userId": { "type": "string", "format": "uuid" },
            "name": { "type": "string" },
            "email": { "type": "string" },
            "role": { "type": "string" }
          }
        }
      }
    }
  })
}

fn document_version_item_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": [
      "id", "externalId", "workspaceId", "docHistoryId", "versionNo",
      "label", "description", "event", "kind", "createdBy", "createdAt",
      "isPinned", "isProtected", "currentVersionId", "isCurrentDocumentVersion",
      "dirtySinceCurrentVersion"
    ],
    "properties": {
      "id": { "type": "string", "format": "uuid" },
      "externalId": { "type": "string" },
      "workspaceId": { "type": "string", "format": "uuid" },
      "docHistoryId": { "type": "integer" },
      "versionNo": { "type": "integer" },
      "label": { "type": "string" },
      "description": { "type": ["string", "null"] },
      "event": { "type": "string" },
      "kind": { "type": "string" },
      "createdBy": { "type": "string", "format": "uuid" },
      "createdAt": { "type": "string" },
      "isPinned": { "type": "boolean" },
      "isProtected": { "type": "boolean" },
      "currentVersionId": { "type": ["string", "null"] },
      "isCurrentDocumentVersion": { "type": "boolean" },
      "dirtySinceCurrentVersion": { "type": "boolean" }
    }
  })
}

fn conversion_warning_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["code", "count"],
    "properties": {
      "code": { "type": "string" },
      "count": { "type": "integer", "minimum": 0 }
    }
  })
}

pub(super) fn tools() -> Vec<Value> {
  vec![
    // ─── MCP-FC-17: Document Governance & Lifecycle ───────────────────────────
    json!({
      "name": "doc_permissions_get",
      "description": "Returns the caller's effective per-document capabilities, document default role, and (when authorized by DocAction::UsersRead) explicit per-user document grants.",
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
    json!({
      "name": "doc_access_update",
      "description": "Updates a document's default role and/or grants, updates, or revokes per-user document roles (Reader, Commenter, Editor, Manager) through the authoritative ACL owner.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "default_role": {
            "type": "string",
            "enum": ["Editor", "Reader", "Viewer", "editor", "reader", "viewer"]
          },
          "grants": {
            "type": "array",
            "maxItems": 200,
            "items": {
              "type": "object",
              "additionalProperties": false,
              "required": ["user_id", "role"],
              "properties": {
                "user_id": { "type": "string", "format": "uuid" },
                "role": {
                  "type": "string",
                  "enum": ["Reader", "Commenter", "Editor", "Manager", "reader", "commenter", "editor", "manager"]
                }
              }
            }
          },
          "revoke_user_ids": {
            "type": "array",
            "maxItems": 200,
            "items": { "type": "string", "format": "uuid" }
          },
          "idempotency_key": idempotency_key_schema()
        }
      }
    }),
    json!({
      "name": "doc_version_diff",
      "description": "Computes a structured block and text diff between two named document versions, or between one named version and the current document state when to_version_id is omitted.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "from_version_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "from_version_id": { "type": "string", "format": "uuid" },
          "to_version_id": {
            "type": "string",
            "format": "uuid",
            "description": "Optional target version UUID; omit to compare from_version_id against the current live document."
          },
          "max_blocks": {
            "type": "integer",
            "minimum": 1,
            "maximum": 500,
            "default": 200
          }
        }
      }
    }),
    json!({
      "name": "doc_version_update",
      "description": "Updates a named document version's label, description, and/or pin status. Changing label or description requires being the version creator or a workspace admin/owner.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "version_id", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "version_id": { "type": "string", "format": "uuid" },
          "label": { "type": "string", "minLength": 1, "maxLength": 160 },
          "description": { "type": "string", "maxLength": 2048 },
          "clear_description": { "type": "boolean", "default": false },
          "pinned": { "type": "boolean" },
          "idempotency_key": idempotency_key_schema()
        }
      }
    }),
    json!({
      "name": "doc_version_delete",
      "description": "Deletes a non-pinned named document version label while retaining the underlying append-only document history chain.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "version_id", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "version_id": { "type": "string", "format": "uuid" },
          "idempotency_key": idempotency_key_schema()
        }
      }
    }),
    json!({
      "name": "doc_history_capture",
      "description": "Captures the current acknowledged document snapshot into immutable history, optionally attaching an explicit version name and description.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "name": { "type": "string", "minLength": 1, "maxLength": 160 },
          "description": { "type": "string", "maxLength": 2048 },
          "idempotency_key": idempotency_key_schema()
        }
      }
    }),
    json!({
      "name": "trash_list",
      "description": "Lists readable trashed documents in a workspace, and optionally trashed databases when include_databases is true and read:databases scope is held.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 },
          "include_databases": { "type": "boolean", "default": false }
        }
      }
    }),
    json!({
      "name": "doc_delete_permanently",
      "description": "Permanently purges an already-trashed Content or Template document. Refuses active untrashed documents and requires confirm=true plus exact expected_external_id match.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "confirm", "expected_external_id", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "confirm": { "type": "boolean", "const": true },
          "expected_external_id": { "type": "string", "minLength": 1 },
          "idempotency_key": idempotency_key_schema()
        }
      }
    }),
    json!({
      "name": "attachment_page_create",
      "description": "Creates a standalone Attachment Page wrapping a verified completed workspace blob using the native Virgultum attachment page builder, with optional folder placement.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "blob_key", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "blob_key": { "type": "string", "minLength": 1, "maxLength": 512 },
          "title": { "type": "string", "minLength": 1, "maxLength": 1024 },
          "name": { "type": "string", "minLength": 1, "maxLength": 512 },
          "embed": { "type": "boolean", "default": false },
          "style": { "type": "string", "enum": ["horizontalThin", "cubeThick"] },
          "folder_id": { "type": "string", "minLength": 1 },
          "folder_path": {
            "type": "array",
            "minItems": 1,
            "items": { "type": "string", "minLength": 1, "maxLength": 256 }
          },
          "idempotency_key": idempotency_key_schema()
        }
      }
    }),
    // ─── MCP-FC-18: Diagrams & Curated Diagram Templates ──────────────────────
    json!({
      "name": "diagram_mermaid_validate",
      "description": "Validates Mermaid diagram source using the authoritative server Merman renderer, returning diagram type, syntax diagnostics, dimensions, and optional bounded SVG.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["source"],
        "properties": {
          "source": { "type": "string", "minLength": 1, "maxLength": 524288 },
          "diagram_id": { "type": "string", "minLength": 1, "maxLength": 128 },
          "include_svg": { "type": "boolean", "default": false }
        }
      }
    }),
    json!({
      "name": "diagram_template_list",
      "description": "Lists server-managed Mermaid and BPMN diagram template bundles enabled for a workspace, filterable by format, diagram type, category, complexity, and locale.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "format": { "type": "string", "enum": ["mermaid", "bpmn"] },
          "diagram_type": { "type": "string", "minLength": 1, "maxLength": 64 },
          "category": { "type": "string", "enum": ["processes", "software", "planning", "data"] },
          "complexity": { "type": "string", "enum": ["starter", "advanced"] },
          "locale": { "type": "string", "minLength": 2, "maxLength": 32 }
        }
      }
    }),
    json!({
      "name": "diagram_template_get",
      "description": "Fetches one curated Mermaid (.mmd) or BPMN (.bpmn) diagram template's raw source and metadata from an enabled workspace diagram bundle revision.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "revision_id", "template_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "revision_id": { "type": "string", "format": "uuid" },
          "template_id": { "type": "string", "minLength": 1, "maxLength": 128 },
          "locale": { "type": "string", "minLength": 2, "maxLength": 32 },
          "include_preview_svg": { "type": "boolean", "default": false }
        }
      }
    }),
    // ─── MCP-FC-19: Office Hub, Blob Text, PDF Lifecycle & Bundles ────────────
    json!({
      "name": "document_import_office",
      "description": "Imports a verified workspace Office blob (.docx, .doc, .odt, .fodt, or .rtf) into a new editable Page with live sync broadcast and optional folder placement.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "blob_key", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "blob_key": { "type": "string", "minLength": 1, "maxLength": 512 },
          "filename": { "type": "string", "minLength": 1, "maxLength": 512 },
          "title": { "type": "string", "minLength": 1, "maxLength": 1024 },
          "password": { "type": "string", "maxLength": 1024 },
          "folder_id": { "type": "string", "minLength": 1 },
          "folder_path": {
            "type": "array",
            "minItems": 1,
            "items": { "type": "string", "minLength": 1, "maxLength": 256 }
          },
          "idempotency_key": idempotency_key_schema()
        }
      }
    }),
    json!({
      "name": "document_export_office",
      "description": "Exports a readable Page document to Word (.docx) or OpenDocument (.odt), returning conversion warnings, SHA-256, Bearer-authenticated downloadPath/URL, and optional inline base64 up to 2 MiB.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "format"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "format": { "type": "string", "enum": ["docx", "odt"] },
          "inline_base64": { "type": "boolean", "default": false }
        }
      }
    }),
    json!({
      "name": "blob_extract_text",
      "description": "Extracts bounded, chunk-paginated plain text from a workspace blob (PDF, DOCX, DOC, ODT, RTF, HTML, Markdown, plain text, or source code) without dumping raw base64 bytes.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "key": { "type": "string", "minLength": 1, "maxLength": 512 },
          "filename": { "type": "string", "minLength": 1, "maxLength": 512 },
          "chunk_offset": { "type": "integer", "minimum": 0, "default": 0 },
          "chunk_limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 },
          "max_chars": { "type": "integer", "minimum": 256, "maximum": 262144, "default": 32768 }
        }
      }
    }),
    json!({
      "name": "pdf_export_history_list",
      "description": "Lists recent PDF export jobs for one readable document in a workspace, including statuses and download availability.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
        }
      }
    }),
    json!({
      "name": "pdf_export_cancel",
      "description": "Cancels a queued PDF export job owned by the caller (or any queued job when called by an active global administrator). Running jobs are not interrupted.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["job_id", "idempotency_key"],
        "properties": {
          "job_id": { "type": "string", "format": "uuid" },
          "idempotency_key": idempotency_key_schema()
        }
      }
    }),
    json!({
      "name": "workspace_export_bundle",
      "description": "Builds a workspace export ZIP bundle in either 'obsidian_vault' or 'selection' format (routing Pages, Presentations, and Workbooks automatically), returning SHA-256, Bearer download metadata, and optional inline base64 up to 2 MiB.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "format"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "format": { "type": "string", "enum": ["obsidian_vault", "selection"] },
          "external_ids": {
            "type": "array",
            "minItems": 1,
            "maxItems": 200,
            "items": { "type": "string", "minLength": 1 }
          },
          "page_format": {
            "type": "string",
            "enum": ["docx", "markdown", "pdf"],
            "default": "docx"
          },
          "inline_base64": { "type": "boolean", "default": false }
        }
      }
    }),
  ]
}

pub(super) fn output_schema(name: &str) -> Option<Value> {
  Some(match name {
    "doc_permissions_get" => doc_permissions_output_schema(),
    "doc_access_update" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["permissions", "defaultRoleUpdated", "grantedCount", "revokedCount"],
      "properties": {
        "permissions": doc_permissions_output_schema(),
        "defaultRoleUpdated": { "type": "boolean" },
        "grantedCount": { "type": "integer", "minimum": 0 },
        "revokedCount": { "type": "integer", "minimum": 0 }
      }
    }),
    "doc_version_diff" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "externalId", "fromVersionId", "toVersionId",
        "comparedAgainstCurrent", "changed", "fromStateVectorSha256",
        "toStateVectorSha256", "fromBlockCount", "toBlockCount",
        "extractionPartial", "totalBlockDiffs", "returnedBlockDiffs",
        "truncated", "blockDiffs", "textDiffs", "notices"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "fromVersionId": { "type": "string", "format": "uuid" },
        "toVersionId": { "type": ["string", "null"] },
        "comparedAgainstCurrent": { "type": "boolean" },
        "changed": { "type": "boolean" },
        "fromStateVectorSha256": { "type": "string" },
        "toStateVectorSha256": { "type": "string" },
        "fromBlockCount": { "type": "integer" },
        "toBlockCount": { "type": "integer" },
        "extractionPartial": { "type": "boolean" },
        "totalBlockDiffs": { "type": "integer", "minimum": 0 },
        "returnedBlockDiffs": { "type": "integer", "minimum": 0 },
        "truncated": { "type": "boolean" },
        "blockDiffs": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["blockId", "kind", "fromFlavour", "toFlavour", "fromText", "toText", "fromChildren", "toChildren"],
            "properties": {
              "blockId": { "type": "string" },
              "kind": { "type": "string", "enum": ["added", "removed", "modified"] },
              "fromFlavour": { "type": ["string", "null"] },
              "toFlavour": { "type": ["string", "null"] },
              "fromText": { "type": ["string", "null"] },
              "toText": { "type": ["string", "null"] },
              "fromChildren": { "type": "array", "items": { "type": "string" } },
              "toChildren": { "type": "array", "items": { "type": "string" } }
            }
          }
        },
        "textDiffs": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["blockId", "fromText", "toText", "removedLines", "addedLines", "removedWords", "addedWords", "runs"],
            "properties": {
              "blockId": { "type": "string" },
              "fromText": { "type": "string" },
              "toText": { "type": "string" },
              "removedLines": { "type": "array", "items": { "type": "string" } },
              "addedLines": { "type": "array", "items": { "type": "string" } },
              "removedWords": { "type": "array", "items": { "type": "string" } },
              "addedWords": { "type": "array", "items": { "type": "string" } },
              "runs": {
                "type": "array",
                "items": {
                  "type": "object",
                  "additionalProperties": false,
                  "required": ["kind", "text"],
                  "properties": {
                    "kind": { "type": "string", "enum": ["unchanged", "added", "removed"] },
                    "text": { "type": "string" }
                  }
                }
              }
            }
          }
        },
        "notices": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["kind", "blockId"],
            "properties": {
              "kind": { "type": "string" },
              "blockId": { "type": ["string", "null"] }
            }
          }
        }
      }
    }),
    "doc_version_update" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["version"],
      "properties": {
        "version": document_version_item_schema()
      }
    }),
    "doc_version_delete" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "externalId", "versionId", "deleted"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "versionId": { "type": "string", "format": "uuid" },
        "deleted": { "type": "boolean" }
      }
    }),
    "doc_history_capture" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "externalId", "historyId", "replayed", "version"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "historyId": { "type": "integer" },
        "replayed": { "type": "boolean" },
        "version": {
          "oneOf": [
            { "type": "null" },
            document_version_item_schema()
          ]
        }
      }
    }),
    "trash_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "documents", "databases", "includeDatabases"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "includeDatabases": { "type": "boolean" },
        "documents": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["externalId", "title", "docKind", "deletedAt"],
            "properties": {
              "externalId": { "type": "string" },
              "title": { "type": "string" },
              "docKind": { "type": "string" },
              "deletedAt": { "type": ["string", "null"] }
            }
          }
        },
        "databases": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["id", "title", "deletedAt", "rowCount", "fieldCount", "viewCount"],
            "properties": {
              "id": { "type": "string", "format": "uuid" },
              "title": { "type": "string" },
              "deletedAt": { "type": ["string", "null"] },
              "rowCount": { "type": "integer" },
              "fieldCount": { "type": "integer" },
              "viewCount": { "type": "integer" }
            }
          }
        }
      }
    }),
    "doc_delete_permanently" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "externalId", "status", "deleted", "rootMetaRemoved", "reason"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "status": { "type": "string" },
        "deleted": { "type": "boolean" },
        "rootMetaRemoved": { "type": "integer", "minimum": 0 },
        "reason": { "type": ["string", "null"] }
      }
    }),
    "attachment_page_create" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "externalId", "title", "blobKey", "filename",
        "mimeType", "sizeBytes", "folderId", "folderEntryId"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "title": { "type": "string" },
        "blobKey": { "type": "string" },
        "filename": { "type": "string" },
        "mimeType": { "type": "string" },
        "sizeBytes": { "type": "integer", "minimum": 0 },
        "folderId": { "type": ["string", "null"] },
        "folderEntryId": { "type": ["string", "null"] }
      }
    }),
    "diagram_mermaid_validate" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["valid", "diagramType", "diagnostics", "width", "height", "svg", "svgOmitted"],
      "properties": {
        "valid": { "type": "boolean" },
        "diagramType": { "type": ["string", "null"] },
        "diagnostics": { "type": "array", "items": { "type": "string" } },
        "width": { "type": ["number", "null"] },
        "height": { "type": ["number", "null"] },
        "svg": { "type": ["string", "null"] },
        "svgOmitted": { "type": "boolean" }
      }
    }),
    "diagram_template_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "locale", "totalTemplates", "bundles"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "locale": { "type": "string" },
        "totalTemplates": { "type": "integer", "minimum": 0 },
        "bundles": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["templateId", "revisionId", "slug", "title", "description", "format", "templates"],
            "properties": {
              "templateId": { "type": "string", "format": "uuid" },
              "revisionId": { "type": "string", "format": "uuid" },
              "slug": { "type": "string" },
              "title": { "type": "string" },
              "description": { "type": "string" },
              "format": { "type": "string", "enum": ["mermaid", "bpmn"] },
              "templates": {
                "type": "array",
                "items": {
                  "type": "object",
                  "additionalProperties": false,
                  "required": ["id", "diagramType", "category", "complexity", "title", "description", "tags", "hasPreview"],
                  "properties": {
                    "id": { "type": "string" },
                    "diagramType": { "type": "string" },
                    "category": { "type": "string" },
                    "complexity": { "type": "string" },
                    "title": { "type": "string" },
                    "description": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "hasPreview": { "type": "boolean" }
                  }
                }
              }
            }
          }
        }
      }
    }),
    "diagram_template_get" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "revisionId", "templateId", "format", "diagramType",
        "category", "complexity", "title", "description", "tags",
        "filename", "contentType", "source", "previewSvg"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "revisionId": { "type": "string", "format": "uuid" },
        "templateId": { "type": "string" },
        "format": { "type": "string", "enum": ["mermaid", "bpmn"] },
        "diagramType": { "type": "string" },
        "category": { "type": "string" },
        "complexity": { "type": "string" },
        "title": { "type": "string" },
        "description": { "type": "string" },
        "tags": { "type": "array", "items": { "type": "string" } },
        "filename": { "type": "string" },
        "contentType": { "type": "string" },
        "source": { "type": "string" },
        "previewSvg": { "type": ["string", "null"] }
      }
    }),
    "document_import_office" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "externalId", "title", "format", "warnings", "bestEffort", "folderId", "folderEntryId"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "title": { "type": "string" },
        "format": { "type": "string" },
        "warnings": { "type": "array", "items": conversion_warning_schema() },
        "bestEffort": { "type": "boolean" },
        "folderId": { "type": ["string", "null"] },
        "folderEntryId": { "type": ["string", "null"] }
      }
    }),
    "document_export_office" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "externalId", "format", "filename", "mimeType",
        "sizeBytes", "sha256", "warnings", "downloadPath", "downloadUrl",
        "downloadMethod", "authentication", "apiKeyScope", "dataBase64",
        "inlineBase64Omitted"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "format": { "type": "string", "enum": ["docx", "odt"] },
        "filename": { "type": "string" },
        "mimeType": { "type": "string" },
        "sizeBytes": { "type": "integer", "minimum": 0 },
        "sha256": { "type": "string" },
        "warnings": { "type": "array", "items": conversion_warning_schema() },
        "downloadPath": { "type": "string" },
        "downloadUrl": { "type": "string" },
        "downloadMethod": { "type": "string" },
        "authentication": { "type": "string" },
        "apiKeyScope": { "type": "string" },
        "dataBase64": { "type": ["string", "null"] },
        "inlineBase64Omitted": { "type": "boolean" }
      }
    }),
    "blob_extract_text" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "key", "format", "title", "language", "pageCount",
        "totalChunks", "returnedChunks", "chunkOffset", "nextChunkOffset",
        "truncated", "text", "chunks"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "key": { "type": "string" },
        "format": { "type": "string" },
        "title": { "type": ["string", "null"] },
        "language": { "type": ["string", "null"] },
        "pageCount": { "type": ["integer", "null"] },
        "totalChunks": { "type": "integer", "minimum": 0 },
        "returnedChunks": { "type": "integer", "minimum": 0 },
        "chunkOffset": { "type": "integer", "minimum": 0 },
        "nextChunkOffset": { "type": ["integer", "null"] },
        "truncated": { "type": "boolean" },
        "text": { "type": "string" },
        "chunks": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["index", "chunkType", "startOffset", "endOffset", "content"],
            "properties": {
              "index": { "type": "integer", "minimum": 0 },
              "chunkType": { "type": "string" },
              "startOffset": { "type": ["integer", "null"] },
              "endOffset": { "type": ["integer", "null"] },
              "content": { "type": "string" }
            }
          }
        }
      }
    }),
    "pdf_export_history_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "externalId", "jobs"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "jobs": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "jobId", "workspaceId", "externalId", "templateId", "status",
              "execution", "createdAt", "startedAt", "finishedAt",
              "artifactExpiresAt", "pageCount", "errorClass", "delivery"
            ],
            "properties": {
              "jobId": { "type": "string", "format": "uuid" },
              "workspaceId": { "type": "string", "format": "uuid" },
              "externalId": { "type": "string" },
              "templateId": { "type": "string" },
              "status": { "type": "string" },
              "execution": { "type": "string" },
              "createdAt": { "type": "string" },
              "startedAt": { "type": ["string", "null"] },
              "finishedAt": { "type": ["string", "null"] },
              "artifactExpiresAt": { "type": ["string", "null"] },
              "pageCount": { "type": ["integer", "null"] },
              "errorClass": { "type": ["string", "null"] },
              "delivery": {
                "type": "object",
                "additionalProperties": false,
                "required": ["available", "url", "authentication", "apiKeyScope"],
                "properties": {
                  "available": { "type": "boolean" },
                  "url": { "type": ["string", "null"] },
                  "authentication": { "type": "string" },
                  "apiKeyScope": { "type": "string" }
                }
              }
            }
          }
        }
      }
    }),
    "pdf_export_cancel" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["jobId", "workspaceId", "externalId", "status", "cancelled"],
      "properties": {
        "jobId": { "type": "string", "format": "uuid" },
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "status": { "type": "string" },
        "cancelled": { "type": "boolean" }
      }
    }),
    "workspace_export_bundle" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "format", "filename", "mimeType", "sizeBytes", "sha256",
        "warningCount", "documentCount", "downloadPath", "downloadUrl",
        "downloadMethod", "downloadBody", "authentication", "apiKeyScope",
        "dataBase64", "inlineBase64Omitted"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "format": { "type": "string", "enum": ["obsidian_vault", "selection"] },
        "filename": { "type": "string" },
        "mimeType": { "type": "string" },
        "sizeBytes": { "type": "integer", "minimum": 0 },
        "sha256": { "type": "string" },
        "warningCount": { "type": "integer", "minimum": 0 },
        "documentCount": { "type": "integer", "minimum": 0 },
        "downloadPath": { "type": "string" },
        "downloadUrl": { "type": "string" },
        "downloadMethod": { "type": "string" },
        "downloadBody": { "type": ["object", "null"] },
        "authentication": { "type": "string" },
        "apiKeyScope": { "type": "string" },
        "dataBase64": { "type": ["string", "null"] },
        "inlineBase64Omitted": { "type": "boolean" }
      }
    }),
    _ => return None,
  })
}
