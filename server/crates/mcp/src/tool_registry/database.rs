// SPDX-License-Identifier: AGPL-3.0-or-later
//! Database output contracts mirror the existing serde DTOs and tool wrappers.
//!
//! Keep UUID-keyed maps dynamic and `serde_json::Value` slots JSON-shaped.
//! Schema changes must be checked against actual tool results, not sample-based
//! inference. Only reachable definitions travel with each discovery entry.

use serde_json::{Map, Value};
use std::{collections::BTreeSet, sync::OnceLock};

fn contracts() -> &'static Value {
  static CONTRACTS: OnceLock<Value> = OnceLock::new();
  CONTRACTS.get_or_init(|| {
    serde_json::from_str(include_str!("database-contracts.json")).expect("valid Database output contracts")
  })
}

pub(super) fn output_schema(name: &str) -> Option<Value> {
  if matches!(name, "database_assistant_status" | "database_assistant_stop") {
    return Some(with_definitions(assistant_setup_output_schema(), &contracts()["$defs"]));
  }
  if matches!(name, "database_assistants_list" | "database_assistant_prepare") {
    return Some(with_definitions(assistant_output_schema(name), &contracts()["$defs"]));
  }
  let contracts = contracts();
  Some(with_definitions(
    match name {
      "database_create" => serde_json::json!({
        "type":"object","additionalProperties":false,"required":["database"],
        "properties":{"database":{"$ref":"#/$defs/DatabaseRecord"},"initialViewId":{"type":"string","format":"uuid"}}
      }),
      "database_get" | "database_update" | "database_trash" | "database_restore" => {
        serde_json::json!({
          "type":"object","additionalProperties":false,"required":["database"],
          "properties":{"database":{"$ref":"#/$defs/DatabaseRecord"}}
        })
      }
      "database_view_get" => serde_json::json!({"type":"object","additionalProperties":false,
        "required":["databaseId","view","effectiveSort","effectiveFilterTree","searchText","effectiveFieldWidths","canEditShared"],
        "properties":{"databaseId":{"type":"string","format":"uuid"},"view":{"$ref":"#/$defs/DatabaseView"},
          "effectiveSort":{"type":"array","items":{"$ref":"#/$defs/DatabaseSortRule"}},
          "effectiveFilterTree":{"anyOf":[{"type":"null"},{"$ref":"#/$defs/DatabaseFilterGroup"}]},
          "searchText":{"type":"string"},"effectiveFieldWidths":{"type":"object","propertyNames":{"format":"uuid"},"additionalProperties":{"type":"integer"}},"canEditShared":{"type":"boolean"}}}),
      "database_view_create" | "database_view_update" => {
        serde_json::json!({"type":"object","additionalProperties":false,"required":["databaseId","view"],"properties":{"databaseId":{"type":"string","format":"uuid"},"view":{"$ref":"#/$defs/DatabaseView"}}})
      }
      "database_view_delete" => {
        serde_json::json!({"type":"object","additionalProperties":false,"required":["databaseId","viewId","deleted"],"properties":{"databaseId":{"type":"string","format":"uuid"},"viewId":{"type":"string","format":"uuid"},"deleted":{"type":"boolean","const":true}}})
      }
      "database_view_reorder" => {
        serde_json::json!({"type":"object","additionalProperties":false,"required":["databaseId","views"],"properties":{"databaseId":{"type":"string","format":"uuid"},"views":{"type":"array","maxItems":200,"items":{"$ref":"#/$defs/DatabaseView"}}}})
      }
      "database_field_create" | "database_field_update" => {
        serde_json::json!({"type":"object","additionalProperties":false,"required":["databaseId","field"],"properties":{"databaseId":{"type":"string","format":"uuid"},"field":{"$ref":"#/$defs/DatabaseField"}}})
      }
      "database_field_delete" => {
        serde_json::json!({"type":"object","additionalProperties":false,"required":["databaseId","fieldId","deleted"],"properties":{"databaseId":{"type":"string","format":"uuid"},"fieldId":{"type":"string","format":"uuid"},"deleted":{"type":"boolean","const":true}}})
      }
      "database_field_reorder" => {
        serde_json::json!({"type":"object","additionalProperties":false,"required":["databaseId","fields"],"properties":{"databaseId":{"type":"string","format":"uuid"},"fields":{"type":"array","maxItems":200,"items":{"$ref":"#/$defs/DatabaseField"}}}})
      }
      "database_delete_permanently" => serde_json::json!({
        "type":"object","additionalProperties":false,"required":["databaseId","workspaceId","createdBy","deleted"],
        "properties":{"databaseId":{"type":"string","format":"uuid"},"workspaceId":{"type":"string","format":"uuid"},
          "createdBy":{"type":["string","null"],"format":"uuid"},"deleted":{"type":"boolean","const":true}}
      }),
      _ => contracts["tools"].get(name)?.clone(),
    },
    &contracts["$defs"],
  ))
}

/// Attach reachable local DTO definitions. Other projections reuse the already
/// described Database cell variants instead of maintaining a second definition.
pub(super) fn with_definitions(mut schema: Value, local_definitions: &Value) -> Value {
  let mut pending = BTreeSet::new();
  collect_references(&schema, &mut pending);
  let mut definitions = Map::new();
  while let Some(name) = pending.pop_first() {
    if definitions.contains_key(&name) {
      continue;
    }
    let definition = local_definitions
      .get(&name)
      .or_else(|| contracts()["$defs"].get(&name))
      .expect("declared Database DTO reference")
      .clone();
    collect_references(&definition, &mut pending);
    definitions.insert(name, definition);
  }
  if !definitions.is_empty() {
    schema["$defs"] = Value::Object(definitions);
  }
  schema
}

fn collect_references(value: &Value, names: &mut BTreeSet<String>) {
  match value {
    Value::Object(object) => {
      if let Some(reference) = object.get("$ref").and_then(Value::as_str) {
        names.insert(
          reference
            .strip_prefix("#/$defs/")
            .expect("local DTO reference")
            .to_owned(),
        );
      }
      for value in object.values() {
        collect_references(value, names);
      }
    }
    Value::Array(values) => {
      for value in values {
        collect_references(value, names);
      }
    }
    _ => {}
  }
}

