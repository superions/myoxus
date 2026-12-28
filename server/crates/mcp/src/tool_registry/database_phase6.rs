// SPDX-License-Identifier: AGPL-3.0-or-later
//! Tool input and strict output JSON Schemas for Phase 6 Database, Workspace
//! Tasks, Task Recurrence, Row Reminders, Row Content Docs, Templates, and
//! Multi-Assistant Execution (`MCP-FC-20`).

use serde_json::{Value, json};

use super::database::{
  assistant_answers_schema, assistant_identity_schema, assistant_target_input_schema, document_review_outcome_schema,
  schedule_window_schema, task_container_outcome_schemas, with_definitions,
};

fn uuid_schema() -> Value {
  json!({ "type": "string", "format": "uuid" })
}

fn nullable_uuid_schema() -> Value {
  json!({ "type": ["string", "null"], "format": "uuid" })
}

fn idempotency_key_schema() -> Value {
  json!({
    "type": "string",
    "minLength": 1,
    "maxLength": 160,
    "description": "Required durable retry key. Reuse only with the semantically identical payload."
  })
}

fn positive_i64_schema() -> Value {
  json!({ "type": "integer", "minimum": 1, "maximum": i64::MAX })
}

fn csv_dialect_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["delimiter", "doubleQuote"],
    "properties": {
      "delimiter": { "type": "string", "enum": ["auto", "comma", "semicolon", "tab", "pipe", "custom"] },
      "customDelimiter": { "type": ["string", "null"] },
      "quote": { "type": ["string", "null"] },
      "escape": { "type": ["string", "null"] },
      "doubleQuote": { "type": "boolean" }
    }
  })
}

fn csv_import_options_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "properties": {
      "dialect": csv_dialect_schema(),
      "firstRowIsHeader": { "type": ["boolean", "null"] },
      "mapping": {
        "type": "array",
        "maxItems": 200,
        "items": {
          "type": "object",
          "additionalProperties": false,
          "required": ["sourceIndex", "importColumn", "isTitle"],
          "properties": {
            "sourceIndex": { "type": "integer", "minimum": 0 },
            "importColumn": { "type": "boolean" },
            "fieldName": { "type": ["string", "null"], "maxLength": 512 },
            "fieldType": { "anyOf": [{ "type": "null" }, { "$ref": "#/$defs/DatabaseFieldType" }] },
            "isTitle": { "type": "boolean" }
          }
        }
      }
    }
  })
}

fn recurrence_value_input_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "properties": {
      "date": { "type": ["string", "null"], "format": "date" },
      "local_date_time": { "type": ["string", "null"], "description": "Local wall-clock datetime YYYY-MM-DDTHH:MM:SS without UTC offset." }
    }
  })
}

fn recurrence_rule_input_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["mode", "zone", "interval"],
    "properties": {
      "mode": { "type": "string", "enum": ["fixed", "after_completion"] },
      "zone": { "type": "string", "minLength": 1, "maxLength": 128, "description": "IANA timezone identifier, e.g. 'UTC' or 'Europe/Berlin'." },
      "interval": { "type": "integer", "minimum": 1, "maximum": 3650 },
      "frequency": { "type": ["string", "null"], "enum": ["daily", "weekly", "monthly", "yearly", null] },
      "start": { "anyOf": [{ "type": "null" }, recurrence_value_input_schema()] },
      "end": { "anyOf": [{ "type": "null" }, recurrence_value_input_schema()] },
      "weekdays": {
        "type": "array",
        "maxItems": 7,
        "items": { "type": "string", "enum": ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"] }
      },
      "day": { "type": ["integer", "null"], "minimum": 1, "maximum": 31 },
      "last_day": { "type": "boolean" },
      "month": { "type": ["integer", "null"], "minimum": 1, "maximum": 12 },
      "relative_unit": { "type": ["string", "null"], "enum": ["days", "weeks", "months", null] }
    }
  })
}

fn recurrence_recipe_input_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["database_id", "title"],
    "properties": {
      "database_id": uuid_schema(),
      "title": { "type": "string", "minLength": 1, "maxLength": 512 },
      "description_document": { "type": ["object", "null"] },
      "description_plain_text": { "type": ["string", "null"], "maxLength": 32768 },
      "assignees": { "type": "array", "maxItems": 64, "items": uuid_schema() },
      "priority": { "type": ["string", "null"], "maxLength": 128 }
    }
  })
}

