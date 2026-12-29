// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP Phase 6 operational tool definitions and strict output schemas
//! (`MCP-FC-22` and `MCP-FC-23`):
//! - XWS (`workspace_content_op_preflight`, `workspace_content_op_execute`,
//!   `workspace_content_op_status`, `workspace_content_op_undo`)
//! - Git Sync reads, trigger & conflict resolution (`git_sync_status`,
//!   `git_sync_runs_list`, `git_sync_bindings_list`, `git_sync_conflicts_list`,
//!   `git_sync_trigger`, `git_sync_conflict_resolve`)
//! - User Inbox & Activity (`notification_list`, `notification_mark_read`,
//!   `notification_mark_all_read`, `workspace_recent_activity_list`,
//!   `doc_audit_list`, `user_preferences_get`)
//!   NOTE: Locked Phase 3 contributor notifications (`DNOT-06`–`DNOT-07`) stay excluded.
//! - Branding & PDF Settings (`workspace_branding_get`,
//!   `workspace_theme_catalog_list`, `document_branding_get`,
//!   `document_branding_update`, `pdf_export_settings_get`,
//!   `pdf_export_settings_update`)
//! - Audio Transcription (`transcription_submit`, `transcription_status_get` —
//!   gated behind `ToolService::Transcription` so both remain hidden from
//!   `tools/list` whenever STT is unconfigured)

use serde_json::{Value, json};

fn idempotency_key_schema() -> Value {
  json!({
    "type": "string",
    "minLength": 1,
    "maxLength": 160,
    "description": "Caller-generated idempotency key for safe retries."
  })
}

fn nullable(schema: Value) -> Value {
  json!({ "oneOf": [{ "type": "null" }, schema] })
}

fn xws_confirmation_input_schema() -> Value {
  json!({
    "type": "array",
    "maxItems": 256,
    "items": {
      "oneOf": [
        {
          "type": "object",
          "additionalProperties": false,
          "required": ["kind", "user_id", "role"],
          "properties": {
            "kind": { "type": "string", "const": "add_target_member" },
            "user_id": { "type": "string", "format": "uuid" },
            "role": { "type": "string", "enum": ["Admin", "Manager", "Collaborator", "Commenter", "Reader"] }
          }
        },
        {
          "type": "object",
          "additionalProperties": false,
          "required": ["kind", "workspace_id", "resource_kind", "id"],
          "properties": {
            "kind": { "type": "string", "const": "copy_document_acl" },
            "workspace_id": { "type": "string", "format": "uuid" },
            "resource_kind": { "type": "string", "enum": ["document", "database", "folder", "tag", "blob"] },
            "id": { "type": "string", "minLength": 1, "maxLength": 512 }
          }
        }
      ]
    }
  })
}

fn xws_resource_output_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["workspaceId", "kind", "id"],
    "properties": {
      "workspaceId": { "type": "string", "format": "uuid" },
      "kind": { "type": "string" },
      "id": { "type": "string" }
    }
  })
}

fn xws_git_sync_summary_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": [
      "isUndo", "choice", "repository", "branch", "sourceProfileId",
      "newRoot", "ownManifest", "intendedEnabled"
    ],
    "properties": {
      "isUndo": { "type": "boolean" },
      "choice": { "type": "string" },
      "repository": { "type": "string" },
      "branch": { "type": "string" },
      "sourceProfileId": { "type": "string", "format": "uuid" },
      "newRoot": { "type": "string" },
      "ownManifest": { "type": "string" },
      "intendedEnabled": { "type": "boolean" }
    }
  })
}

fn xws_operation_output_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": [
      "id", "kind", "sourceWorkspaceId", "targetWorkspaceId", "status",
      "revision", "errorCode", "errorPhase", "errorMessage", "originOperationId",
      "gitSyncPending", "gitSyncErrorCode", "gitSyncRetryExhausted", "gitSync"
    ],
    "properties": {
      "id": { "type": "string", "format": "uuid" },
      "kind": { "type": "string" },
      "sourceWorkspaceId": { "type": "string", "format": "uuid" },
      "targetWorkspaceId": { "type": ["string", "null"] },
      "status": { "type": "string" },
      "revision": { "type": ["string", "null"] },
      "errorCode": { "type": ["string", "null"] },
      "errorPhase": { "type": ["string", "null"] },
      "errorMessage": { "type": ["string", "null"] },
      "originOperationId": { "type": ["string", "null"] },
      "gitSyncPending": { "type": "boolean" },
      "gitSyncErrorCode": { "type": ["string", "null"] },
      "gitSyncRetryExhausted": { "type": "boolean" },
      "gitSync": nullable(xws_git_sync_summary_schema())
    }
  })
}

fn xws_preflight_output_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": [
      "operation", "revision", "blockers", "gitSync", "missingResources",
      "requiredConfirmations", "membershipImpacts", "conflicts",
      "resourceCounts", "resourceCount", "membershipImpactCount"
    ],
    "properties": {
      "operation": xws_operation_output_schema(),
      "revision": { "type": "string" },
      "blockers": { "type": "array", "items": { "type": "string" } },
      "gitSync": nullable(xws_git_sync_summary_schema()),
      "missingResources": { "type": "array", "items": xws_resource_output_schema() },
      "requiredConfirmations": {
        "type": "array",
        "items": {
          "type": "object",
          "additionalProperties": false,
          "required": ["kind", "userId", "role", "resource"],
          "properties": {
            "kind": { "type": "string" },
            "userId": { "type": ["string", "null"] },
            "role": { "type": ["string", "null"] },
            "resource": nullable(xws_resource_output_schema())
          }
        }
      },
      "membershipImpacts": {
        "type": "array",
        "items": {
          "type": "object",
          "additionalProperties": false,
          "required": ["userId", "currentRole", "requiredRole", "requiredCapability"],
          "properties": {
            "userId": { "type": "string", "format": "uuid" },
            "currentRole": { "type": ["string", "null"] },
            "requiredRole": { "type": "string" },
            "requiredCapability": { "type": "string" }
          }
        }
      },
      "conflicts": {
        "type": "array",
        "items": {
          "type": "object",
          "additionalProperties": false,
          "required": ["kind", "resource", "suggestedName"],
          "properties": {
            "kind": { "type": "string" },
            "resource": xws_resource_output_schema(),
            "suggestedName": { "type": ["string", "null"] }
          }
        }
      },
      "resourceCounts": {
        "type": "array",
        "items": {
          "type": "object",
          "additionalProperties": false,
          "required": ["kind", "count"],
          "properties": {
            "kind": { "type": "string" },
            "count": { "type": "integer", "minimum": 0 }
          }
        }
      },
      "resourceCount": { "type": "integer", "minimum": 0 },
      "membershipImpactCount": { "type": "integer", "minimum": 0 }
    }
  })
}