/// Additive schema/lifecycle adapters keep the existing canonical DTO definition.
pub(super) fn schema_definitions() -> Vec<Value> {
  use serde_json::json;
  ["database_get", "database_create", "database_update", "database_trash", "database_restore", "database_delete_permanently"].into_iter().map(|name| {
    let mut properties = serde_json::Map::new();
    let mut required = vec![json!("database_id")];
    if name == "database_create" {
      required = vec![json!("workspace_id"), json!("title")];
      properties.insert("workspace_id".into(), json!({"type":"string","format":"uuid"}));
      properties.insert("title".into(), json!({"type":"string","minLength":1,"maxLength":512}));
      properties.insert("description".into(), json!({"type":["string","null"],"maxLength":65536}));
      properties.insert("assistant_confirmation".into(),assistant_confirmation_schema());
      properties.insert("initial_view_kind".into(), json!({"type":"string","enum":["table","kanban","list","gallery","calendar","timeline","gantt","progress"],"description":"Generic creation accepts table/kanban. A confirmed package accepts only its reviewed native View kind."}));
    } else {
      properties.insert("database_id".into(), json!({"type":"string","format":"uuid"}));
      if name == "database_update" {
        properties.insert("title".into(), json!({"type":"string","minLength":1,"maxLength":512}));
        properties.insert("description".into(), json!({"type":["string","null"],"maxLength":65536}));
      }
      if name != "database_get" {
        required.push(json!("expected_edit_revision"));
        properties.insert("expected_edit_revision".into(), json!({"type":"integer","minimum":1,"maximum":i64::MAX}));
      }
      if name == "database_delete_permanently" {
        required.extend([json!("workspace_id"),json!("confirm")]);
        properties.insert("workspace_id".into(), json!({"type":"string","format":"uuid"}));
        properties.insert("confirm".into(), json!({"type":"boolean","const":true}));
      }
    }
    if name != "database_get" {
      required.push(json!("idempotency_key"));
      properties.insert("idempotency_key".into(), json!({"type":"string","minLength":1,"maxLength":160}));
    }
    json!({"name":name,"description": match name {
      "database_get" => "Reads the complete current Database schema with fields, saved views and edit revisions. Rows remain separately paginated.",
      "database_create" => "Creates a native Generic Database with a title and Table/Kanban, or applies a reviewed admitted Project package with its selected native View.",
      "database_update" => "Updates Database title/description at the captured revision. Omission preserves description; null clears it.",
      "database_trash" => "Moves a Database to trash at the captured revision, retaining its identity, rows, views and attachments.",
      "database_restore" => "Restores a trashed Database through the existing current creator/manager policy at the captured revision.",
      _ => "Permanently deletes an already-trashed disposable Database. Requires workspace binding, explicit confirmation and its captured revision."
    },"inputSchema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}})
  }).collect()
}

pub(super) fn field_definitions() -> Vec<Value> {
  use serde_json::json;
  ["database_field_create", "database_field_update", "database_field_delete", "database_field_reorder"].into_iter().map(|name| {
    let mut properties = serde_json::Map::from_iter([
      ("database_id".into(), json!({"type":"string","format":"uuid"})),
      ("idempotency_key".into(), json!({"type":"string","minLength":1,"maxLength":160})),
    ]);
    let mut required = vec!["database_id", "idempotency_key"];
    if name == "database_field_reorder" {
      required.extend(["field_ids", "expected_edit_revisions"]);
      properties.insert("field_ids".into(), json!({"type":"array","minItems":1,"maxItems":200,"uniqueItems":true,"items":{"type":"string","format":"uuid"}}));
      properties.insert("expected_edit_revisions".into(), json!({"type":"object","minProperties":1,"maxProperties":200,"propertyNames":{"format":"uuid"},"additionalProperties":{"type":"integer","minimum":1,"maximum":i64::MAX}}));
    } else {
      if name != "database_field_create" {
        required.extend(["field_id", "expected_edit_revision"]);
        properties.insert("field_id".into(), json!({"type":"string","format":"uuid"}));
        properties.insert("expected_edit_revision".into(), json!({"type":"integer","minimum":1,"maximum":i64::MAX}));
      } else {
        required.extend(["name", "field_type"]);
        properties.insert("field_type".into(), json!({"$ref":"#/$defs/DatabaseFieldType"}));
      }
      if name != "database_field_delete" {
        properties.insert("name".into(), json!({"type":"string","minLength":1,"maxLength":512}));
        properties.insert("required".into(), json!({"type":"boolean"}));
        properties.insert("config".into(), json!({"$ref":"#/$defs/DatabaseFieldConfig"}));
      }
    }
    let mut input = with_definitions(json!({"type":"object","additionalProperties":false,"required":required,"properties":properties}), &contracts()["$defs"]);
    // Input option bounds are MCP admission limits; output keeps the canonical
    // DTO contract so existing larger schemas are never silently truncated.
    if let Some(variants) = input.get_mut("$defs").and_then(|defs|defs.get_mut("DatabaseFieldConfig")).and_then(|config|config.get_mut("oneOf")).and_then(Value::as_array_mut) {
      for variant in variants {
        if let Some(options) = variant.get_mut("properties").and_then(|properties| properties.get_mut("options")) {
          options["maxItems"] = json!(200);
        }
      }
    }
    json!({"name":name,"description":"Changes fields through the canonical Database schema owner and current creator/manager policy. Config uses the complete canonical kind-tagged shape (65536-byte ceiling; at most 200 options), never field-type replacement. Update/delete require the captured field revision; reorder includes every field and revision. Unknown composed outcomes remain fenced.","inputSchema": input})
  }).collect()
}

/// Saved-view input definitions reuse the canonical typed configs and icons.
pub(super) fn view_definitions() -> Vec<Value> {
  use serde_json::json;
  ["database_view_get","database_view_create","database_view_update","database_view_delete","database_view_reorder"].into_iter().map(|name| {
    let mut properties = Map::from_iter([("database_id".into(),json!({"type":"string","format":"uuid"}))]);
    let mut required = vec!["database_id"];
    if name != "database_view_get" {
      required.push("idempotency_key");
      properties.insert("idempotency_key".into(),json!({"type":"string","minLength":1,"maxLength":160}));
    }
    if name == "database_view_reorder" {
      required.extend(["view_ids","expected_edit_revisions"]);
      properties.insert("view_ids".into(),json!({"type":"array","minItems":1,"maxItems":200,"uniqueItems":true,"items":{"type":"string","format":"uuid"}}));
      properties.insert("expected_edit_revisions".into(),json!({"type":"object","minProperties":1,"maxProperties":200,"propertyNames":{"format":"uuid"},"additionalProperties":{"type":"integer","minimum":1,"maximum":i64::MAX}}));
    } else {
      if name != "database_view_create" {
        required.push("view_id");
        properties.insert("view_id".into(),json!({"type":"string","format":"uuid"}));
        if name != "database_view_get" {
          required.push("expected_edit_revision");
          properties.insert("expected_edit_revision".into(),json!({"type":"integer","minimum":1,"maximum":i64::MAX}));
        }
      }
      if matches!(name,"database_view_create" | "database_view_update") {
        properties.insert("name".into(),json!({"type":"string","minLength":1,"maxLength":512}));
        properties.insert("view_kind".into(),json!({"$ref":"#/$defs/DatabaseViewKind"}));
        properties.insert("config".into(),json!({"$ref":"#/$defs/DatabaseViewConfig","description":"Complete canonical config from database_get; maximum serialized size 65536 bytes."}));
        properties.insert("icon".into(),json!({"anyOf":[{"type":"null"},{"$ref":"#/$defs/DatabaseViewIcon"}]}));
        if name == "database_view_create" {required.extend(["name","view_kind","config"]);}
      }
      if name == "database_view_delete" {properties.insert("replacement_view_id".into(),json!({"type":"string","format":"uuid"}));}
    }
    json!({"name":name,"description":match name {
      "database_view_get"=>"Reads the canonical saved view and the current actor's effective sort/filter/search/width projection. Never overwrites shared config or personal state.",
      "database_view_create"=>"Creates a saved view with canonical kind/config/icon through the existing schema owner.",
      "database_view_update"=>"Updates shared view name/kind/config/icon at the captured revision. Omitted icon is preserved; null clears it. Personal overrides remain unchanged.",
      "database_view_delete"=>"Deletes a disposable saved view at its captured revision, preserving rows. Required profile roles use the current compatible replacement rule.",
      _=>"Reorders every saved view exactly once with each captured revision; stale state is never forced."
    },"inputSchema":with_definitions(json!({"type":"object","additionalProperties":false,"required":required,"properties":properties}),&contracts()["$defs"])})
  }).collect()
}

/// Upgrade `database_query` input schema with ad-hoc `filter`, `filter_tree`,
/// `sort`, and `schedule_window` backed by canonical `$defs`.
pub(super) fn bind_database_query_schema(input_schema: &mut Value) {
  use serde_json::json;
  if let Some(properties) = input_schema.get_mut("properties").and_then(Value::as_object_mut) {
    properties.insert(
      "filter".into(),
      json!({
        "type": "array",
        "maxItems": 100,
        "items": { "$ref": "#/$defs/DatabaseFilterRule" },
        "description": "Optional ad-hoc flat filter rules applied on top of or instead of the view filters (mutually exclusive with filter_tree)."
      }),
    );
    properties.insert(
      "filter_tree".into(),
      json!({
        "anyOf": [{ "type": "null" }, { "$ref": "#/$defs/DatabaseFilterGroup" }],
        "description": "Optional ad-hoc recursive AND/OR filter tree (mutually exclusive with filter)."
      }),
    );
    properties.insert(
      "sort".into(),
      json!({
        "type": "array",
        "maxItems": 10,
        "items": { "$ref": "#/$defs/DatabaseSortRule" },
        "description": "Optional ad-hoc sort rules overriding saved view sorting."
      }),
    );
    properties.insert(
      "schedule_window".into(),
      json!({
        "anyOf": [{ "type": "null" }, { "$ref": "#/$defs/DatabaseScheduleWindow" }],
        "description": "Optional visible Calendar/Timeline/Gantt date-range window."
      }),
    );
  }
  let local_defs = json!({
    "DatabaseScheduleWindow": schedule_window_schema(),
  });
  *input_schema = with_definitions(input_schema.clone(), &local_defs);
}

pub(super) fn schedule_window_schema() -> Value {
  serde_json::json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["fieldId", "start", "end"],
    "properties": {
      "fieldId": { "type": "string", "format": "uuid" },
      "endFieldId": { "type": ["string", "null"], "format": "uuid" },
      "start": { "type": "string", "format": "date-time" },
      "end": { "type": "string", "format": "date-time" }
    }
  })
}

