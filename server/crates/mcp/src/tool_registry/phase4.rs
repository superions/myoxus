// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP tool definitions and strict output schemas for Phase 4 (`MCP-FC-14` through `MCP-FC-16`):
//! - Search & Knowledge Graph: `document_metadata_index_query`, `database_search`,
//!   `rag_context_match`, `document_unlinked_mentions`
//! - Metadata Taxonomies, Custom Properties & Review Planning:
//!   `document_metadata_catalog_get`, `doc_custom_properties_get`,
//!   `doc_custom_properties_update`, `doc_review_planning_get`, `doc_review_planning_configure`
//! - Full OKF v0.3 Completeness: `okf_bundle_validate`, `okf_bundle_export`,
//!   `okf_bundle_import`, `okf_log_read`, `okf_verification_record`

use serde_json::{Value, json};

fn idempotency_key_input_schema() -> Value {
  json!({
    "type": "string",
    "minLength": 1,
    "maxLength": 160,
    "description": "Required durable retry key. Reuse only with the semantically identical payload."
  })
}

fn export_scope_output_schema() -> Value {
  json!({
    "oneOf": [
      {
        "type": "object",
        "additionalProperties": false,
        "required": ["kind"],
        "properties": {
          "kind": { "type": "string", "const": "workspace" }
        }
      },
      {
        "type": "object",
        "additionalProperties": false,
        "required": ["kind", "folderId"],
        "properties": {
          "kind": { "type": "string", "const": "folder" },
          "folderId": { "type": "string" }
        }
      }
    ]
  })
}

fn okf_validation_summary_output_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["errorCount", "warningCount", "infoCount", "findings"],
    "properties": {
      "errorCount": { "type": "integer", "minimum": 0 },
      "warningCount": { "type": "integer", "minimum": 0 },
      "infoCount": { "type": "integer", "minimum": 0 },
      "findings": {
        "type": "array",
        "maxItems": 100,
        "items": {
          "type": "object",
          "additionalProperties": false,
          "required": ["code", "severity", "path", "message"],
          "properties": {
            "code": { "type": "string" },
            "severity": { "type": "string", "enum": ["error", "warning", "info"] },
            "path": { "type": "string" },
            "line": { "type": ["integer", "null"], "minimum": 1 },
            "message": { "type": "string" }
          }
        }
      }
    }
  })
}

fn custom_property_input_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["key", "valueType"],
    "properties": {
      "key": { "type": "string", "minLength": 1, "maxLength": 64 },
      "valueType": { "type": "string", "enum": ["text", "number", "checkbox", "date", "list"] },
      "textValue": { "type": ["string", "null"], "maxLength": 512 },
      "numberValue": { "type": ["number", "null"] },
      "boolValue": { "type": ["boolean", "null"] },
      "dateValue": { "type": ["string", "null"], "description": "ISO YYYY-MM-DD calendar date." },
      "listValues": {
        "type": ["array", "null"],
        "maxItems": 32,
        "items": { "type": "string", "maxLength": 128 }
      }
    }
  })
}

fn custom_property_output_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["key", "valueType"],
    "properties": {
      "key": { "type": "string" },
      "valueType": { "type": "string", "enum": ["text", "number", "checkbox", "date", "list"] },
      "textValue": { "type": ["string", "null"] },
      "numberValue": { "type": ["number", "null"] },
      "boolValue": { "type": ["boolean", "null"] },
      "dateValue": { "type": ["string", "null"] },
      "listValues": { "type": "array", "items": { "type": "string" } }
    }
  })
}

fn custom_properties_output_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["externalId", "aliases", "properties", "okfDeclarations", "updatedAt"],
    "properties": {
      "externalId": { "type": "string" },
      "aliases": { "type": "array", "items": { "type": "string" } },
      "properties": { "type": "array", "items": custom_property_output_schema() },
      "okfDeclarations": { "type": "object" },
      "updatedAt": { "type": "string", "format": "date-time" }
    }
  })
}