fn git_sync_profile_summary_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": [
      "id", "workspaceId", "repoUrl", "branch", "rootPath", "manifestPath",
      "syncDirection", "triggerMode", "pollingIntervalSecs", "cronExpression",
      "cronTimezone", "cronMisfirePolicy", "cronNextScheduledAt",
      "cronPendingMisfireScheduledFor", "authMethod", "enabled",
      "maxMirrorStorageMb", "officeSyncMode", "standaloneFileMode",
      "effectiveOfficeSyncMode", "effectiveStandaloneFileMode",
      "credentialConfigured", "credentialInherited", "credentialExpiresAt",
      "createdAt", "updatedAt"
    ],
    "properties": {
      "id": { "type": "string", "format": "uuid" },
      "workspaceId": { "type": "string", "format": "uuid" },
      "repoUrl": { "type": "string" },
      "branch": { "type": "string" },
      "rootPath": { "type": "string" },
      "manifestPath": { "type": "string" },
      "syncDirection": { "type": "string" },
      "triggerMode": { "type": "string" },
      "pollingIntervalSecs": { "type": ["integer", "null"] },
      "cronExpression": { "type": ["string", "null"] },
      "cronTimezone": { "type": ["string", "null"] },
      "cronMisfirePolicy": { "type": ["string", "null"] },
      "cronNextScheduledAt": { "type": ["string", "null"] },
      "cronPendingMisfireScheduledFor": { "type": ["string", "null"] },
      "authMethod": { "type": "string" },
      "enabled": { "type": "boolean" },
      "maxMirrorStorageMb": { "type": ["integer", "null"] },
      "officeSyncMode": { "type": ["string", "null"] },
      "standaloneFileMode": { "type": ["string", "null"] },
      "effectiveOfficeSyncMode": { "type": "string" },
      "effectiveStandaloneFileMode": { "type": "string" },
      "credentialConfigured": { "type": "boolean" },
      "credentialInherited": { "type": "boolean" },
      "credentialExpiresAt": { "type": ["string", "null"] },
      "createdAt": { "type": "string" },
      "updatedAt": { "type": "string" }
    }
  })
}

fn git_sync_run_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": [
      "id", "direction", "triggerSource", "scheduledFor", "status",
      "startedAt", "finishedAt", "jobId", "commitBefore", "commitAfter",
      "observedRemoteOid", "reconciliationRequired", "reconciliationReason",
      "docsCreated", "docsUpdated", "docsDeleted", "conflictsFound",
      "filesPulled", "filesPushed", "filesDeleted", "filesDenied",
      "filesWarned", "foldersSynced", "fileDiagnostics", "errorMessage",
      "errorClass"
    ],
    "properties": {
      "id": { "type": "string", "format": "uuid" },
      "direction": { "type": "string" },
      "triggerSource": { "type": "string" },
      "scheduledFor": { "type": ["string", "null"] },
      "status": { "type": "string" },
      "startedAt": { "type": "string" },
      "finishedAt": { "type": ["string", "null"] },
      "jobId": { "type": ["string", "null"] },
      "commitBefore": { "type": ["string", "null"] },
      "commitAfter": { "type": ["string", "null"] },
      "observedRemoteOid": { "type": ["string", "null"] },
      "reconciliationRequired": { "type": "boolean" },
      "reconciliationReason": { "type": ["string", "null"] },
      "docsCreated": { "type": "integer" },
      "docsUpdated": { "type": "integer" },
      "docsDeleted": { "type": "integer" },
      "conflictsFound": { "type": "integer" },
      "filesPulled": { "type": "integer" },
      "filesPushed": { "type": "integer" },
      "filesDeleted": { "type": "integer" },
      "filesDenied": { "type": "integer" },
      "filesWarned": { "type": "integer" },
      "foldersSynced": { "type": "integer" },
      "fileDiagnostics": {
        "type": "array",
        "items": {
          "type": "object",
          "additionalProperties": false,
          "required": ["repoPath", "kind", "detectedMime", "message"],
          "properties": {
            "repoPath": { "type": "string" },
            "kind": { "type": "string" },
            "detectedMime": { "type": ["string", "null"] },
            "message": { "type": "string" }
          }
        }
      },
      "errorMessage": { "type": ["string", "null"] },
      "errorClass": { "type": ["string", "null"] }
    }
  })
}

fn brand_asset_summary_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["id", "slot", "variant", "qualityClass", "publicUrl", "mime", "widthPx", "heightPx"],
    "properties": {
      "id": { "type": "string", "format": "uuid" },
      "slot": { "type": "string" },
      "variant": { "type": "string" },
      "qualityClass": { "type": "string" },
      "publicUrl": { "type": ["string", "null"] },
      "mime": { "type": "string" },
      "widthPx": { "type": ["integer", "null"] },
      "heightPx": { "type": ["integer", "null"] }
    }
  })
}