pub(super) fn assistant_identity_schema() -> Value {
  serde_json::json!({"type":"object","additionalProperties":false,"required":["id","version","digest"],"properties":{"id":{"type":"string","minLength":1,"maxLength":128},"version":{"type":"string","maxLength":64},"digest":{"type":"string","pattern":"^[a-f0-9]{64}$"}}})
}
pub(super) fn assistant_answers_schema() -> Value {
  // These are native tagged answer values, not an executable presentation blob.
  // The admitted input declaration validates every value before preparation.
  serde_json::json!({"type":"object","maxProperties":128,"additionalProperties":{"type":"object","additionalProperties":false,"required":["kind","value"],"properties":{"kind":{"type":"string","enum":["taskReferences","document","text","boolean","choice","choices","date","dateTime","members","databaseDestination","rowTemplate","row","rowSelection","folder"]},"value":{}}}})
}
pub(super) fn assistant_target_input_schema() -> Value {
  serde_json::json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["database_id"],
    "properties": {
      "database_id": { "type": "string", "format": "uuid" },
      "task_id": { "type": ["string", "null"], "format": "uuid" }
    }
  })
}
fn assistant_target_output_schema() -> Value {
  serde_json::json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["databaseId", "taskId"],
    "properties": {
      "databaseId": { "type": "string", "format": "uuid" },
      "taskId": { "type": ["string", "null"], "format": "uuid" }
    }
  })
}
fn assistant_task_ref_schema() -> Value {
  serde_json::json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["databaseId", "rowId"],
    "properties": {
      "databaseId": { "type": "string", "format": "uuid" },
      "rowId": { "type": "string", "format": "uuid" }
    }
  })
}
fn assistant_confirmation_schema() -> Value {
  serde_json::json!({"type":"object","additionalProperties":false,"required":["request_id","identity","answers","plan_digest","locale"],"properties":{"request_id":{"type":"string","format":"uuid"},"admission_confirmation":{"type":["string","null"],"pattern":"^[a-f0-9]{64}$"},"identity":assistant_identity_schema(),"answers":assistant_answers_schema(),"plan_digest":{"type":"string","pattern":"^[a-f0-9]{64}$"},"locale":{"type":"string"},"client_version":{"type":["integer","null"],"minimum":1,"maximum":4294967295u64}}})
}
pub(super) fn assistant_definitions() -> Vec<Value> {
  use serde_json::json;
  ["database_assistants_list","database_assistant_prepare","database_assistant_status","database_assistant_stop"].into_iter().map(|name|{
    let mut props = serde_json::Map::new();
    props.insert("workspace_id".into(), json!({"type":"string","format":"uuid"}));
    let mut required = vec![json!("workspace_id")];
    if name == "database_assistants_list" {
      props.insert("assistant_kind".into(), json!({
        "type": ["string", "null"],
        "enum": ["project_creation", "document_review", "task_handover", "task_maintenance", "task_preparation", "context_documents", "all", null],
        "description": "Filter by assistant family or 'all'. Defaults to 'project_creation'."
      }));
    } else {
      props.insert("assistant_kind".into(), json!({
        "type": ["string", "null"],
        "enum": ["project_creation", "document_review", "task_handover", "task_maintenance", "task_preparation", "context_documents", null],
        "description": "Assistant family. Defaults to 'project_creation'."
      }));
    }
    if name == "database_assistant_prepare" {
      required.extend([json!("identity"), json!("answers")]);
      props.insert("target".into(), json!({"anyOf": [{"type":"null"}, assistant_target_input_schema()], "description": "Required for task-container assistants (document_review, task_handover, task_maintenance, task_preparation, context_documents)."}));
      props.insert("identity".into(), assistant_identity_schema());
      props.insert("answers".into(), assistant_answers_schema());
      props.insert("locale".into(), json!({"type":["string","null"]}));
      props.insert("client_version".into(), json!({"type":["integer","null"],"minimum":1,"maximum":4294967295u64}));
      props.insert("previous_review_run_id".into(), json!({"type":["string","null"],"format":"uuid","description":"Optional prior document_review run ID when preparing a re-review for assistant_kind='document_review'."}));
    }
    if name == "database_assistant_status" {
      props.insert("request_id".into(), json!({"type":["string","null"],"format":"uuid"}));
      props.insert("run_id".into(), json!({"type":["string","null"],"format":"uuid"}));
      props.insert("database_id".into(), json!({"type":["string","null"],"format":"uuid"}));
    }
    if name == "database_assistant_stop" {
      props.insert("request_id".into(), json!({"type":["string","null"],"format":"uuid"}));
      props.insert("run_id".into(), json!({"type":["string","null"],"format":"uuid"}));
    }
    let description = match name {
      "database_assistants_list" => "Lists current admitted Database and Task Container assistant packages across all 6 assistant families (project_creation, document_review, task_handover, task_maintenance, task_preparation, context_documents). Does not create content.",
      "database_assistant_prepare" => "Prepares a canonical assistant plan without writes across all 6 assistant families. Confirm project_creation through database_create and task-container assistants through database_assistant_execute.",
      "database_assistant_status" => "Reads the current actor's accepted assistant request, automation run, or task preparation configuration without resuming writes.",
      _ => "Stops the current actor's active assistant setup or workflow run across all 6 assistant families. Preserves existing or edited contents.",
    };
    json!({"name":name,"description":description,"inputSchema":{"type":"object","additionalProperties":false,"required":required,"properties":props}})
  }).collect()
}

