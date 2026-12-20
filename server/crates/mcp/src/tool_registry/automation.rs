// SPDX-License-Identifier: AGPL-3.0-or-later
//! Workspace Automation MCP tool definitions and strict output-schema
//! projections.
//!
//! Inventory list reads (`automation_list`, `automation_run_list`,
//! `automation_run_get`, `automation_dead_letter_list`) exclude trigger and
//! action payloads. Phase 6 (`MCP-FC-21`) adds `automation_get`,
//! `automation_create`, and `automation_disable` with strictly redacted webhook
//! secret/credential projections.

use serde_json::{Value, json};

fn object(properties: Value) -> Value {
  let required = properties
    .as_object()
    .expect("schema properties")
    .keys()
    .cloned()
    .collect::<Vec<_>>();
  json!({"type":"object","additionalProperties":false,"required":required,"properties":properties})
}

pub(super) fn definitions() -> Vec<Value> {
  let mut defs: Vec<Value> = [
    "automation_list",
    "automation_run_list",
    "automation_run_get",
    "automation_dead_letter_list",
  ]
  .into_iter()
  .map(|name| {
    let mut properties = if name == "automation_run_get" {
      json!({"run_id":{"type":"string","format":"uuid"}})
    } else {
      json!({"workspace_id":{"type":"string","format":"uuid"},"limit":{"type":"integer","minimum":1,"maximum":200,"default":50},"offset":{"type":"integer","minimum":0,"maximum":i64::MAX-200,"default":0}})
    };
    if name == "automation_run_list" {
      properties["automation_id"] = json!({"type":"string","format":"uuid"});
      properties["include_dead_letter"] = json!({"type":"boolean","default":false});
    }
    json!({"name":name,"description":"Read Workspace Automation inventory or run status with read:automations and current Workspace Read permission. Lists return explicit continuation; trigger/action content and raw errors are excluded.","inputSchema":{"type":"object","additionalProperties":false,"required":[if name=="automation_run_get" {"run_id"} else {"workspace_id"}],"properties":properties}})
  })
  .collect();

  defs.push(json!({
    "name": "automation_get",
    "description": "Reads one Workspace Automation rule including its trigger and strictly redacted action definitions (webhook signing secrets and embedded URL credentials are never returned). Requires `read:automations` scope and current Workspace Read permission.",
    "inputSchema": {
      "type": "object",
      "additionalProperties": false,
      "required": ["automation_id"],
      "properties": {
        "automation_id": { "type": "string", "format": "uuid" },
        "workspace_id": { "type": ["string", "null"], "format": "uuid", "description": "Optional workspace UUID guard; returns NOT_FOUND if the automation belongs to a different workspace." }
      }
    }
  }));

  defs.push(json!({
    "name": "automation_create",
    "description": "Creates a shared Workspace Automation rule in a workspace with its trigger and ordered actions. Webhook signing secrets are accepted on input and strictly redacted in every readback. Requires `write:automations` scope, current Workspace Manager role or higher, and `idempotency_key`.",
    "inputSchema": {
      "type": "object",
      "additionalProperties": false,
      "required": ["workspace_id", "name", "trigger", "actions", "idempotency_key"],
      "properties": {
        "workspace_id": { "type": "string", "format": "uuid" },
        "name": { "type": "string", "minLength": 1, "maxLength": 256 },
        "description": { "type": ["string", "null"], "maxLength": 2048 },
        "trigger": {
          "type": "object",
          "additionalProperties": false,
          "required": ["trigger_type", "database_id"],
          "properties": {
            "trigger_type": { "type": "string", "enum": ["row_created", "row_updated", "relation_changed", "status_select_changed"] },
            "database_id": { "type": "string", "format": "uuid" },
            "field_id": { "type": ["string", "null"], "format": "uuid" },
            "select_option_id": { "type": ["string", "null"], "maxLength": 256 }
          }
        },
        "actions": {
          "type": "array",
          "minItems": 1,
          "maxItems": 25,
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["config"],
            "properties": {
              "position": { "type": "integer", "minimum": 0, "maximum": 24 },
              "config": {
                "oneOf": [
                  {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["kind", "database_id"],
                    "properties": {
                      "kind": { "const": "create_row" },
                      "database_id": { "type": "string", "format": "uuid" },
                      "title_template": { "type": ["string", "null"], "maxLength": 512 },
                      "cells": {
                        "type": ["array", "null"],
                        "maxItems": 100,
                        "items": {
                          "type": "object",
                          "additionalProperties": false,
                          "required": ["field_id", "value"],
                          "properties": {
                            "field_id": { "type": "string", "format": "uuid" },
                            "value": { "type": "object", "description": "DatabaseCellValueData JSON: { kind, value }." }
                          }
                        }
                      }
                    }
                  },
                  {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["kind", "row_id", "field_id", "value"],
                    "properties": {
                      "kind": { "const": "update_cell" },
                      "row_id": { "type": "string", "format": "uuid" },
                      "field_id": { "type": "string", "format": "uuid" },
                      "value": { "type": "object", "description": "DatabaseCellValueData JSON: { kind, value }." }
                    }
                  },
                  {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["kind", "title_template"],
                    "properties": {
                      "kind": { "const": "create_linked_document" },
                      "title_template": { "type": "string", "minLength": 1, "maxLength": 512 },
                      "relation_field_id": { "type": ["string", "null"], "format": "uuid" }
                    }
                  },
                  {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["kind", "url"],
                    "properties": {
                      "kind": { "const": "notify_webhook" },
                      "url": { "type": "string", "minLength": 1, "maxLength": 2048 },
                      "secret_ref": { "type": ["string", "null"], "maxLength": 1024 }
                    }
                  }
                ]
              }
            }
          }
        },
        "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
      }
    }
  }));

  defs.push(json!({
    "name": "automation_disable",
    "description": "Disables a shared Workspace Automation rule so future database events do not trigger new runs. Requires `write:automations` scope, current Workspace Manager role or higher, and `idempotency_key`.",
    "inputSchema": {
      "type": "object",
      "additionalProperties": false,
      "required": ["automation_id", "idempotency_key"],
      "properties": {
        "automation_id": { "type": "string", "format": "uuid" },
        "workspace_id": { "type": ["string", "null"], "format": "uuid" },
        "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
      }
    }
  }));

  defs
}