fn local_defs() -> Value {
  let uuid = uuid_schema();
  let nullable_uuid = nullable_uuid_schema();
  let recurrence_value_out = json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["date", "localDateTime"],
    "properties": {
      "date": { "type": ["string", "null"] },
      "localDateTime": { "type": ["string", "null"] }
    }
  });
  let recurrence_occurrence_out = json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["nominal", "dueAt"],
    "properties": {
      "nominal": recurrence_value_out,
      "dueAt": { "type": "string", "format": "date-time" }
    }
  });
  let recurrence_member_out = json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["id", "occurrenceId", "rowId", "capturedDatabaseId", "slot", "advancedAt", "advanceKind", "successorOccurrenceId"],
    "properties": {
      "id": uuid,
      "occurrenceId": nullable_uuid,
      "rowId": uuid,
      "capturedDatabaseId": uuid,
      "slot": { "anyOf": [{ "type": "null" }, recurrence_occurrence_out] },
      "advancedAt": { "type": ["string", "null"], "format": "date-time" },
      "advanceKind": { "type": ["string", "null"] },
      "successorOccurrenceId": nullable_uuid
    }
  });
  json!({
    "DatabaseScheduleWindow": schedule_window_schema(),
    "DatabaseRowGroupSummary": {
      "type": "object",
      "additionalProperties": false,
      "required": ["key", "label", "rowCount", "groups"],
      "properties": {
        "key": { "type": "string" },
        "label": { "type": "string" },
        "rowCount": { "type": "integer", "minimum": 0 },
        "groups": {
          "type": "array",
          "items": { "$ref": "#/$defs/DatabaseRowGroupSummary" }
        }
      }
    },
    "DatabaseProgressGroupSummary": {
      "type": "object",
      "additionalProperties": false,
      "required": ["key", "label", "totalCount", "completedCount", "incompleteCount", "blockedCount", "overdueCount", "averageProgress"],
      "properties": {
        "key": { "type": "string" },
        "label": { "type": "string" },
        "totalCount": { "type": "integer", "minimum": 0 },
        "completedCount": { "type": "integer", "minimum": 0 },
        "incompleteCount": { "type": "integer", "minimum": 0 },
        "blockedCount": { "type": "integer", "minimum": 0 },
        "overdueCount": { "type": "integer", "minimum": 0 },
        "averageProgress": { "type": ["number", "null"] }
      }
    },
    "DatabaseActivityEntry": {
      "type": "object",
      "additionalProperties": false,
      "required": ["id", "workspaceId", "databaseId", "rowId", "eventType", "actorUserId", "actorDisplayName", "payload", "createdAt"],
      "properties": {
        "id": uuid,
        "workspaceId": uuid,
        "databaseId": uuid,
        "rowId": nullable_uuid,
        "eventType": { "type": "string" },
        "actorUserId": nullable_uuid,
        "actorDisplayName": { "type": ["string", "null"] },
        "payload": {},
        "createdAt": { "type": "string", "format": "date-time" }
      }
    },
    "DatabaseCsvDialect": csv_dialect_schema(),
    "DatabaseCsvDetectedColumn": {
      "type": "object",
      "additionalProperties": false,
      "required": ["index", "sourceHeader", "fieldName", "fieldType", "isTitle"],
      "properties": {
        "index": { "type": "integer", "minimum": 0 },
        "sourceHeader": { "type": "string" },
        "fieldName": { "type": "string" },
        "fieldType": { "$ref": "#/$defs/DatabaseFieldType" },
        "isTitle": { "type": "boolean" }
      }
    },
    "DatabaseCsvAppliedColumnMapping": {
      "type": "object",
      "additionalProperties": false,
      "required": ["sourceIndex", "importColumn", "sourceHeader", "fieldName", "fieldType", "isTitle"],
      "properties": {
        "sourceIndex": { "type": "integer", "minimum": 0 },
        "importColumn": { "type": "boolean" },
        "sourceHeader": { "type": "string" },
        "fieldName": { "type": "string" },
        "fieldType": { "$ref": "#/$defs/DatabaseFieldType" },
        "isTitle": { "type": "boolean" }
      }
    },
    "DatabaseCsvPreview": {
      "type": "object",
      "additionalProperties": false,
      "required": ["detectedDelimiter", "detectedDialect", "appliedDialect", "detectedColumns", "appliedMapping", "confidence", "inferredFields", "rowCount", "errors", "warnings", "workspaceTagDiagnostics"],
      "properties": {
        "detectedDelimiter": { "type": "string" },
        "detectedDialect": { "$ref": "#/$defs/DatabaseCsvDialect" },
        "appliedDialect": { "$ref": "#/$defs/DatabaseCsvDialect" },
        "detectedColumns": { "type": "array", "items": { "$ref": "#/$defs/DatabaseCsvDetectedColumn" } },
        "appliedMapping": { "type": "array", "items": { "$ref": "#/$defs/DatabaseCsvAppliedColumnMapping" } },
        "confidence": { "type": "string" },
        "inferredFields": { "type": "array", "items": { "$ref": "#/$defs/DatabaseField" } },
        "rowCount": { "type": "integer", "minimum": 0 },
        "errors": { "type": "array", "items": { "$ref": "#/$defs/DatabaseCsvDiagnostic" } },
        "warnings": { "type": "array", "items": { "$ref": "#/$defs/DatabaseCsvDiagnostic" } },
        "workspaceTagDiagnostics": { "type": "array", "items": { "$ref": "#/$defs/DatabaseWorkspaceTagImportDiagnostic" } }
      }
    },
    "DatabaseCsvImportResult": {
      "type": "object",
      "additionalProperties": false,
      "required": ["database", "createdFieldCount", "createdRowCount", "createdDocCount", "skippedRowCount", "failedRows", "errors", "warnings", "workspaceTagDiagnostics"],
      "properties": {
        "database": { "$ref": "#/$defs/DatabaseRecord" },
        "createdFieldCount": { "type": "integer", "minimum": 0 },
        "createdRowCount": { "type": "integer", "minimum": 0 },
        "createdDocCount": { "type": "integer", "minimum": 0 },
        "skippedRowCount": { "type": "integer", "minimum": 0 },
        "failedRows": { "type": "array", "items": { "$ref": "#/$defs/DatabaseBulkRowOutcome" } },
        "errors": { "type": "array", "items": { "$ref": "#/$defs/DatabaseCsvDiagnostic" } },
        "warnings": { "type": "array", "items": { "$ref": "#/$defs/DatabaseCsvDiagnostic" } },
        "workspaceTagDiagnostics": { "type": "array", "items": { "$ref": "#/$defs/DatabaseWorkspaceTagImportDiagnostic" } }
      }
    },
    "DatabaseStarterTemplateSummary": {
      "type": "object",
      "additionalProperties": false,
      "required": ["id", "version", "digest", "name", "nameKey", "description", "descriptionKey", "category", "profileKind", "defaultViewKinds", "sampleRowCount", "defaultVariant", "importMappings"],
      "properties": {
        "id": { "type": "string" },
        "version": { "type": "string" },
        "digest": { "type": "string" },
        "name": { "type": "string" },
        "nameKey": { "type": "string" },
        "description": { "type": "string" },
        "descriptionKey": { "type": "string" },
        "category": { "type": "string", "enum": ["database", "project"] },
        "profileKind": { "$ref": "#/$defs/DatabaseProfileKind" },
        "defaultViewKinds": { "type": "array", "items": { "$ref": "#/$defs/DatabaseViewKind" } },
        "sampleRowCount": { "type": "integer", "minimum": 0 },
        "defaultVariant": {
          "type": "object",
          "additionalProperties": false,
          "required": ["priority", "complexity", "structure"],
          "properties": {
            "priority": { "type": "string", "enum": ["threeStep", "fiveStep"] },
            "complexity": { "type": "string", "enum": ["threeStep", "fiveStep"] },
            "structure": { "type": "string", "enum": ["tasks_only", "phases", "milestones", "phases_and_milestones"] }
          }
        },
        "importMappings": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["key", "nameKey", "columnMappings"],
            "properties": {
              "key": { "type": "string" },
              "nameKey": { "type": "string" },
              "columnMappings": {
                "type": "array",
                "items": {
                  "type": "object",
                  "additionalProperties": false,
                  "required": ["sourceHeader", "fieldKey", "required"],
                  "properties": {
                    "sourceHeader": { "type": "string" },
                    "fieldKey": { "type": "string" },
                    "required": { "type": "boolean" }
                  }
                }
              }
            }
          }
        }
      }
    },
    "DatabaseTaskSummary": {
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "databaseId", "rowId", "projectTitle", "title", "descriptionPreview", "editRevision", "updatedAt", "deletedAt", "status", "assignees", "due", "priority", "canEdit", "hasAssignees", "hasDue", "hasPriority", "isSubtask", "hasDependencies", "blockers", "activeDocumentReviewRunId", "documentReviewRole"],
      "properties": {
        "workspaceId": uuid,
        "databaseId": uuid,
        "rowId": uuid,
        "projectTitle": { "type": "string" },
        "title": { "type": "string" },
        "descriptionPreview": { "type": ["string", "null"] },
        "editRevision": { "type": "integer", "minimum": 1 },
        "updatedAt": { "type": "string", "format": "date-time" },
        "deletedAt": { "type": ["string", "null"], "format": "date-time" },
        "status": { "anyOf": [{ "type": "null" }, { "$ref": "#/$defs/DatabaseStatusOption" }] },
        "assignees": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["id", "name"],
            "properties": {
              "id": uuid,
              "name": { "type": "string" }
            }
          }
        },
        "due": { "anyOf": [{ "type": "null" }, { "$ref": "#/$defs/DatabaseDateTimeValue" }] },
        "priority": { "anyOf": [{ "type": "null" }, { "$ref": "#/$defs/DatabaseSelectOption" }] },
        "canEdit": { "type": "boolean" },
        "hasAssignees": { "type": "boolean" },
        "hasDue": { "type": "boolean" },
        "hasPriority": { "type": "boolean" },
        "isSubtask": { "type": ["boolean", "null"] },
        "hasDependencies": { "type": ["boolean", "null"] },
        "activeDocumentReviewRunId": nullable_uuid,
        "documentReviewRole": { "type": ["string", "null"], "enum": ["review", "follow_up", null] },
        "blockers": {
          "anyOf": [
            { "type": "null" },
            {
              "type": "object",
              "additionalProperties": false,
              "required": ["available", "activeCount", "unresolvedCount", "diagnostics"],
              "properties": {
                "available": { "type": "boolean" },
                "activeCount": { "type": ["integer", "null"], "minimum": 0 },
                "unresolvedCount": { "type": ["integer", "null"], "minimum": 0 },
                "diagnostics": { "type": "array", "items": { "type": "string" } }
              }
            }
          ]
        }
      }
    },
    "DatabaseUnavailableProject": {
      "type": "object",
      "additionalProperties": false,
      "required": ["databaseId", "title", "reasonCode"],
      "properties": {
        "databaseId": uuid,
        "title": { "type": "string" },
        "reasonCode": { "type": "string" }
      }
    },
    "DatabaseTaskMoveSelection": {
      "type": "object",
      "additionalProperties": false,
      "required": ["rowId", "expectedEditRevision", "cellRevisions"],
      "properties": {
        "rowId": uuid,
        "expectedEditRevision": { "type": "integer", "minimum": 1 },
        "cellRevisions": { "type": "object", "propertyNames": { "format": "uuid" }, "additionalProperties": { "type": "integer", "minimum": 0 } }
      }
    },
    "DatabaseTaskMoveInput": {
      "type": "object",
      "additionalProperties": false,
      "required": ["sourceEditRevision", "targetEditRevision", "workspaceId", "sourceDatabaseId", "targetDatabaseId", "sourceSchemaRevision", "targetSchemaRevision", "selection", "phaseRowId", "milestoneRowId"],
      "properties": {
        "sourceEditRevision": { "type": "integer", "minimum": 1 },
        "targetEditRevision": { "type": "integer", "minimum": 1 },
        "workspaceId": uuid,
        "sourceDatabaseId": uuid,
        "targetDatabaseId": uuid,
        "sourceSchemaRevision": { "type": "integer", "minimum": 1 },
        "targetSchemaRevision": { "type": "integer", "minimum": 1 },
        "selection": { "type": "array", "items": { "$ref": "#/$defs/DatabaseTaskMoveSelection" } },
        "phaseRowId": nullable_uuid,
        "milestoneRowId": nullable_uuid
      }
    },
    "DatabaseTaskMovePreview": {
      "type": "object",
      "additionalProperties": false,
      "required": ["input", "eligible", "reasons", "requiredRelatedTasks", "boundaries", "allocatesDisplayIds"],
      "properties": {
        "input": { "$ref": "#/$defs/DatabaseTaskMoveInput" },
        "eligible": { "type": "boolean" },
        "reasons": { "type": "array", "items": { "type": "string" } },
        "requiredRelatedTasks": { "type": "array", "items": uuid },
        "boundaries": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["rowId", "fieldId", "relatedRowId", "inbound", "recoverableTrash"],
            "properties": {
              "rowId": uuid,
              "fieldId": uuid,
              "relatedRowId": uuid,
              "inbound": { "type": "boolean" },
              "recoverableTrash": { "type": "boolean" }
            }
          }
        },
        "allocatesDisplayIds": { "type": "boolean" }
      }
    },
    "DatabaseTaskMoveResult": {
      "type": "object",
      "additionalProperties": false,
      "required": ["sourceDatabaseId", "targetDatabaseId", "rows"],
      "properties": {
        "sourceDatabaseId": uuid,
        "targetDatabaseId": uuid,
        "rows": { "type": "array", "items": { "$ref": "#/$defs/DatabaseRowRecord" } }
      }
    },
    "TaskRecurrenceView": {
      "type": "object",
      "additionalProperties": false,
      "required": ["id", "workspaceId", "actorId", "currentMemberId", "revision", "generation", "lifecycle", "rule", "recipe", "pausedAt", "blockedReason", "next", "pending", "preservedNext", "effectiveAfter", "members"],
      "properties": {
        "id": uuid,
        "workspaceId": uuid,
        "actorId": nullable_uuid,
        "currentMemberId": nullable_uuid,
        "revision": { "type": "integer", "minimum": 1 },
        "generation": { "type": "integer", "minimum": 0 },
        "lifecycle": { "type": "string", "enum": ["active", "paused", "ended"] },
        "rule": {
          "type": "object",
          "additionalProperties": false,
          "required": ["mode", "zone", "interval", "frequency", "start", "end", "weekdays", "day", "lastDay", "month", "relativeUnit", "dateOnly"],
          "properties": {
            "mode": { "type": "string", "enum": ["fixed", "after_completion"] },
            "zone": { "type": "string" },
            "interval": { "type": "integer", "minimum": 1 },
            "frequency": { "type": ["string", "null"], "enum": ["daily", "weekly", "monthly", "yearly", null] },
            "start": { "anyOf": [{ "type": "null" }, recurrence_value_out] },
            "end": { "anyOf": [{ "type": "null" }, recurrence_value_out] },
            "weekdays": { "type": "array", "items": { "type": "string" } },
            "day": { "type": ["integer", "null"] },
            "lastDay": { "type": "boolean" },
            "month": { "type": ["integer", "null"] },
            "relativeUnit": { "type": ["string", "null"], "enum": ["days", "weeks", "months", null] },
            "dateOnly": { "type": "boolean" }
          }
        },
        "recipe": {
          "type": "object",
          "additionalProperties": false,
          "required": ["databaseId", "title", "description", "assignees", "priority"],
          "properties": {
            "databaseId": uuid,
            "title": { "type": "string" },
            "description": { "anyOf": [{ "type": "null" }, { "$ref": "#/$defs/DatabaseRichTextValue" }] },
            "assignees": { "type": "array", "items": uuid },
            "priority": { "type": ["string", "null"] }
          }
        },
        "pausedAt": { "type": ["string", "null"], "format": "date-time" },
        "blockedReason": { "type": ["string", "null"] },
        "next": { "anyOf": [{ "type": "null" }, recurrence_occurrence_out] },
        "pending": { "anyOf": [{ "type": "null" }, recurrence_occurrence_out] },
        "preservedNext": { "anyOf": [{ "type": "null" }, recurrence_member_out] },
        "effectiveAfter": { "anyOf": [{ "type": "null" }, recurrence_member_out] },
        "members": { "type": "array", "items": recurrence_member_out }
      }
    },
    "DatabaseRowReminder": {
      "type": "object",
      "additionalProperties": false,
      "required": ["id", "workspaceId", "databaseId", "rowId", "fieldId", "userId", "offsetMinutes", "triggerAt", "status", "scheduleRevision", "firedAt", "cancelledAt", "createdAt", "updatedAt"],
      "properties": {
        "id": uuid,
        "workspaceId": uuid,
        "databaseId": uuid,
        "rowId": uuid,
        "fieldId": uuid,
        "userId": uuid,
        "offsetMinutes": { "type": "integer", "minimum": 0 },
        "triggerAt": { "type": "string", "format": "date-time" },
        "status": { "type": "string", "enum": ["scheduled", "claimed", "fired", "cancelled"] },
        "scheduleRevision": { "type": "integer", "minimum": 1 },
        "firedAt": { "type": ["string", "null"], "format": "date-time" },
        "cancelledAt": { "type": ["string", "null"], "format": "date-time" },
        "createdAt": { "type": "string", "format": "date-time" },
        "updatedAt": { "type": "string", "format": "date-time" }
      }
    }
  })
}