fn assistant_run_output_schema() -> Value {
  serde_json::json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["id", "workspaceId", "automationId", "status", "attemptCount", "errorCode", "errorMessage", "deadLetter", "queuedAt", "startedAt", "finishedAt"],
    "properties": {
      "id": { "type": "string", "format": "uuid" },
      "workspaceId": { "type": "string", "format": "uuid" },
      "automationId": { "type": ["string", "null"], "format": "uuid" },
      "status": { "type": "string", "enum": ["queued", "running", "succeeded", "failed", "dead_letter", "skipped"] },
      "attemptCount": { "type": "integer", "minimum": 0 },
      "errorCode": { "type": ["string", "null"] },
      "errorMessage": { "type": ["string", "null"] },
      "deadLetter": { "type": "boolean" },
      "queuedAt": { "type": "string", "format": "date-time" },
      "startedAt": { "type": ["string", "null"], "format": "date-time" },
      "finishedAt": { "type": ["string", "null"], "format": "date-time" }
    }
  })
}

fn assistant_folder_schema() -> Value {
  serde_json::json!({"oneOf":[
    {"type":"object","additionalProperties":false,"required":["kind","id"],"properties":{"kind":{"const":"existing"},"id":{"type":"string","minLength":1}}},
    {"type":"object","additionalProperties":false,"required":["kind","name","parent"],"properties":{"kind":{"const":"new"},"name":{"type":"string","minLength":1,"maxLength":8192},"parent":{"type":["string","null"]}}}
  ]})
}

fn assistant_document_source_schema() -> Value {
  let pin = serde_json::json!({"type":"object","additionalProperties":false,"required":["id","version","sha256"],"properties":{"id":{"type":"string"},"version":{"type":"string"},"sha256":{"type":"string","pattern":"^[a-f0-9]{64}$"}}});
  serde_json::json!({"type":"object","additionalProperties":false,"required":["componentId","templateId","version","digest","bundle"],"properties":{"componentId":{"type":"string"},"templateId":{"type":"string"},"version":{"type":"string"},"digest":{"type":"string","pattern":"^[a-f0-9]{64}$"},"bundle":pin}})
}

