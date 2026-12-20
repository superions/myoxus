// SPDX-License-Identifier: AGPL-3.0-or-later
//! Calendar MCP tool definitions and strict output-schema projections.
//!
//! Shipped calendar tools (`calendar_events_list`, `calendar_conflicts_check`,
//! `calendar_event_create`, `calendar_event_update`, `calendar_event_delete`)
//! mirror `tools::calendar::event_json` and keep their existing wire
//! representation. Phase 6 (`MCP-FC-21`) adds optional recurrence input on
//! `calendar_event_create` plus 10 read/write tools covering event detail,
//! free/busy, RSVP, series/recurrence control, tags, ICS export/import, and
//! metadata-only calendar account listing.

use serde_json::{Value, json};

/// Strict JSON Schema for the optional `recurrence` property on
/// `calendar_event_create`. Matches `tools::calendar::parse_recurrence`.
#[allow(dead_code)]
pub(super) fn recurrence_input_schema() -> Value {
  let schedule_value = json!({
    "type": "object",
    "additionalProperties": false,
    "oneOf": [
      { "required": ["date"], "not": { "required": ["local_date_time"] } },
      { "required": ["local_date_time"], "not": { "required": ["date"] } }
    ],
    "properties": {
      "date": {
        "type": "string",
        "format": "date",
        "description": "Civil calendar date (YYYY-MM-DD) for all-day recurring events."
      },
      "local_date_time": {
        "type": "string",
        "description": "Civil local date-time (YYYY-MM-DDTHH:MM:SS) without timezone offset for timed recurring events."
      }
    }
  });
  json!({
    "oneOf": [
      { "type": "null" },
      {
        "type": "object",
        "additionalProperties": false,
        "required": ["frequency"],
        "description": "Optional native recurrence rule. When `start` is omitted, it is derived from `starts_at`, `all_day`, and `zone`.",
        "properties": {
          "frequency": {
            "type": "string",
            "enum": ["daily", "weekly", "monthly", "yearly"]
          },
          "interval": {
            "type": "integer",
            "minimum": 1,
            "maximum": 1000,
            "default": 1
          },
          "zone": {
            "type": "string",
            "minLength": 1,
            "maxLength": 128,
            "default": "UTC",
            "description": "IANA timezone identifier (e.g. 'UTC', 'Europe/Berlin')."
          },
          "start": { "oneOf": [{ "type": "null" }, schedule_value] },
          "end": { "oneOf": [{ "type": "null" }, schedule_value] },
          "weekdays": {
            "type": ["array", "null"],
            "minItems": 1,
            "maxItems": 7,
            "uniqueItems": true,
            "items": {
              "type": "string",
              "enum": ["monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday"]
            },
            "description": "Required non-empty weekday list when frequency is 'weekly'."
          },
          "day": {
            "type": ["integer", "null"],
            "minimum": 1,
            "maximum": 31,
            "description": "Day of month (1..=31) for 'monthly' (mutually exclusive with last_day=true) or 'yearly'."
          },
          "last_day": {
            "type": "boolean",
            "default": false,
            "description": "When true with frequency='monthly', schedules on the last day of each month."
          },
          "month": {
            "type": ["integer", "null"],
            "minimum": 1,
            "maximum": 12,
            "description": "Calendar month (1..=12), required when frequency is 'yearly'."
          }
        }
      }
    ]
  })
}

