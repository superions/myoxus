// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP comment tool input definitions and output schemas.

use serde_json::{Map, Value, json};

pub(super) fn comment_create_definition() -> Value {
  json!({"name":"comment_create","description":"Creates a canonical comment or reply through the shared Comment/Blob owners. Requires current CommentsCreate and a durable replay key. Parent and attachment IDs must belong to the external document. The complete input respects the configured document byte limit. Attachments and anchor persistence follow the atomic comment/notification commit; partial failures retain uncertain admission and must not be retried with a new key. Identical authorized replay returns the original result without recreating effects. An anchor without doc_text retains the existing no-anchor behavior.","inputSchema":{"type":"object","additionalProperties":false,"required":["workspace_id","external_id","body","idempotency_key"],"properties":{
    "workspace_id":{"type":"string","format":"uuid"},"external_id":{"type":"string","minLength":1,"maxLength":512},
    "body":{"type":["object","array","string","number","boolean","null"],"description":"Canonical comment JSON; no Markdown conversion. The complete input is bounded by the configured document export byte limit."},
    "parent_comment_id":{"type":["string","null"],"format":"uuid"},
    "attachment_keys":{"type":["array","null"],"maxItems":100,"uniqueItems":true,"items":{"type":"string","minLength":1,"maxLength":1024}},
    "selection_anchor":{"type":["object","null"],"additionalProperties":false,"required":["quote"],"properties":{"quote":{"type":"string","minLength":1,"maxLength":8192},"start":{"type":["integer","null"],"minimum":0,"maximum":i32::MAX},"end":{"type":["integer","null"],"minimum":0,"maximum":i32::MAX},"prefix":{"type":["string","null"],"maxLength":8192},"suffix":{"type":["string","null"],"maxLength":8192}}},
    "doc_text":{"type":["string","null"],"maxLength":(8*1024*1024)},
    "idempotency_key":{"type":"string","minLength":1,"maxLength":160}
  }}})
}

pub(super) fn comment_create_output_schema() -> Value {
  json!({"type":"object","additionalProperties":false,"required":["workspaceId","externalId","commentId","parentCommentId","created","attachmentKeys","selectionAnchor"],"properties":{
    "workspaceId":{"type":"string","format":"uuid"},"externalId":{"type":"string","minLength":1,"maxLength":512},"commentId":{"type":"string","format":"uuid"},"parentCommentId":{"type":["string","null"],"format":"uuid"},"created":{"type":"boolean","const":true},
    "attachmentKeys":{"type":"array","maxItems":100,"uniqueItems":true,"items":{"type":"string","minLength":1,"maxLength":1024}},
    "selectionAnchor":{"type":["object","null"],"additionalProperties":false,"required":["quote","start","end","strategy"],"properties":{"quote":{"type":"string","maxLength":8192},"start":{"type":"integer","minimum":0},"end":{"type":"integer","minimum":0},"strategy":{"type":"string","enum":["direct_range","nearby_quote_search","global_quote_search","context_boundary_search"]}}}
  }})
}