fn project_prepared_plan_schema() -> Value {
  use serde_json::json;
  let uuid = json!({"type":"string","format":"uuid"});
  let mut fields = serde_json::Map::new();
  for key in ["workspaceId", "actorId"] {
    fields.insert(key.into(), uuid.clone());
  }
  fields.insert("package".into(), assistant_identity_schema());
  fields.insert("answers".into(), assistant_answers_schema());
  for key in [
    "componentId",
    "templateId",
    "templateVersion",
    "templateDigest",
    "title",
    "priority",
    "complexity",
    "structure",
    "defaultCurrency",
    "initialViewKey",
    "initialViewKind",
  ] {
    fields.insert(key.into(), json!({"type":"string"}));
  }
  fields.insert("description".into(), json!({"type":["string","null"]}));
  let folder = assistant_folder_schema();
  fields.insert("folder".into(), json!({"anyOf":[{"type":"null"},folder]}));
  fields.insert(
    "clientVersion".into(),
    json!({"type":["integer","null"],"minimum":1,"maximum":4294967295u64}),
  );
  let document_source = assistant_document_source_schema();
  fields.insert("documents".into(), json!({"type":"array","maxItems":64,"items":{"type":"object","additionalProperties":false,"required":["source","sourceRevisionId","sourceContentDigest","sourceRevisionDigest","locale","title","variables","folder"],"properties":{"source":document_source,"sourceRevisionId":uuid,"sourceContentDigest":{"type":"string","pattern":"^[a-f0-9]{64}$"},"sourceRevisionDigest":{"type":"string","pattern":"^[a-f0-9]{64}$"},"locale":{"type":"string"},"title":{"type":"string"},"variables":{"type":"object","maxProperties":6,"additionalProperties":{"type":"string","maxLength":8192},"propertyNames":{"enum":["project.title","project.goal","project.scope","project.start_date","project.end_date","project.people"]}},"folder":folder}}}));
  fields.insert("includeSampleRows".into(), json!({"type":"boolean"}));
  fields.insert("locale".into(), json!({"type":"string","enum":["en","de","fr","es"]}));
  fields.insert("executionAvailable".into(), json!({"type":"boolean"}));
  let copy = json!({"type":"object","additionalProperties":false,"required":["en","de","fr","es"],"properties":{"en":{"type":"string"},"de":{"type":"string"},"fr":{"type":"string"},"es":{"type":"string"}}});
  let date = json!({"anyOf":[{"type":"null"},{"type":"object","additionalProperties":false,"required":["start","end"],"properties":{"start":{"type":"string","format":"date"},"end":{"type":["string","null"],"format":"date"}}}]});
  fields.insert("setup".into(),json!({"type":"object","additionalProperties":false,"required":["goal","scope","startDate","endDate","people","scaffold"],"properties":{
    "goal":{"type":["string","null"],"maxLength":65536},"scope":{"type":["string","null"],"maxLength":65536},
    "startDate":date,"endDate":date,
    "people":{"type":"array","maxItems":128,"uniqueItems":true,"items":uuid},
    "scaffold":{"type":"array","maxItems":64,"items":{"type":"object","additionalProperties":false,"required":["id","kind","title"],"properties":{"id":{"type":"string","minLength":1,"maxLength":128},"kind":{"type":"string","enum":["phase","milestone"]},"title":copy}}}
  }}));
  let count = json!({"type":"integer","minimum":0});
  fields.insert("counts".into(),json!({"type":"object","additionalProperties":false,"required":["phases","milestones","sampleRows","explicitTasks"],"properties":{"phases":count,"milestones":count,"sampleRows":count,"explicitTasks":count}}));
  let required = fields.keys().cloned().collect::<Vec<_>>();
  json!({"type":"object","additionalProperties":false,"required":required,"properties":fields})
}

fn context_documents_plan_schema() -> Value {
  use serde_json::json;
  let uuid = json!({"type":"string","format":"uuid"});
  let folder = assistant_folder_schema();
  let document_source = assistant_document_source_schema();
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["actorId", "workspaceId", "target", "package", "answers", "locale", "clientVersion", "documents", "folder", "executionAvailable"],
    "properties": {
      "actorId": uuid,
      "workspaceId": uuid,
      "target": assistant_target_output_schema(),
      "package": assistant_identity_schema(),
      "answers": assistant_answers_schema(),
      "locale": { "type": "string" },
      "clientVersion": { "type": "integer", "minimum": 1 },
      "documents": {
        "type": "array",
        "maxItems": 64,
        "items": {
          "type": "object",
          "additionalProperties": false,
          "required": ["source", "sourceRevisionId", "sourceContentDigest", "sourceRevisionDigest", "locale", "title", "variables", "folder"],
          "properties": {
            "source": document_source,
            "sourceRevisionId": uuid,
            "sourceContentDigest": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
            "sourceRevisionDigest": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
            "locale": { "type": "string" },
            "title": { "type": "string" },
            "variables": { "type": "object", "additionalProperties": { "type": "string" } },
            "folder": folder
          }
        }
      },
      "folder": folder,
      "executionAvailable": { "type": "boolean" },
      "context": {
        "type": "object",
        "additionalProperties": false,
        "required": ["containerTitle", "taskTitle"],
        "properties": {
          "containerTitle": { "type": "string" },
          "taskTitle": { "type": ["string", "null"] }
        }
      }
    }
  })
}

fn document_review_plan_schema() -> Value {
  use serde_json::json;
  let uuid = json!({"type":"string","format":"uuid"});
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": [
      "actorId", "workspaceId", "target", "package", "answers", "locale", "clientVersion",
      "sourceDocumentId", "sourceExternalId", "sourceRevision", "reviewerId",
      "destinationDatabaseId", "title", "deadlineAt", "deadlineTimeZone",
      "sourceMetadataDeadline", "note", "createHandoverTask", "autoTransitionStatus",
      "autoVersionOnApproval", "previousReviewRunId", "executionAvailable"
    ],
    "properties": {
      "actorId": uuid,
      "workspaceId": uuid,
      "target": assistant_target_output_schema(),
      "package": assistant_identity_schema(),
      "answers": assistant_answers_schema(),
      "locale": { "type": "string" },
      "clientVersion": { "type": "integer", "minimum": 1 },
      "sourceDocumentId": uuid,
      "sourceExternalId": { "type": "string" },
      "sourceRevision": { "type": "string" },
      "reviewerId": uuid,
      "destinationDatabaseId": uuid,
      "title": { "type": "string" },
      "deadlineAt": { "type": "string", "format": "date-time" },
      "deadlineTimeZone": { "type": "string" },
      "sourceMetadataDeadline": { "type": ["string", "null"], "format": "date-time" },
      "note": { "type": ["string", "null"] },
      "createHandoverTask": { "type": "boolean" },
      "autoTransitionStatus": { "type": "boolean" },
      "autoVersionOnApproval": { "type": "boolean" },
      "previousReviewRunId": { "type": ["string", "null"], "format": "uuid" },
      "executionAvailable": { "type": "boolean" }
    }
  })
}