fn review_planning_output_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": [
      "externalId",
      "enabled",
      "metadataRevision",
      "responsibleId",
      "sourceDeadline",
      "nextStart",
      "processDeadline",
      "zone",
      "leadDays",
      "renewalInterval",
      "renewValidUntil",
      "destinationDatabaseId",
      "reviewerOverrideId",
      "autoTransitionStatus",
      "autoVersionOnApproval",
      "createHandoverTask",
      "ready",
      "blockedReason",
      "runId"
    ],
    "properties": {
      "externalId": { "type": "string" },
      "enabled": { "type": "boolean" },
      "metadataRevision": { "type": "integer", "minimum": 0 },
      "responsibleId": { "type": ["string", "null"], "format": "uuid" },
      "sourceDeadline": { "type": ["string", "null"], "format": "date-time" },
      "nextStart": { "type": ["string", "null"], "format": "date-time" },
      "processDeadline": { "type": ["string", "null"], "format": "date-time" },
      "zone": { "type": "string" },
      "leadDays": { "type": "integer", "minimum": 1, "maximum": 90 },
      "renewalInterval": {
        "anyOf": [
          { "type": "null" },
          {
            "type": "object",
            "additionalProperties": false,
            "required": ["amount", "unit"],
            "properties": {
              "amount": { "type": "integer", "minimum": 1, "maximum": 3650 },
              "unit": { "type": "string", "enum": ["days", "weeks", "months"] }
            }
          }
        ]
      },
      "renewValidUntil": { "type": "boolean" },
      "destinationDatabaseId": { "type": ["string", "null"], "format": "uuid" },
      "reviewerOverrideId": { "type": ["string", "null"], "format": "uuid" },
      "autoTransitionStatus": { "type": "boolean" },
      "autoVersionOnApproval": { "type": "boolean" },
      "createHandoverTask": { "type": "boolean" },
      "ready": { "type": "boolean" },
      "blockedReason": { "type": ["string", "null"] },
      "runId": { "type": ["string", "null"], "format": "uuid" }
    }
  })
}

fn concept_inventory_entry_output_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["externalId", "title", "status", "staleAfter", "lastVerifiedAt"],
    "properties": {
      "externalId": { "type": "string" },
      "title": { "type": "string" },
      "status": { "type": "string", "enum": ["draft", "stable", "deprecated"] },
      "staleAfter": { "type": ["string", "null"] },
      "lastVerifiedAt": { "type": ["string", "null"] }
    }
  })
}