pub(super) fn output_schema(name: &str) -> Option<Value> {
  let id = json!({"type":"string","format":"uuid"});
  let nullable_id = json!({"type":["string","null"],"format":"uuid"});
  let time = json!({"type":"string","format":"date-time"});
  let nullable_time = json!({"type":["string","null"],"format":"date-time"});
  let nullable_text = json!({"type":["string","null"]});
  let trigger =
    json!({"type":"string","enum":["row_created","row_updated","relation_changed","status_select_changed"]});
  let action_type =
    json!({"type":"string","enum":["create_row","update_cell","create_linked_document","notify_webhook"]});

  if matches!(name, "automation_get" | "automation_create" | "automation_disable") {
    let cell_value = object(json!({
      "kind": {"type":"string"},
      "value": {}
    }));
    let cell_view = object(json!({
      "fieldId": id,
      "value": cell_value
    }));
    let action_config = json!({
      "oneOf": [
        object(json!({
          "kind": {"const":"createRow"},
          "databaseId": id,
          "titleTemplate": nullable_text,
          "cells": {"type":"array","maxItems":100,"items":cell_view}
        })),
        object(json!({
          "kind": {"const":"updateCell"},
          "rowId": id,
          "fieldId": id,
          "value": cell_value
        })),
        object(json!({
          "kind": {"const":"createLinkedDocument"},
          "titleTemplate": {"type":"string"},
          "relationFieldId": nullable_id
        })),
        object(json!({
          "kind": {"const":"notifyWebhook"},
          "url": {"type":"string"},
          "hasSecret": {"type":"boolean"},
          "secretRef": {"type":["string","null"],"enum":["[REDACTED]",null]}
        }))
      ]
    });
    let action_view = object(json!({
      "position": {"type":"integer","minimum":0},
      "actionType": action_type,
      "config": action_config
    }));
    let trigger_view = object(json!({
      "triggerType": trigger,
      "databaseId": id,
      "fieldId": nullable_id,
      "selectOptionId": nullable_text
    }));
    let detail = object(json!({
      "id": id,
      "workspaceId": id,
      "name": {"type":"string"},
      "description": nullable_text,
      "status": {"type":"string","enum":["enabled","disabled"]},
      "trigger": trigger_view,
      "actions": {"type":"array","maxItems":25,"items":action_view},
      "createdBy": nullable_id,
      "updatedBy": nullable_id,
      "createdAt": time,
      "updatedAt": time
    }));
    return Some(object(json!({"automation": detail})));
  }

  let run = object(json!({"id":id,"automationId":nullable_id,"workspaceId":id,
    "origin":{"type":"string","enum":["rule","confirmed_request","document_review","task_handover","task_maintenance","workspace_setup"]},"requestId":nullable_id,"jobId":{"type":["string","null"]},"triggerType":{"oneOf":[trigger,{"type":"null"}]},
    "status":{"type":"string","enum":["queued","running","succeeded","failed","dead_letter","skipped"]},"attemptCount":{"type":"integer","minimum":0},
    "errorCode":{"type":["string","null"],"enum":[null,"MIX_AUTOMATION_NOT_FOUND","MIX_AUTOMATION_FORBIDDEN","MIX_AUTOMATION_TRIGGER_INVALID","MIX_AUTOMATION_ACTION_INVALID","MIX_AUTOMATION_RATE_LIMITED","MIX_AUTOMATION_IDEMPOTENCY_CONFLICT","MIX_AUTOMATION_WEBHOOK_FAILED","MIX_AUTOMATION_RUN_FAILED","MIX_AUTOMATION_RUN_NOT_RETRYABLE","MIX_AUTOMATION_INPUTS_UNAVAILABLE"]},
    "errorSummary":{"type":["string","null"],"maxLength":128},"deadLetter":{"type":"boolean"},"queuedAt":time,"startedAt":nullable_time,"finishedAt":nullable_time}));
  if name == "automation_run_get" {
    return Some(object(json!({"run":run})));
  }
  let (key, item) = if name == "automation_list" {
    (
      "automations",
      object(
        json!({"id":id,"workspaceId":id,"name":{"type":"string"},"status":{"type":"string","enum":["enabled","disabled"]},"triggerType":trigger,"databaseId":id,"fieldId":nullable_id,"actionTypes":{"type":"array","items":action_type},"createdBy":nullable_id,"updatedBy":nullable_id,"createdAt":time,"updatedAt":time}),
      ),
    )
  } else {
    ("runs", run)
  };
  let mut properties = json!({"offset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":200},"has_more":{"type":"boolean"},"next_offset":{"type":["integer","null"],"minimum":0}});
  properties[key] = json!({"type":"array","maxItems":200,"items":item});
  Some(object(properties))
}