pub(super) fn document_review_outcome_schema() -> Value {
  use serde_json::json;
  let uuid = json!({"type":"string","format":"uuid"});
  let nullable_uuid = json!({"type":["string","null"],"format":"uuid"});
  let transition_outcome = json!({
    "type": ["string", "null"],
    "enum": ["transitioned", "already_in_target", "schema_not_applicable", "edge_unavailable", "validation_blocked", null]
  });
  let automation_outcomes = json!({
    "anyOf": [
      { "type": "null" },
      {
        "type": "object",
        "additionalProperties": false,
        "required": [
          "startStatusOutcome",
          "startStatusKey",
          "decisionStatusOutcome",
          "decisionStatusKey",
          "handoverTaskSkipped",
          "renewedReviewDueAt",
          "renewedValidUntil",
          "validUntilPrecedesNextReview",
          "approvalVersionOutcome"
        ],
        "properties": {
          "startStatusOutcome": transition_outcome,
          "startStatusKey": { "type": ["string", "null"] },
          "decisionStatusOutcome": transition_outcome,
          "decisionStatusKey": { "type": ["string", "null"] },
          "handoverTaskSkipped": { "type": "boolean" },
          "renewedReviewDueAt": { "type": ["string", "null"], "format": "date-time" },
          "renewedValidUntil": { "type": ["string", "null"], "format": "date-time" },
          "validUntilPrecedesNextReview": { "type": "boolean" },
          "approvalVersionOutcome": { "type": ["string", "null"] }
        }
      }
    ]
  });
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": [
      "assistantKind", "run", "acceptedPlan", "acceptedPlanDigest", "waitId",
      "expectedTaskEditRevision", "expectedStatusEditRevision", "sourceAvailable",
      "currentSourceRevision", "reviewTaskId", "followUpTaskId", "reviewTaskAvailable",
      "followUpTaskAvailable", "decision", "decisionReason", "canApprove",
      "canRequestChanges", "canRetry", "canStop", "reasonCode",
      "documentTitle", "requesterId", "reviewerId", "note", "approvalNote",
      "reviewState", "reviewSnapshotId", "approvedVersionId", "approvedVersionHistoryId",
      "approvedVersionLabel", "autoTransitionStatus", "autoVersionOnApproval",
      "createHandoverTask", "automationOutcomes", "sourceChangedSinceStart",
      "previousReviewRunId", "createdAt", "decidedAt"
    ],
    "properties": {
      "assistantKind": { "const": "document_review" },
      "run": assistant_run_output_schema(),
      "acceptedPlan": document_review_plan_schema(),
      "acceptedPlanDigest": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
      "waitId": { "type": "string" },
      "expectedTaskEditRevision": { "type": ["integer", "null"] },
      "expectedStatusEditRevision": { "type": ["integer", "null"] },
      "sourceAvailable": { "type": "boolean" },
      "currentSourceRevision": { "type": ["string", "null"] },
      "reviewTaskId": uuid,
      "followUpTaskId": uuid,
      "reviewTaskAvailable": { "type": "boolean" },
      "followUpTaskAvailable": { "type": "boolean" },
      "decision": { "type": ["string", "null"], "enum": ["approve", "request_changes", null] },
      "decisionReason": { "type": ["string", "null"] },
      "canApprove": { "type": "boolean" },
      "canRequestChanges": { "type": "boolean" },
      "canRetry": { "type": "boolean" },
      "canStop": { "type": "boolean" },
      "reasonCode": { "type": ["string", "null"] },
      "documentTitle": { "type": ["string", "null"] },
      "requesterId": uuid,
      "reviewerId": uuid,
      "note": { "type": ["string", "null"] },
      "approvalNote": { "type": ["string", "null"] },
      "reviewState": {
        "type": "string",
        "enum": ["pending", "approved", "changes_requested", "expired", "invalidated", "stopped", "failed"]
      },
      "reviewSnapshotId": { "type": ["string", "null"] },
      "approvedVersionId": nullable_uuid,
      "approvedVersionHistoryId": { "type": ["string", "null"] },
      "approvedVersionLabel": { "type": ["string", "null"] },
      "autoTransitionStatus": { "type": "boolean" },
      "autoVersionOnApproval": { "type": "boolean" },
      "createHandoverTask": { "type": "boolean" },
      "automationOutcomes": automation_outcomes,
      "sourceChangedSinceStart": { "type": "boolean" },
      "previousReviewRunId": nullable_uuid,
      "createdAt": { "type": "string", "format": "date-time" },
      "decidedAt": { "type": ["string", "null"], "format": "date-time" }
    }
  })
}

fn task_handover_plan_schema() -> Value {
  use serde_json::json;
  let uuid = json!({"type":"string","format":"uuid"});
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["actorId", "workspaceId", "target", "package", "answers", "locale", "clientVersion", "sourceDocumentId", "sourceExternalId", "prerequisites", "responsibleId", "destinationDatabaseId", "title", "deadlineAt", "deadlineTimeZone", "executionAvailable"],
    "properties": {
      "actorId": uuid,
      "workspaceId": uuid,
      "target": assistant_target_output_schema(),
      "package": assistant_identity_schema(),
      "answers": assistant_answers_schema(),
      "locale": { "type": "string" },
      "clientVersion": { "type": "integer", "minimum": 1 },
      "sourceDocumentId": uuid,
      "sourceExternalId": { "type": "string" },
      "prerequisites": { "type": "array", "items": assistant_task_ref_schema() },
      "responsibleId": uuid,
      "destinationDatabaseId": uuid,
      "title": { "type": "string" },
      "deadlineAt": { "type": "string", "format": "date-time" },
      "deadlineTimeZone": { "type": "string" },
      "executionAvailable": { "type": "boolean" }
    }
  })
}