fn document_branding_output_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": [
      "workspaceId", "logoLargeBlob", "logoSmallBlob", "footerText",
      "colorPolicy", "colorPaletteKey", "brandColorPrimary", "brandColorAccent",
      "brandColorRule", "brandColorText", "brandColorBackground", "availablePalettes"
    ],
    "properties": {
      "workspaceId": { "type": "string", "format": "uuid" },
      "logoLargeBlob": { "type": ["string", "null"] },
      "logoSmallBlob": { "type": ["string", "null"] },
      "footerText": { "type": ["string", "null"] },
      "colorPolicy": { "type": "string" },
      "colorPaletteKey": { "type": ["string", "null"] },
      "brandColorPrimary": { "type": ["string", "null"] },
      "brandColorAccent": { "type": ["string", "null"] },
      "brandColorRule": { "type": ["string", "null"] },
      "brandColorText": { "type": ["string", "null"] },
      "brandColorBackground": { "type": ["string", "null"] },
      "availablePalettes": {
        "type": "array",
        "items": {
          "type": "object",
          "additionalProperties": false,
          "required": [
            "themeSlug", "themeName", "paletteKey", "name",
            "primaryColor", "accentColor", "ruleColor", "textColor",
            "backgroundColor", "isDefault"
          ],
          "properties": {
            "themeSlug": { "type": "string" },
            "themeName": { "type": "string" },
            "paletteKey": { "type": "string" },
            "name": { "type": "string" },
            "primaryColor": { "type": "string" },
            "accentColor": { "type": "string" },
            "ruleColor": { "type": "string" },
            "textColor": { "type": "string" },
            "backgroundColor": { "type": "string" },
            "isDefault": { "type": "boolean" }
          }
        }
      }
    }
  })
}

fn pdf_export_settings_output_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": [
      "workspaceId", "defaultTemplateId", "defaultLocale", "defaultPaperSize",
      "defaultColorProfile", "defaultImageQuality", "ligaturesEnabled"
    ],
    "properties": {
      "workspaceId": { "type": "string", "format": "uuid" },
      "defaultTemplateId": { "type": ["string", "null"] },
      "defaultLocale": { "type": ["string", "null"] },
      "defaultPaperSize": { "type": ["string", "null"] },
      "defaultColorProfile": { "type": ["string", "null"] },
      "defaultImageQuality": { "type": ["string", "null"] },
      "ligaturesEnabled": { "type": "boolean" }
    }
  })
}

fn transcription_job_output_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": [
      "jobId", "workspaceId", "blobKey", "status", "errorMessage", "model",
      "language", "durationSeconds", "text", "segments", "title", "summary",
      "actions", "targetExternalId", "createdAt", "updatedAt"
    ],
    "properties": {
      "jobId": { "type": "string", "format": "uuid" },
      "workspaceId": { "type": "string", "format": "uuid" },
      "blobKey": { "type": ["string", "null"] },
      "status": { "type": "string", "enum": ["pending", "running", "finished", "failed"] },
      "errorMessage": { "type": ["string", "null"] },
      "model": { "type": ["string", "null"] },
      "language": { "type": ["string", "null"] },
      "durationSeconds": { "type": ["number", "null"] },
      "text": { "type": ["string", "null"] },
      "segments": {
        "type": "array",
        "items": {
          "type": "object",
          "additionalProperties": false,
          "required": ["text", "startSeconds", "endSeconds", "speaker"],
          "properties": {
            "text": { "type": "string" },
            "startSeconds": { "type": ["number", "null"] },
            "endSeconds": { "type": ["number", "null"] },
            "speaker": { "type": ["string", "null"] }
          }
        }
      },
      "title": { "type": ["string", "null"] },
      "summary": { "type": ["string", "null"] },
      "actions": { "type": ["string", "null"] },
      "targetExternalId": { "type": ["string", "null"] },
      "createdAt": { "type": "string" },
      "updatedAt": { "type": "string" }
    }
  })
}