pub(super) fn comment_lifecycle_definitions() -> Vec<Value> {
  ["comment_update", "comment_set_resolved", "comment_delete", "comment_thread_mark_read", "comment_threads_mark_all_read"].into_iter().map(|name| {
    let mut properties = Map::from_iter([
      ("workspace_id".into(), json!({"type":"string","format":"uuid"})),
      ("external_id".into(), json!({"type":"string","minLength":1,"maxLength":512})),
      ("idempotency_key".into(), json!({"type":"string","minLength":1,"maxLength":160})),
    ]);
    if name != "comment_threads_mark_all_read" { properties.insert("comment_id".into(), json!({"type":"string","format":"uuid"})); }
    if name == "comment_update" { properties.insert("body".into(), json!({"type":["object","array","string","number","boolean","null"],"description":"Canonical comment JSON, bounded by the configured document byte limit."})); }
    if name == "comment_set_resolved" { properties.insert("resolved".into(), json!({"type":"boolean"})); }
    let required = properties.keys().cloned().collect::<Vec<_>>();
    json!({"name":name,"description":"Delegates to the shared Comment lifecycle/read-state owner after current document binding and authorization, before durable replay. Update/delete/resolve preserve the original-author CommentsCreate fallback. Delete is soft deletion; resolved=false reopens. Read-state writes require current CommentsRead and affect only the key owner: a single ID must be a live top-level thread, and bulk marking covers every live thread in this document without a page limit. Requires write:docs and a durable replay key; uncertain outcomes require operator readback, never a new key.","inputSchema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}})
  }).collect()
}

pub(super) fn comment_lifecycle_output_schema(name: &str) -> Value {
  let mut properties = Map::from_iter([
    ("workspaceId".into(), json!({"type":"string","format":"uuid"})),
    (
      "externalId".into(),
      json!({"type":"string","minLength":1,"maxLength":512}),
    ),
  ]);
  if name != "comment_threads_mark_all_read" {
    properties.insert("commentId".into(), json!({"type":"string","format":"uuid"}));
  }
  let flag = match name {
    "comment_update" => "updated",
    "comment_set_resolved" => "resolved",
    "comment_delete" => "deleted",
    _ => "markedRead",
  };
  if name == "comment_threads_mark_all_read" {
    properties.insert(
      "affectedThreads".into(),
      json!({"type":"integer","minimum":0,"maximum":i64::MAX}),
    );
  } else {
    properties.insert(flag.into(), json!({"type":"boolean"}));
  }
  if name == "comment_thread_mark_read" || name == "comment_threads_mark_all_read" {
    properties.insert("userId".into(), json!({"type":"string","format":"uuid"}));
  }
  let required = properties.keys().cloned().collect::<Vec<_>>();
  json!({"type":"object","additionalProperties":false,"required":required,"properties":properties})
}

pub(super) fn comment_tool_definitions() -> Vec<Value> {
  ["comment_thread_list", "comment_reply_list", "comment_history_list"].into_iter().map(|name| {
    let mut properties = Map::from_iter([
      ("workspace_id".into(), json!({"type":"string","format":"uuid"})),
      ("external_id".into(), json!({"type":"string","minLength":1,"maxLength":512})),
      ("offset".into(), json!({"type":"integer","minimum":0,"maximum":(i64::MAX-200),"default":0})),
      ("limit".into(), json!({"type":"integer","minimum":1,"maximum":200,"default":50})),
    ]);
    let mut required=vec!["workspace_id","external_id"];
    match name {
      "comment_thread_list" => {properties.insert("filter".into(),json!({"type":"string","enum":["all","open","resolved","mine"],"default":"all"}));},
      _ => {let key=if name=="comment_reply_list" {"parent_comment_id"}else{"comment_id"};required.push(key);properties.insert(key.into(),json!({"type":"string","format":"uuid"}));}
    }
    json!({"name":name,"description":"Reads canonical persisted comments through current CommentsRead authority. IDs are bound to the workspace-local external document key. Filters precede bounded offset pagination; a full page may advertise an empty final page. Output is bounded by the document export byte limit; use a smaller limit if exceeded. Historical attribution includes UUID/display name only.","inputSchema":{"type":"object","additionalProperties":false,"required":required,"properties":properties}})
  }).collect()
}

pub(super) fn comment_output_schema(name: &str) -> Value {
  let author = json!({"type":"object","additionalProperties":false,"required":["id","name"],"properties":{"id":{"type":"string","format":"uuid"},"name":{"type":["string","null"]}}});
  let body = json!({"type":["object","array","string","number","boolean","null"],"description":"Canonical persisted comment JSON without format conversion."});
  let mut properties = Map::from_iter([
    ("workspaceId".into(), json!({"type":"string","format":"uuid"})),
    (
      "externalId".into(),
      json!({"type":"string","minLength":1,"maxLength":512}),
    ),
    (
      "offset".into(),
      json!({"type":"integer","minimum":0,"maximum":(i64::MAX-200)}),
    ),
    ("limit".into(), json!({"type":"integer","minimum":1,"maximum":200})),
    ("next_offset".into(), json!({"type":["integer","null"],"minimum":0})),
  ]);
  let list;

  let item = if name == "comment_history_list" {
    list = "history";
    properties.insert("commentId".into(), json!({"type":"string","format":"uuid"}));
    json!({"type":"object","additionalProperties":false,"required":["id","body","editor","editedAt"],"properties":{"id":{"type":"integer"},"body":body,"editor":author,"editedAt":{"type":"string","format":"date-time"}}})
  } else {
    let mut fields = Map::from_iter([
      ("id".into(), json!({"type":"string","format":"uuid"})),
      (
        "parentCommentId".into(),
        json!({"type":["string","null"],"format":"uuid"}),
      ),
      ("author".into(), author),
      ("body".into(), body),
      ("resolved".into(), json!({"type":"boolean"})),
      ("createdAt".into(), json!({"type":"string","format":"date-time"})),
      ("updatedAt".into(), json!({"type":"string","format":"date-time"})),
    ]);
    if name == "comment_thread_list" {
      list = "threads";
      properties.insert(
        "filter".into(),
        json!({"type":"string","enum":["all","open","resolved","mine"]}),
      );
      fields.insert("readAt".into(), json!({"type":["string","null"],"format":"date-time"}));
      fields.insert("unread".into(), json!({"type":"boolean"}));
    } else {
      list = "replies";
      properties.insert("parentCommentId".into(), json!({"type":"string","format":"uuid"}));
    }
    // Keep required locked to frozen v1 keys so additive Word comment metadata
    // stays optional and backwards compatible with mcp_v1_baseline.json.
    let required = fields.keys().cloned().collect::<Vec<_>>();
    fields.insert(
      "externalAuthor".into(),
      json!({
        "type": ["object", "null"],
        "additionalProperties": false,
        "required": ["name"],
        "properties": {
          "name": {"type": "string"},
          "initials": {"type": ["string", "null"]},
          "email": {"type": ["string", "null"]},
          "source": {"type": ["string", "null"]}
        }
      }),
    );
    fields.insert("textDocDurableId".into(), json!({"type": ["string", "null"]}));
    json!({"type":"object","additionalProperties":false,"required":required,"properties":fields})
  };
  properties.insert(list.into(), json!({"type":"array","maxItems":200,"items":item}));
  let required = properties.keys().cloned().collect::<Vec<_>>();
  json!({"type":"object","additionalProperties":false,"required":required,"properties":properties})
}