fn task_maintenance_plan_schema() -> Value {
  use serde_json::json;
  let uuid = json!({"type":"string","format":"uuid"});
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["actorId", "workspaceId", "target", "package", "answers", "locale", "clientVersion", "proposal", "executionAvailable"],
    "properties": {
      "actorId": uuid,
      "workspaceId": uuid,
      "target": assistant_target_output_schema(),
      "package": assistant_identity_schema(),
      "answers": assistant_answers_schema(),
      "locale": { "type": "string" },
      "clientVersion": { "type": "integer", "minimum": 1 },
      "executionAvailable": { "type": "boolean" },
      "proposal": {
        "type": "object",
        "additionalProperties": false,
        "required": ["actorId", "workspaceId", "databaseId", "digest", "tasks", "findings", "patches", "rowPreconditions"],
        "properties": {
          "actorId": uuid,
          "workspaceId": uuid,
          "databaseId": uuid,
          "digest": { "type": "string" },
          "tasks": { "type": "array", "items": assistant_task_ref_schema() },
          "findings": {
            "type": "array",
            "items": {
              "type": "object",
              "additionalProperties": false,
              "required": ["task", "fieldId", "kind"],
              "properties": {
                "task": assistant_task_ref_schema(),
                "fieldId": uuid,
                "kind": { "type": "string", "enum": ["requiredValueMissing", "dueBeforeStart", "referenceUnavailable", "assignmentSuggestion"] }
              }
            }
          },
          "patches": {
            "type": "array",
            "items": {
              "type": "object",
              "additionalProperties": false,
              "required": ["rowId", "fieldId", "oldValue", "value", "clear", "expectedEditRevision"],
              "properties": {
                "rowId": uuid,
                "fieldId": uuid,
                "oldValue": { "anyOf": [{ "type": "null" }, { "$ref": "#/$defs/DatabaseCellValueData" }] },
                "value": { "anyOf": [{ "type": "null" }, { "$ref": "#/$defs/DatabaseCellValueData" }] },
                "clear": { "type": "boolean" },
                "expectedEditRevision": { "type": "integer", "minimum": 0 }
              }
            }
          },
          "rowPreconditions": {
            "type": "array",
            "items": {
              "type": "object",
              "additionalProperties": false,
              "required": ["rowId", "expectedEditRevision"],
              "properties": {
                "rowId": uuid,
                "expectedEditRevision": { "type": "integer", "minimum": 1 }
              }
            }
          }
        }
      }
    }
  })
}

fn task_preparation_source_schema() -> Value {
  serde_json::json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["source", "sourceRevisionId", "sourceRevisionDigest", "sourceContentDigest", "locale", "title", "variables"],
    "properties": {
      "source": assistant_document_source_schema(),
      "sourceRevisionId": { "type": "string", "format": "uuid" },
      "sourceRevisionDigest": { "type": "string" },
      "sourceContentDigest": { "type": "string" },
      "locale": { "type": "string" },
      "title": { "type": "string" },
      "variables": { "type": "object", "additionalProperties": { "type": "string" } }
    }
  })
}

fn task_preparation_plan_schema() -> Value {
  use serde_json::json;
  let uuid = json!({"type":"string","format":"uuid"});
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["actorId", "workspaceId", "target", "package", "answers", "locale", "clientVersion", "source", "executionAvailable"],
    "properties": {
      "actorId": uuid,
      "workspaceId": uuid,
      "target": assistant_target_output_schema(),
      "package": assistant_identity_schema(),
      "answers": assistant_answers_schema(),
      "locale": { "type": "string" },
      "clientVersion": { "type": "integer", "minimum": 1 },
      "source": task_preparation_source_schema(),
      "executionAvailable": { "type": "boolean" }
    }
  })
}

pub(super) fn task_container_outcome_schemas() -> Vec<Value> {
  use serde_json::json;
  let uuid = json!({"type":"string","format":"uuid"});
  let starter_doc = json!({"type":"object","additionalProperties":false,"required":["componentId","reservedDocumentId","externalId","created","placed"],"properties":{"componentId":{"type":"string"},"reservedDocumentId":uuid,"externalId":{"type":["string","null"]},"created":{"type":"boolean"},"placed":{"type":"boolean"}}});
  let context_docs_outcome = json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["assistantKind", "requestId", "status", "run", "canRetry", "canStop", "folderId", "placementComplete", "documents", "acceptedPlan", "acceptedPlanDigest", "currentReview", "reasonCode"],
    "properties": {
      "assistantKind": { "const": "context_documents" },
      "requestId": uuid,
      "status": { "type": "string", "enum": ["ready","pending","stopRequested","stopped","reReviewRequired","unavailable"] },
      "run": { "anyOf": [{ "type": "null" }, assistant_run_output_schema()] },
      "canRetry": { "type": "boolean" },
      "canStop": { "type": "boolean" },
      "folderId": { "type": "string" },
      "placementComplete": { "type": "boolean" },
      "documents": { "type": "array", "maxItems": 64, "items": starter_doc },
      "acceptedPlan": context_documents_plan_schema(),
      "acceptedPlanDigest": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
      "currentReview": {
        "anyOf": [
          { "type": "null" },
          {
            "type": "object",
            "additionalProperties": false,
            "required": ["plan", "planDigest"],
            "properties": {
              "plan": context_documents_plan_schema(),
              "planDigest": { "type": "string", "pattern": "^[a-f0-9]{64}$" }
            }
          }
        ]
      },
      "reasonCode": { "type": ["string", "null"] }
    }
  });
  let document_review_outcome = document_review_outcome_schema();
  let task_handover_outcome = json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["assistantKind", "run", "acceptedPlan", "acceptedPlanDigest", "resultTaskId", "resultTask", "resultAvailable", "sourceAvailable", "prerequisites", "canRetry", "canStop", "reasonCode"],
    "properties": {
      "assistantKind": { "const": "task_handover" },
      "run": assistant_run_output_schema(),
      "acceptedPlan": task_handover_plan_schema(),
      "acceptedPlanDigest": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
      "resultTaskId": uuid,
      "resultTask": { "anyOf": [{ "type": "null" }, assistant_task_ref_schema()] },
      "resultAvailable": { "type": "boolean" },
      "sourceAvailable": { "type": "boolean" },
      "prerequisites": {
        "type": "array",
        "items": {
          "type": "object",
          "additionalProperties": false,
          "required": ["reference", "available", "title", "complete"],
          "properties": {
            "reference": assistant_task_ref_schema(),
            "available": { "type": "boolean" },
            "title": { "type": ["string", "null"] },
            "complete": { "type": "boolean" }
          }
        }
      },
      "canRetry": { "type": "boolean" },
      "canStop": { "type": "boolean" },
      "reasonCode": { "type": ["string", "null"] }
    }
  });
  let task_maintenance_outcome = json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["assistantKind", "requestId", "run", "acceptedPlan", "acceptedPlanDigest", "confirmation", "waitId", "canConfirm", "canApply", "canDecline", "canRetry", "canStop", "reasonCode"],
    "properties": {
      "assistantKind": { "const": "task_maintenance" },
      "requestId": uuid,
      "run": assistant_run_output_schema(),
      "acceptedPlan": task_maintenance_plan_schema(),
      "acceptedPlanDigest": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
      "confirmation": {
        "anyOf": [
          { "type": "null" },
          {
            "type": "object",
            "additionalProperties": false,
            "required": ["requestId", "waitId", "proposalDigest", "outcome", "acceptedAt"],
            "properties": {
              "requestId": uuid,
              "waitId": { "type": "string" },
              "proposalDigest": { "type": "string" },
              "outcome": { "type": "string", "enum": ["apply", "decline"] },
              "acceptedAt": { "type": "string", "format": "date-time" }
            }
          }
        ]
      },
      "waitId": { "type": "string" },
      "canConfirm": { "type": "boolean" },
      "canApply": { "type": "boolean" },
      "canDecline": { "type": "boolean" },
      "canRetry": { "type": "boolean" },
      "canStop": { "type": "boolean" },
      "reasonCode": { "type": ["string", "null"] }
    }
  });
  let task_preparation_config = json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["assistantKind", "id", "actorId", "workspaceId", "databaseId", "executionRevision", "planDigest", "status", "package", "answers", "locale", "clientVersion", "source"],
    "properties": {
      "assistantKind": { "const": "task_preparation" },
      "id": uuid,
      "actorId": uuid,
      "workspaceId": uuid,
      "databaseId": uuid,
      "executionRevision": { "type": "integer", "minimum": 0 },
      "planDigest": { "type": "string" },
      "status": { "type": "string", "enum": ["enabled", "disabled"] },
      "package": assistant_identity_schema(),
      "answers": assistant_answers_schema(),
      "locale": { "type": "string" },
      "clientVersion": { "type": "integer", "minimum": 1 },
      "source": { "anyOf": [{ "type": "null" }, task_preparation_source_schema()] }
    }
  });
  let task_preparation_run = json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["assistantKind", "run", "target", "documentId", "documentExternalId", "canRetry", "canStop"],
    "properties": {
      "assistantKind": { "const": "task_preparation" },
      "run": assistant_run_output_schema(),
      "target": assistant_task_ref_schema(),
      "documentId": { "type": ["string", "null"], "format": "uuid" },
      "documentExternalId": { "type": ["string", "null"] },
      "canRetry": { "type": "boolean" },
      "canStop": { "type": "boolean" }
    }
  });
  vec![
    context_docs_outcome,
    document_review_outcome,
    task_handover_outcome,
    task_maintenance_outcome,
    task_preparation_config,
    task_preparation_run,
  ]
}