pub(super) fn tools() -> Vec<Value> {
  let defs = local_defs();
  let uuid = uuid_schema();
  let nullable_uuid = nullable_uuid_schema();
  let idem = idempotency_key_schema();
  let pos_rev = positive_i64_schema();

  vec![
    // ── Read Tools (8) ───────────────────────────────────────────────────────
    json!({
      "name": "database_row_groups_list",
      "description": "Lists server-aggregated row groups and optional nested subgroups for a saved Database view.",
      "inputSchema": with_definitions(json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["database_id", "view_id"],
        "properties": {
          "database_id": uuid,
          "view_id": uuid,
          "search": { "type": ["string", "null"], "maxLength": 200 },
          "schedule_window": { "anyOf": [{ "type": "null" }, { "$ref": "#/$defs/DatabaseScheduleWindow" }] },
          "locale": { "type": ["string", "null"], "maxLength": 32 }
        }
      }), &defs)
    }),
    json!({
      "name": "database_progress_get",
      "description": "Reads server-computed Progress view summary counts (total, completed, incomplete, blocked, overdue, average progress, and per-group rollups).",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["database_id", "view_id"],
        "properties": {
          "database_id": uuid,
          "view_id": uuid
        }
      })
    }),
    json!({
      "name": "database_activity_list",
      "description": "Lists workspace-visible Database activity events (row, cell, bulk, import/export, and lifecycle events) with optional database, row, actor, event type, and date-range filters.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": uuid,
          "database_id": nullable_uuid,
          "row_id": nullable_uuid,
          "actor_user_id": nullable_uuid,
          "event_types": { "type": ["array", "null"], "maxItems": 32, "items": { "type": "string", "minLength": 1, "maxLength": 64 } },
          "from": { "type": ["string", "null"], "format": "date-time" },
          "to": { "type": ["string", "null"], "format": "date-time" },
          "offset": { "type": "integer", "minimum": 0, "default": 0 },
          "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 }
        }
      })
    }),
    json!({
      "name": "database_csv_import_preview",
      "description": "Previews RFC-4180 CSV dialect detection, inferred Database columns, row count, and diagnostics without creating a Database.",
      "inputSchema": with_definitions(json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "database_title"],
        "properties": {
          "workspace_id": uuid,
          "database_title": { "type": "string", "minLength": 1, "maxLength": 512 },
          "content_text": { "type": ["string", "null"], "description": "UTF-8 CSV text payload (supply either content_text or content_base64)." },
          "content_base64": { "type": ["string", "null"], "description": "Standard base64-encoded CSV payload (supply either content_text or content_base64)." },
          "options": { "anyOf": [{ "type": "null" }, csv_import_options_schema()] }
        }
      }), &defs)
    }),
    json!({
      "name": "database_starter_templates_list",
      "description": "Lists server-owned Database and Project starter template offerings and their default variant selections.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": [],
        "properties": {
          "workspace_id": nullable_uuid,
          "category": { "type": ["string", "null"], "enum": ["database", "project", null] }
        }
      })
    }),
    json!({
      "name": "workspace_tasks_list",
      "description": "Lists cross-project Workspace Tasks with scope, lifecycle, sort, project, assignee, status group, due preset, search, blocked-only, and cursor pagination.",
      "inputSchema": with_definitions(json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": uuid,
          "scope": { "type": ["string", "null"], "enum": ["mine", "all", "following", null] },
          "lifecycle": { "type": ["string", "null"], "enum": ["open", "closed", "all", "trash", null] },
          "sort": { "type": ["string", "null"], "enum": ["due", "priority", "project", "priority_project", "priorityProject", null] },
          "project_ids": { "type": ["array", "null"], "maxItems": 500, "items": uuid },
          "assignee_id": nullable_uuid,
          "status_group": { "anyOf": [{ "type": "null" }, { "$ref": "#/$defs/DatabaseStatusGroup" }] },
          "due": { "type": ["string", "null"], "enum": ["overdue", "today", "next_seven_days", "nextSevenDays", "unscheduled", null] },
          "search": { "type": ["string", "null"], "maxLength": 200 },
          "blocked_only": { "type": ["boolean", "null"], "default": false },
          "time_zone": { "type": ["string", "null"], "maxLength": 128, "default": "UTC" },
          "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 },
          "cursor": { "type": ["string", "null"], "maxLength": 32768 }
        }
      }), &defs)
    }),
    json!({
      "name": "task_recurrence_list",
      "description": "Lists native Task recurrence series in a workspace, or resolves one series by series_id or row_id.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": uuid,
          "series_id": nullable_uuid,
          "row_id": nullable_uuid,
          "after": nullable_uuid,
          "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
        }
      })
    }),
    json!({
      "name": "database_row_reminder_list",
      "description": "Lists the current user's personal reminders attached to a DateTime cell of a Database row.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["database_id", "row_id", "field_id"],
        "properties": {
          "database_id": uuid,
          "row_id": uuid,
          "field_id": uuid
        }
      })
    }),
    // ── Write Tools (18: 17 in database_phase6 + database_assistant_execute) ─
    json!({
      "name": "database_rows_bulk_update",
      "description": "Atomically applies typed cell updates or clears across up to 200 Database rows in a single transaction.",
      "inputSchema": with_definitions(json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["database_id", "patches", "idempotency_key"],
        "properties": {
          "database_id": uuid,
          "patches": {
            "type": "array",
            "minItems": 1,
            "maxItems": 200,
            "items": {
              "type": "object",
              "additionalProperties": false,
              "required": ["row_id", "cells"],
              "properties": {
                "row_id": uuid,
                "cells": {
                  "type": "array",
                  "minItems": 1,
                  "maxItems": 100,
                  "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["field_id"],
                    "properties": {
                      "field_id": uuid,
                      "value": { "anyOf": [{ "type": "null" }, { "$ref": "#/$defs/DatabaseCellValueData" }] },
                      "clear": { "type": "boolean" },
                      "expected_edit_revision": { "type": ["integer", "null"], "minimum": 0, "maximum": i64::MAX }
                    }
                  }
                }
              }
            }
          },
          "idempotency_key": idem
        }
      }), &defs)
    }),
    json!({
      "name": "database_rows_bulk_delete",
      "description": "Atomically soft-deletes up to 500 Database rows in one transaction.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["database_id", "row_ids", "idempotency_key"],
        "properties": {
          "database_id": uuid,
          "row_ids": { "type": "array", "minItems": 1, "maxItems": 500, "uniqueItems": true, "items": uuid },
          "expected_edit_revisions": { "type": ["object", "null"], "maxProperties": 500, "propertyNames": { "format": "uuid" }, "additionalProperties": pos_rev },
          "idempotency_key": idem
        }
      })
    }),
    json!({
      "name": "database_rows_bulk_restore",
      "description": "Atomically restores up to 500 soft-deleted Database rows in one transaction.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["database_id", "row_ids", "idempotency_key"],
        "properties": {
          "database_id": uuid,
          "row_ids": { "type": "array", "minItems": 1, "maxItems": 500, "uniqueItems": true, "items": uuid },
          "expected_edit_revisions": { "type": ["object", "null"], "maxProperties": 500, "propertyNames": { "format": "uuid" }, "additionalProperties": pos_rev },
          "idempotency_key": idem
        }
      })
    }),
    json!({
      "name": "database_row_reorder",
      "description": "Reorders a single Database row to a zero-based position or atomically rewrites positions for a batch of rows.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["database_id", "idempotency_key"],
        "properties": {
          "database_id": uuid,
          "row_id": nullable_uuid,
          "position": { "type": ["integer", "null"], "minimum": 0, "maximum": i32::MAX },
          "expected_edit_revision": { "type": ["integer", "null"], "minimum": 1, "maximum": i64::MAX },
          "positions": {
            "type": ["array", "null"],
            "minItems": 1,
            "maxItems": 500,
            "items": {
              "type": "object",
              "additionalProperties": false,
              "required": ["row_id", "position"],
              "properties": {
                "row_id": uuid,
                "position": { "type": "integer", "minimum": 0, "maximum": i32::MAX }
              }
            }
          },
          "expected_edit_revisions": { "type": ["object", "null"], "maxProperties": 500, "propertyNames": { "format": "uuid" }, "additionalProperties": pos_rev },
          "idempotency_key": idem
        }
      })
    }),
    json!({
      "name": "database_row_content_doc_manage",
      "description": "Creates an owned database_row body document, attaches or detaches an existing workspace document by external_id, or promotes an owned row document into a standalone content page. Requires both write:databases and write:docs.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["database_id", "row_id", "action", "expected_edit_revision", "idempotency_key"],
        "properties": {
          "database_id": uuid,
          "row_id": uuid,
          "action": { "type": "string", "enum": ["create", "attach", "detach", "promote"] },
          "external_id": { "type": ["string", "null"], "minLength": 1, "maxLength": 255, "description": "Required when action is 'attach'; omitted otherwise." },
          "expected_edit_revision": pos_rev,
          "idempotency_key": idem
        }
      })
    }),
    json!({
      "name": "database_csv_import",
      "description": "Imports an RFC-4180 CSV payload into a brand-new server-backed Database with optional dialect and column mapping overrides.",
      "inputSchema": with_definitions(json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "database_title", "idempotency_key"],
        "properties": {
          "workspace_id": uuid,
          "database_title": { "type": "string", "minLength": 1, "maxLength": 512 },
          "content_text": { "type": ["string", "null"] },
          "content_base64": { "type": ["string", "null"] },
          "options": { "anyOf": [{ "type": "null" }, csv_import_options_schema()] },
          "idempotency_key": idem
        }
      }), &defs)
    }),
    json!({
      "name": "database_create_from_template",
      "description": "Materializes a new Database or Project from a server-owned starter template catalog entry.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "template_id", "title", "idempotency_key"],
        "properties": {
          "workspace_id": uuid,
          "template_id": { "type": "string", "minLength": 1, "maxLength": 255 },
          "title": { "type": "string", "minLength": 1, "maxLength": 512 },
          "description": { "type": ["string", "null"], "maxLength": 65536 },
          "include_sample_rows": { "type": ["boolean", "null"], "default": false },
          "priority_preset": { "type": ["string", "null"], "enum": ["threeStep", "fiveStep", "three_step", "five_step", null] },
          "complexity_preset": { "type": ["string", "null"], "enum": ["threeStep", "fiveStep", "three_step", "five_step", null] },
          "structure_preset": { "type": ["string", "null"], "enum": ["tasks_only", "phases", "milestones", "phases_and_milestones", null] },
          "default_currency": { "type": ["string", "null"], "minLength": 3, "maxLength": 3 },
          "idempotency_key": idem
        }
      })
    }),
    json!({
      "name": "database_row_template_create",
      "description": "Binds a Template Registry entry as a reusable row template on a Database.",
      "inputSchema": with_definitions(json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["database_id", "template_id", "name", "idempotency_key"],
        "properties": {
          "database_id": uuid,
          "template_id": uuid,
          "name": { "type": "string", "minLength": 1, "maxLength": 255 },
          "description": { "type": ["string", "null"], "maxLength": 2000 },
          "row_kind": { "type": ["string", "null"], "enum": ["record", "task", "phase", "milestone", null] },
          "position": { "type": ["integer", "null"], "minimum": 0, "maximum": i32::MAX },
          "enabled": { "type": ["boolean", "null"], "default": true },
          "is_default": { "type": ["boolean", "null"], "default": false },
          "initial_cell_values": { "type": ["object", "null"], "propertyNames": { "format": "uuid" }, "additionalProperties": { "$ref": "#/$defs/DatabaseCellValueData" } },
          "idempotency_key": idem
        }
      }), &defs)
    }),
    json!({
      "name": "database_row_template_update",
      "description": "Updates a Database row template binding at its captured edit revision.",
      "inputSchema": with_definitions(json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["database_id", "row_template_id", "expected_edit_revision", "idempotency_key"],
        "properties": {
          "database_id": uuid,
          "row_template_id": uuid,
          "expected_edit_revision": pos_rev,
          "name": { "type": "string", "minLength": 1, "maxLength": 255 },
          "description": { "type": ["string", "null"], "maxLength": 2000 },
          "position": { "type": ["integer", "null"], "minimum": 0, "maximum": i32::MAX },
          "enabled": { "type": ["boolean", "null"] },
          "is_default": { "type": ["boolean", "null"] },
          "initial_cell_values": { "type": ["object", "null"], "propertyNames": { "format": "uuid" }, "additionalProperties": { "$ref": "#/$defs/DatabaseCellValueData" } },
          "idempotency_key": idem
        }
      }), &defs)
    }),
    json!({
      "name": "database_row_template_delete",
      "description": "Deletes a Database row template binding at its captured edit revision.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["database_id", "row_template_id", "expected_edit_revision", "idempotency_key"],
        "properties": {
          "database_id": uuid,
          "row_template_id": uuid,
          "expected_edit_revision": pos_rev,
          "idempotency_key": idem
        }
      })
    }),
    json!({
      "name": "workspace_task_create_from_source",
      "description": "Captures a native Workspace Task linked to an immutable document source origin (external_id, optional block_id and selection_anchor).",
      "inputSchema": with_definitions(json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "database_id", "request_id", "source_external_id", "title", "idempotency_key"],
        "properties": {
          "workspace_id": uuid,
          "database_id": uuid,
          "request_id": uuid,
          "source_external_id": { "type": "string", "minLength": 1, "maxLength": 255 },
          "block_id": { "type": ["string", "null"], "maxLength": 255 },
          "selection_anchor": { "type": ["string", "null"], "maxLength": 512 },
          "title": { "type": "string", "minLength": 1, "maxLength": 512 },
          "initial_cells": {
            "type": ["array", "null"],
            "maxItems": 100,
            "items": {
              "type": "object",
              "additionalProperties": false,
              "required": ["field_id", "value"],
              "properties": {
                "field_id": uuid,
                "value": { "$ref": "#/$defs/DatabaseCellValueData" }
              }
            }
          },
          "idempotency_key": idem
        }
      }), &defs)
    }),
    json!({
      "name": "workspace_task_move",
      "description": "Previews (when dry_run=true) or commits an explicit, revision-fenced move of up to 64 Tasks between managed Task containers in the same workspace.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": [
          "workspace_id",
          "source_database_id",
          "target_database_id",
          "source_edit_revision",
          "target_edit_revision",
          "source_schema_revision",
          "target_schema_revision",
          "selection",
          "idempotency_key"
        ],
        "properties": {
          "workspace_id": uuid,
          "source_database_id": uuid,
          "target_database_id": uuid,
          "source_edit_revision": pos_rev,
          "target_edit_revision": pos_rev,
          "source_schema_revision": pos_rev,
          "target_schema_revision": pos_rev,
          "selection": {
            "type": "array",
            "minItems": 1,
            "maxItems": 64,
            "items": {
              "type": "object",
              "additionalProperties": false,
              "required": ["row_id", "expected_edit_revision"],
              "properties": {
                "row_id": uuid,
                "expected_edit_revision": pos_rev,
                "cell_revisions": { "type": ["object", "null"], "propertyNames": { "format": "uuid" }, "additionalProperties": { "type": "integer", "minimum": 0, "maximum": i64::MAX } }
              }
            }
          },
          "phase_row_id": nullable_uuid,
          "milestone_row_id": nullable_uuid,
          "dry_run": { "type": ["boolean", "null"], "default": false },
          "idempotency_key": idem
        }
      })
    }),
    json!({
      "name": "project_create",
      "description": "Creates a new native Project Database from the server's default Project template with configurable priority, complexity, structure, and currency presets.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "title", "idempotency_key"],
        "properties": {
          "workspace_id": uuid,
          "title": { "type": "string", "minLength": 1, "maxLength": 512 },
          "description": { "type": ["string", "null"], "maxLength": 65536 },
          "priority_preset": { "type": ["string", "null"], "enum": ["threeStep", "fiveStep", "three_step", "five_step", null] },
          "complexity_preset": { "type": ["string", "null"], "enum": ["threeStep", "fiveStep", "three_step", "five_step", null] },
          "structure_preset": { "type": ["string", "null"], "enum": ["tasks_only", "phases", "milestones", "phases_and_milestones", null] },
          "default_currency": { "type": ["string", "null"], "minLength": 3, "maxLength": 3 },
          "idempotency_key": idem
        }
      })
    }),
    json!({
      "name": "task_recurrence_configure",
      "description": "Adopts an existing Task row into a new native Task recurrence series with fixed or after_completion scheduling.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "database_id", "row_id", "expected_row_revision", "expected_due_revision", "rule", "recipe", "idempotency_key"],
        "properties": {
          "workspace_id": uuid,
          "database_id": uuid,
          "row_id": uuid,
          "expected_row_revision": pos_rev,
          "expected_due_revision": { "type": "integer", "minimum": 0, "maximum": i64::MAX },
          "rule": recurrence_rule_input_schema(),
          "recipe": recurrence_recipe_input_schema(),
          "idempotency_key": idem
        }
      })
    }),
    json!({
      "name": "task_recurrence_control",
      "description": "Controls an existing Task recurrence series: pause, resume, skip a current member occurrence, or end the series.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "series_id", "expected_revision", "action", "idempotency_key"],
        "properties": {
          "workspace_id": uuid,
          "series_id": uuid,
          "expected_revision": pos_rev,
          "action": { "type": "string", "enum": ["pause", "resume", "skip", "end"] },
          "member_id": nullable_uuid,
          "expected_row_revision": { "type": ["integer", "null"], "minimum": 1, "maximum": i64::MAX },
          "expected_status_revision": { "type": ["integer", "null"], "minimum": 0, "maximum": i64::MAX },
          "idempotency_key": idem
        }
      })
    }),
    json!({
      "name": "database_row_reminder_set",
      "description": "Creates or updates a personal reminder for the authenticated user on a DateTime cell of a Database row.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["database_id", "row_id", "field_id", "offset_minutes", "idempotency_key"],
        "properties": {
          "database_id": uuid,
          "row_id": uuid,
          "field_id": uuid,
          "offset_minutes": { "type": "integer", "minimum": 0, "maximum": 525_600 },
          "idempotency_key": idem
        }
      })
    }),
    json!({
      "name": "database_row_reminder_delete",
      "description": "Cancels and removes one of the authenticated user's personal Database row reminders.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["database_id", "reminder_id", "idempotency_key"],
        "properties": {
          "database_id": uuid,
          "reminder_id": uuid,
          "idempotency_key": idem
        }
      })
    }),
    json!({
      "name": "database_assistant_execute",
      "description": "Executes a confirmed non-ProjectCreation assistant action: start (context_documents, document_review, task_handover, task_maintenance), decide (document_review), confirm_corrections (task_maintenance apply/decline), or configure (task_preparation).",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "assistant_kind", "action", "idempotency_key"],
        "properties": {
          "workspace_id": uuid,
          "assistant_kind": { "type": "string", "enum": ["document_review", "task_handover", "task_maintenance", "task_preparation", "context_documents"] },
          "action": { "type": "string", "enum": ["start", "decide", "confirm_corrections", "configure"] },
          "target": { "anyOf": [{ "type": "null" }, assistant_target_input_schema()] },
          "request_id": nullable_uuid,
          "run_id": nullable_uuid,
          "wait_id": { "type": ["string", "null"], "minLength": 1, "maxLength": 255 },
          "identity": { "anyOf": [{ "type": "null" }, assistant_identity_schema()] },
          "answers": { "anyOf": [{ "type": "null" }, assistant_answers_schema()] },
          "locale": { "type": ["string", "null"], "minLength": 2, "maxLength": 32 },
          "client_version": { "type": ["integer", "null"], "minimum": 1, "maximum": 4294967295u64 },
          "plan_digest": { "type": ["string", "null"], "pattern": "^[a-f0-9]{64}$" },
          "admission_confirmation": { "type": ["string", "null"], "pattern": "^[a-f0-9]{64}$" },
          "proposal_digest": { "type": ["string", "null"], "minLength": 1, "maxLength": 128 },
          "outcome": { "type": ["string", "null"], "enum": ["apply", "decline", null] },
          "decision": { "type": ["string", "null"], "enum": ["approve", "request_changes", null] },
          "reason": { "type": ["string", "null"], "maxLength": 65536 },
          "note": { "type": ["string", "null"], "maxLength": 8192 },
          "previous_review_run_id": nullable_uuid,
          "expected_document_revision": { "type": ["string", "null"], "minLength": 1, "maxLength": 256 },
          "expected_task_edit_revision": { "type": ["integer", "null"], "minimum": 0, "maximum": i64::MAX },
          "expected_status_edit_revision": { "type": ["integer", "null"], "minimum": 0, "maximum": i64::MAX },
          "rule_id": nullable_uuid,
          "expected_execution_revision": { "type": ["integer", "null"], "minimum": 0, "maximum": i64::MAX },
          "enabled": { "type": ["boolean", "null"] },
          "idempotency_key": idem
        }
      })
    }),
    json!({
      "name": "document_review_list",
      "description": "Lists formal document reviews in a workspace (filtered by role assigned_to_me/requested_by_me/all, lifecycle states, and search) or for a single document by workspace-local `external_id` (mutually exclusive with role/states/search and additionally requires `read:docs` scope plus live document Read). Read-only; `role=all` requires Workspace Manager+.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": uuid,
          "external_id": { "type": ["string", "null"], "minLength": 1, "maxLength": 256 },
          "role": { "type": ["string", "null"], "enum": ["assigned_to_me", "requested_by_me", "all", null] },
          "states": {
            "type": ["array", "null"],
            "maxItems": 16,
            "items": {
              "type": "string",
              "enum": ["pending", "approved", "changes_requested", "expired", "invalidated", "stopped", "failed"]
            }
          },
          "search": { "type": ["string", "null"], "maxLength": 256 },
          "limit": { "type": ["integer", "null"], "minimum": 1, "maximum": 100 },
          "offset": { "type": ["integer", "null"], "minimum": 0, "maximum": 100000 }
        }
      })
    }),
    json!({
      "name": "document_review_preflight",
      "description": "Runs read-only pre-flight diagnostics for requesting a formal document review on an existing document identified by workspace-local `external_id` (title, reviewer read/decide permissions, missing required metadata count, unresolved comment count, active review run, status schema capability, and suggested reviewer/deadline). Requires `read:docs` scope and document Read.",
      "inputSchema": json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id"],
        "properties": {
          "workspace_id": uuid,
          "external_id": { "type": "string", "minLength": 1, "maxLength": 256 },
          "reviewer_id": nullable_uuid
        }
      })
    }),
  ]
}