/// Returns MCP tool definitions (`name`, `description`, `inputSchema`) for all 14 Phase 4 tools.
pub(super) fn tools() -> Vec<Value> {
  vec![
    // ─── MCP-FC-14 ────────────────────────────────────────────────────────────
    json!({
      "name": "document_metadata_index_query",
      "description": "Structured, cursor-paginated, ACL-filtered query over workspace document governance metadata (docKind, isWorkbook, primaryMode, document types, statuses, classifications, Labels, review due windows, validity windows). Returns authoritative structured JSON with a compact text summary. Requires `read:docs` scope.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "doc_kinds": {
            "type": "array",
            "maxItems": 10,
            "items": { "type": "string", "enum": ["content", "overview", "database_row", "template", "guide"] }
          },
          "editor_kind": { "type": ["string", "null"], "enum": ["standard", "workbook", "word_document", null] },
          "is_workbook": { "type": ["boolean", "null"] },
          "is_template": { "type": ["boolean", "null"] },
          "primary_mode": { "type": ["string", "null"], "enum": ["page", "edgeless", "presentation", null] },
          "document_type_ids": { "type": "array", "maxItems": 50, "items": { "type": "string", "format": "uuid" } },
          "status_ids": { "type": "array", "maxItems": 50, "items": { "type": "string", "format": "uuid" } },
          "classification_ids": { "type": "array", "maxItems": 50, "items": { "type": "string", "format": "uuid" } },
          "tag_ids": { "type": "array", "maxItems": 50, "items": { "type": "string", "format": "uuid" } },
          "review_due_before": { "type": ["string", "null"], "format": "date-time" },
          "review_due_after": { "type": ["string", "null"], "format": "date-time" },
          "valid_until_before": { "type": ["string", "null"], "format": "date-time" },
          "valid_until_after": { "type": ["string", "null"], "format": "date-time" },
          "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 },
          "cursor": { "type": ["string", "null"], "description": "Opaque signed nextCursor from the same workspace and filter combination." }
        }
      }
    }),
    json!({
      "name": "database_search",
      "description": "Full-text search across active workspace Databases and their rows, optionally scoped to one database_id. Enforces live workspace read permissions and active-database visibility. Requires `read:databases` scope.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "query"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "query": { "type": "string", "minLength": 1, "maxLength": 200 },
          "database_id": { "type": ["string", "null"], "format": "uuid" },
          "include_databases": { "type": "boolean", "default": true },
          "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 },
          "offset": { "type": "integer", "minimum": 0, "default": 0 }
        }
      }
    }),
    json!({
      "name": "rag_context_match",
      "description": "Semantic chunk retrieval over workspace document and file pgvector embeddings paired with current workspace embedding readiness status. Enforces live per-document ACLs and ignored-document exclusions, degrading cleanly with embeddingStatus.available=false when embeddings are disabled or not yet indexed. Requires `read:docs` scope.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "query"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "query": { "type": "string", "minLength": 1, "maxLength": 1000 },
          "include_docs": { "type": "boolean", "default": true },
          "include_files": { "type": "boolean", "default": false },
          "doc_external_ids": { "type": "array", "maxItems": 50, "items": { "type": "string", "minLength": 1 } },
          "file_ids": { "type": "array", "maxItems": 50, "items": { "type": "string", "minLength": 1 } },
          "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 10 },
          "threshold": { "type": ["number", "null"], "minimum": 0.0, "maximum": 2.0, "description": "Maximum cosine distance (0 = identical, 2 = opposite)." }
        }
      }
    }),
    json!({
      "name": "document_unlinked_mentions",
      "description": "Finds ACL-readable workspace documents that mention a target document's title or aliases in plain text without an explicit incoming graph link yet. Requires both `read:docs` and `read:document_graph` scopes.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 25 }
        }
      }
    }),
    // ─── MCP-FC-15 ────────────────────────────────────────────────────────────
    json!({
      "name": "document_metadata_catalog_get",
      "description": "Returns workspace governance metadata taxonomies (documentTypes, statusSchemas, statusValues with okfStatus mappings, statusTransitions with requiredMetadataFields/requiredRoles/createsVersion/dateEnforcement, fieldDefinitions, valueDefinitions, and workspaceDocumentSettings) so callers can discover valid UUIDs, OKF status mappings, and allowed transitions before calling doc_metadata_update or doc_metadata_transition. Requires `read:docs` scope and workspace Read.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" }
        }
      }
    }),
    json!({
      "name": "doc_custom_properties_get",
      "description": "Reads a document's canonical search/wikilink aliases, typed custom properties, and structured OKF v0.3 declarations (`docs.meta.okf`). Requires `read:docs` scope and document Read.",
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
      "name": "doc_custom_properties_update",
      "description": "Updates a document's aliases, typed custom properties, and/or structured OKF v0.3 declarations while preserving unrelated metadata and enforcing document kind and actor-aware governance field locks. Omitted fields remain unchanged; setting an okf_declarations key to null removes it unless replace_okf_declarations=true. Requires `write:docs` scope, document PropertiesUpdate, and `idempotency_key`.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "aliases": {
            "type": "array",
            "maxItems": 32,
            "items": { "type": "string", "maxLength": 128 }
          },
          "properties": {
            "type": "array",
            "maxItems": 64,
            "items": custom_property_input_schema()
          },
          "okf_declarations": {
            "type": "object",
            "description": "Standard OKF v0.3 concept frontmatter keys or x-* vendor extension keys merged into docs.meta.okf. Server-projected x-myoxus-* keys cannot be overridden."
          },
          "replace_okf_declarations": { "type": "boolean", "default": false },
          "idempotency_key": idempotency_key_input_schema()
        }
      }
    }),
    json!({
      "name": "doc_review_planning_get",
      "description": "Reads the document's scheduled formal-review consent, deadline, readiness status, and blocking reason without modifying metadata. Requires `read:docs` scope and document Read.",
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
      "name": "doc_review_planning_configure",
      "description": "Enables or disables formal scheduled review planning for a document with optimistic metadata revision fencing (`expected_metadata_revision`). Requires `write:docs` scope, document PropertiesUpdate, formal review start authority when enabling, and `idempotency_key`.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "enabled", "expected_metadata_revision", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "enabled": { "type": "boolean" },
          "expected_metadata_revision": { "type": "integer", "minimum": 0 },
          "lead_days": { "type": ["integer", "null"], "minimum": 1, "maximum": 90 },
          "renewal_interval": {
            "anyOf": [
              { "type": "null" },
              {
                "type": "object",
                "additionalProperties": false,
                "required": ["amount", "unit"],
                "properties": {
                  "amount": { "type": "integer", "minimum": 1, "maximum": 3650 },
                  "unit": { "type": "string", "enum": ["days", "weeks", "months"] }
                }
              }
            ]
          },
          "renew_valid_until": { "type": ["boolean", "null"] },
          "destination_database_id": { "type": ["string", "null"], "format": "uuid" },
          "reviewer_override_id": { "type": ["string", "null"], "format": "uuid" },
          "auto_transition_status": { "type": ["boolean", "null"] },
          "auto_version_on_approval": { "type": ["boolean", "null"] },
          "create_handover_task": { "type": ["boolean", "null"] },
          "idempotency_key": idempotency_key_input_schema()
        }
      }
    }),
    // ─── MCP-FC-16 ────────────────────────────────────────────────────────────
    json!({
      "name": "okf_bundle_validate",
      "description": "Runs full server-side OKF v0.3 preview projection and specification validation over a workspace or folder subtree (zero blob downloads), returning conformance status, validation findings, and stale/deprecated/unverified concept inventory. Requires `read:docs` scope and workspace Read.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "folder_id": { "type": ["string", "null"], "maxLength": 256 },
          "include_log": { "type": "boolean", "default": false },
          "include_lifecycle_fallback": { "type": "boolean", "default": true },
          "reference_date": { "type": ["string", "null"], "description": "Optional ISO YYYY-MM-DD reference date for stale concept classification (defaults to today UTC)." }
        }
      }
    }),
    json!({
      "name": "okf_bundle_export",
      "description": "Builds an ACL-filtered pure OKF v0.3 `.okf.zip` bundle for a workspace or folder subtree and returns manifest/validation summary, SHA-256 digest, authenticated POST download path/body (usable with MCP Bearer token and `read:docs`), and optional inline base64 when `inline_base64=true` and archive size <= 2 MiB. Requires `read:docs` scope.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "folder_id": { "type": ["string", "null"], "maxLength": 256 },
          "include_log": { "type": "boolean", "default": false },
          "include_lifecycle_fallback": { "type": "boolean", "default": true },
          "license": { "type": ["string", "null"], "maxLength": 256 },
          "description": { "type": ["string", "null"], "maxLength": 1000 },
          "inline_base64": { "type": "boolean", "default": false }
        }
      }
    }),
    json!({
      "name": "okf_bundle_import",
      "description": "Validates (`dry_run=true`, default) or atomically imports (`dry_run=false`) an OKF v0.3 `.zip` or `.tar.gz` archive uploaded as a workspace blob into the target workspace or folder. Enforces OKF v0.3 validation, tag merging, overview bindings, and live workspace permissions. Requires `write:docs` scope, workspace CreateDoc + BlobsRead, and `idempotency_key`.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "blob_key", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "blob_key": { "type": "string", "minLength": 1, "maxLength": 512 },
          "dry_run": { "type": "boolean", "default": true },
          "target_folder_id": { "type": ["string", "null"], "maxLength": 256 },
          "placement_mode": { "type": "string", "enum": ["new_subfolder", "direct"], "default": "new_subfolder" },
          "idempotency_key": idempotency_key_input_schema()
        }
      }
    }),
    json!({
      "name": "okf_log_read",
      "description": "Projects the ACL-filtered workspace or folder OKF v0.3 changelog (`log.md`, newest date first) from named document versions and optional lifecycle fallbacks without exposing user email addresses. Requires `read:docs` scope and workspace Read.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "folder_id": { "type": ["string", "null"], "maxLength": 256 },
          "include_lifecycle_fallback": { "type": "boolean", "default": true },
          "limit": { "type": "integer", "minimum": 1, "maximum": 500, "default": 100 }
        }
      }
    }),
    json!({
      "name": "okf_verification_record",
      "description": "Records a structured OKF v0.3 verification attestation (`by`, `at`, `method`, optional `evidence`) into canonical `docs.meta.okf.verified` and optionally schedules `next_review_at` into native review metadata (`reviewDueAt`, enforcing actor-aware field locks). Immediately visible via `read_doc(representation='markdown', include_okf_frontmatter=true)`. Requires `write:docs` scope, document PropertiesUpdate, and `idempotency_key`.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "method", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "verified_at": { "type": ["string", "null"], "description": "Optional YYYY-MM-DD date or RFC 3339 timestamp (defaults to current UTC timestamp)." },
          "verified_by": { "type": ["string", "null"], "description": "Optional OKF actor ID (<human|agent|system|org|tool>:<id>); defaults to human:<authenticated_user_id>." },
          "method": { "type": "string", "minLength": 1, "maxLength": 128 },
          "evidence": { "type": ["string", "null"], "maxLength": 2048 },
          "next_review_at": { "type": ["string", "null"], "format": "date-time" },
          "idempotency_key": idempotency_key_input_schema()
        }
      }
    }),
  ]
}