fn assistant_setup_output_schema() -> Value {
  use serde_json::json;
  let prepared = project_prepared_plan_schema();
  let uuid = json!({"type":"string","format":"uuid"});
  let project_setup = json!({"type":"object","additionalProperties":false,
  "required":["requestId","status","reservedDatabaseId","acceptedPlan","currentReview","database","reasonCode","documents","folderId","placementComplete"],
  "properties":{
    "requestId":uuid,"reservedDatabaseId":uuid,
    "status":{"type":"string","enum":["ready","pending","stopRequested","stopped","reReviewRequired","unavailable"]},
    "acceptedPlan":prepared,"currentReview":{"anyOf":[{"type":"null"},prepared]},
    "database":{"anyOf":[{"type":"null"},{"$ref":"#/$defs/DatabaseRecord"}]},
    "reasonCode":{"type":["string","null"]},
    "folderId":{"type":["string","null"]},"placementComplete":{"type":"boolean"},
    "documents":{"type":"array","maxItems":64,"items":{"type":"object","additionalProperties":false,"required":["componentId","reservedDocumentId","externalId","created","placed"],"properties":{"componentId":{"type":"string"},"reservedDocumentId":uuid,"externalId":{"type":["string","null"]},"created":{"type":"boolean"},"placed":{"type":"boolean"}}}}
  }});
  let mut variants = vec![json!({"type":"null"}), project_setup];
  variants.extend(task_container_outcome_schemas());
  json!({"type":"object","additionalProperties":false,"required":["setup"],"properties":{"setup":{"anyOf":variants}}})
}
fn assistant_output_schema(name: &str) -> Value {
  use serde_json::json;
  let assistant_kind = json!({"type":"string","enum":["project_creation","document_review","task_handover","task_maintenance","task_preparation","context_documents"]});
  if name == "database_assistants_list" {
    let copy = json!({"type":"object","additionalProperties":false,"required":["en","de","fr","es"],"properties":{"en":{"type":"string"},"de":{"type":"string"},"fr":{"type":"string"},"es":{"type":"string"}}});
    // Input defaults/choices retain their native tagged JSON representation.
    let answer = assistant_answers_schema()["additionalProperties"].clone();
    let input = json!({"type":"object","additionalProperties":false,"required":["id","target","label","description","valueType","required","default","choices","visibleWhen"],"properties":{"id":{"type":"string"},"target":{"type":"string"},"label":copy,"description":{"anyOf":[{"type":"null"},copy]},"valueType":{"type":"string"},"required":{"type":"boolean"},"default":{"anyOf":[{"type":"null"},answer]},"choices":{"type":"array","maxItems":256,"items":{"type":"object","additionalProperties":false,"required":["id","label","value"],"properties":{"id":{"type":"string"},"label":copy,"value":answer}}},"visibleWhen":{"type":["object","null"],"additionalProperties":false,"required":["kind","input"],"properties":{"kind":{"type":"string","enum":["present","equals"]},"input":{"type":"string"},"value":answer}}}});
    return json!({"type":"object","additionalProperties":false,"required":["packages"],"properties":{"packages":{"type":"array","maxItems":64,"items":{"type":"object","additionalProperties":false,"required":["assistantKind","identity","name","description","inputs"],"properties":{"assistantKind":assistant_kind,"identity":assistant_identity_schema(),"name":copy,"description":copy,"inputs":{"type":"array","maxItems":128,"items":input}}}}}});
  }
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["assistantKind", "plan", "planDigest"],
    "properties": {
      "assistantKind": assistant_kind,
      "planDigest": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
      "plan": {
        "oneOf": [
          project_prepared_plan_schema(),
          context_documents_plan_schema(),
          document_review_plan_schema(),
          task_handover_plan_schema(),
          task_maintenance_plan_schema(),
          task_preparation_plan_schema()
        ]
      }
    }
  })
}