pub(super) fn output_schema(name: &str) -> Option<Value> {
  let defs = local_defs();
  let uuid = uuid_schema();
  let nullable_uuid = nullable_uuid_schema();

  let schema = match name {
    "database_row_groups_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["databaseId", "viewId", "groups"],
      "properties": {
        "databaseId": uuid,
        "viewId": uuid,
        "groups": { "type": "array", "items": { "$ref": "#/$defs/DatabaseRowGroupSummary" } }
      }
    }),
    "database_progress_get" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["databaseId", "progress"],
      "properties": {
        "databaseId": uuid,
        "progress": {
          "type": "object",
          "additionalProperties": false,
          "required": ["viewId", "progressFieldId", "groupFieldId", "totalCount", "completedCount", "incompleteCount", "blockedCount", "overdueCount", "averageProgress", "groups"],
          "properties": {
            "viewId": uuid,
            "progressFieldId": uuid,
            "groupFieldId": nullable_uuid,
            "totalCount": { "type": "integer", "minimum": 0 },
            "completedCount": { "type": "integer", "minimum": 0 },
            "incompleteCount": { "type": "integer", "minimum": 0 },
            "blockedCount": { "type": "integer", "minimum": 0 },
            "overdueCount": { "type": "integer", "minimum": 0 },
            "averageProgress": { "type": ["number", "null"] },
            "groups": { "type": "array", "items": { "$ref": "#/$defs/DatabaseProgressGroupSummary" } }
          }
        }
      }
    }),
    "database_activity_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "entries", "totalCount", "offset", "limit"],
      "properties": {
        "workspaceId": uuid,
        "entries": { "type": "array", "items": { "$ref": "#/$defs/DatabaseActivityEntry" } },
        "totalCount": { "type": "integer", "minimum": 0 },
        "offset": { "type": "integer", "minimum": 0 },
        "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
      }
    }),
    "database_csv_import_preview" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "preview"],
      "properties": {
        "workspaceId": uuid,
        "preview": { "$ref": "#/$defs/DatabaseCsvPreview" }
      }
    }),
    "database_starter_templates_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["templates"],
      "properties": {
        "templates": { "type": "array", "items": { "$ref": "#/$defs/DatabaseStarterTemplateSummary" } }
      }
    }),
    "workspace_tasks_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "defaultDestination", "tasks", "totalCount", "projectCount", "coverageComplete", "statusOptions", "unavailableProjects", "nextCursor"],
      "properties": {
        "workspaceId": uuid,
        "defaultDestination": {
          "anyOf": [
            { "type": "null" },
            {
              "type": "object",
              "additionalProperties": false,
              "required": ["databaseId", "title", "editRevision", "schemaRevision"],
              "properties": {
                "databaseId": uuid,
                "title": { "type": "string" },
                "editRevision": { "type": "integer", "minimum": 1 },
                "schemaRevision": { "type": "integer", "minimum": 1 }
              }
            }
          ]
        },
        "tasks": { "type": "array", "items": { "$ref": "#/$defs/DatabaseTaskSummary" } },
        "totalCount": { "type": "integer", "minimum": 0 },
        "projectCount": { "type": "integer", "minimum": 0 },
        "coverageComplete": { "type": "boolean" },
        "statusOptions": { "type": "array", "items": { "$ref": "#/$defs/DatabaseStatusOption" } },
        "unavailableProjects": { "type": "array", "items": { "$ref": "#/$defs/DatabaseUnavailableProject" } },
        "nextCursor": { "type": ["string", "null"] }
      }
    }),
    "task_recurrence_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "series"],
      "properties": {
        "workspaceId": uuid,
        "series": { "type": "array", "items": { "$ref": "#/$defs/TaskRecurrenceView" } }
      }
    }),
    "database_row_reminder_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["databaseId", "rowId", "fieldId", "reminders"],
      "properties": {
        "databaseId": uuid,
        "rowId": uuid,
        "fieldId": uuid,
        "reminders": { "type": "array", "items": { "$ref": "#/$defs/DatabaseRowReminder" } }
      }
    }),
    "database_rows_bulk_update" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["databaseId", "result"],
      "properties": {
        "databaseId": uuid,
        "result": { "$ref": "#/$defs/DatabaseBulkOperationResult" }
      }
    }),
    "database_rows_bulk_delete" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["databaseId", "deleted", "result"],
      "properties": {
        "databaseId": uuid,
        "deleted": { "type": "boolean", "const": true },
        "result": { "$ref": "#/$defs/DatabaseBulkOperationResult" }
      }
    }),
    "database_rows_bulk_restore" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["databaseId", "restored", "result"],
      "properties": {
        "databaseId": uuid,
        "restored": { "type": "boolean", "const": true },
        "result": { "$ref": "#/$defs/DatabaseBulkOperationResult" }
      }
    }),
    "database_row_reorder" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["databaseId", "row", "result"],
      "properties": {
        "databaseId": uuid,
        "row": { "anyOf": [{ "type": "null" }, { "$ref": "#/$defs/DatabaseRowRecord" }] },
        "result": { "anyOf": [{ "type": "null" }, { "$ref": "#/$defs/DatabaseBulkOperationResult" }] }
      }
    }),
    "database_row_content_doc_manage" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["databaseId", "rowId", "action", "contentExternalId", "ownsContentDoc", "row"],
      "properties": {
        "databaseId": uuid,
        "rowId": uuid,
        "action": { "type": "string", "enum": ["create", "attach", "detach", "promote"] },
        "contentExternalId": { "type": ["string", "null"] },
        "ownsContentDoc": { "type": "boolean" },
        "row": { "$ref": "#/$defs/DatabaseRowRecord" }
      }
    }),
    "database_csv_import" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "result"],
      "properties": {
        "workspaceId": uuid,
        "result": { "$ref": "#/$defs/DatabaseCsvImportResult" }
      }
    }),
    "database_create_from_template" | "project_create" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["database"],
      "properties": {
        "database": { "$ref": "#/$defs/DatabaseRecord" }
      }
    }),
    "database_row_template_create" | "database_row_template_update" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["databaseId", "binding"],
      "properties": {
        "databaseId": uuid,
        "binding": { "$ref": "#/$defs/DatabaseRowTemplateBinding" }
      }
    }),
    "database_row_template_delete" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["databaseId", "rowTemplateId", "deleted"],
      "properties": {
        "databaseId": uuid,
        "rowTemplateId": uuid,
        "deleted": { "type": "boolean", "const": true }
      }
    }),
    "workspace_task_create_from_source" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "databaseId", "rowId", "requestId", "editRevision", "replayed", "targetTrashed", "source", "row"],
      "properties": {
        "workspaceId": uuid,
        "databaseId": uuid,
        "rowId": uuid,
        "requestId": uuid,
        "editRevision": { "type": "integer", "minimum": 1 },
        "replayed": { "type": "boolean" },
        "targetTrashed": { "type": "boolean" },
        "source": {
          "type": "object",
          "additionalProperties": false,
          "required": ["sourceWorkspaceId", "externalId", "blockId", "selectionAnchor"],
          "properties": {
            "sourceWorkspaceId": uuid,
            "externalId": { "type": "string" },
            "blockId": { "type": ["string", "null"] },
            "selectionAnchor": { "type": ["string", "null"] }
          }
        },
        "row": { "anyOf": [{ "type": "null" }, { "$ref": "#/$defs/DatabaseRowRecord" }] }
      }
    }),
    "workspace_task_move" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["dryRun", "preview", "result"],
      "properties": {
        "dryRun": { "type": "boolean" },
        "preview": { "anyOf": [{ "type": "null" }, { "$ref": "#/$defs/DatabaseTaskMovePreview" }] },
        "result": { "anyOf": [{ "type": "null" }, { "$ref": "#/$defs/DatabaseTaskMoveResult" }] }
      }
    }),
    "task_recurrence_configure" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["series"],
      "properties": {
        "series": { "$ref": "#/$defs/TaskRecurrenceView" }
      }
    }),
    "task_recurrence_control" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["action", "series"],
      "properties": {
        "action": { "type": "string", "enum": ["pause", "resume", "skip", "end"] },
        "series": { "$ref": "#/$defs/TaskRecurrenceView" }
      }
    }),
    "database_row_reminder_set" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["reminder"],
      "properties": {
        "reminder": { "$ref": "#/$defs/DatabaseRowReminder" }
      }
    }),
    "database_row_reminder_delete" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["databaseId", "reminderId", "deleted"],
      "properties": {
        "databaseId": uuid,
        "reminderId": uuid,
        "deleted": { "type": "boolean", "const": true }
      }
    }),
    "database_assistant_execute" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["assistantKind", "action", "result"],
      "properties": {
        "assistantKind": { "type": "string", "enum": ["document_review", "task_handover", "task_maintenance", "task_preparation", "context_documents"] },
        "action": { "type": "string", "enum": ["start", "decide", "confirm_corrections", "configure"] },
        "result": { "anyOf": task_container_outcome_schemas() }
      }
    }),
    "document_review_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "activeReview", "items", "totalCount", "hasMore"],
      "properties": {
        "workspaceId": uuid,
        "activeReview": { "anyOf": [{ "type": "null" }, document_review_outcome_schema()] },
        "items": { "type": "array", "items": document_review_outcome_schema() },
        "totalCount": { "type": "integer", "minimum": 0 },
        "hasMore": { "type": "boolean" }
      }
    }),
    "document_review_preflight" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId", "documentTitle", "reviewerCanRead", "reviewerCanDecide",
        "missingRequiredMetadataCount", "unresolvedCommentCount", "activeReviewRunId",
        "activeStatusSchemaKey", "supportsAutoStatusTransition", "canCreateNamedVersion",
        "suggestedReviewerId", "suggestedDeadlineAt"
      ],
      "properties": {
        "workspaceId": uuid,
        "documentTitle": { "type": "string" },
        "reviewerCanRead": { "type": ["boolean", "null"] },
        "reviewerCanDecide": { "type": ["boolean", "null"] },
        "missingRequiredMetadataCount": { "type": "integer", "minimum": 0 },
        "unresolvedCommentCount": { "type": "integer", "minimum": 0 },
        "activeReviewRunId": nullable_uuid,
        "activeStatusSchemaKey": { "type": ["string", "null"] },
        "supportsAutoStatusTransition": { "type": "boolean" },
        "canCreateNamedVersion": { "type": "boolean" },
        "suggestedReviewerId": nullable_uuid,
        "suggestedDeadlineAt": { "type": ["string", "null"], "format": "date-time" }
      }
    }),
    _ => return None,
  };

  Some(with_definitions(schema, &defs))
}