pub(super) fn tools() -> Vec<Value> {
  vec![
    // ─── MCP-FC-22: Cross-Workspace Content Operations (XWS) ──────────────────
    json!({
      "name": "workspace_content_op_preflight",
      "description": "Computes a mutation-free server-authoritative preflight plan for a cross-workspace content operation (copy, move, link, or extract_folder), returning its revision, blockers, required confirmations, conflicts, and resource counts without mutating destination content.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["kind", "source_workspace_id"],
        "properties": {
          "kind": { "type": "string", "enum": ["copy", "move", "link", "extract_folder", "extract"] },
          "source_workspace_id": { "type": "string", "format": "uuid" },
          "target_workspace_id": {
            "type": "string",
            "format": "uuid",
            "description": "Required for copy, move, and link; must be omitted for extract_folder."
          },
          "resources": {
            "type": "array",
            "minItems": 1,
            "maxItems": 256,
            "items": {
              "type": "object",
              "additionalProperties": false,
              "required": ["kind", "id"],
              "properties": {
                "kind": { "type": "string", "enum": ["document", "database", "folder", "tag", "blob"] },
                "id": { "type": "string", "minLength": 1, "maxLength": 512 }
              }
            }
          },
          "folder_id": { "type": "string", "minLength": 1, "maxLength": 512 },
          "copy_document_acl": { "type": "boolean", "default": false },
          "extract_workspace_name": { "type": "string", "minLength": 1, "maxLength": 256 },
          "git_sync_choice": { "type": "string", "enum": ["move", "disconnect"] },
          "link_entry_id": { "type": "string", "minLength": 1, "maxLength": 512 },
          "link_parent_id": { "type": "string", "minLength": 1, "maxLength": 512 },
          "link_index": { "type": "string", "minLength": 1, "maxLength": 512 },
          "idempotency_id": { "type": "string", "format": "uuid" }
        }
      }
    }),
    json!({
      "name": "workspace_content_op_execute",
      "description": "Admits and queues a previously preflighted cross-workspace content operation (copy, move, link, extract_folder, or undo counter-move) bound to its exact preflight revision and required confirmations.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["operation_id", "revision", "idempotency_key"],
        "properties": {
          "operation_id": { "type": "string", "format": "uuid" },
          "revision": { "type": "string", "minLength": 1, "maxLength": 256 },
          "confirmations": xws_confirmation_input_schema(),
          "idempotency_key": idempotency_key_schema()
        }
      }
    }),
    json!({
      "name": "workspace_content_op_status",
      "description": "Returns the actor-scoped, redacted durable status projection of a cross-workspace content operation.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["operation_id"],
        "properties": {
          "operation_id": { "type": "string", "format": "uuid" }
        }
      }
    }),
    json!({
      "name": "workspace_content_op_undo",
      "description": "Prepares a receipt-bound inverse counter-Move preflight for a succeeded move or extract_folder operation, and optionally executes it immediately when execute=true and no blockers exist.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["origin_operation_id", "idempotency_key"],
        "properties": {
          "origin_operation_id": { "type": "string", "format": "uuid" },
          "execute": { "type": "boolean", "default": false },
          "confirmations": xws_confirmation_input_schema(),
          "idempotency_key": idempotency_key_schema()
        }
      }
    }),
    // ─── MCP-FC-22: Git Sync Operational Reads, Manual Trigger & Conflict Resolution ─
    json!({
      "name": "git_sync_status",
      "description": "Returns the credential-free Git Sync profile summary, latest run, binding/conflict counters, partial-session progress, and workspace mirror storage usage. Never exposes tokens, passwords, SSH keys, or webhook secrets.",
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
      "name": "git_sync_runs_list",
      "description": "Lists recent Git Sync run history records for a workspace in descending start-time order with scrubbed diagnostics and zero credential material.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
        }
      }
    }),
    json!({
      "name": "git_sync_bindings_list",
      "description": "Lists active Git Sync document bindings (keyed by workspace externalId) and blob file bindings for a workspace.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "include_tombstoned_files": { "type": "boolean", "default": false },
          "limit": { "type": "integer", "minimum": 1, "maximum": 500, "default": 200 },
          "offset": { "type": "integer", "minimum": 0, "default": 0 }
        }
      }
    }),
    json!({
      "name": "git_sync_conflicts_list",
      "description": "Lists Git Sync document and file conflicts for a workspace. Document conflict content bodies are omitted unless include_content=true and the caller holds live DocAction::Read on the bound document.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "include_resolved": { "type": "boolean", "default": false },
          "include_content": { "type": "boolean", "default": false }
        }
      }
    }),
    json!({
      "name": "git_sync_trigger",
      "description": "Manually triggers a Git Sync run for an enabled workspace profile through the authoritative sync dispatcher.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "direction": {
            "type": "string",
            "enum": ["Bidirectional", "MyoxusToGit", "GitToMyoxus"]
          },
          "idempotency_key": idempotency_key_schema()
        }
      }
    }),
    json!({
      "name": "git_sync_conflict_resolve",
      "description": "Resolves an open Git Sync document or file conflict via the authoritative server conflict engine (MyoxusWins, GitWins, ManualMerge for compatible document conflicts, or Dismissed). Requires write:workspaces and WorkspaceAction::SettingsUpdate, plus write:docs and DocAction::Update (or DocAction::Delete for ModifyVsDelete + GitWins) when mutating document content. Never exposes credentials.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "conflict_id", "conflict_kind", "resolution", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "conflict_id": { "type": "string", "format": "uuid" },
          "conflict_kind": {
            "type": "string",
            "enum": ["document", "file"],
            "description": "Whether conflict_id refers to a document conflict or a standalone file conflict."
          },
          "resolution": {
            "type": "string",
            "enum": ["MyoxusWins", "GitWins", "ManualMerge", "Dismissed"],
            "description": "Resolution strategy. ManualMerge is only supported for compatible document conflicts and requires merged_content."
          },
          "merged_content": {
            "type": "string",
            "minLength": 1,
            "maxLength": 1048576,
            "description": "Merged Markdown content (<= 1 MiB). Required when conflict_kind is 'document' and resolution is 'ManualMerge'; rejected otherwise."
          },
          "idempotency_key": idempotency_key_schema()
        }
      }
    }),
    // ─── MCP-FC-23: User Inbox Notifications, Activity, Audit & Preferences ───
    json!({
      "name": "notification_list",
      "description": "Returns a cursor-paginated page of Phases 1–2 Inbox notifications strictly scoped to the authenticated API-key owner, with live ACL-hydrated bodies.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "properties": {
          "first": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 },
          "offset": { "type": "integer", "minimum": 0, "default": 0 },
          "after": { "type": "string", "minLength": 1, "maxLength": 256 },
          "include_read": { "type": "boolean", "default": false },
          "types": {
            "type": "array",
            "minItems": 1,
            "maxItems": 32,
            "items": {
              "type": "string",
              "enum": [
                "general", "mention", "comment", "comment_reply", "invitation",
                "invitation_accepted", "invitation_blocked", "member_approval",
                "member_approved", "member_approval_declined", "member_removed",
                "role_changed", "comment_mention", "calendar_reminder",
                "calendar_protocol_ready",
                "database_row_reminder", "database_row_assigned",
                "database_task_changed", "doc_shared", "workspace_content_moved",
                "document_changed", "document_review_requested",
                "document_review_reminder", "document_review_approved",
                "document_review_changes_requested", "document_review_attention_required"
              ]
            }
          }
        }
      }
    }),
    json!({
      "name": "notification_mark_read",
      "description": "Marks a single Inbox notification owned by the authenticated API-key owner as read.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["notification_id", "idempotency_key"],
        "properties": {
          "notification_id": { "type": "string", "format": "uuid" },
          "idempotency_key": idempotency_key_schema()
        }
      }
    }),
    json!({
      "name": "notification_mark_all_read",
      "description": "Marks all unread Inbox notifications owned by the authenticated API-key owner as read.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["idempotency_key"],
        "properties": {
          "idempotency_key": idempotency_key_schema()
        }
      }
    }),
    json!({
      "name": "workspace_recent_activity_list",
      "description": "Lists recently updated readable documents in a workspace (filtered per document by DocAction::Read), optionally including last-accessed members when authorized by WorkspaceAction::UsersRead.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 },
          "offset": { "type": "integer", "minimum": 0, "default": 0 },
          "include_last_accessed_members": { "type": "boolean", "default": false },
          "member_limit_per_doc": { "type": "integer", "minimum": 1, "maximum": 20, "default": 5 }
        }
      }
    }),
    json!({
      "name": "doc_audit_list",
      "description": "Lists redacted document-domain audit entries for a specific readable document from the authoritative document audit projection, excluding global operational audit events, credentials, and raw emails.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "groups": {
            "type": "array",
            "maxItems": 10,
            "items": {
              "type": "string",
              "enum": [
                "document_lifecycle", "metadata_policy", "status_schema",
                "status_transition", "document_type", "version_policy",
                "workspace_settings", "document_metadata", "document_version",
                "pdf_export"
              ]
            }
          },
          "event_key_prefix": { "type": "string", "minLength": 1, "maxLength": 160 },
          "from": { "type": "string", "format": "date-time" },
          "to": { "type": "string", "format": "date-time" },
          "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 },
          "offset": { "type": "integer", "minimum": 0, "default": 0 }
        }
      }
    }),
    json!({
      "name": "user_preferences_get",
      "description": "Returns read-only effective locale, timezone, Phases 1–2 notification toggles, and editor preferences for the authenticated API-key owner.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "properties": {}
      }
    }),
    // ─── MCP-FC-23: Branding & PDF Export Settings ────────────────────────────
    json!({
      "name": "workspace_branding_get",
      "description": "Returns the effective server-owned theme profile, brand assets, and organization identity projected for a workspace.",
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
      "name": "workspace_theme_catalog_list",
      "description": "Lists server-owned themes and font families available in the branding catalog alongside the workspace's active theme selection.",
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
      "name": "document_branding_get",
      "description": "Returns the workspace's document-visible branding profile (logos, footer text, color policy/palette, custom colors) and server-derived document color palettes.",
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
      "name": "document_branding_update",
      "description": "Updates workspace document branding footer text and/or document color strategy (either a server-derived color_policy + palette_key or an atomic #RRGGBB primary_color/accent_color pair).",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "footer_text": { "type": "string", "maxLength": 1024 },
          "clear_footer_text": { "type": "boolean", "default": false },
          "color_policy": { "type": "string", "enum": ["theme_palette", "plain"] },
          "palette_key": { "type": "string", "minLength": 1, "maxLength": 64 },
          "primary_color": { "type": "string", "pattern": "^#[0-9A-Fa-f]{6}$" },
          "accent_color": { "type": "string", "pattern": "^#[0-9A-Fa-f]{6}$" },
          "clear_colors": { "type": "boolean", "default": false },
          "idempotency_key": idempotency_key_schema()
        }
      }
    }),
    json!({
      "name": "pdf_export_settings_get",
      "description": "Returns the effective per-workspace PDF export renderer defaults (default template, locale, paper size, color profile, image quality, and ligatures).",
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
      "name": "pdf_export_settings_update",
      "description": "Updates per-workspace PDF export defaults (assigned default_template_id, paper_size, locale, color_profile, image_quality, and ligatures_enabled).",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "default_template_id": { "type": "string", "format": "uuid" },
          "paper_size": { "type": "string", "enum": ["A4", "Letter", "A3", "A5"] },
          "locale": { "type": "string", "minLength": 1, "maxLength": 64 },
          "color_profile": { "type": "string", "enum": ["sRGB", "CMYK_FOGRA39", "CMYK_SWOP"] },
          "image_quality": { "type": "string", "enum": ["low", "med", "high", "lossless"] },
          "ligatures_enabled": { "type": "boolean" },
          "idempotency_key": idempotency_key_schema()
        }
      }
    }),
    // ─── MCP-FC-23: Audio Transcription (ToolService::Transcription) ──────────
    json!({
      "name": "transcription_submit",
      "description": "Submits an existing workspace audio blob for server-side speech-to-text transcription. Hidden from tools/list when STT is not configured.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "blob_key", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "blob_key": { "type": "string", "minLength": 1, "maxLength": 512 },
          "idempotency_key": idempotency_key_schema()
        }
      }
    }),
    json!({
      "name": "transcription_status_get",
      "description": "Returns status, transcript text, timed segments, and optional target document link for an audio transcription job owned by the authenticated API-key owner.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "job_id": { "type": "string", "format": "uuid" },
          "blob_key": { "type": "string", "minLength": 1, "maxLength": 512 }
        }
      }
    }),
  ]
}