/// Returns strict JSON output schemas (`additionalProperties: false`) for all 14 Phase 4 tools.
pub(super) fn output_schema(name: &str) -> Option<Value> {
  match name {
    "document_metadata_index_query" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "items", "totalMatched", "nextCursor", "exhausted"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "items": {
          "type": "array",
          "maxItems": 200,
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "externalId",
              "title",
              "docKind",
              "isWorkbook",
              "isTemplate",
              "primaryMode",
              "documentTypeId",
              "documentTypeLabel",
              "statusId",
              "statusLabel",
              "classificationId",
              "classificationLabel",
              "responsibleUserId",
              "responsibleName",
              "reviewDueAt",
              "validUntil",
              "journalDate",
              "currentVersionId",
              "versionLabel",
              "dirtySinceCurrentVersion",
              "tagIds",
              "canPublish"
            ],
            "properties": {
              "externalId": { "type": "string" },
              "title": { "type": "string" },
              "docKind": { "type": "string", "enum": ["content", "overview", "database_row", "template", "guide"] },
              "editorKind": { "type": "string", "enum": ["standard", "workbook", "word_document"] },
              "isWorkbook": { "type": "boolean" },
              "isTemplate": { "type": "boolean" },
              "primaryMode": { "type": ["string", "null"] },
              "documentTypeId": { "type": ["string", "null"], "format": "uuid" },
              "documentTypeLabel": { "type": ["string", "null"] },
              "statusId": { "type": ["string", "null"], "format": "uuid" },
              "statusLabel": { "type": ["string", "null"] },
              "classificationId": { "type": ["string", "null"], "format": "uuid" },
              "classificationLabel": { "type": ["string", "null"] },
              "responsibleUserId": { "type": ["string", "null"], "format": "uuid" },
              "responsibleName": { "type": ["string", "null"] },
              "reviewDueAt": { "type": ["string", "null"], "format": "date-time" },
              "validUntil": { "type": ["string", "null"], "format": "date-time" },
              "journalDate": { "type": ["string", "null"], "format": "date" },
              "currentVersionId": { "type": ["string", "null"], "format": "uuid" },
              "versionLabel": { "type": ["string", "null"] },
              "dirtySinceCurrentVersion": { "type": "boolean" },
              "tagIds": { "type": "array", "items": { "type": "string", "format": "uuid" } },
              "canPublish": { "type": "boolean" }
            }
          }
        },
        "totalMatched": { "type": "integer", "minimum": 0 },
        "nextCursor": { "type": ["string", "null"] },
        "exhausted": { "type": "boolean" }
      }
    })),
    "database_search" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "query", "databases", "rows", "totalDatabases", "totalRows", "offset", "limit"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "query": { "type": "string" },
        "databases": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["databaseId", "title", "description", "rowCount", "fieldCount", "updatedAt"],
            "properties": {
              "databaseId": { "type": "string", "format": "uuid" },
              "title": { "type": "string" },
              "description": { "type": ["string", "null"] },
              "rowCount": { "type": "integer", "minimum": 0 },
              "fieldCount": { "type": "integer", "minimum": 0 },
              "updatedAt": { "type": "string", "format": "date-time" }
            }
          }
        },
        "rows": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["rowId", "databaseId", "databaseTitle", "title", "snippet", "hasContentDocument", "updatedAt"],
            "properties": {
              "rowId": { "type": "string", "format": "uuid" },
              "databaseId": { "type": "string", "format": "uuid" },
              "databaseTitle": { "type": "string" },
              "title": { "type": "string" },
              "snippet": { "type": ["string", "null"] },
              "hasContentDocument": { "type": "boolean" },
              "updatedAt": { "type": "string", "format": "date-time" }
            }
          }
        },
        "totalDatabases": { "type": "integer", "minimum": 0 },
        "totalRows": { "type": "integer", "minimum": 0 },
        "offset": { "type": "integer", "minimum": 0 },
        "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
      }
    })),
    "rag_context_match" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "embeddingStatus", "docs", "files"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "embeddingStatus": {
          "type": "object",
          "additionalProperties": false,
          "required": [
            "configured",
            "model",
            "dimensions",
            "totalDocs",
            "embeddedDocs",
            "processing",
            "failed",
            "available",
            "unavailableReason"
          ],
          "properties": {
            "configured": { "type": "boolean" },
            "model": { "type": "string" },
            "dimensions": { "type": "integer", "minimum": 0 },
            "totalDocs": { "type": "integer", "minimum": 0 },
            "embeddedDocs": { "type": "integer", "minimum": 0 },
            "processing": { "type": "boolean" },
            "failed": { "type": "boolean" },
            "available": { "type": "boolean" },
            "unavailableReason": { "type": ["string", "null"] }
          }
        },
        "docs": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["externalId", "title", "chunk", "content", "score"],
            "properties": {
              "externalId": { "type": "string" },
              "title": { "type": "string" },
              "chunk": { "type": "integer", "minimum": 0 },
              "content": { "type": "string" },
              "score": { "type": "number" }
            }
          }
        },
        "files": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["fileId", "blobId", "name", "mimeType", "chunk", "content", "score"],
            "properties": {
              "fileId": { "type": "string" },
              "blobId": { "type": ["string", "null"] },
              "name": { "type": "string" },
              "mimeType": { "type": "string" },
              "chunk": { "type": "integer", "minimum": 0 },
              "content": { "type": "string" },
              "score": { "type": "number" }
            }
          }
        }
      }
    })),
    "document_unlinked_mentions" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "targetExternalId", "termsSearched", "mentions"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "targetExternalId": { "type": "string" },
        "termsSearched": { "type": "array", "items": { "type": "string" } },
        "mentions": {
          "type": "array",
          "maxItems": 50,
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["sourceExternalId", "sourceTitle", "matchedTerm", "snippet", "matchCount", "updatedAt"],
            "properties": {
              "sourceExternalId": { "type": "string" },
              "sourceTitle": { "type": "string" },
              "matchedTerm": { "type": "string" },
              "snippet": { "type": "string" },
              "matchCount": { "type": "integer", "minimum": 1 },
              "updatedAt": { "type": "string", "format": "date-time" }
            }
          }
        }
      }
    })),
    "document_metadata_catalog_get" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId",
        "documentTypes",
        "statusSchemas",
        "statusValues",
        "statusTransitions",
        "fieldDefinitions",
        "valueDefinitions",
        "workspaceDocumentSettings"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "documentTypes": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["id", "key", "label", "description", "icon", "color", "isActive", "isSuggested"],
            "properties": {
              "id": { "type": "string", "format": "uuid" },
              "key": { "type": "string" },
              "label": { "type": "string" },
              "description": { "type": ["string", "null"] },
              "icon": { "type": ["string", "null"] },
              "color": { "type": ["string", "null"] },
              "isActive": { "type": "boolean" },
              "isSuggested": { "type": "boolean" }
            }
          }
        },
        "statusSchemas": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["id", "key", "label", "description", "complexity", "isPreset", "isActive"],
            "properties": {
              "id": { "type": "string", "format": "uuid" },
              "key": { "type": "string" },
              "label": { "type": "string" },
              "description": { "type": ["string", "null"] },
              "complexity": { "type": "string" },
              "isPreset": { "type": "boolean" },
              "isActive": { "type": "boolean" }
            }
          }
        },
        "statusValues": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "id",
              "schemaId",
              "schemaKey",
              "key",
              "label",
              "description",
              "color",
              "icon",
              "sortOrder",
              "terminal",
              "isActive",
              "okfStatus"
            ],
            "properties": {
              "id": { "type": "string", "format": "uuid" },
              "schemaId": { "type": "string", "format": "uuid" },
              "schemaKey": { "type": "string" },
              "key": { "type": "string" },
              "label": { "type": "string" },
              "description": { "type": ["string", "null"] },
              "color": { "type": ["string", "null"] },
              "icon": { "type": ["string", "null"] },
              "sortOrder": { "type": "integer" },
              "terminal": { "type": "boolean" },
              "isActive": { "type": "boolean" },
              "okfStatus": { "type": "string", "enum": ["draft", "stable", "deprecated"] }
            }
          }
        },
        "statusTransitions": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "schemaId",
              "schemaKey",
              "fromStatusId",
              "fromStatusKey",
              "fromOkfStatus",
              "toStatusId",
              "toStatusKey",
              "toOkfStatus",
              "requiredRoles",
              "requiredMetadataFields",
              "createsVersion",
              "setsVersionKind",
              "dateEnforcement"
            ],
            "properties": {
              "schemaId": { "type": "string", "format": "uuid" },
              "schemaKey": { "type": "string" },
              "fromStatusId": { "type": "string", "format": "uuid" },
              "fromStatusKey": { "type": "string" },
              "fromOkfStatus": { "type": "string", "enum": ["draft", "stable", "deprecated"] },
              "toStatusId": { "type": "string", "format": "uuid" },
              "toStatusKey": { "type": "string" },
              "toOkfStatus": { "type": "string", "enum": ["draft", "stable", "deprecated"] },
              "requiredRoles": { "type": "array", "items": { "type": "string" } },
              "requiredMetadataFields": { "type": "array", "items": { "type": "string" } },
              "createsVersion": { "type": "string", "enum": ["never", "optional", "required"] },
              "setsVersionKind": {
                "type": ["string", "null"],
                "enum": ["checkpoint", "milestone", "published", "exported", "restored", null]
              },
              "dateEnforcement": { "type": "string", "enum": ["warn", "block_transition", "block_export"] }
            }
          }
        },
        "fieldDefinitions": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "key",
              "label",
              "enabled",
              "requiredMode",
              "editableBy",
              "visibleInHeader",
              "visibleInProperties",
              "visibleInLists",
              "exportMode"
            ],
            "properties": {
              "key": { "type": "string" },
              "label": { "type": "string" },
              "enabled": { "type": "boolean" },
              "requiredMode": { "type": "string" },
              "editableBy": { "type": "string" },
              "visibleInHeader": { "type": "boolean" },
              "visibleInProperties": { "type": "boolean" },
              "visibleInLists": { "type": "boolean" },
              "exportMode": { "type": "string" }
            }
          }
        },
        "valueDefinitions": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["id", "fieldKey", "key", "label", "description", "color", "icon", "sortOrder", "isActive"],
            "properties": {
              "id": { "type": "string", "format": "uuid" },
              "fieldKey": { "type": "string" },
              "key": { "type": "string" },
              "label": { "type": "string" },
              "description": { "type": ["string", "null"] },
              "color": { "type": ["string", "null"] },
              "icon": { "type": ["string", "null"] },
              "sortOrder": { "type": "integer" },
              "isActive": { "type": "boolean" }
            }
          }
        },
        "workspaceDocumentSettings": {
          "oneOf": [
            { "type": "null" },
            {
              "type": "object",
              "additionalProperties": false,
              "required": [
                "workspaceId",
                "statusSchemaId",
                "defaultStatusId",
                "versionPolicyId",
                "defaultDocumentTypeId",
                "defaultClassificationId",
                "defaultRetentionPolicyId",
                "updatedAt"
              ],
              "properties": {
                "workspaceId": { "type": "string", "format": "uuid" },
                "statusSchemaId": { "type": ["string", "null"], "format": "uuid" },
                "defaultStatusId": { "type": ["string", "null"], "format": "uuid" },
                "versionPolicyId": { "type": ["string", "null"], "format": "uuid" },
                "defaultDocumentTypeId": { "type": ["string", "null"], "format": "uuid" },
                "defaultClassificationId": { "type": ["string", "null"], "format": "uuid" },
                "defaultRetentionPolicyId": { "type": ["string", "null"], "format": "uuid" },
                "updatedAt": { "type": "string", "format": "date-time" }
              }
            }
          ]
        }
      }
    })),
    "doc_custom_properties_get" | "doc_custom_properties_update" => Some(custom_properties_output_schema()),
    "doc_review_planning_get" | "doc_review_planning_configure" => Some(review_planning_output_schema()),
    "okf_bundle_validate" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId",
        "scope",
        "scopeTitle",
        "filename",
        "conformanceStatus",
        "valid",
        "clean",
        "documentCount",
        "overviewCount",
        "folderCount",
        "assetCount",
        "externalLinkCount",
        "estimatedUncompressedBytes",
        "validation",
        "conceptInventory"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "scope": export_scope_output_schema(),
        "scopeTitle": { "type": "string" },
        "filename": { "type": "string" },
        "conformanceStatus": { "type": "string", "enum": ["clean", "valid_with_warnings", "invalid"] },
        "valid": { "type": "boolean" },
        "clean": { "type": "boolean" },
        "documentCount": { "type": "integer", "minimum": 0 },
        "overviewCount": { "type": "integer", "minimum": 0 },
        "folderCount": { "type": "integer", "minimum": 0 },
        "assetCount": { "type": "integer", "minimum": 0 },
        "externalLinkCount": { "type": "integer", "minimum": 0 },
        "estimatedUncompressedBytes": { "type": "integer", "minimum": 0 },
        "validation": okf_validation_summary_output_schema(),
        "conceptInventory": {
          "type": "object",
          "additionalProperties": false,
          "required": [
            "referenceDate",
            "totalConcepts",
            "staleCount",
            "deprecatedCount",
            "unverifiedCount",
            "truncated",
            "stale",
            "deprecated",
            "unverified"
          ],
          "properties": {
            "referenceDate": { "type": "string", "format": "date" },
            "totalConcepts": { "type": "integer", "minimum": 0 },
            "staleCount": { "type": "integer", "minimum": 0 },
            "deprecatedCount": { "type": "integer", "minimum": 0 },
            "unverifiedCount": { "type": "integer", "minimum": 0 },
            "truncated": { "type": "boolean" },
            "stale": { "type": "array", "items": concept_inventory_entry_output_schema() },
            "deprecated": { "type": "array", "items": concept_inventory_entry_output_schema() },
            "unverified": { "type": "array", "items": concept_inventory_entry_output_schema() }
          }
        }
      }
    })),
    "okf_bundle_export" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId",
        "scope",
        "filename",
        "mimeType",
        "sizeBytes",
        "sha256",
        "documentCount",
        "overviewCount",
        "folderCount",
        "assetCount",
        "includeLog",
        "validation",
        "downloadPath",
        "downloadUrl",
        "downloadMethod",
        "downloadRequestBody",
        "authentication",
        "apiKeyScope",
        "dataBase64",
        "inlineBase64Omitted"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "scope": export_scope_output_schema(),
        "filename": { "type": "string" },
        "mimeType": { "type": "string", "const": "application/zip" },
        "sizeBytes": { "type": "integer", "minimum": 0 },
        "sha256": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
        "documentCount": { "type": "integer", "minimum": 0 },
        "overviewCount": { "type": "integer", "minimum": 0 },
        "folderCount": { "type": "integer", "minimum": 0 },
        "assetCount": { "type": "integer", "minimum": 0 },
        "includeLog": { "type": "boolean" },
        "validation": okf_validation_summary_output_schema(),
        "downloadPath": { "type": "string" },
        "downloadUrl": { "type": "string", "format": "uri" },
        "downloadMethod": { "type": "string", "const": "POST" },
        "downloadRequestBody": { "type": "object" },
        "authentication": { "type": "string", "const": "session_or_api_key" },
        "apiKeyScope": { "type": "string", "const": "read:docs" },
        "dataBase64": { "type": ["string", "null"], "contentEncoding": "base64" },
        "inlineBase64Omitted": { "type": "boolean" }
      }
    })),
    "okf_bundle_import" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId",
        "dryRun",
        "applied",
        "applyAllowed",
        "importId",
        "bundleTitle",
        "targetFolderId",
        "placementMode",
        "conceptCount",
        "overviewCount",
        "folderCount",
        "assetCount",
        "skippedLogCount",
        "targetOverviewPreservedExisting",
        "validation",
        "diagnostics",
        "importedDocumentExternalIds"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "dryRun": { "type": "boolean" },
        "applied": { "type": "boolean" },
        "applyAllowed": { "type": "boolean" },
        "importId": { "type": ["string", "null"], "format": "uuid" },
        "bundleTitle": { "type": "string" },
        "targetFolderId": { "type": ["string", "null"] },
        "placementMode": { "type": "string", "enum": ["new_subfolder", "direct"] },
        "conceptCount": { "type": "integer", "minimum": 0 },
        "overviewCount": { "type": "integer", "minimum": 0 },
        "folderCount": { "type": "integer", "minimum": 0 },
        "assetCount": { "type": "integer", "minimum": 0 },
        "skippedLogCount": { "type": "integer", "minimum": 0 },
        "targetOverviewPreservedExisting": { "type": "boolean" },
        "validation": okf_validation_summary_output_schema(),
        "diagnostics": {
          "type": "array",
          "maxItems": 100,
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["code", "severity", "message", "sourcePath"],
            "properties": {
              "code": { "type": "string" },
              "severity": { "type": "string", "enum": ["blocking", "informational"] },
              "message": { "type": "string" },
              "sourcePath": { "type": ["string", "null"] }
            }
          }
        },
        "importedDocumentExternalIds": { "type": "array", "items": { "type": "string" } }
      }
    })),
    "okf_log_read" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "scope", "entryCount", "markdown", "entries"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "scope": export_scope_output_schema(),
        "entryCount": { "type": "integer", "minimum": 0 },
        "markdown": { "type": "string" },
        "entries": {
          "type": "array",
          "maxItems": 500,
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["date", "timestamp", "kind", "title", "externalId", "relPath", "summary", "actor"],
            "properties": {
              "date": { "type": "string", "format": "date" },
              "timestamp": { "type": ["string", "null"], "format": "date-time" },
              "kind": { "type": "string" },
              "title": { "type": "string" },
              "externalId": { "type": "string" },
              "relPath": { "type": "string" },
              "summary": { "type": ["string", "null"] },
              "actor": { "type": ["string", "null"] }
            }
          }
        }
      }
    })),
    "okf_verification_record" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["externalId", "recorded", "verifiedCount", "nextReviewAt", "updatedAt"],
      "properties": {
        "externalId": { "type": "string" },
        "recorded": {
          "type": "object",
          "additionalProperties": false,
          "required": ["verifiedBy", "verifiedAt", "method"],
          "properties": {
            "verifiedBy": { "type": "string" },
            "verifiedAt": { "type": "string" },
            "method": { "type": "string" },
            "evidence": { "type": ["string", "null"] }
          }
        },
        "verifiedCount": { "type": "integer", "minimum": 1 },
        "nextReviewAt": { "type": ["string", "null"], "format": "date-time" },
        "updatedAt": { "type": "string", "format": "date-time" }
      }
    })),
    _ => None,
  }
}