/// Phase 6 (`MCP-FC-21`) calendar tool definitions.
#[allow(dead_code)]
pub(super) fn tools() -> Vec<Value> {
  vec![
    json!({
      "name": "calendar_event_get",
      "description": "Reads full details for one calendar event in a workspace, including participants, reminders, recurrence timing, and optionally expanded occurrences within a bounded window (<= 93 days). Requires `read:calendar` scope and workspace SettingsRead permission.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "event_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "event_id": { "type": "string", "format": "uuid" },
          "include_instances": { "type": "boolean", "default": false },
          "instances_from": { "type": ["string", "null"], "format": "date-time", "description": "Required when include_instances is true; RFC 3339 timestamp with offset." },
          "instances_to": { "type": ["string", "null"], "format": "date-time", "description": "Required when include_instances is true; RFC 3339 timestamp with offset." }
        }
      }
    }),
    json!({
      "name": "calendar_free_busy",
      "description": "Computes busy intervals across a bounded workspace time window (<= 93 days), optionally projected per requested user UUID (up to 100 users). Requires `read:calendar` scope and workspace SettingsRead permission.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "from", "to"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "from": { "type": "string", "format": "date-time" },
          "to": { "type": "string", "format": "date-time" },
          "user_ids": {
            "type": ["array", "null"],
            "maxItems": 100,
            "items": { "type": "string", "format": "uuid" }
          }
        }
      }
    }),
    json!({
      "name": "calendar_event_rsvp_update",
      "description": "Updates the authenticated caller's RSVP status on a workspace-native calendar event where the caller is a participant. External calendar events are strictly read-only. Requires `write:calendar` scope, workspace Read permission, and `idempotency_key`.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "event_id", "status", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "event_id": { "type": "string", "format": "uuid" },
          "status": { "type": "string", "enum": ["accepted", "declined", "tentative", "needs_action"] },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
        }
      }
    }),
    json!({
      "name": "calendar_series_list",
      "description": "Lists recurring calendar master series in a workspace along with their canonical recurrence definitions, lifecycle states, and optimistic revisions. Requires `read:calendar` scope and workspace SettingsRead permission.",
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
      "name": "calendar_recurrence_control",
      "description": "Pauses, resumes, or ends a workspace-native recurring calendar series with optimistic revision checking (`expected_revision`). External events are strictly read-only. Requires `write:calendar` scope, workspace CreateDoc permission, and `idempotency_key`.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "event_id", "expected_revision", "action", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "event_id": { "type": "string", "format": "uuid" },
          "expected_revision": { "type": "integer", "minimum": 1 },
          "action": { "type": "string", "enum": ["pause", "resume", "end"] },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
        }
      }
    }),
    json!({
      "name": "calendar_event_tags_list",
      "description": "Lists all calendar event tags defined for a workspace. Requires `read:calendar` scope and workspace SettingsRead permission.",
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
      "name": "calendar_event_tag_manage",
      "description": "Creates, updates, or deletes a workspace calendar event tag. Requires `write:calendar` scope, workspace SettingsUpdate permission, and `idempotency_key`.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "action", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "action": { "type": "string", "enum": ["create", "update", "delete"] },
          "tag_id": { "type": ["string", "null"], "format": "uuid", "description": "Required for 'update' and 'delete'; forbidden for 'create'." },
          "name": { "type": ["string", "null"], "minLength": 1, "maxLength": 128, "description": "Required for 'create', optional for 'update', forbidden for 'delete'." },
          "color": { "type": ["string", "null"], "minLength": 1, "maxLength": 32, "description": "Required for 'create', optional for 'update', forbidden for 'delete'." },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
        }
      }
    }),
    json!({
      "name": "calendar_ics_export",
      "description": "Exports workspace calendar events within a bounded time window (<= 366 days) as an RFC 5545 VCALENDAR (ICS) string. Requires `read:calendar` scope and workspace SettingsRead permission.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "from", "to"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "from": { "type": "string", "format": "date-time" },
          "to": { "type": "string", "format": "date-time" }
        }
      }
    }),
    json!({
      "name": "calendar_ics_import",
      "description": "Imports VEVENT entries from an RFC 5545 VCALENDAR (ICS) payload (up to 5 MiB and 500 events) as workspace-native calendar events. Requires `write:calendar` scope, workspace SettingsUpdate permission, and `idempotency_key`.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "ics_body", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "ics_body": { "type": "string", "minLength": 1, "maxLength": 5242880 },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
        }
      }
    }),
    json!({
      "name": "calendar_accounts_list",
      "description": "Lists strictly metadata-only summaries of the authenticated caller's own linked external calendar accounts (provider, display name, status, enabled state, sync timestamps). Never returns passwords, OAuth tokens, sync tokens, webhook channels, or raw provider configuration. Requires `read:calendar` scope.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "properties": {}
      }
    }),
  ]
}