pub(super) fn output_schema(name: &str) -> Option<Value> {
  Some(match name {
    // ─── XWS ─────────────────────────────────────────────────────────────────
    "workspace_content_op_preflight" => xws_preflight_output_schema(),
    "workspace_content_op_execute" | "workspace_content_op_status" => xws_operation_output_schema(),
    "workspace_content_op_undo" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["executed", "operation", "preflight"],
      "properties": {
        "executed": { "type": "boolean" },
        "operation": xws_operation_output_schema(),
        "preflight": xws_preflight_output_schema()
      }
    }),
    // ─── Git Sync ────────────────────────────────────────────────────────────
    "git_sync_status" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "policyEnabled", "configured", "profile", "lastRun",
        "openConflicts", "totalBindings", "openDocConflicts", "openFileConflicts",
        "totalDocBindings", "totalFileBindings", "partialSessionId",
        "partialStatus", "partialHasMore", "partialTotalItems",
        "partialProcessedItems", "partialFailedItems", "storageUsage"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "policyEnabled": { "type": "boolean" },
        "configured": { "type": "boolean" },
        "profile": nullable(git_sync_profile_summary_schema()),
        "lastRun": nullable(git_sync_run_schema()),
        "openConflicts": { "type": "integer", "minimum": 0 },
        "totalBindings": { "type": "integer", "minimum": 0 },
        "openDocConflicts": { "type": "integer", "minimum": 0 },
        "openFileConflicts": { "type": "integer", "minimum": 0 },
        "totalDocBindings": { "type": "integer", "minimum": 0 },
        "totalFileBindings": { "type": "integer", "minimum": 0 },
        "partialSessionId": { "type": ["string", "null"] },
        "partialStatus": { "type": ["string", "null"] },
        "partialHasMore": { "type": "boolean" },
        "partialTotalItems": { "type": "integer", "minimum": 0 },
        "partialProcessedItems": { "type": "integer", "minimum": 0 },
        "partialFailedItems": { "type": "integer", "minimum": 0 },
        "storageUsage": {
          "type": "object",
          "additionalProperties": false,
          "required": ["mirrorBytes", "limitBytes", "usagePercent"],
          "properties": {
            "mirrorBytes": { "type": "integer", "minimum": 0 },
            "limitBytes": { "type": "integer", "minimum": 0 },
            "usagePercent": { "type": "number", "minimum": 0 }
          }
        }
      }
    }),
    "git_sync_runs_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "profileId", "runs"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "profileId": { "type": ["string", "null"] },
        "runs": { "type": "array", "items": git_sync_run_schema() }
      }
    }),
    "git_sync_bindings_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "profileId", "totalDocumentBindings",
        "totalFileBindings", "documentBindings", "fileBindings"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "profileId": { "type": ["string", "null"] },
        "totalDocumentBindings": { "type": "integer", "minimum": 0 },
        "totalFileBindings": { "type": "integer", "minimum": 0 },
        "documentBindings": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "id", "externalId", "syncId", "repoPath", "sourceFormat",
              "baselineRepoPath", "tombstone", "updatedAt"
            ],
            "properties": {
              "id": { "type": "string", "format": "uuid" },
              "externalId": { "type": ["string", "null"] },
              "syncId": { "type": "string", "format": "uuid" },
              "repoPath": { "type": "string" },
              "sourceFormat": { "type": "string" },
              "baselineRepoPath": { "type": ["string", "null"] },
              "tombstone": { "type": "boolean" },
              "updatedAt": { "type": "string" }
            }
          }
        },
        "fileBindings": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "id", "blobKey", "repoPath", "contentHash", "mimeType",
              "fileSize", "tombstoned", "createdAt", "updatedAt"
            ],
            "properties": {
              "id": { "type": "string", "format": "uuid" },
              "blobKey": { "type": "string" },
              "repoPath": { "type": "string" },
              "contentHash": { "type": "string" },
              "mimeType": { "type": "string" },
              "fileSize": { "type": "integer" },
              "tombstoned": { "type": "boolean" },
              "createdAt": { "type": "string" },
              "updatedAt": { "type": "string" }
            }
          }
        }
      }
    }),
    "git_sync_conflicts_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "profileId", "documentConflicts", "fileConflicts"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "profileId": { "type": ["string", "null"] },
        "documentConflicts": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "id", "bindingId", "externalId", "repoPath", "conflictType",
              "resolution", "sourceFormat", "myoxusRepoPath", "gitRepoPath",
              "baselineRepoPath", "myoxusContent", "gitContent",
              "contentTruncated", "allowedResolutions", "createdAt", "resolvedAt"
            ],
            "properties": {
              "id": { "type": "string", "format": "uuid" },
              "bindingId": { "type": ["string", "null"] },
              "externalId": { "type": ["string", "null"] },
              "repoPath": { "type": "string" },
              "conflictType": { "type": "string" },
              "resolution": { "type": "string" },
              "sourceFormat": { "type": "string" },
              "myoxusRepoPath": { "type": ["string", "null"] },
              "gitRepoPath": { "type": ["string", "null"] },
              "baselineRepoPath": { "type": ["string", "null"] },
              "myoxusContent": { "type": ["string", "null"] },
              "gitContent": { "type": ["string", "null"] },
              "contentTruncated": { "type": "boolean" },
              "allowedResolutions": { "type": "array", "items": { "type": "string" } },
              "createdAt": { "type": "string" },
              "resolvedAt": { "type": ["string", "null"] }
            }
          }
        },
        "fileConflicts": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "id", "runId", "bindingId", "blobKey", "repoPath", "conflictType",
              "resolution", "gitHash", "myoxusHash", "baselineHash",
              "allowedResolutions", "createdAt", "resolvedAt"
            ],
            "properties": {
              "id": { "type": "string", "format": "uuid" },
              "runId": { "type": "string", "format": "uuid" },
              "bindingId": { "type": ["string", "null"] },
              "blobKey": { "type": ["string", "null"] },
              "repoPath": { "type": "string" },
              "conflictType": { "type": "string" },
              "resolution": { "type": "string" },
              "gitHash": { "type": ["string", "null"] },
              "myoxusHash": { "type": ["string", "null"] },
              "baselineHash": { "type": ["string", "null"] },
              "allowedResolutions": { "type": "array", "items": { "type": "string" } },
              "createdAt": { "type": "string" },
              "resolvedAt": { "type": ["string", "null"] }
            }
          }
        }
      }
    }),
    "git_sync_trigger" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "profileId", "inserted", "dispatched", "run"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "profileId": { "type": "string", "format": "uuid" },
        "inserted": { "type": "boolean" },
        "dispatched": { "type": "boolean" },
        "run": git_sync_run_schema()
      }
    }),
    "git_sync_conflict_resolve" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "resolved", "workspaceId", "profileId", "conflictId",
        "conflictKind", "externalId", "repoPath", "conflictType", "resolution"
      ],
      "properties": {
        "resolved": { "type": "boolean" },
        "workspaceId": { "type": "string", "format": "uuid" },
        "profileId": { "type": "string", "format": "uuid" },
        "conflictId": { "type": "string", "format": "uuid" },
        "conflictKind": { "type": "string", "enum": ["document", "file"] },
        "externalId": { "type": ["string", "null"] },
        "repoPath": { "type": "string" },
        "conflictType": { "type": "string" },
        "resolution": { "type": "string", "enum": ["MyoxusWins", "GitWins", "ManualMerge", "Dismissed"] }
      }
    }),
    // ─── Inbox Notifications, Activity, Audit & User Preferences ─────────────
    "notification_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["userId", "unreadCount", "totalCount", "edges", "pageInfo"],
      "properties": {
        "userId": { "type": "string", "format": "uuid" },
        "unreadCount": { "type": "integer", "minimum": 0 },
        "totalCount": { "type": "integer", "minimum": 0 },
        "edges": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["cursor", "notification"],
            "properties": {
              "cursor": { "type": "string" },
              "notification": {
                "type": "object",
                "additionalProperties": false,
                "required": [
                  "id", "notificationType", "level", "read", "readAt",
                  "createdAt", "updatedAt", "body"
                ],
                "properties": {
                  "id": { "type": "string", "format": "uuid" },
                  "notificationType": { "type": "string" },
                  "level": { "type": "string" },
                  "read": { "type": "boolean" },
                  "readAt": { "type": ["string", "null"] },
                  "createdAt": { "type": "string" },
                  "updatedAt": { "type": "string" },
                  "body": { "type": "object" }
                }
              }
            }
          }
        },
        "pageInfo": {
          "type": "object",
          "additionalProperties": false,
          "required": ["startCursor", "endCursor", "hasNextPage", "hasPreviousPage"],
          "properties": {
            "startCursor": { "type": ["string", "null"] },
            "endCursor": { "type": ["string", "null"] },
            "hasNextPage": { "type": "boolean" },
            "hasPreviousPage": { "type": "boolean" }
          }
        }
      }
    }),
    "notification_mark_read" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["notificationId", "markedRead", "unreadCount"],
      "properties": {
        "notificationId": { "type": "string", "format": "uuid" },
        "markedRead": { "type": "boolean" },
        "unreadCount": { "type": "integer", "minimum": 0 }
      }
    }),
    "notification_mark_all_read" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["markedCount", "unreadCount"],
      "properties": {
        "markedCount": { "type": "integer", "minimum": 0 },
        "unreadCount": { "type": "integer", "minimum": 0 }
      }
    }),
    "workspace_recent_activity_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "totalCount", "hasNextPage", "hasPreviousPage",
        "lastAccessedMembersVisible", "items"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "totalCount": { "type": "integer", "minimum": 0 },
        "hasNextPage": { "type": "boolean" },
        "hasPreviousPage": { "type": "boolean" },
        "lastAccessedMembersVisible": { "type": "boolean" },
        "items": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "externalId", "title", "docKind", "createdAt", "updatedAt",
              "creatorId", "lastUpdaterId", "lastAccessedMembers"
            ],
            "properties": {
              "externalId": { "type": "string" },
              "title": { "type": "string" },
              "docKind": { "type": "string" },
              "createdAt": { "type": "string" },
              "updatedAt": { "type": "string" },
              "creatorId": { "type": ["string", "null"] },
              "lastUpdaterId": { "type": ["string", "null"] },
              "lastAccessedMembers": {
                "type": "array",
                "items": {
                  "type": "object",
                  "additionalProperties": false,
                  "required": ["userId", "name", "lastAccessedAt"],
                  "properties": {
                    "userId": { "type": "string", "format": "uuid" },
                    "name": { "type": "string" },
                    "lastAccessedAt": { "type": "string" }
                  }
                }
              }
            }
          }
        }
      }
    }),
    "doc_audit_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "externalId", "totalCount", "entries"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "totalCount": { "type": "integer", "minimum": 0 },
        "entries": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "id", "source", "group", "eventKey", "sourceCategory",
              "target", "actor", "oldValue", "newValue", "metadata", "createdAt"
            ],
            "properties": {
              "id": { "type": "string" },
              "source": { "type": "string" },
              "group": { "type": "string" },
              "eventKey": { "type": "string" },
              "sourceCategory": { "type": "string" },
              "target": nullable(json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["targetType", "id", "label"],
                "properties": {
                  "targetType": { "type": "string" },
                  "id": { "type": "string" },
                  "label": { "type": ["string", "null"] }
                }
              })),
              "actor": nullable(json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["userId", "kind", "displayName"],
                "properties": {
                  "userId": { "type": ["string", "null"] },
                  "kind": { "type": "string" },
                  "displayName": { "type": ["string", "null"] }
                }
              })),
              "oldValue": {},
              "newValue": {},
              "metadata": {},
              "createdAt": { "type": "string" }
            }
          }
        }
      }
    }),
    "user_preferences_get" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "userId", "locale", "defaultDocumentLanguage", "timezone",
        "dateFormat", "timeFormat", "colorMode", "journalFirstDayOfWeek",
        "journalShowCalendarWeeks", "notifications", "editor", "updatedAt"
      ],
      "properties": {
        "userId": { "type": "string", "format": "uuid" },
        "locale": { "type": "string" },
        "defaultDocumentLanguage": { "type": "string" },
        "timezone": { "type": "string" },
        "dateFormat": { "type": "string" },
        "timeFormat": { "type": "string" },
        "colorMode": { "type": "string" },
        "journalFirstDayOfWeek": { "type": "string" },
        "journalShowCalendarWeeks": { "type": "boolean" },
        "notifications": {
          "type": "object",
          "additionalProperties": false,
          "required": [
            "receiveInvitationEmail", "receiveMentionEmail",
            "receiveCommentEmail", "notifyCreatedDocuments"
          ],
          "properties": {
            "receiveInvitationEmail": { "type": "boolean" },
            "receiveMentionEmail": { "type": "boolean" },
            "receiveCommentEmail": { "type": "boolean" },
            "notifyCreatedDocuments": { "type": "boolean" }
          }
        },
        "editor": {
          "type": "object",
          "additionalProperties": false,
          "required": [
            "fontFamily", "fontSize", "newDocumentMode", "fullWidthLayout",
            "openDocumentMode", "edgelessDefaultTheme"
          ],
          "properties": {
            "fontFamily": { "type": "string" },
            "fontSize": { "type": "integer" },
            "newDocumentMode": { "type": "string" },
            "fullWidthLayout": { "type": "boolean" },
            "openDocumentMode": { "type": "string" },
            "edgelessDefaultTheme": { "type": "string" }
          }
        },
        "updatedAt": { "type": ["string", "null"] }
      }
    }),
    // ─── Branding & PDF Export Settings ──────────────────────────────────────
    "workspace_branding_get" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "scope", "inheritsGlobal", "themeMode",
        "theme", "logo", "productMark", "organization"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "scope": { "type": "string" },
        "inheritsGlobal": { "type": "boolean" },
        "themeMode": { "type": "string" },
        "theme": {
          "type": "object",
          "additionalProperties": false,
          "required": [
            "slug", "name", "category", "previewGroup", "previewOrder",
            "origin", "locked", "isDefault", "colorSchemaSlug",
            "typographySlug", "colors", "typographyStyles"
          ],
          "properties": {
            "slug": { "type": "string" },
            "name": { "type": "string" },
            "category": { "type": ["string", "null"] },
            "previewGroup": { "type": ["string", "null"] },
            "previewOrder": { "type": "integer" },
            "origin": { "type": "string" },
            "locked": { "type": "boolean" },
            "isDefault": { "type": "boolean" },
            "colorSchemaSlug": { "type": "string" },
            "typographySlug": { "type": "string" },
            "colors": { "type": "object" },
            "typographyStyles": {
              "type": "array",
              "items": {
                "type": "object",
                "additionalProperties": false,
                "required": [
                  "styleKey", "fontFamilySlug", "fontFamily", "cssFamily",
                  "fontWeight", "fontStyle", "sizePx", "lineHeight", "pdfRole"
                ],
                "properties": {
                  "styleKey": { "type": "string" },
                  "fontFamilySlug": { "type": "string" },
                  "fontFamily": { "type": "string" },
                  "cssFamily": { "type": "string" },
                  "fontWeight": { "type": "integer" },
                  "fontStyle": { "type": "string" },
                  "sizePx": { "type": ["number", "null"] },
                  "lineHeight": { "type": ["number", "null"] },
                  "pdfRole": { "type": ["string", "null"] }
                }
              }
            }
          }
        },
        "logo": nullable(brand_asset_summary_schema()),
        "productMark": nullable(brand_asset_summary_schema()),
        "organization": {
          "type": "object",
          "additionalProperties": false,
          "required": ["displayName", "legalName", "shortName", "jurisdiction", "websiteUrl", "addressLines"],
          "properties": {
            "displayName": { "type": ["string", "null"] },
            "legalName": { "type": ["string", "null"] },
            "shortName": { "type": ["string", "null"] },
            "jurisdiction": { "type": ["string", "null"] },
            "websiteUrl": { "type": ["string", "null"] },
            "addressLines": { "type": "array", "items": { "type": "string" } }
          }
        }
      }
    }),
    "workspace_theme_catalog_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "activeThemeSlug", "activeThemeMode",
        "inheritsGlobal", "catalogHash", "themes", "fontFamilies"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "activeThemeSlug": { "type": "string" },
        "activeThemeMode": { "type": "string" },
        "inheritsGlobal": { "type": "boolean" },
        "catalogHash": { "type": "string" },
        "themes": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "slug", "name", "category", "previewGroup", "previewOrder",
              "origin", "locked", "isDefault", "colorSchemaSlug", "typographySlug"
            ],
            "properties": {
              "slug": { "type": "string" },
              "name": { "type": "string" },
              "category": { "type": ["string", "null"] },
              "previewGroup": { "type": ["string", "null"] },
              "previewOrder": { "type": "integer" },
              "origin": { "type": "string" },
              "locked": { "type": "boolean" },
              "isDefault": { "type": "boolean" },
              "colorSchemaSlug": { "type": "string" },
              "typographySlug": { "type": "string" }
            }
          }
        },
        "fontFamilies": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": [
              "slug", "displayName", "cssFamily", "genericClass",
              "source", "licenseSpdx", "licenseStatus", "isSelectable"
            ],
            "properties": {
              "slug": { "type": "string" },
              "displayName": { "type": "string" },
              "cssFamily": { "type": "string" },
              "genericClass": { "type": "string" },
              "source": { "type": "string" },
              "licenseSpdx": { "type": "string" },
              "licenseStatus": { "type": "string" },
              "isSelectable": { "type": "boolean" }
            }
          }
        }
      }
    }),
    "document_branding_get" | "document_branding_update" => document_branding_output_schema(),
    "pdf_export_settings_get" | "pdf_export_settings_update" => pdf_export_settings_output_schema(),
    // ─── Audio Transcription ─────────────────────────────────────────────────
    "transcription_submit" | "transcription_status_get" => transcription_job_output_schema(),
    _ => return None,
  })
}