pub(super) fn output_schema(name: &str) -> Option<Value> {
  let uuid = json!({"type":"string","format":"uuid"});
  let timestamp = json!({"type":"string","format":"date-time"});
  let nullable_uuid = json!({"oneOf":[{"type":"null"},uuid]});
  let nullable_timestamp = json!({"oneOf":[{"type":"null"},timestamp]});
  let nullable_text = json!({"type":["string","null"]});
  let event = json!({
    "type":"object","additionalProperties":false,
    "required":["id","origin","workspaceId","startsAt","endsAt","title","description","location","allDay","allMembers","tagId","sourceExternalId","recurrenceParentId","updatedAt"],
    "properties":{
      "id":uuid,"origin":{"type":"string","enum":["native","external"]},
      "workspaceId":nullable_uuid,"startsAt":timestamp,"endsAt":timestamp,
      "title":nullable_text,"description":nullable_text,"location":nullable_text,
      "allDay":{"type":"boolean"},"allMembers":{"type":"boolean"},
      "tagId":nullable_uuid,"sourceExternalId":nullable_text,
      "recurrenceParentId":nullable_uuid,"updatedAt":timestamp
    }
  });
  let native_event = {
    let mut native = event.clone();
    native["properties"]["origin"] = json!({"type":"string","const":"native"});
    native["properties"]["workspaceId"] = uuid.clone();
    native
  };
  let participant = json!({
    "type":"object","additionalProperties":false,
    "required":["id","userId","email","displayName","responseStatus","isOrganizer"],
    "properties":{
      "id":uuid,"userId":nullable_uuid,"email":{"type":"string"},
      "displayName":nullable_text,"responseStatus":{"type":"string"},
      "isOrganizer":{"type":"boolean"}
    }
  });
  let reminder = json!({
    "type":"object","additionalProperties":false,
    "required":["id","channel","minutesBefore","scheduledFor","deliveredAt"],
    "properties":{
      "id":uuid,"channel":{"type":"string"},
      "minutesBefore":{"type":"integer","minimum":0},
      "scheduledFor":timestamp,"deliveredAt":nullable_timestamp
    }
  });
  let instance = json!({
    "type":"object","additionalProperties":false,
    "required":["id","eventId","instanceStart","instanceEnd","isOverride","isCancelled","title","description","location"],
    "properties":{
      "id":uuid,"eventId":uuid,"instanceStart":timestamp,"instanceEnd":timestamp,
      "isOverride":{"type":"boolean"},"isCancelled":{"type":"boolean"},
      "title":nullable_text,"description":nullable_text,"location":nullable_text
    }
  });
  let schedule_value = json!({
    "type":"object","additionalProperties":false,
    "required":["date","localDateTime"],
    "properties":{
      "date":{"type":["string","null"],"format":"date"},
      "localDateTime":nullable_text
    }
  });
  let recurrence_rule = json!({
    "type":"object","additionalProperties":false,
    "required":["frequency","interval","zone","dateOnly","start","end","weekdays","day","lastDay","month"],
    "properties":{
      "frequency":{"type":"string","enum":["daily","weekly","monthly","yearly"]},
      "interval":{"type":"integer","minimum":1},
      "zone":{"type":"string"},
      "dateOnly":{"type":"boolean"},
      "start":schedule_value,
      "end":{"oneOf":[{"type":"null"},schedule_value]},
      "weekdays":{"type":"array","maxItems":7,"items":{"type":"string","enum":["monday","tuesday","wednesday","thursday","friday","saturday","sunday"]}},
      "day":{"type":["integer","null"],"minimum":1,"maximum":31},
      "lastDay":{"type":"boolean"},
      "month":{"type":["integer","null"],"minimum":1,"maximum":12}
    }
  });
  let recurrence = json!({
    "type":"object","additionalProperties":false,
    "required":["id","revision","zone","lifecycle","endsBefore","pausedAt","readOnly","rule","sourceRrule","unsupportedReason"],
    "properties":{
      "id":uuid,
      "revision":{"type":"integer","minimum":1},
      "zone":{"type":"string"},
      "lifecycle":{"type":"string","enum":["active","paused","ended"]},
      "endsBefore":nullable_timestamp,
      "pausedAt":nullable_timestamp,
      "readOnly":{"type":"boolean"},
      "rule":{"oneOf":[{"type":"null"},recurrence_rule]},
      "sourceRrule":nullable_text,
      "unsupportedReason":nullable_text
    }
  });
  let nullable_recurrence = json!({"oneOf":[{"type":"null"},recurrence]});
  let tag = json!({
    "type":"object","additionalProperties":false,
    "required":["id","workspaceId","name","color","createdAt","updatedAt"],
    "properties":{
      "id":uuid,"workspaceId":uuid,"name":{"type":"string"},"color":{"type":"string"},
      "createdAt":timestamp,"updatedAt":timestamp
    }
  });
  let busy_period = json!({
    "type":"object","additionalProperties":false,
    "required":["start","end"],
    "properties":{"start":timestamp,"end":timestamp}
  });

  match name {
    "calendar_event_create" | "calendar_event_update" => Some(native_event),
    "calendar_event_delete" => Some(json!({
      "type":"object","additionalProperties":false,"required":["deleted","id"],
      "properties":{"deleted":{"type":"boolean","const":true},"id":uuid}
    })),
    "calendar_events_list" | "calendar_conflicts_check" => {
      let (key, item) = if name == "calendar_events_list" {
        ("events", event)
      } else {
        (
          "conflicts",
          json!({
            "type":"object","additionalProperties":false,
            "required":["eventId","startsAt","endsAt","title"],
            "properties":{"eventId":uuid,"startsAt":timestamp,"endsAt":timestamp,"title":nullable_text}
          }),
        )
      };
      Some(json!({
        "type":"object","additionalProperties":false,
        "required":["workspaceId","from","to",key],
        "properties":{"workspaceId":uuid,"from":timestamp,"to":timestamp,(key):{"type":"array","maxItems":500,"items":item}}
      }))
    }
    "calendar_event_get" => Some(json!({
      "type":"object","additionalProperties":false,
      "required":[
        "id","origin","workspaceId","startsAt","endsAt","title","description","descriptionDelta",
        "location","allDay","allMembers","tagId","sourceExternalId","recurrenceParentId",
        "recurrenceId","updatedAt","participants","reminders","recurrence","instances"
      ],
      "properties":{
        "id":uuid,"origin":{"type":"string","enum":["native","external"]},
        "workspaceId":uuid,"startsAt":timestamp,"endsAt":timestamp,
        "title":nullable_text,"description":nullable_text,
        "descriptionDelta":{"type":["object","array","null"]},
        "location":nullable_text,"allDay":{"type":"boolean"},"allMembers":{"type":"boolean"},
        "tagId":nullable_uuid,"sourceExternalId":nullable_text,
        "recurrenceParentId":nullable_uuid,"recurrenceId":nullable_timestamp,
        "updatedAt":timestamp,
        "participants":{"type":"array","items":participant},
        "reminders":{"type":"array","items":reminder},
        "recurrence":nullable_recurrence,
        "instances":{"type":"array","maxItems":500,"items":instance}
      }
    })),
    "calendar_free_busy" => Some(json!({
      "type":"object","additionalProperties":false,
      "required":["workspaceId","from","to","busyPeriods","users"],
      "properties":{
        "workspaceId":uuid,"from":timestamp,"to":timestamp,
        "busyPeriods":{"type":"array","maxItems":500,"items":busy_period},
        "users":{
          "type":"array","maxItems":100,
          "items":{
            "type":"object","additionalProperties":false,
            "required":["userId","busyPeriods"],
            "properties":{
              "userId":uuid,
              "busyPeriods":{"type":"array","maxItems":500,"items":busy_period}
            }
          }
        }
      }
    })),
    "calendar_event_rsvp_update" => Some(json!({
      "type":"object","additionalProperties":false,
      "required":["eventId","workspaceId","userId","status","responseStatus","updatedAt","participants"],
      "properties":{
        "eventId":uuid,"workspaceId":uuid,"userId":uuid,
        "status":{"type":"string","enum":["accepted","declined","tentative","needs_action"]},
        "responseStatus":{"type":"string","enum":["ACCEPTED","DECLINED","TENTATIVE","NEEDS-ACTION"]},
        "updatedAt":timestamp,
        "participants":{"type":"array","items":participant}
      }
    })),
    "calendar_series_list" => Some(json!({
      "type":"object","additionalProperties":false,
      "required":["workspaceId","series"],
      "properties":{
        "workspaceId":uuid,
        "series":{
          "type":"array","maxItems":500,
          "items":{
            "type":"object","additionalProperties":false,
            "required":[
              "id","origin","workspaceId","startsAt","endsAt","title","description",
              "location","allDay","allMembers","tagId","sourceExternalId","updatedAt","recurrence"
            ],
            "properties":{
              "id":uuid,"origin":{"type":"string","enum":["native","external"]},
              "workspaceId":uuid,"startsAt":timestamp,"endsAt":timestamp,
              "title":nullable_text,"description":nullable_text,"location":nullable_text,
              "allDay":{"type":"boolean"},"allMembers":{"type":"boolean"},
              "tagId":nullable_uuid,"sourceExternalId":nullable_text,
              "updatedAt":timestamp,"recurrence":nullable_recurrence
            }
          }
        }
      }
    })),
    "calendar_recurrence_control" => Some(json!({
      "type":"object","additionalProperties":false,
      "required":["workspaceId","eventId","action","event","recurrence"],
      "properties":{
        "workspaceId":uuid,"eventId":uuid,
        "action":{"type":"string","enum":["pause","resume","end"]},
        "event":native_event,
        "recurrence":nullable_recurrence
      }
    })),
    "calendar_event_tags_list" => Some(json!({
      "type":"object","additionalProperties":false,
      "required":["workspaceId","tags"],
      "properties":{
        "workspaceId":uuid,
        "tags":{"type":"array","maxItems":500,"items":tag}
      }
    })),
    "calendar_event_tag_manage" => Some(json!({
      "type":"object","additionalProperties":false,
      "required":["workspaceId","action","tagId","deleted","tag"],
      "properties":{
        "workspaceId":uuid,
        "action":{"type":"string","enum":["create","update","delete"]},
        "tagId":uuid,
        "deleted":{"type":"boolean"},
        "tag":{"oneOf":[{"type":"null"},tag]}
      }
    })),
    "calendar_ics_export" => Some(json!({
      "type":"object","additionalProperties":false,
      "required":["workspaceId","from","to","eventCount","byteSize","ics"],
      "properties":{
        "workspaceId":uuid,"from":timestamp,"to":timestamp,
        "eventCount":{"type":"integer","minimum":0},
        "byteSize":{"type":"integer","minimum":0},
        "ics":{"type":"string"}
      }
    })),
    "calendar_ics_import" => Some(json!({
      "type":"object","additionalProperties":false,
      "required":["workspaceId","importedCount","skippedCount","importedEventIds","errors"],
      "properties":{
        "workspaceId":uuid,
        "importedCount":{"type":"integer","minimum":0},
        "skippedCount":{"type":"integer","minimum":0},
        "importedEventIds":{"type":"array","maxItems":500,"items":uuid},
        "errors":{"type":"array","items":{"type":"string"}}
      }
    })),
    "calendar_accounts_list" => Some(json!({
      "type":"object","additionalProperties":false,
      "required":["accounts"],
      "properties":{
        "accounts":{
          "type":"array",
          "items":{
            "type":"object","additionalProperties":false,
            "required":[
              "id","provider","providerAccountId","displayName","email","status",
              "enabled","hasError","refreshIntervalMinutes","expiresAt","lastSyncAt",
              "calendarsCount","createdAt","updatedAt","calendars"
            ],
            "properties":{
              "id":uuid,
              "provider":{"type":"string","enum":["google","caldav"]},
              "providerAccountId":{"type":"string"},
              "displayName":nullable_text,
              "email":nullable_text,
              "status":{"type":"string"},
              "enabled":{"type":"boolean"},
              "hasError":{"type":"boolean"},
              "refreshIntervalMinutes":{"type":"integer","minimum":1,"maximum":1440},
              "expiresAt":nullable_timestamp,
              "lastSyncAt":nullable_timestamp,
              "calendarsCount":{"type":"integer","minimum":0},
              "createdAt":timestamp,
              "updatedAt":timestamp,
              "calendars":{
                "type":"array",
                "items":{
                  "type":"object","additionalProperties":false,
                  "required":["id","externalCalendarId","enabled","lastSyncAt"],
                  "properties":{
                    "id":uuid,
                    "externalCalendarId":{"type":"string"},
                    "enabled":{"type":"boolean"},
                    "lastSyncAt":timestamp
                  }
                }
              }
            }
          }
        }
      }
    })),
    _ => None,
  }
}
