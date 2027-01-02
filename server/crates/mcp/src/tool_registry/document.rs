// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP document, template, patch, version, and readback tool definitions and schemas.

use serde_json::{Value, json};

use super::comments::{comment_create_output_schema, comment_lifecycle_output_schema, comment_output_schema};
use super::pdf_export::pdf_export_output_schema;
use super::tag::{workspace_tag_color_role_output_schema, workspace_tag_compact_output_schema};
use super::workspace::{organization_read_output_schema, user_output_schema, workspace_member_output_schema};
use super::{automation, calendar, core, database, organization};

pub(super) fn document_publication_tool_definitions() -> [Value; 2] {
  [
    json!({
      "name": "doc_publication_get",
      "description": "Returns the stored and effective publication status for one readable document addressed by its external ID.",
      "inputSchema": {
        "type": "object", "required": ["workspace_id", "external_id"], "additionalProperties": false,
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 }
        }
      }
    }),
    json!({
      "name": "doc_publication_set",
      "description": "Publishes or revokes one document. Requires write:docs plus read:docs for authoritative readback; document ACLs still apply. Publishing never enables workspace or server delivery switches.",
      "inputSchema": {
        "type": "object", "required": ["workspace_id", "external_id", "public", "idempotency_key"],
        "additionalProperties": false,
        "allOf": [{
          "if": { "properties": { "public": { "const": false } }, "required": ["public"] },
          "then": { "not": { "required": ["mode"] } }
        }],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "public": { "type": "boolean" },
          "mode": { "type": "string", "enum": ["Page", "Edgeless"], "default": "Page" },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
        }
      }
    }),
  ]
}

pub(super) fn document_template_tool_definitions() -> [Value; 6] {
  [
    json!({
      "name": "document_template_list",
      "description": "Lists readable user-visible document templates from canonical workspace documents. Bodies remain available only through read_doc.",
      "inputSchema": rmcp::handler::server::common::schema_for_input::<crate::tools::DocumentTemplateListRequest>()
        .expect("Document template list input is an object").as_ref()
    }),
    json!({
      "name": "document_template_get",
      "description": "Gets readable metadata and required variable names for one user-visible document template without returning its body.",
      "inputSchema": rmcp::handler::server::common::schema_for_input::<crate::tools::DocumentTemplateGetRequest>()
        .expect("Document template get input is an object").as_ref()
    }),
    json!({
      "name": "document_template_create",
      "description": "Creates one canonical document template from structured content or Markdown and places it in one existing workspace folder.",
      "inputSchema": {
        "type": "object",
        "required": ["workspace_id", "title", "idempotency_key"],
        "additionalProperties": false,
        "oneOf": [
          { "required": ["fragment"], "not": { "required": ["content_markdown"] } },
          { "required": ["content_markdown"], "not": { "required": ["fragment"] } }
        ],
        "allOf": [{
          "oneOf": [
            { "required": ["folder_id"], "not": { "required": ["folder_path"] } },
            { "required": ["folder_path"], "not": { "required": ["folder_id"] } }
          ]
        }],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "title": { "type": "string", "minLength": 1, "maxLength": 1024 },
          "fragment": { "$ref": "#/$defs/documentFragment" },
          "content_markdown": { "type": "string", "maxLength": 1048576 },
          "folder_id": { "type": "string", "minLength": 1 },
          "folder_path": {
            "type": "array", "minItems": 1,
            "items": { "type": "string", "minLength": 1, "maxLength": 256 }
          },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
        }
      }
    }),
    json!({
      "name": "document_template_instantiate",
      "description": "Creates one ordinary document from a readable same-workspace template by cloning native editor content into an existing folder. Omitted supported automatic values use authorized server facts and the applying account's regional preferences; explicit legacy values remain caller-authored.",
      "inputSchema": {
        "type": "object",
        "required": ["workspace_id", "template_external_id", "idempotency_key"],
        "additionalProperties": false,
        "oneOf": [
          { "required": ["folder_id"], "not": { "required": ["folder_path"] } },
          { "required": ["folder_path"], "not": { "required": ["folder_id"] } }
        ],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "template_external_id": { "type": "string", "minLength": 1 },
          "context_parent_external_id": { "type": "string", "minLength": 1, "description": "Optional same-workspace readable parent used only for template substitution; creates no parent relationship." },
          "title": { "type": "string", "minLength": 1, "maxLength": 1024 },
          "variables": {
            "type": "object",
            "maxProperties": 100,
            "propertyNames": { "minLength": 1, "maxLength": 128 },
            "additionalProperties": {
              "oneOf": [
                { "type": "string", "maxLength": 8192 },
                {
                  "type": "array", "maxItems": 500,
                  "items": { "type": "string", "maxLength": 8192 }
                },
                {
                  "type": "array", "minItems": 1, "maxItems": 500,
                  "items": {
                    "type": "object", "maxProperties": 100,
                    "propertyNames": { "minLength": 1, "maxLength": 128, "pattern": "^[A-Za-z][A-Za-z0-9_-]*(\\.[A-Za-z][A-Za-z0-9_-]*)*$" },
                    "additionalProperties": { "type": "string", "maxLength": 8192 }
                  }
                }
              ]
            }
          },
          "folder_id": { "type": "string", "minLength": 1 },
          "folder_path": {
            "type": "array", "minItems": 1,
            "items": { "type": "string", "minLength": 1, "maxLength": 256 }
          },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
        }
      }
    }),
    document_template_state_tool_definition(
      "document_template_mark",
      "Marks one existing document as a user-visible document template through its canonical metadata property.",
    ),
    document_template_state_tool_definition(
      "document_template_unmark",
      "Removes user-visible document-template status from one existing document through its canonical metadata property.",
    ),
  ]
}

pub(super) fn document_template_state_tool_definition(name: &str, description: &str) -> Value {
  json!({
    "name": name,
    "description": description,
    "inputSchema": {
      "type": "object",
      "required": ["workspace_id", "external_id", "idempotency_key"],
      "additionalProperties": false,
      "properties": {
        "workspace_id": { "type": "string", "format": "uuid" },
        "external_id": { "type": "string", "minLength": 1 },
        "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
      }
    }
  })
}

pub(super) fn document_image_insert_tool_definition() -> Value {
  json!({
    "name": "document_image_insert",
    "description": "Inserts one completed same-workspace document asset as an editor-native image block after an optional block or at the document end.",
    "inputSchema": {
      "type": "object",
      "required": ["workspace_id", "external_id", "asset_ref", "idempotency_key"],
      "additionalProperties": false,
      "properties": {
        "workspace_id": { "type": "string", "format": "uuid" },
        "external_id": { "type": "string", "minLength": 1 },
        "asset_ref": { "type": "string", "pattern": "^assets/[a-f0-9]{64}$" },
        "expected_revision": { "type": "integer", "minimum": 0, "description": "Optional content revision from read_doc; checked atomically before insertion." },
        "after_block_id": { "type": "string", "minLength": 1 },
        "caption": { "type": "string", "maxLength": 4096 },
        "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
      }
    }
  })
}

pub(super) fn document_reference_insert_tool_definition() -> Value {
  json!({
    "name": "document_reference_insert",
    "description": "Inserts one editor-native linked-page reference paragraph into an existing document after an optional block or at the document end.",
    "inputSchema": {
      "type": "object",
      "required": ["workspace_id", "external_id", "target_external_id", "label", "idempotency_key"],
      "additionalProperties": false,
      "properties": {
        "workspace_id": { "type": "string", "format": "uuid" },
        "external_id": { "type": "string", "minLength": 1 },
        "target_external_id": { "type": "string", "minLength": 1 },
        "expected_revision": { "type": "integer", "minimum": 0, "description": "Optional content revision from read_doc; checked atomically before insertion." },
        "label": { "type": "string", "minLength": 1, "maxLength": 1024 },
        "after_block_id": { "type": "string", "minLength": 1 },
        "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
      }
    }
  })
}

pub(super) fn document_import_tool_definition() -> Value {
  json!({
    "name": "document_import",
    "description": "Creates one document from a structured fragment or Markdown and places it in one existing workspace folder. Structured image blocks require completed references from document_asset_upload_prepare; Markdown image URLs retain their existing external/lossy semantics.",
    "inputSchema": {
      "type": "object",
      "required": ["workspace_id", "title", "idempotency_key"],
      "additionalProperties": false,
      "properties": {
        "workspace_id": { "type": "string", "format": "uuid" },
        "title": { "type": "string", "minLength": 1, "maxLength": 1024 },
        "fragment": { "$ref": "#/$defs/documentFragment" },
        "content_markdown": { "type": "string", "maxLength": 1048576 },
        "folder_id": { "type": "string", "minLength": 1 },
        "folder_path": {
          "type": "array", "minItems": 1,
          "items": { "type": "string", "minLength": 1, "maxLength": 256 }
        },
        "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
      },
      "allOf": [
        {
          "oneOf": [
            { "required": ["fragment"], "not": { "required": ["content_markdown"] } },
            { "required": ["content_markdown"], "not": { "required": ["fragment"] } }
          ]
        },
        {
          "oneOf": [
            { "required": ["folder_id"], "not": { "required": ["folder_path"] } },
            { "required": ["folder_path"], "not": { "required": ["folder_id"] } }
          ]
        }
      ],
      "$defs": {
        "documentFragment": {
          "type": "object",
          "required": ["blocks"],
          "properties": { "blocks": { "type": "array", "items": { "type": "object" } } }
        }
      }
    }
  })
}

pub(super) fn document_palette_schema() -> Value {
  json!({"type":"string", "enum":["red","orange","yellow","green","teal","blue","purple","grey"]})
}

pub(super) fn document_label_tone_schema() -> Value {
  json!({"type":"string", "enum":["neutral","info","positive","warning","danger","accent"]})
}

pub(super) fn document_attribute_change_schema(value: Value) -> Value {
  json!({"oneOf":[
    {"type":"object", "required":["action","value"], "additionalProperties":false,
     "properties":{"action":{"const":"set"}, "value":value}},
    {"type":"object", "required":["action"], "additionalProperties":false,
     "properties":{"action":{"const":"remove"}}}
  ]})
}

pub(super) fn document_text_formatting_schema() -> Value {
  json!({
    "type": "object", "minProperties": 1, "additionalProperties": false,
    "properties": {
      "bold": {"type": "boolean"}, "italic": {"type": "boolean"},
      "underline": {"type":"boolean"},
      "color":document_attribute_change_schema(document_palette_schema()),
      "background":document_attribute_change_schema(document_palette_schema()),
      "labelTone":document_attribute_change_schema(document_label_tone_schema()),
      "strike": {"type": "boolean"}, "code": {"type": "boolean"},
      "link": {"oneOf": [
        {"type": "object", "required": ["action", "href"], "additionalProperties": false,
          "properties": {"action": {"const": "set"}, "href": {"type": "string", "minLength": 1, "maxLength": 4096}}},
        {"type": "object", "required": ["action"], "additionalProperties": false,
          "properties": {"action": {"const": "remove"}}}
      ]}
    }
  })
}

pub(super) fn document_citation_reference_schema() -> Value {
  json!({"oneOf":[
    {"type":"object","required":["type","docId"],"additionalProperties":false,"properties":{
      "type":{"const":"doc"},"docId":{"type":"string","minLength":1},"workspaceId":{"type":"string","format":"uuid"},"title":{"type":"string"},"description":{"type":"string"}
    }},
    {"type":"object","required":["type","blobId"],"additionalProperties":false,"properties":{
      "type":{"const":"attachment"},"blobId":{"type":"string","minLength":1},"workspaceId":{"type":"string","format":"uuid"},"fileName":{"type":"string"},"fileType":{"type":"string"},"title":{"type":"string"},"description":{"type":"string"}
    }},
    {"type":"object","required":["type","url"],"additionalProperties":false,"properties":{
      "type":{"const":"url"},"url":{"type":"string","minLength":1},"favicon":{"type":"string"},"title":{"type":"string"},"description":{"type":"string"}
    }}
  ]})
}

pub(super) fn document_inline_reference_schema() -> Value {
  json!({"type":"object","required":["pageId"],"additionalProperties":false,"properties":{
    "pageId":{"type":"string","minLength":1,"maxLength":4096,"description":"Public external document key in this workspace; resolved and checked for current target Read permission on each call/replay."},
    "title":{"type":"string","minLength":1,"maxLength":1024,"description":"Optional authored label; omission uses the normal document title presentation."}
  }})
}

pub(super) fn document_text_spans_schema() -> Value {
  let citation_reference = document_citation_reference_schema();
  let footnote = json!({"oneOf":[
    {"type":"object","required":["label","reference"],"additionalProperties":false,"properties":{"label":{"type":"string","minLength":1},"reference":citation_reference.clone()}},
    {"type":"object","required":["label","definitionId"],"additionalProperties":false,"properties":{"label":{"type":"string","minLength":1},"definitionId":{"type":"string","minLength":1}}}
  ]});
  let mention = json!({"type":"object","required":["member"],"additionalProperties":false,"properties":{"member":{"type":"string","format":"uuid","description":"Active accepted workspace member UUID from workspace_member_list; checked with current UsersRead authority on every call/replay. Inserts without notification; mention_user remains a separate action."}}});
  let spans = json!({
    "type": "array",
    "items": {
      "type": "object",
      "required": ["text"],
      "additionalProperties": false,
      "allOf":[{"if":{"required":["mention"]},"then":{"properties":{"text":{"const":" "},"link":{"type":"null"}},"not":{"anyOf":[{"required":["reference"]},{"required":["footnote"]},{"required":["annotationId"]}]}}},{"if":{"required":["reference"]},"then":{"properties":{"text":{"const":" "},"link":{"type":"null"}},"not":{"required":["footnote"]}}},{"if":{"required":["annotationId"]},"then":{"properties":{"text":{"type":"string","minLength":1},"annotationId":{"type":"string"},"bold":{"const":false},"italic":{"const":false},"strike":{"const":false},"code":{"const":false},"underline":{"const":false},"link":{"type":"null"}},"additionalProperties":false}},{"if":{"required":["latex"]},"then":{"properties":{"text":{"const":" "},"link":{"type":"null"},"bold":{"const":false},"italic":{"const":false},"strike":{"const":false},"code":{"const":false},"underline":{"const":false}},"not":{"anyOf":[{"required":["reference"]},{"required":["footnote"]},{"required":["annotationId"]},{"required":["mention"]}]}}}],
      "properties": {
        "text": { "type": "string" },
        "bold": { "type": "boolean", "default": false },
        "underline": {"type":"boolean"}, "color":document_palette_schema(),
        "background":document_palette_schema(), "labelTone":document_label_tone_schema(),
        "italic": { "type": "boolean", "default": false },
        "strike": { "type": "boolean", "default": false },
        "code": { "type": "boolean", "default": false },
        "link": { "type": ["string", "null"] }, "mention":mention, "footnote":footnote, "reference":document_inline_reference_schema(), "annotationId":{"type":"string","minLength":1,"maxLength":4096,"description":"Insertion-local annotation grouping key. The full literal text body receives a fresh native identity on insertion; read native annotationId for subsequent edit_annotation calls."}, "latex":{"type":"string","description":"Inline formula source (LaTeX). The span text must be a single space and no other marks or semantic atoms may be set."}
      }
    }
  });
  spans
}

pub(super) fn table_presentation_schema() -> Value {
  let change = document_attribute_change_schema;
  json!({"type":"object","minProperties":1,"additionalProperties":false,"properties":{
    "appearance":change(json!({"enum":["grid","ruled","plain"]})),
    "density":change(json!({"enum":["normal","compact"]})),
    "textAlign":change(json!({"enum":["left","center","right"]}))
  }})
}

pub(super) fn table_coordinate_properties_schema(row: bool) -> Value {
  let change = document_attribute_change_schema;
  let mut schema = json!({"type":"object","minProperties":1,"additionalProperties":false,"properties":{
    "backgroundColor":change(document_palette_schema())
  }});
  if !row {
    schema["properties"]["textAlign"] = change(json!({"enum":["left","center","right"]}));
    schema["properties"]["width"] = change(
      json!({"type":"number","minimum":60,"description":"Finite native resize width in pixels; the editor clamps to 60 and has no resize maximum. Removal restores the absent automatic width."}),
    );
  }
  schema
}

pub(super) fn document_block_properties_schema() -> Value {
  let change = document_attribute_change_schema;
  let palette = document_palette_schema();
  let mut background = palette.clone();
  background["enum"]
    .as_array_mut()
    .expect("palette enum")
    .push(json!("default"));
  let mut properties = serde_json::Map::from_iter([
    (
      "headerRows".into(),
      json!({"type":"integer","minimum":0,"description":"Native tables only: count of leading header rows, bounded by current rows and excluding repeat prototypes. Zero removes designation; omission preserves it."}),
    ),
    ("headingLevel".into(), json!({"type":"integer","minimum":1,"maximum":6})),
    ("listKind".into(), json!({"enum":["bulleted","numbered","todo"]})),
    ("checked".into(), json!({"type":"boolean"})),
    ("language".into(), json!({"type":"string","maxLength":128})),
  ]);
  for name in ["alt", "title", "url"] {
    properties.insert(name.into(), json!({"type":"string","maxLength":4096}));
  }
  for name in ["collapsed", "foldable", "defaultOpen", "wrap", "preview", "lineNumber"] {
    properties.insert(name.into(), change(json!({"type":"boolean"})));
  }
  properties.insert("table".into(), table_presentation_schema());
  properties.insert("textAlign".into(), change(json!({"enum":["left","center","right"]})));
  properties.insert("presentation".into(), change(json!({"const":"eyebrow","description":"Plain text paragraphs only; heading and quote renderers do not use this presentation."})));
  properties.insert(
    "order".into(),
    change(json!({"type":"integer","minimum":-9007199254740991_i64,"maximum":9007199254740991_i64})),
  );
  properties.insert(
    "calloutType".into(),
    change(json!({"type":"string","minLength":1,"maxLength":128,"allOf":[{"pattern":"^[a-zA-Z]"},{"not":{"pattern":"[^a-zA-Z0-9_-]"}}]})),
  );
  properties.insert("backgroundColorName".into(), change(background));
  properties.insert("appearance".into(), change(json!({"enum":["soft","accent","outline"]})));
  properties.insert("caption".into(), change(json!({"type":"string","maxLength":4096})));
  properties.insert(
    "label".into(),
    json!({"type":"string","minLength":1,"maxLength":512,"description":"Local footnote definition only: new label. Must pass the Markdown footnote-label grammar and not collide with an existing definition, footnoteIdentifier or marker (normalized comparison). Omission preserves the current label."}),
  );
  properties.insert(
    "placement".into(),
    change(json!({"enum":["footnote","endnote"],"description":"Local footnote definition only. Remove reverts to the legacy absent footnote default without rewriting stored data."})),
  );
  properties.insert(
    "latex".into(),
    json!({"type":"string","maxLength":1048576,"description":"Block formula (myoxus:latex) only: new source. Omission preserves the source; an explicit empty string clears it without deleting or converting the block."}),
  );
  properties.insert(
    "xml".into(),
    json!({"type":"string","minLength":1,"maxLength":1048576,"description":"BPMN 2.0 block (myoxus:bpmn) only: new BPMN 2.0 XML source (up to 1 MiB)."}),
  );
  properties.insert(
    "name".into(),
    json!({"type":"string","minLength":1,"maxLength":512,"description":"Attachment block (myoxus:attachment) only: display filename."}),
  );
  properties.insert(
    "mimeType".into(),
    json!({"type":"string","minLength":1,"maxLength":256,"description":"Attachment block (myoxus:attachment) only: MIME media type."}),
  );
  properties.insert(
    "pageId".into(),
    json!({"type":"string","minLength":1,"maxLength":512,"description":"Synced document embed (myoxus:embed-synced-doc) only: same-workspace target external document key (checked for live DocAction::Read)."}),
  );
  properties.insert(
    "maxDepth".into(),
    json!({"type":"integer","minimum":1,"maximum":6,"description":"Table of contents (myoxus:table-of-contents) only: maximum heading level (1..=6)."}),
  );
  properties.insert(
    "folderId".into(),
    change(json!({"type":"string","minLength":1,"maxLength":256,"description":"Document directory index (myoxus:document-index) only: target folder ID filter."})),
  );
  properties.insert(
    "eventId".into(),
    json!({"type":"string","format":"uuid","description":"Calendar event card (myoxus:event) only: same-workspace native calendar event UUID."}),
  );
  properties.insert("icon".into(),change(json!({"oneOf":[
    {"type":"object","required":["type","unicode"],"additionalProperties":false,"properties":{"type":{"const":"emoji"},"unicode":{"type":"string","minLength":1,"maxLength":64,"not":{"pattern":"[\\u0000-\\u001f\\u007f-\\u009f]"}}}},
    {"type":"object","required":["type","name","color"],"additionalProperties":false,"properties":{"type":{"const":"myoxus-icon"},"name":{"type":"string","minLength":1,"maxLength":128,"description":"Canonical editor glyph name without the Icon suffix."},"color":palette}}
  ]})));
  json!({"type":"object","minProperties":1,"additionalProperties":false,"properties":properties})
}

/// Typed citation source reference: doc, url or attachment. The required target
/// field is selected by type; optional metadata fields are strings. A supplied
/// `workspaceId` selects the target workspace; omission uses the document
/// workspace.
pub(super) fn citation_reference_schema() -> Value {
  document_citation_reference_schema()
}

pub(super) fn fragment_properties_schema(kind: &str) -> Value {
  let mut schema = document_block_properties_schema();
  let allowed: &[&str] = match kind {
    "paragraph" => &["textAlign", "presentation"],
    "quote" => &["textAlign"],
    "heading" => &["textAlign", "collapsed"],
    "list_item" => &["textAlign", "collapsed", "order"],
    "callout" => &[
      "calloutType",
      "icon",
      "backgroundColorName",
      "appearance",
      "foldable",
      "defaultOpen",
    ],
    "code" => &["wrap", "caption", "preview", "lineNumber"],
    _ => &[],
  };
  schema["properties"]
    .as_object_mut()
    .expect("property schema")
    .retain(|k, _| allowed.contains(&k.as_str()));
  schema
}

pub(super) fn document_fragment_schema(min_items: usize, allow_images: bool, allow_references: bool) -> Value {
  let citation_reference = document_citation_reference_schema();
  let mut spans = document_text_spans_schema();
  if !allow_references {
    // Composed document_import deliberately retains its narrower lifecycle contract.
    spans["items"]["properties"]
      .as_object_mut()
      .expect("span properties")
      .remove("reference");
  }
  let text_block = |kind: &str| {
    json!({
      "type": "object",
      "required": ["kind", "spans"],
      "additionalProperties": false,
      "properties": { "kind": { "const": kind }, "spans": spans.clone() }
    })
  };
  let mut schema = json!({
    "type": "object",
    "required": ["schemaVersion", "blocks"],
    "additionalProperties": false,
    "properties": {
      "schemaVersion": { "const": "myoxus.document-fragment.v1" },
      "blocks": {
        "type": "array",
        "minItems": min_items,
        "items": { "$ref": "#/$defs/documentFragment/$defs/documentBlock" }
      }
    },
    "$defs": {
      "documentBlock": {
        "oneOf": [
          text_block("paragraph"),
          {
            "type": "object", "required": ["kind", "level", "spans"], "additionalProperties": false,
            "properties": {
              "kind": { "const": "heading" }, "level": { "type": "integer", "minimum": 1, "maximum": 6 },
              "spans": spans.clone()
            }
          },
          {
            "type": "object", "required": ["kind", "listKind", "spans"], "additionalProperties": false,
            "properties": {
              "kind": { "const": "list_item" },
              "listKind": { "type": "string", "enum": ["bulleted", "numbered", "todo"] },
              "spans": spans.clone(), "checked": { "type": "boolean", "default": false },
              "children": { "type": "array", "items": { "$ref": "#/$defs/documentFragment/$defs/documentBlock" } }
            }
          },
          text_block("quote"),
          {"type":"object","required":["kind","spans"],"additionalProperties":false,"properties":{
            "kind":{"const":"callout"},"spans":spans.clone(),"calloutType":{"type":"string"},"title":{"type":"string"},"foldable":{"type":"boolean"},"defaultOpen":{"type":"boolean"},"children":{"type":"array","items":{"$ref":"#/$defs/documentFragment/$defs/documentBlock"}}
          }},
          {"type":"object","required":["kind","definitionId","label","children"],"additionalProperties":false,"properties":{
            "kind":{"const":"footnote_definition"},"definitionId":{"type":"string","minLength":1,"description":"Fragment-local identity, rebound to a new native block ID on insertion."},"label":{"type":"string","minLength":1},"placement":{"enum":["footnote","endnote"]},"children":{"type":"array","items":{"$ref":"#/$defs/documentFragment/$defs/documentBlock"}}
          }},
          {"type":"object","required":["kind","label","reference"],"additionalProperties":false,"properties":{
            "kind":{"const":"citation_definition"},"label":{"type":"string","minLength":1},"reference":citation_reference.clone()
          }},
          {
            "type": "object", "required": ["kind", "text"], "additionalProperties": false,
            "properties": { "kind": { "const": "code" }, "language": { "type": "string" }, "text": { "type": "string" } }
          },
          {
            "type": "object", "required": ["kind", "latex"], "additionalProperties": false,
            "properties": { "kind": { "const": "latex" }, "latex": { "type": "string", "description": "Block formula source (LaTeX); written to the editor's native myoxus:latex block." } }
          },
          {
            "type": "object", "required": ["kind", "source"], "additionalProperties": false,
            "properties": {
              "kind": { "const": "mermaid" }, "source": { "type": "string", "minLength": 1 },
              "title": { "type": "string" }, "caption": { "type": "string" }
            }
          },
          {
            "type": "object", "required": ["kind", "xml"], "additionalProperties": false,
            "properties": {
              "kind": { "const": "bpmn" }, "xml": { "type": "string", "minLength": 1, "maxLength": 1048576 },
              "title": { "type": "string", "maxLength": 512 }, "caption": { "type": "string", "maxLength": 4096 }
            }
          },
          {
            "type": "object", "required": ["kind", "sourceId", "name"], "additionalProperties": false,
            "properties": {
              "kind": { "const": "attachment" },
              "sourceId": { "type": "string", "minLength": 1, "maxLength": 512 },
              "name": { "type": "string", "minLength": 1, "maxLength": 512 },
              "size": { "type": "integer", "minimum": 0 },
              "mimeType": { "type": "string", "maxLength": 256 },
              "caption": { "type": "string", "maxLength": 4096 }
            }
          },
          {
            "type": "object", "required": ["kind", "pageId"], "additionalProperties": false,
            "properties": {
              "kind": { "const": "embed_synced_doc" },
              "pageId": { "type": "string", "minLength": 1, "maxLength": 512 },
              "caption": { "type": "string", "maxLength": 4096 }
            }
          },
          {
            "type": "object", "required": ["kind"], "additionalProperties": false,
            "properties": {
              "kind": { "const": "table_of_contents" },
              "maxDepth": { "type": "integer", "minimum": 1, "maximum": 6 }
            }
          },
          {
            "type": "object", "required": ["kind"], "additionalProperties": false,
            "properties": {
              "kind": { "const": "document_index" },
              "folderId": { "type": "string", "minLength": 1, "maxLength": 256 },
              "title": { "type": "string", "maxLength": 512 }
            }
          },
          {
            "type": "object", "required": ["kind", "eventId"], "additionalProperties": false,
            "properties": {
              "kind": { "const": "event" },
              "eventId": { "type": "string", "format": "uuid" }
            }
          },
          { "type": "object", "required": ["kind"], "additionalProperties": false, "properties": { "kind": { "const": "divider" } } },
          {
            "type": "object", "required": ["kind", "source"], "additionalProperties": false,
            "properties": { "kind": { "const": "image" }, "source": { "type": "string", "minLength": 1 }, "alt": { "type": "string" } }
          },
          {
            "type": "object", "required": ["kind", "url"], "additionalProperties": false,
            "properties": { "kind": { "const": "bookmark" }, "url": { "type": "string", "minLength": 1 }, "title": { "type": "string" } }
          },
          {
            "type": "object", "required": ["kind", "rows"], "additionalProperties": false,
            "properties": {
              "kind": { "const": "table" },
              "properties": table_presentation_schema(),
              "headerRows": { "type": "integer", "minimum": 0, "description": "Number of leading header rows, bounded by the row count. Zero means no header; omission preserves the absent native property." },
              "cellSpans": {
                "type": "array",
                "description": "Merged anchor cells (colspan > 1 or rowspan > 1). Covered slots in rows must be empty; spans must not overlap or cross headerRows.",
                "items": {
                  "type": "object",
                  "required": ["row", "column", "colspan", "rowspan"],
                  "additionalProperties": false,
                  "properties": {
                    "row": { "type": "integer", "minimum": 0 },
                    "column": { "type": "integer", "minimum": 0 },
                    "colspan": { "type": "integer", "minimum": 1, "maximum": 100 },
                    "rowspan": { "type": "integer", "minimum": 1, "maximum": 2000 }
                  }
                }
              },
              "rows": {
                "type": "array", "items": {
                  "type": "array", "items": { "type": "array", "items": spans["items"].clone() }
                }
              }
            }
          }
        ]
      }
    }
  });
  if let Some(variants) = schema
    .pointer_mut("/$defs/documentBlock/oneOf")
    .and_then(Value::as_array_mut)
  {
    for variant in variants {
      if let Some(kind) = variant
        .pointer("/properties/kind/const")
        .and_then(Value::as_str)
        .map(str::to_string)
        && ["paragraph", "heading", "quote", "list_item", "callout", "code"].contains(&kind.as_str())
      {
        variant["properties"]["properties"] = fragment_properties_schema(&kind);
      }
    }
  }
  schema["$defs"]["documentBlock"]["oneOf"].as_array_mut().expect("block variants").push(json!({"type":"object","required":["kind","text"],"additionalProperties":false,"properties":{"kind":{"const":"annotation"},"text":{"type":"string"}}}));
  if !allow_images {
    schema["$defs"]["documentBlock"]["oneOf"]
      .as_array_mut()
      .expect("document block variants")
      .retain(|variant| variant["properties"]["kind"]["const"] != "image");
  }
  schema
}

pub(super) fn mutation_readback_schema() -> Value {
  json!({"oneOf": [
    {"type":"object", "additionalProperties":false, "required":["status"],
     "properties":{"status":{"const":"complete"}}},
    {"type":"object", "additionalProperties":false, "required":["status","reason"],
     "properties":{"status":{"const":"unavailable"}, "reason":{"enum":[
       "read_access_denied", "asset_access_denied", "projection_failed", "output_limit",
       "affected_block_unavailable", "legacy_commit_unavailable"
     ]}}}
  ]})
}

pub(super) fn document_output_schema(name: &str) -> Option<Value> {
  if let Some(schema) = super::presentation::output_schema(name) {
    return Some(schema);
  }
  if let Some(schema) = super::text_doc::output_schema(name) {
    return Some(schema);
  }
  if let Some(schema) = super::workbook::output_schema(name) {
    return Some(schema);
  }
  if let Some(schema) = super::phase4::output_schema(name) {
    return Some(schema);
  }
  if let Some(schema) = super::phase5::output_schema(name) {
    return Some(schema);
  }
  if let Some(schema) = super::database_phase6::output_schema(name) {
    return Some(schema);
  }
  if let Some(schema) = super::phase6_ops::output_schema(name) {
    return Some(schema);
  }
  match name {
    "automation_list"
    | "automation_get"
    | "automation_create"
    | "automation_disable"
    | "automation_run_list"
    | "automation_run_get"
    | "automation_dead_letter_list" => automation::output_schema(name),
    "comment_create" => Some(comment_create_output_schema()),
    "comment_update"
    | "comment_set_resolved"
    | "comment_delete"
    | "comment_thread_mark_read"
    | "comment_threads_mark_all_read" => Some(comment_lifecycle_output_schema(name)),
    "comment_thread_list" | "comment_reply_list" | "comment_history_list" => Some(comment_output_schema(name)),
    "list_workspaces"
    | "list_pages"
    | "folder_tree"
    | "folder_list"
    | "folder_create"
    | "folder_update"
    | "folder_delete"
    | "folder_overview_get"
    | "folder_overview_create"
    | "folder_overview_delete"
    | "folder_entry_list"
    | "folder_entry_create"
    | "folder_entry_update"
    | "folder_entry_delete"
    | "folder_path_ensure"
    | "folder_entry_place"
    | "blob_list"
    | "blob_get_metadata"
    | "blob_read"
    | "blob_upload"
    | "blob_delete"
    | "template_list_for_workspace"
    | "template_request_reconcile"
    | "template_suggestions"
    | "pdf_template_list"
    | "document_graph_read"
    | "automation_run_retry"
    | "automation_run_stop"
    | "doc_version_list"
    | "doc_version_create"
    | "doc_metadata_get"
    | "doc_metadata_validate"
    | "doc_metadata_transition"
    | "doc_metadata_update" => core::output_schema(name),
    "organization_unit_list"
    | "organization_unit_get"
    | "organization_unit_delete_preview"
    | "organization_unit_create"
    | "organization_unit_update"
    | "organization_unit_move"
    | "organization_unit_set_status"
    | "organization_unit_delete_permanent" => organization::output_schema(name),
    "calendar_events_list"
    | "calendar_conflicts_check"
    | "calendar_event_create"
    | "calendar_event_update"
    | "calendar_event_delete"
    | "calendar_event_get"
    | "calendar_free_busy"
    | "calendar_series_list"
    | "calendar_event_tags_list"
    | "calendar_ics_export"
    | "calendar_accounts_list"
    | "calendar_event_rsvp_update"
    | "calendar_recurrence_control"
    | "calendar_event_tag_manage"
    | "calendar_ics_import" => calendar::output_schema(name),
    "database_assistants_list"
    | "database_assistant_prepare"
    | "database_assistant_status"
    | "database_assistant_stop"
    | "database_view_get"
    | "database_view_create"
    | "database_view_update"
    | "database_view_delete"
    | "database_view_reorder"
    | "database_field_create"
    | "database_field_update"
    | "database_field_delete"
    | "database_field_reorder"
    | "database_get"
    | "database_create"
    | "database_update"
    | "database_trash"
    | "database_restore"
    | "database_delete_permanently" => database::output_schema(name),
    "database_list"
    | "database_query"
    | "database_csv_export"
    | "database_json_export"
    | "database_json_import_preview"
    | "database_json_import"
    | "database_notion_export"
    | "database_notion_import_preview"
    | "database_notion_import"
    | "database_row_create"
    | "database_cell_update"
    | "database_row_get"
    | "database_row_update"
    | "database_row_delete"
    | "database_row_restore"
    | "database_row_from_template"
    | "database_row_templates_list" => database::output_schema(name),
    "user_delete" => Some(
      json!({"type":"object","additionalProperties":false,"required":["user_id","deleted"],"properties":{"user_id":{"type":"string","format":"uuid"},"deleted":{"type":"boolean","const":true}}}),
    ),
    "user_set_admin" => Some(
      json!({"type":"object","additionalProperties":false,"required":["user_id","previous_is_admin","is_admin"],"properties":{"user_id":{"type":"string","format":"uuid"},"previous_is_admin":{"type":"boolean"},"is_admin":{"type":"boolean"}}}),
    ),
    "organization_unit_member_add" | "organization_unit_member_set_role" | "organization_unit_member_remove" => Some(
      json!({"type":"object","additionalProperties":false,"required":["unit_id","user_id","previous_role","role","manager_capability_changed","manager_capability"],"properties":{"unit_id":{"type":"string","format":"uuid"},"user_id":{"type":"string","format":"uuid"},"previous_role":{"type":["string","null"],"enum":["reader","member","manager",null]},"role":{"type":["string","null"],"enum":["reader","member","manager",null]},"manager_capability_changed":{"type":"boolean"},"manager_capability":{"type":["boolean","null"]}}}),
    ),
    "organization_get"
    | "organization_unit_type_list"
    | "organization_unit_member_list"
    | "user_organization_memberships" => Some(organization_read_output_schema(name)),
    "user_get" | "user_create" => Some(user_output_schema(true)),
    "user_update" | "user_suspend" | "user_enable" => Some(user_output_schema(false)),
    "user_list" => Some(json!({
      "type": "object", "additionalProperties": false,
      "required": ["users", "offset", "limit", "total", "next_offset"],
      "properties": {
        "users": {"type": "array", "maxItems": 100, "items": user_output_schema(true)},
        "offset": {"type": "integer", "minimum": 0}, "limit": {"type": "integer", "minimum": 1, "maximum": 100},
        "total": {"type": "integer", "minimum": 0}, "next_offset": {"type": ["integer", "null"], "minimum": 0}
      }
    })),
    "user_reset_link" => Some(json!({
      "type": "object", "additionalProperties": false,
      "required": ["user_id", "reset_link", "expires_at"],
      "properties": {"user_id": {"type": "string", "format": "uuid"}, "reset_link": {"type": "string", "format": "uri"},
        "expires_at": {"type": "string", "format": "date-time"}}
    })),
    "search_docs" => Some(json!({
      "type": "object", "required": ["results", "total_count", "next_cursor", "exhausted"], "additionalProperties": false,
      "properties": {
        "results": {"type": "array", "maxItems": 50, "items": {
          "type": "object", "required": ["externalId", "title", "snippet", "updated_at"], "additionalProperties": false,
          "properties": {
            "externalId": {"type": "string"}, "title": {"type": "string"}, "snippet": {"type": "string"},
            "docKind": {"type": "string", "enum": ["content", "overview", "database_row", "template", "guide"]},
            "editorKind": {"type": "string", "enum": ["standard", "workbook", "text_document"]},
            "primaryMode": {"type": ["string", "null"], "enum": ["page", "edgeless", "presentation", null]},
            "updated_at": {"type": "string", "format": "date-time", "description": "Index timestamp; not source verification or current native modification time."},
            "okf_type": {"type": "string"}, "description": {"type": "string"},
            "description_source": {"type": "string", "enum": ["imported_declaration", "indexed_content"]},
            "description_index_updated_at": {"type": "string", "format": "date-time"},
            "document_updated_at": {"type": "string", "format": "date-time"},
            "metadata_updated_at": {"type": "string", "format": "date-time"},
            "tags": {"type": "array", "items": {"type": "object", "additionalProperties": false,
              "required": ["id", "label"], "properties": {"id": {"type": "string", "format": "uuid"}, "label": {"type": "string"}}}},
            "enrichment_diagnostics": {"type": "array", "maxItems": 4, "items": {"type": "string"}}
          }
        }},
        "total_count": {"type": "integer", "minimum": 0, "maximum": 50, "description": "Returned result count, not a global match count."},
        "next_cursor": {"type": ["string", "null"]}, "exhausted": {"type": "boolean"},
        "search_mode": {"type": "string", "enum": ["full_text", "hybrid"]},
        "semantic_applied": {"type": "boolean"},
        "semantic_fallback_reason": {"type": ["string", "null"]}
      }
    })),
    "workspace_owner_transfer" => Some(json!({"type":"object","additionalProperties":false,
      "required":["workspaceId","mode","ownerPrincipalType","ownerPrincipalId","transferred"],"properties":{
        "workspaceId":{"type":"string","format":"uuid"},"mode":{"type":"string","enum":["member","principal"]},
        "ownerPrincipalType":{"type":"string","enum":["user","ou"]},"ownerPrincipalId":{"type":"string","format":"uuid"},
        "transferred":{"type":"boolean","const":true}}})),
    "workspace_management_unit_set" => Some(json!({"type":"object","additionalProperties":false,
      "required":["workspaceId","managementUnitId","updated"],"properties":{
        "workspaceId":{"type":"string","format":"uuid"},"managementUnitId":{"type":["string","null"],"format":"uuid"},
        "updated":{"type":"boolean","const":true}}})),
    "workspace_member_invite" => Some(workspace_member_output_schema("Pending")),
    "workspace_invite_link_get" => Some(
      json!({"type":"object","additionalProperties":false,"required":["workspaceId","active","expiresAt"],
      "properties":{"workspaceId":{"type":"string","format":"uuid"},"active":{"type":"boolean"},"expiresAt":{"type":["string","null"],"format":"date-time"}}}),
    ),
    "workspace_invite_link_create" => Some(
      json!({"type":"object","additionalProperties":false,"required":["workspaceId","link","expiresAt"],
      "properties":{"workspaceId":{"type":"string","format":"uuid"},"link":{"type":"string","format":"uri"},"expiresAt":{"type":["string","null"],"format":"date-time"}}}),
    ),
    "workspace_invite_link_revoke" => Some(
      json!({"type":"object","additionalProperties":false,"required":["workspaceId","revoked"],
      "properties":{"workspaceId":{"type":"string","format":"uuid"},"revoked":{"type":"boolean","const":true}}}),
    ),
    "workspace_member_add" => Some(workspace_member_output_schema("Accepted")),
    "workspace_member_list" => Some(json!({"type":"object","additionalProperties":false,
      "required":["members","offset","limit","next_offset"],"properties":{
      "members":{"type":"array","maxItems":200,"items":workspace_member_output_schema("Accepted")},
      "offset":{"type":"integer","minimum":0},"limit":{"type":"integer","minimum":1,"maximum":200},
      "next_offset":{"type":["integer","null"],"minimum":0}}})),
    "workspace_member_set_role" | "workspace_member_remove" => {
      let field = if name == "workspace_member_remove" {
        "removed"
      } else {
        "updated"
      };
      Some(
        json!({"type":"object","additionalProperties":false,"required":["workspaceId","userId",field],
        "properties":{"workspaceId":{"type":"string","format":"uuid"},"userId":{"type":"string","format":"uuid"},
          (field):{"type":"boolean","const":true}}}),
      )
    }
    "workspace_delete" => Some(
      json!({"type":"object","additionalProperties":false,"required":["id","deleted"],
      "properties":{"id":{"type":"string","format":"uuid"},"deleted":{"type":"boolean","const":true}}}),
    ),
    "workspace_restore" => Some(
      json!({"type":"object","additionalProperties":false,"required":["id","restored"],
      "properties":{"id":{"type":"string","format":"uuid"},"restored":{"type":"boolean","const":true}}}),
    ),
    "workspace_create" => Some(json!({
      "type": "object", "additionalProperties": false, "required": ["id", "classification", "initialized"],
      "properties": {
        "id": {"type": "string", "format": "uuid"},
        "classification": {"type": "string", "enum": ["personal", "user_owned", "shared"]},
        "initialized": {"type": "boolean", "const": true}
      }
    })),
    "workspace_get" | "workspace_update" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "id", "name", "description", "public", "enable_sharing",
        "publicly_accessible", "public_document_selection_count", "public_url"
      ],
      "properties": {
        "id": { "type": "string", "format": "uuid" },
        "name": { "type": "string" },
        "description": { "type": "string" },
        "public": { "type": "boolean" },
        "enable_sharing": { "type": "boolean" },
        "publicly_accessible": { "type": "boolean" },
        "public_document_selection_count": { "type": "integer", "minimum": 0 },
        "public_url": { "type": ["string", "null"], "format": "uri" }
      }
    })),
    "doc_publication_get" | "doc_publication_set" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "externalId", "public", "mode", "publiclyAccessible", "publicUrl"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string" },
        "public": { "type": "boolean" },
        "mode": { "type": ["string", "null"], "enum": ["Page", "Edgeless", null] },
        "publiclyAccessible": { "type": "boolean" },
        "publicUrl": { "type": ["string", "null"], "format": "uri" }
      }
    })),
    "workspace_tag_list" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["items", "offset", "limit", "nextOffset"],
      "properties": {
        "items": { "type": "array", "items": workspace_tag_compact_output_schema() },
        "offset": { "type": "integer", "minimum": 0 },
        "limit": { "type": "integer", "minimum": 1, "maximum": 200 },
        "nextOffset": { "type": ["integer", "null"], "minimum": 0 }
      }
    })),
    "workspace_tag_get"
    | "workspace_tag_create"
    | "workspace_tag_rename"
    | "workspace_tag_recolor"
    | "workspace_tag_description_update"
    | "workspace_tag_archive"
    | "workspace_tag_restore" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["id", "name", "colorRole", "archived", "description"],
      "properties": {
        "id": { "type": "string", "format": "uuid" },
        "name": { "type": "string" },
        "colorRole": workspace_tag_color_role_output_schema(),
        "archived": { "type": "boolean" },
        "description": { "type": ["string", "null"] }
      }
    })),
    "workspace_tag_delete_permanently" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["tagId", "deleted"],
      "properties": {
        "tagId": { "type": "string", "format": "uuid" },
        "deleted": { "const": true }
      }
    })),
    "document_tags_get" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["externalId", "tags"],
      "properties": {
        "externalId": { "type": "string" },
        "tags": { "type": "array", "items": workspace_tag_compact_output_schema() }
      }
    })),
    "document_tags_set" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["externalId", "tags"],
      "properties": {
        "externalId": { "type": "string" },
        "tags": { "type": "array", "items": workspace_tag_compact_output_schema() }
      }
    })),
    "document_template_list" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["offset", "limit", "nextOffset", "templates"],
      "properties": {
        "offset": { "type": "integer" },
        "limit": { "type": "integer" },
        "nextOffset": { "type": ["integer", "null"], "minimum": 0 },
        "templates": { "type": "array", "items": document_template_summary_output_schema() }
      }
    })),
    "document_template_get" => Some(document_template_summary_output_schema()),
    "document_template_create" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "externalId", "title", "isTemplate", "documentRevision", "rootRevision",
        "folderId", "folderPath", "entryId", "inputMode"
      ],
      "properties": {
        "externalId": { "type": "string" },
        "title": { "type": "string" },
        "isTemplate": { "type": "boolean", "const": true },
        "documentRevision": { "type": "integer" },
        "rootRevision": { "type": "integer" },
        "folderId": { "type": "string" },
        "folderPath": { "type": "array", "items": { "type": "string" } },
        "entryId": { "type": "string" },
        "inputMode": { "type": "string", "enum": ["fragment", "markdown"] }
      }
    })),
    "document_template_instantiate" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "externalId", "documentRevision", "rootRevision", "folderId", "folderPath", "entryId"
      ],
      "properties": {
        "externalId": { "type": "string" },
        "documentRevision": { "type": "integer" },
        "rootRevision": { "type": "integer" },
        "folderId": { "type": "string" },
        "folderPath": { "type": "array", "items": { "type": "string" } },
        "entryId": { "type": "string" }
      }
    })),
    "document_template_mark" | "document_template_unmark" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["externalId", "isTemplate"],
      "properties": {
        "externalId": { "type": "string" },
        "isTemplate": { "type": "boolean" }
      }
    })),
    "read_doc" => Some(document_read_output_schema()),
    "doc_version_read" => Some(document_version_read_output_schema()),
    "pdf_export_create" | "pdf_export_get" => Some(pdf_export_output_schema()),
    "doc_version_restore" => Some(json!({
      "type": "object", "additionalProperties": false,
      "required": ["workspaceId","externalId","sourceVersionId","versionId","docHistoryId","label","versionNo","sequence","revision","recoveryHistoryId","restoredAt"],
      "properties": {
        "workspaceId":{"type":"string","format":"uuid"},"externalId":{"type":"string"},
        "sourceVersionId":{"type":"string","format":"uuid"},"versionId":{"type":"string","format":"uuid"},
        "docHistoryId":{"type":"integer","minimum":1},"recoveryHistoryId":{"type":"integer","minimum":1},
        "label":{"type":"string","minLength":1},"versionNo":{"type":["integer","null"],"minimum":1},
        "sequence":{"type":"integer","minimum":0},"revision":{"type":"integer","minimum":0},
        "restoredAt":{"type":"string","format":"date-time"}
      }
    })),
    "create_page" => Some(json!({
      "type": "object",
      "required": ["externalId", "title", "created_at", "leaf_sequence", "root_sequence"],
      "properties": {
        "externalId": { "type": "string" }, "title": { "type": "string" },
        "created_at": { "type": "string", "format": "date-time" },
        "leaf_sequence": { "type": "integer" }, "root_sequence": { "type": "integer" }
      }
    })),
    "document_import" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "externalId", "title", "documentRevision", "rootRevision",
        "folderId", "folderPath", "entryId", "blockCount", "inputMode"
      ],
      "properties": {
        "externalId": { "type": "string" },
        "title": { "type": "string" },
        "documentRevision": { "type": "integer" },
        "rootRevision": { "type": "integer" },
        "folderId": { "type": "string" },
        "folderPath": { "type": "array", "items": { "type": "string" } },
        "entryId": { "type": "string" },
        "blockCount": { "type": "integer", "minimum": 0 },
        "inputMode": { "type": "string", "enum": ["fragment", "markdown"] },
        "markdownDiagnosticCount": { "type": "integer", "minimum": 0 }
      }
    })),
    "document_image_insert" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["externalId", "assetRef", "insertedBlockId", "revision"],
      "properties": {
        "externalId": { "type": "string" },
        "assetRef": { "type": "string" },
        "insertedBlockId": { "type": "string" },
        "revision": { "type": "integer" }
      }
    })),
    "document_asset_upload_prepare" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "assetRef", "uploadUrl", "alreadyUploaded"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "assetRef": { "type": "string" },
        "uploadUrl": { "type": ["string", "null"] },
        "alreadyUploaded": { "type": "boolean" }
      }
    })),
    "document_reference_insert" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["sourceExternalId", "targetExternalId", "insertedBlockId", "revision"],
      "properties": {
        "sourceExternalId": { "type": "string" },
        "targetExternalId": { "type": "string" },
        "insertedBlockId": { "type": "string" },
        "revision": { "type": "integer" }
      }
    })),
    "update_doc" => Some(json!({
      "type": "object",
      "$defs": document_read_output_schema()["$defs"].clone(),
      "required": ["externalId", "operation", "sequence", "revision", "affectedBlockIds", "updatedBlocks", "readback", "insertedBlockIds", "removedBlockIds", "recoveryHistoryId"],
      "properties": {
        "externalId": { "type": "string" }, "operation": { "const": "replace_all" },
        "sequence": { "type": "integer" }, "revision": { "type": "integer" },
        "affectedBlockIds": { "type": "array", "items": { "type": "string" } },
        "updatedBlocks": { "type": "array", "items": { "$ref": "#/$defs/block" } },
        "readback": mutation_readback_schema(),
        "insertedBlockIds": { "type": "array", "items": { "type": "string" } },
        "removedBlockIds": { "type": "array", "items": { "type": "string" } },
        "recoveryHistoryId": { "type": ["integer", "null"] }
      }
    })),
    "doc_patch" => Some(json!({
      "type": "object",
      "$defs": document_read_output_schema()["$defs"].clone(),
      "oneOf": [
        {
          "type": "object",
          "required": ["externalId", "operation", "sequence", "revision", "affectedBlockIds", "updatedBlocks", "readback", "insertedBlockIds", "removedBlockIds"],
          "properties": {
            "externalId": { "type": "string" }, "operation": { "type": "string", "not": { "const": "update_title" } },
            "sequence": { "type": "integer" }, "revision": { "type": "integer" },
            "affectedBlockIds": { "type": "array", "items": { "type": "string" } },
            "updatedBlocks": { "type": "array", "items": { "$ref": "#/$defs/block" } },
            "readback": mutation_readback_schema(),
            "insertedBlockIds": { "type": "array", "items": { "type": "string" } },
            "removedBlockIds": { "type": "array", "items": { "type": "string" } }
          }
        },
        {
          "type": "object",
          "required": ["externalId", "operation", "revision", "affectedBlockIds", "leafSequence", "rootSequence", "updatedAt"],
          "properties": {
            "externalId": { "type": "string" }, "operation": { "const": "update_title" },
            "revision": { "type": "integer" }, "affectedBlockIds": { "type": "array", "items": { "type": "string" } },
            "leafSequence": { "type": "integer" }, "rootSequence": { "type": "integer" },
            "updatedAt": { "type": "string", "format": "date-time" }
          }
        }
      ]
    })),
    "delete_page" => Some(json!({
      "type": "object", "required": ["externalId", "deleted_at", "root_sequence"],
      "properties": {
        "externalId": { "type": "string" },
        "deleted_at": { "type": "string", "format": "date-time" }, "root_sequence": { "type": "integer" }
      }
    })),
    "restore_page" => Some(json!({
      "type": "object", "required": ["externalId", "restored_at", "root_sequence"],
      "properties": {
        "externalId": { "type": "string" },
        "restored_at": { "type": "string", "format": "date-time" }, "root_sequence": { "type": "integer" }
      }
    })),
    "page_projection_scan" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "items", "nextCursor", "observedRootSequence", "completeness", "healthy"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "items": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["sourceId", "externalDocId", "internalSourceId", "sqlPresent", "rootPresent", "leafPresent", "rootEntryCount", "identityConflict", "findings"],
            "properties": {
              "sourceId": { "type": "string" },
              "externalDocId": { "type": ["string", "null"] },
              "internalSourceId": { "type": ["string", "null"], "format": "uuid" },
              "sqlPresent": { "type": "boolean" },
              "rootPresent": { "type": "boolean" },
              "leafPresent": { "type": "boolean" },
              "rootEntryCount": { "type": "integer" },
              "identityConflict": { "type": "boolean" },
              "findings": { "$ref": "#/$defs/findings" }
            }
          }
        },
        "nextCursor": { "type": ["string", "null"] },
        "observedRootSequence": { "type": "integer" },
        "completeness": { "type": "string", "enum": ["complete", "incomplete"] },
        "healthy": { "type": "boolean" }
      },
      "$defs": {
        "findings": {
          "type": "array",
          "items": {
            "type": "object",
            "additionalProperties": false,
            "required": ["externalDocId", "internalSourceId", "driftClass", "repairable", "reason"],
            "properties": {
              "externalDocId": { "type": ["string", "null"] },
              "internalSourceId": { "type": ["string", "null"], "format": "uuid" },
              "driftClass": { "type": "string", "enum": ["missing_root_entry", "missing_sql_metadata", "missing_leaf", "title_mismatch", "trash_mismatch", "orphan"] },
              "repairable": { "type": "boolean" },
              "reason": { "type": "string" }
            }
          }
        }
      }
    })),
    "page_projection_inspect" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "externalDocId", "sqlPresent", "rootPresent", "leafPresent", "normalizedTitle", "isTrashed", "findings", "fingerprint"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalDocId": { "type": "string" },
        "sqlPresent": { "type": "boolean" },
        "rootPresent": { "type": "boolean" },
        "leafPresent": { "type": "boolean" },
        "normalizedTitle": { "type": ["string", "null"] },
        "isTrashed": { "type": ["boolean", "null"] },
        "findings": {
          "type": "array",
          "items": {
            "type": "object", "additionalProperties": false,
            "required": ["externalDocId", "internalSourceId", "driftClass", "repairable", "reason"],
            "properties": {
              "externalDocId": { "type": ["string", "null"] },
              "internalSourceId": { "type": ["string", "null"], "format": "uuid" },
              "driftClass": { "type": "string", "enum": ["missing_root_entry", "missing_sql_metadata", "missing_leaf", "title_mismatch", "trash_mismatch", "orphan"] },
              "repairable": { "type": "boolean" }, "reason": { "type": "string" }
            }
          }
        },
        "fingerprint": { "type": "string" }
      }
    })),
    "page_projection_repair" => Some(json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["externalDocId", "fingerprint", "mode", "changed", "findings", "commit"],
      "properties": {
        "externalDocId": { "type": "string" },
        "fingerprint": { "type": "string" },
        "mode": { "type": "string", "enum": ["dry_run", "apply"] },
        "changed": { "type": "boolean" },
        "findings": {
          "type": "array",
          "items": {
            "type": "object", "additionalProperties": false,
            "required": ["externalDocId", "internalSourceId", "driftClass", "repairable", "reason"],
            "properties": {
              "externalDocId": { "type": ["string", "null"] },
              "internalSourceId": { "type": ["string", "null"], "format": "uuid" },
              "driftClass": { "type": "string", "enum": ["missing_root_entry", "missing_sql_metadata", "missing_leaf", "title_mismatch", "trash_mismatch", "orphan"] },
              "repairable": { "type": "boolean" }, "reason": { "type": "string" }
            }
          }
        },
        "commit": {
          "oneOf": [
            { "type": "null" },
            {
              "type": "object", "additionalProperties": false,
              "required": ["changed", "leafSequence"],
              "properties": {
                "changed": { "type": "boolean" },
                "leafSequence": { "type": ["integer", "null"] }
              }
            }
          ]
        }
      }
    })),
    _ => None,
  }
}

pub(super) fn document_template_summary_output_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["externalId", "title", "isTemplate", "requiredVariables"],
    "properties": {
      "externalId": { "type": "string" },
      "title": { "type": "string" },
      "isTemplate": { "type": "boolean", "const": true },
      "requiredVariables": { "type": "array", "items": { "type": "string" }, "uniqueItems": true }
    }
  })
}

// Keep this native command schema outside the catalog's large macro expansion.
pub(super) fn document_patch_tool_definition() -> Value {
  json!({
    "name": "doc_patch",
    "description": "Patches native content/title without a document export/import roundtrip. Read the target/section first and pass expected_revision plus an idempotency key; use strict_loss=true for deprecated Markdown input. Native citations, local footnotes and callouts remain native, and unrelated imported properties are retained. On conflict reread; after a lost response retry identical arguments with the same key. Each call commits independently. Requires write:docs and current document Update.",
    "inputSchema": {
      "type": "object",
      "required": ["workspace_id", "external_id", "operation", "idempotency_key"],
      "properties": {
        "workspace_id": { "type": "string", "format": "uuid" },
        "external_id": { "type": "string" },
        "operation": {
          "type": "string",
          "enum": DOCUMENT_PATCH_OPERATIONS
        },
        "title": { "type": "string", "minLength": 1, "maxLength": 1024 },
        "expected_revision": { "type": "integer", "minimum": 0, "description": "Optional current document revision from read_doc; stale writes fail with a conflict." },
        "fragment": { "$ref": "#/$defs/documentFragment" },
        "content_markdown": {
          "type": "string",
          "maxLength": 1048576,
          "description": "Deprecated input boundary normalized into DocumentFragment before mutation."
        },
        "block_id": {
          "type": "string",
          "minLength": 1,
          "description": "Stable target block ID for insert_after_block and replace_block."
        },
        "after_block_id": { "type": "string", "minLength": 1 },
        "parent_block_id": { "type": "string", "minLength": 1 },
        "source_block_id": {"type":"string", "minLength":1},
        "position": {"type":"integer", "minimum":0, "maximum":u32::MAX},
        "block_kind": {"enum":["paragraph","quote","heading1","heading2","heading3","heading4","heading5","heading6","bulleted","numbered","todo"], "description":"Same-flavour conversion retains ID; paragraph/list conversion returns a fresh inserted ID and retires the old ID."},
        "start": { "type": "integer", "minimum": 0, "maximum": u32::MAX },
        "end": { "type": "integer", "minimum": 0, "maximum": u32::MAX },
        "replacement": { "type": "string", "maxLength": 1048576 },
        "replacement_spans": document_text_spans_schema(),
        "annotation_id": {"type":"string","minLength":1,"maxLength":4096,"description":"Existing native inline annotation identity on the selected block/cell. Supply start from the first run of its contiguous body (with the usual range_unit); edit_annotation replaces the full literal body, preserving identity. Empty replacement removes it."},
        "text_field": {"enum":["text","title"],"description":"Target text field."},
        "range_unit": { "type": "string", "enum": ["utf8_bytes", "utf16_code_units", "unicode_scalars"], "description": "Text positions use UTF-8 bytes when omitted. Explicit UTF-16 code units or Unicode scalars are converted to native offsets; encoding boundaries are required, not grapheme boundaries." },
        "expected_text": { "type": "string", "maxLength": 1048576, "description": "Optional exact original selected text, or the complete contiguous literal body for edit_annotation. Compared under the content lock before editing; no Unicode normalization is applied." },
        "formatting": { "$ref": "#/$defs/documentTextFormatting" },
        "after_row_id": { "type": "string", "minLength": 1 },
        "after_column_id": { "type": "string", "minLength": 1 },
        "row_id": { "type": "string", "minLength": 1 },
        "column_id": { "type": "string", "minLength": 1 },
        "colspan": { "type": "integer", "minimum": 1, "maximum": 100, "description": "Merged column width for merge_table_cells." },
        "rowspan": { "type": "integer", "minimum": 1, "maximum": 2000, "description": "Merged row height for merge_table_cells." },
        "properties": {"anyOf":[{"$ref":"#/$defs/documentBlockProperties"},table_coordinate_properties_schema(false)]},
        "heading": {
          "type": "string",
          "minLength": 1,
          "maxLength": 512,
          "description": "Heading text or markdown heading marker used by heading operations."
        },
        "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 }
      },
      "$defs": {
        "documentFragment": {
          "type": "object",
          "required": ["blocks"],
          "properties": {
            "blocks": { "type": "array", "minItems": 1, "items": { "type": "object", "required": ["type"] } }
          }
        },
        "documentTextFormatting": document_text_formatting_schema(),
        "documentBlockProperties": document_block_properties_schema()
      }
    }
  })
}

// Keep the operation slice outside the large schema macro so its expansion
// depth stays bounded. patch_operation_fields validates every published name.
pub(super) const DOCUMENT_PATCH_OPERATIONS: &[&str] = &[
  "append_blocks",
  "prepend_blocks",
  "insert_after_block",
  "replace_block",
  "replace_heading_section",
  "append_to_heading",
  "append",
  "prepend",
  "update_title",
  "delete_block",
  "move_block",
  "convert_block",
  "duplicate_block",
  "split_block",
  "join_blocks",
  "edit_text",
  "edit_annotation",
  "format_text",
  "edit_table_cell",
  "merge_table_cells",
  "unmerge_table_cells",
  "insert_table_row",
  "delete_table_row",
  "move_table_row",
  "duplicate_table_row",
  "clear_table_row",
  "insert_table_column",
  "delete_table_column",
  "move_table_column",
  "duplicate_table_column",
  "clear_table_column",
  "update_table_row_properties",
  "update_table_column_properties",
  "update_block_properties",
  "update_citation",
];

/// Required fields, optional destinations and fragment admission. The wire
/// schema and execution share this table so non-fragment edits stay callable.
pub(crate) fn patch_operation_fields(
  operation: &str,
) -> Option<(&'static [&'static str], &'static [&'static str], bool)> {
  Some(match operation {
    "append" | "append_blocks" | "prepend" | "prepend_blocks" => (&[], &[], true),
    "insert_after_block" | "replace_block" => (&["block_id"], &[], true),
    "replace_heading_section" | "append_to_heading" => (&["heading"], &[], true),
    "delete_block" => (&["block_id"], &[], false),
    "move_block" => (&["block_id"], &["after_block_id", "parent_block_id"], false),
    "edit_annotation" => (
      &["block_id", "annotation_id", "start", "replacement"],
      &["range_unit", "expected_text", "row_id", "column_id"],
      false,
    ),
    "edit_text" => (
      &["block_id", "start", "end"],
      &[
        "replacement",
        "replacement_spans",
        "text_field",
        "range_unit",
        "expected_text",
      ],
      false,
    ),
    "insert_table_row" => (&["block_id"], &["after_row_id"], false),
    "delete_table_row" => (&["block_id", "row_id"], &[], false),
    "move_table_row" => (&["block_id", "row_id"], &["after_row_id"], false),
    "duplicate_table_row" => (&["block_id", "row_id"], &[], false),
    "clear_table_row" => (&["block_id", "row_id"], &[], false),
    "insert_table_column" => (&["block_id"], &["after_column_id"], false),
    "delete_table_column" => (&["block_id", "column_id"], &[], false),
    "move_table_column" => (&["block_id", "column_id"], &["after_column_id"], false),
    "duplicate_table_column" => (&["block_id", "column_id"], &[], false),
    "clear_table_column" => (&["block_id", "column_id"], &[], false),
    "edit_table_cell" => (
      &["block_id", "row_id", "column_id", "start", "end"],
      &["replacement", "replacement_spans", "range_unit", "expected_text"],
      false,
    ),
    "format_text" => (
      &["block_id", "start", "end", "formatting"],
      &["row_id", "column_id", "range_unit", "expected_text"],
      false,
    ),
    "duplicate_block" => (&["block_id"], &[], false),
    "split_block" => (&["block_id", "position"], &["range_unit"], false),
    "join_blocks" => (&["block_id", "source_block_id"], &[], false),
    "convert_block" => (&["block_id", "block_kind"], &[], false),
    "update_block_properties" => (&["block_id", "properties"], &[], false),
    "update_citation" => (&["label"], &["new_label", "reference"], false),
    "merge_table_cells" => (&["block_id", "row_id", "column_id", "colspan", "rowspan"], &[], false),
    "unmerge_table_cells" => (&["block_id", "row_id", "column_id"], &[], false),
    "update_table_row_properties" => (&["block_id", "row_id", "properties"], &[], false),
    "update_table_column_properties" => (&["block_id", "column_id", "properties"], &[], false),
    "update_title" => (&["title"], &[], false),
    _ => return None,
  })
}

pub(super) fn bind_patch_operation_schema(schema: &mut Value) {
  let operations = schema["properties"]["operation"]["enum"]
    .as_array()
    .expect("patch operations");
  let fields = [
    "title",
    "fragment",
    "content_markdown",
    "block_id",
    "after_block_id",
    "parent_block_id",
    "block_kind",
    "position",
    "source_block_id",
    "after_row_id",
    "after_column_id",
    "start",
    "end",
    "replacement",
    "replacement_spans",
    "annotation_id",
    "text_field",
    "formatting",
    "row_id",
    "column_id",
    "colspan",
    "rowspan",
    "range_unit",
    "expected_text",
    "properties",
    "heading",
    "strict_loss",
    "label",
    "new_label",
    "reference",
  ];
  let variants: Vec<_> = operations
    .iter()
    .map(|operation| {
      let (required, optional, fragment) =
        patch_operation_fields(operation.as_str().expect("operation name")).expect("operation contract");
      let forbidden: Vec<_> = fields
        .iter()
        .filter(|key| {
          !required.contains(key)
            && !optional.contains(key)
            && !(fragment && ["fragment", "content_markdown", "strict_loss"].contains(key))
        })
        .map(|key| json!({"required": [key]}))
        .collect();
      let mut variant =
        json!({"properties": {"operation": {"const": operation}}, "required": required, "not": {"anyOf": forbidden}});
      if matches!(operation.as_str(), Some("edit_text" | "edit_table_cell")) {
        variant["oneOf"] = json!([{"required":["replacement"]},{"required":["replacement_spans"]}]);
      }
      if operation == "edit_text" {
        variant["allOf"] = json!([{"if":{"properties":{"text_field":{"const":"title"}},"required":["text_field"]},"then":{"required":["replacement"],"properties":{"replacement":{"not":{"pattern":"[\\r\\n]"}}},"not":{"required":["replacement_spans"]}}}]);
      }
      if operation == "update_block_properties" { variant["properties"]["properties"] = document_block_properties_schema(); }
      if operation == "update_citation" {
        // At least one of new_label/reference is required; both may be supplied
        // for a simultaneous rename and source change.
        variant["anyOf"] = json!([{"required":["new_label"]},{"required":["reference"]}]);
      }
      if operation == "update_table_row_properties" { variant["properties"]["properties"] = table_coordinate_properties_schema(true); }
      if operation == "update_table_column_properties" { variant["properties"]["properties"] = table_coordinate_properties_schema(false); }
      if matches!(operation.as_str(), Some("format_text" | "edit_annotation")) {
        variant["oneOf"] = json!([
          {"not":{"anyOf":[{"required":["row_id"]},{"required":["column_id"]}]}},
          {"required":["row_id","column_id"]}
        ]);
      }
      if fragment {
        variant["oneOf"] = json!([{"required": ["fragment"]}, {"required": ["content_markdown"]}]);
      }
      variant
    })
    .collect();
  // The citation fields are admitted at the top level so `additionalProperties:
  // false` does not reject valid `update_citation` calls; every other operation
  // forbids them through its variant's `not` clause.
  schema["properties"]["label"] = json!({"type":"string","minLength":1,"maxLength":512,"description":"Existing citation source label (normalized comparison)."});
  schema["properties"]["new_label"] = json!({"type":"string","minLength":1,"maxLength":512,"description":"Replacement source label; omit to keep the current label."});
  schema["properties"]["reference"] = citation_reference_schema();
  schema["oneOf"] = json!(variants);
  schema["additionalProperties"] = json!(false);
}

pub(super) fn document_version_restore_tool_definition() -> Value {
  json!({
    "name": "doc_version_restore",
    "description": "Restores one exact named content snapshot through the atomic history owner. Read the current revision first; confirm_restore=true, expected_revision and an idempotency key are required. Preserves pre-restore recovery and current native workflow/type/deadline fields; recovery does not claim historical metadata or source verification. Current write:docs and document Update also gate identical committed replay.",
    "inputSchema": {
      "type":"object","additionalProperties":false,
      "required":["workspace_id","external_id","version_id","confirm_restore","expected_revision","idempotency_key"],
      "properties": {
        "workspace_id":{"type":"string","format":"uuid"},"external_id":{"type":"string","minLength":1},
        "version_id":{"type":"string","format":"uuid"},"confirm_restore":{"const":true},
        "expected_revision":{"type":"integer","minimum":0},"idempotency_key":{"type":"string","minLength":1,"maxLength":160}
      }
    }
  })
}

pub(super) fn document_version_read_tool_definition() -> Value {
  json!({
    "name": "doc_version_read",
    "description": "Reads one immutable named content version with bounded structured pagination. Current workspace membership, document Read and read:docs apply on every page. No nearest-time/live fallback; current native metadata is not historical metadata captured with this content.",
    "inputSchema": {
      "type": "object", "required": ["workspace_id", "external_id", "version_id"], "additionalProperties": false,
      "properties": {
        "workspace_id": {"type": "string", "format": "uuid"},
        "external_id": {"type": "string", "minLength": 1},
        "version_id": {"type": "string", "format": "uuid"},
        "cursor": {"type": "string", "description": "Opaque nextCursor from this exact version and reader."},
        "limit": {"type": "integer", "minimum": 1, "maximum": 200, "default": 50}
      }
    }
  })
}

pub(super) fn document_version_read_output_schema() -> Value {
  let read = document_read_output_schema();
  let mut schema = read["oneOf"][0].clone();
  schema["$defs"] = read["$defs"].clone();
  let required = schema["required"].as_array_mut().expect("structured fields");
  required.retain(|field| field != "revision");
  required.extend([json!("versionId"), json!("docHistoryId")]);
  let properties = schema["properties"].as_object_mut().expect("structured properties");
  properties.remove("revision");
  properties.remove("selection");
  properties.insert("versionId".into(), json!({"type": "string", "format": "uuid"}));
  properties.insert("docHistoryId".into(), json!({"type": "integer", "minimum": 1}));
  properties.get_mut("projection").expect("projection schema")["properties"]["source"] =
    json!({"const": "named_version_snapshot"});
  schema
}

pub(super) fn native_text_output_schema() -> Value {
  let mut span_properties = serde_json::Map::new();
  for name in [
    "bold",
    "italic",
    "strike",
    "code",
    "underline",
    "superscript",
    "subscript",
    "protected",
  ] {
    span_properties.insert(name.into(), json!({"type":"boolean"}));
  }
  for name in ["color", "background", "labelTone", "link", "text", "fontFamily"] {
    span_properties.insert(name.into(), json!({"type":["string","null"]}));
  }
  span_properties.insert("fontSize".into(), json!({"type":"integer","minimum":6,"maximum":200}));
  for name in ["start", "end"] {
    span_properties.insert(name.into(), json!({"type":"integer","minimum":0,"maximum":u32::MAX}));
  }
  span_properties.insert("mention".into(), json!({"type":"object","required":["member"],"additionalProperties":false,"properties":{"member":{"type":"string","minLength":1}}}));
  span_properties.insert("annotationId".into(), json!({"type":"string","minLength":1}));
  span_properties.insert("reference".into(), json!({"type":"object","required":["pageId"],"additionalProperties":false,"properties":{"pageId":{"type":"string"},"title":{"type":"string"}}}));
  span_properties.insert("latex".into(), json!({"type":"string"}));
  span_properties.insert(
    "footnote".into(),
    json!({"type":"object","required":["label"],"additionalProperties":false,"properties":{
      "label":{"type":"string"},
      "definitionId":{"type":"string"},
      "reference":{"type":"object"}
    }}),
  );
  let mut native_properties = serde_json::Map::new();
  for name in [
    "type",
    "textAlign",
    "presentation",
    "backgroundColorName",
    "appearance",
    "language",
    "caption",
    "latex",
  ] {
    native_properties.insert(name.into(), json!({"type":["string","null"]}));
  }
  for name in [
    "collapsed",
    "checked",
    "foldable",
    "defaultOpen",
    "wrap",
    "preview",
    "lineNumber",
  ] {
    native_properties.insert(name.into(), json!({"type":["boolean","null"]}));
  }
  native_properties.insert("headerRows".into(), json!({"type":"integer","minimum":0}));
  native_properties.insert("density".into(), json!({"type":"string"}));
  for name in ["rows", "columns"] {
    native_properties.insert(name.into(), json!({"type":"object","additionalProperties":{"type":"object","additionalProperties":false,"properties":{
      "rowId":{"type":"string"},"columnId":{"type":"string"},"order":{"type":"string"},"backgroundColor":{"type":"string"},"textAlign":{"type":"string"},"width":{"type":"number"},
      "repeat":{"type":"object","additionalProperties":false,"properties":{"source":{"type":"string"},"alias":{"type":"string"}}}
    }}}));
  }
  native_properties.insert("order".into(), json!({"type":["number","null"]}));
  native_properties.insert("label".into(), json!({"type":["string","null"]}));
  native_properties.insert("placement".into(), json!({"type":["string","null"]}));
  native_properties.insert("numberStyle".into(), json!({"type":["string","null"]}));
  native_properties.insert("citation".into(), json!({"type":"object","required":["label"],"additionalProperties":false,"properties":{"label":{"type":"string"},"reference":{"type":"object"}}}));
  native_properties.insert("icon".into(),json!({"type":"object","additionalProperties":false,"properties":{"type":{"type":"string"},"unicode":{"type":"string"},"name":{"type":"string"},"color":{"type":"string"}}}));
  json!({"type":"object", "additionalProperties":false, "required":["kind","fields"], "properties":{
    "kind":{"type":"string", "enum":["myoxus:paragraph","myoxus:list","myoxus:callout","myoxus:code","myoxus:table","myoxus:latex","myoxus:mermaid","myoxus:bpmn","myoxus:annotation","myoxus:page","myoxus:note","myoxus:footnote-definition","myoxus:bookmark","myoxus:embed-linked-doc","myoxus:embed-synced-doc","myoxus:table-of-contents","myoxus:document-index","myoxus:event","myoxus:attachment"]},
    "properties":{"type":"object", "additionalProperties":false,"properties":native_properties},
    "fields":{"type":"array", "items":{"type":"object", "additionalProperties":false, "required":["field","rangeUnit","length","spans"],"properties":{
      "field":{"enum":["text","title","source"]}, "rowId":{"type":"string"}, "columnId":{"type":"string"},
      "rangeUnit":{"const":"utf8_bytes"}, "length":{"type":"integer","minimum":0,"maximum":u32::MAX},
      "spans":{"type":"array","items":{"type":"object", "additionalProperties":false,
        "required":["start","end","text","bold","italic","strike","code","underline","link","color","background","labelTone","protected"],
        "properties":span_properties}}
    }}}
  }})
}

pub(super) fn document_read_output_schema() -> Value {
  let inline_text = json!({
    "type": "object",
    "required": ["text", "bold", "italic", "strike", "code", "link"],
    "additionalProperties": false,
    "properties": {
      "text": { "type": "string" },
      "bold": { "type": "boolean" },
      "italic": { "type": "boolean" },
      "strike": { "type": "boolean" },
      "superscript": { "type": "boolean" },
      "subscript": { "type": "boolean" },
      "font_size": { "type": "integer", "minimum": 6, "maximum": 200 },
      "code": { "type": "boolean" },
      "link": { "type": ["string", "null"] },
      "local_footnote": {
        "type": "object", "required": ["definition_id", "label", "reference_id", "resolved", "placement", "number"], "additionalProperties": false,
        "properties": {
          "definition_id": { "type": "string" }, "label": { "type": "string" }, "reference_id": { "type": "string" },
          "resolved": { "type": "boolean" }, "placement": { "enum": ["footnote", "endnote", null] },
          "number_style": { "enum": ["decimal", "lower-roman"] },
          "number": { "type": ["integer", "null"], "minimum": 1 }
        }
      }
    }
  });
  let block_id = json!({ "type": "string", "minLength": 1 });
  let text_block = |kind: &str| {
    json!({
      "type": "object",
      "required": ["kind", "blockId", "text"],
      "additionalProperties": false,
      "properties": {
        "kind": { "const": kind },
        "blockId": block_id.clone(),
        "text": { "type": "array", "items": inline_text.clone() }
      }
    })
  };
  let mut block = json!({
    "oneOf": [
      text_block("paragraph"),
      {
        "type": "object", "required": ["kind", "blockId", "level", "text"], "additionalProperties": false,
        "properties": {
          "kind": { "const": "heading" }, "blockId": block_id.clone(),
          "level": { "type": "integer", "minimum": 1, "maximum": 6 },
          "text": { "type": "array", "items": inline_text.clone() }
        }
      },
      {
        "type": "object", "required": ["kind", "blockId", "list"], "additionalProperties": false,
        "properties": {
          "kind": { "const": "list" }, "blockId": block_id.clone(),
          "list": {
            "type": "object", "required": ["kind", "items"], "additionalProperties": false,
            "properties": {
              "kind": { "type": "string", "enum": ["bulleted", "numbered", "todo"] },
              "items": { "type": "array", "items": {
                "type": "object", "required": ["blockId", "text", "todoChecked", "children"], "additionalProperties": false,
                "properties": {
                  "blockId": block_id.clone(),
                  "text": { "type": "array", "items": inline_text.clone() },
                  "todoChecked": { "type": ["boolean", "null"] },
                  "children": { "type": "array", "items": { "$ref": "#/$defs/block" } }
                }
              }}
            }
          }
        }
      },
      text_block("quote"),
      {
        "type": "object", "required": ["kind", "blockId", "text", "appearance", "children"], "additionalProperties": false,
        "properties": {
          "kind": { "const": "callout" }, "blockId": block_id.clone(),
          "text": { "type": "array", "items": inline_text.clone() },
          "appearance": { "enum": ["soft", "accent", "outline"] },
          "title": { "type": "string" },
          "children": { "type": "array", "items": { "$ref": "#/$defs/block" } }
        }
      },
      {
        "type": "object", "required": ["kind", "blockId", "label", "placement", "number", "referenceOrder", "children", "backlinks"], "additionalProperties": false,
        "properties": {
          "kind": { "const": "footnote_definition" }, "blockId": block_id.clone(), "label": { "type": "string" },
          "placement": { "enum": ["footnote", "endnote", null] }, "numberStyle": { "enum": ["decimal", "lower-roman"] }, "number": { "type": ["integer", "null"], "minimum": 1 },
          "referenceOrder": { "type": ["integer", "null"], "minimum": 0 },
          "children": { "type": "array", "items": { "$ref": "#/$defs/block" } },
          "backlinks": { "type": "array", "items": { "type": "string" } }
        }
      },
      {
        "type": "object", "required": ["kind", "blockId", "language", "text"], "additionalProperties": false,
        "properties": {
          "kind": { "const": "code" }, "blockId": block_id.clone(),
          "language": { "type": ["string", "null"] }, "text": { "type": "string" }
        }
      },
      {
        "type": "object", "required": ["kind", "blockId", "source", "title", "caption"], "additionalProperties": false,
        "properties": {
          "kind": { "const": "mermaid" }, "blockId": block_id.clone(), "source": { "type": "string" },
          "title": { "type": "string" }, "caption": { "type": "string" }
        }
      },
      {
        "type": "object", "required": ["kind", "blockId", "xml", "title"], "additionalProperties": false,
        "properties": {
          "kind": { "const": "bpmn" }, "blockId": block_id.clone(), "xml": { "type": "string" },
          "title": { "type": "string" }, "caption": { "type": "string" }
        }
      },
      {
        "type": "object", "required": ["kind", "blockId", "sourceId", "name"], "additionalProperties": false,
        "properties": {
          "kind": { "const": "attachment" }, "blockId": block_id.clone(),
          "sourceId": { "type": "string" }, "name": { "type": "string" },
          "size": { "type": "integer", "minimum": 0 }, "mimeType": { "type": "string" },
          "caption": { "type": "string" }
        }
      },
      {
        "type": "object", "required": ["kind", "blockId", "pageId"], "additionalProperties": false,
        "properties": {
          "kind": { "const": "embed_synced_doc" }, "blockId": block_id.clone(),
          "pageId": { "type": "string" }, "caption": { "type": "string" }
        }
      },
      {
        "type": "object", "required": ["kind", "blockId", "title", "minLevel", "maxLevel"], "additionalProperties": false,
        "properties": {
          "kind": { "const": "table_of_contents" }, "blockId": block_id.clone(),
          "title": { "type": "string" }, "minLevel": { "type": "integer", "minimum": 1, "maximum": 6 },
          "maxLevel": { "type": "integer", "minimum": 1, "maximum": 6 }
        }
      },
      {
        "type": "object", "required": ["kind", "blockId", "title"], "additionalProperties": false,
        "properties": {
          "kind": { "const": "document_index" }, "blockId": block_id.clone(),
          "folderId": { "type": "string" }, "title": { "type": "string" }
        }
      },
      {
        "type": "object", "required": ["kind", "blockId", "eventId"], "additionalProperties": false,
        "properties": {
          "kind": { "const": "event" }, "blockId": block_id.clone(),
          "eventId": { "type": "string" }
        }
      },
      {
        "type": "object", "required": ["kind", "blockId"], "additionalProperties": false,
        "properties": { "kind": { "const": "divider" }, "blockId": block_id.clone() }
      },
      {
        "type": "object", "required": ["kind", "blockId", "asset"], "additionalProperties": false,
        "properties": {
          "kind": { "const": "image" }, "blockId": block_id.clone(), "asset": { "$ref": "#/$defs/assetRef" }
        }
      },
      {
        "type": "object", "required": ["kind", "blockId", "url", "title"], "additionalProperties": false,
        "properties": {
          "kind": { "const": "bookmark_card" }, "blockId": block_id.clone(),
          "url": { "type": "string" }, "title": { "type": "string" }
        }
      },
      {
        "type": "object", "required": ["kind", "blockId", "rows"], "additionalProperties": false,
        "properties": {
          "kind": { "const": "table" }, "blockId": block_id.clone(),
          "headerRows": { "type": "integer", "minimum": 0 },
          "appearance": { "enum": ["grid", "ruled", "plain"] },
          "density": { "enum": ["normal", "compact"] },
          "cellSpans": {
            "type": "array",
            "items": {
              "type": "object",
              "required": ["row", "column", "colspan", "rowspan"],
              "additionalProperties": false,
              "properties": {
                "row": { "type": "integer", "minimum": 0 },
                "column": { "type": "integer", "minimum": 0 },
                "colspan": { "type": "integer", "minimum": 1 },
                "rowspan": { "type": "integer", "minimum": 1 }
              }
            }
          },
          "rows": { "type": "array", "items": { "type": "array", "items": {
            "type": "array", "items": inline_text.clone()
          }}}
        }
      },
      {
        "type": "object", "required": ["kind", "blockId"], "additionalProperties": false,
        "properties": { "kind": { "const": "table_placeholder" }, "blockId": block_id.clone() }
      },
      {
        "type": "object", "required": ["kind", "blockId", "flavour"], "additionalProperties": false,
        "properties": {
          "kind": { "const": "unsupported_block" }, "blockId": block_id, "flavour": { "type": "string" }
        }
      }
    ]
  });
  for variant in block["oneOf"].as_array_mut().expect("block variants") {
    variant["properties"]
      .as_object_mut()
      .expect("block properties")
      .insert("native".into(), json!({"$ref":"#/$defs/nativeText"}));
  }
  block["oneOf"][2]["properties"]["list"]["properties"]["items"]["items"]["properties"]
    .as_object_mut()
    .expect("list item properties")
    .insert("native".into(), json!({"$ref":"#/$defs/nativeText"}));
  json!({
    "type": "object",
    "oneOf": [
      {
        "type": "object",
        "required": ["schemaVersion", "revision", "document", "projection", "page"],
        "additionalProperties": false,
        "properties": {
          "schemaVersion": { "const": "myoxus.document-projection.v1" },
          "revision": { "type": "integer", "minimum": 0 },
          "document": {
            "type": "object",
            "required": ["workspaceId", "externalId", "title", "metadataBadges", "blocks", "assets"],
            "additionalProperties": false,
            "properties": {
              "workspaceId": { "type": "string", "format": "uuid" },
              "externalId": { "type": "string" },
              "title": { "type": "string" },
              "metadataBadges": { "type": "array", "items": { "$ref": "#/$defs/documentBadge" } },
              "editorKind": { "type": "string", "enum": ["standard", "workbook", "text_document"] },
              "primaryMode": { "type": "string", "enum": ["page", "edgeless", "presentation"] },
              "workbookSummary": {
                "type": "object",
                "required": ["headId", "revisionId", "signed", "calculation", "sheets", "guidance"],
                "additionalProperties": false,
                "properties": {
                  "headId": { "type": "string", "format": "uuid" },
                  "revisionId": { "type": "string", "format": "uuid" },
                  "signed": { "type": "boolean" },
                  "calculation": { "type": "string", "enum": ["imported", "updated", "pending", "requires_excel"] },
                  "sheets": {
                    "type": "array",
                    "items": {
                      "type": "object",
                      "required": ["id", "name", "active", "rowCount", "columnCount", "frozenRows", "frozenColumns", "protected"],
                      "additionalProperties": false,
                      "properties": {
                        "id": { "type": "string", "format": "uuid" },
                        "name": { "type": "string" },
                        "active": { "type": "boolean" },
                        "rowCount": { "type": "integer", "minimum": 0 },
                        "columnCount": { "type": "integer", "minimum": 0 },
                        "frozenRows": { "type": "integer", "minimum": 0 },
                        "frozenColumns": { "type": "integer", "minimum": 0 },
                        "protected": { "type": "boolean" }
                      }
                    }
                  },
                  "guidance": { "type": "string" }
                }
              },
              "presentationSummary": {
                "type": "object",
                "required": ["slideCount", "slides", "guidance"],
                "additionalProperties": false,
                "properties": {
                  "slideCount": { "type": "integer", "minimum": 0 },
                  "templateId": { "type": "string" },
                  "aspectRatio": { "type": "string" },
                  "slideSize": {
                    "type": "object",
                    "required": ["width", "height"],
                    "additionalProperties": false,
                    "properties": {
                      "width": { "type": "number" },
                      "height": { "type": "number" }
                    }
                  },
                  "slides": {
                    "type": "array",
                    "items": {
                      "type": "object",
                      "required": ["frameId", "slideNumber", "title", "hidden"],
                      "additionalProperties": false,
                      "properties": {
                        "frameId": { "type": "string" },
                        "slideNumber": { "type": "integer", "minimum": 1 },
                        "title": { "type": "string" },
                        "slideLayout": { "type": "string" },
                        "hidden": { "type": "boolean" }
                      }
                    }
                  },
                  "guidance": { "type": "string" }
                }
              },
              "blocks": { "type": "array", "items": { "$ref": "#/$defs/block" } },
              "tableIdentities": { "type": "object", "additionalProperties": {
                "type": "object", "required": ["rowIds", "columnIds"], "additionalProperties": false,
                "properties": {
                  "rowIds": {"type": "array", "minItems": 0, "uniqueItems": true, "items": {"type": "string", "minLength": 1}},
                  "columnIds": {"type": "array", "minItems": 0, "uniqueItems": true, "items": {"type": "string", "minLength": 1}}
                }
              }},
              "assets": { "type": "array", "items": { "$ref": "#/$defs/documentAsset" } }
            }
          },
          "selection": {
            "type": "object", "required": ["selector", "complete", "totalBlocks", "identities"], "additionalProperties": false,
            "properties": {
              "selector": { "oneOf": [
                { "type": "object", "required": ["kind", "blockId"], "additionalProperties": false, "properties": { "kind": { "enum": ["block", "section"] }, "blockId": { "type": "string", "minLength": 1 } } },
                { "type": "object", "required": ["kind"], "additionalProperties": false, "properties": { "kind": { "const": "outline" } } }
              ] },
              "complete": { "type": "boolean" }, "totalBlocks": { "type": "integer", "minimum": 0 },
              "identities": { "type": "array", "maxItems": 200, "items": {
                "type": "object", "required": ["blockId", "parentIds", "parentCount", "parentsComplete", "childIds", "childCount", "childrenComplete", "context"], "additionalProperties": false,
                "properties": {
                  "blockId": { "type": "string" },
                  "parentIds": { "type": "array", "maxItems": 200, "items": { "type": "string" } },
                  "parentCount": { "type": "integer", "minimum": 0 }, "parentsComplete": { "type": "boolean" },
                  "childIds": { "type": "array", "maxItems": 200, "items": { "type": "string" } },
                  "childCount": { "type": "integer", "minimum": 0 }, "childrenComplete": { "type": "boolean" },
                  "context": { "type": "boolean" }
                }
              } }
            }
          },
          "projection": {
            "type": "object", "required": ["source", "complete", "diagnostics"], "additionalProperties": false,
            "properties": {
              "source": { "type": "string", "enum": ["yjs", "workbook", "presentation"] }, "complete": { "type": "boolean" },
              "diagnostics": { "type": "array", "items": { "$ref": "#/$defs/diagnostic" } }
            }
          },
          "page": {
            "type": "object", "required": ["nextCursor"], "additionalProperties": false,
            "properties": { "nextCursor": { "type": ["string", "null"] } }
          }
        }
      },
      {
        "type": "object",
        "required": ["schemaVersion", "revision", "format", "mediaType", "data", "lossy", "complete", "diagnostics"],
        "additionalProperties": false,
        "properties": {
          "schemaVersion": { "const": "myoxus.document-projection.v1" },
          "format": { "type": "string", "enum": ["html", "markdown", "plain_text", "raw_yjs"] },
          "revision": { "type": "integer", "minimum": 0 },
          "mediaType": { "type": "string" },
          "okf": { "type": "object", "required": ["frontmatter", "retained_frontmatter", "retrieval_reference", "metadata_revision", "metadata_projection_version", "tags", "diagnostics"], "additionalProperties": false,
            "properties": {
              "frontmatter": { "type": "object" }, "retained_frontmatter": { "type": "object" },
              "retrieval_reference": { "type": "string" }, "metadata_revision": { "type": "integer" },
              "metadata_projection_version": { "type": "string" },
              "tags": { "type": "array", "items": { "type": "object", "required": ["id", "label"], "additionalProperties": false, "properties": { "id": { "type": "string", "format": "uuid" }, "label": { "type": "string" } } } },
              "diagnostics": { "type": "array", "maxItems": 32, "items": { "type": "string" } }
            }
          },
          "rendererVersion": { "type": ["string", "null"] },
          "data": { "type": "string" }, "lossy": { "type": "boolean" }, "complete": { "type": "boolean" },
          "diagnostics": { "type": "array", "items": { "$ref": "#/$defs/diagnostic" } },
          "assets": { "type": "array", "items": { "$ref": "#/$defs/privateAsset" } }
        }
      }
    ],
    "$defs": {
      "block": block,
      "nativeText": native_text_output_schema(),
      "assetRef": {
        "type": "object", "required": ["source", "alt", "publicUrl"], "additionalProperties": false,
        "properties": {
          "source": { "type": "string" }, "alt": { "type": "string" },
          "publicUrl": { "type": ["string", "null"] }
        }
      },
      "documentAsset": {
        "type": "object", "required": ["source", "alt", "blobRead"], "additionalProperties": false,
        "properties": {
          "source": { "type": "string" }, "alt": { "type": "string" },
          "blobRead": { "$ref": "#/$defs/blobRead" }
        }
      },
      "blobRead": {
        "type": "object", "required": ["tool", "arguments"], "additionalProperties": false,
        "properties": {
          "tool": { "const": "blob_read" },
          "arguments": {
            "type": "object", "required": ["workspace_id", "key"], "additionalProperties": false,
            "properties": {
              "workspace_id": { "type": "string", "format": "uuid" }, "key": { "type": "string" }
            }
          }
        }
      },
      "documentBadge": {
        "type": "object", "required": ["key", "label", "value"], "additionalProperties": false,
        "properties": { "key": { "type": "string" }, "label": { "type": "string" }, "value": { "type": "string" } }
      },
      "diagnostic": {
        "type": "object", "required": ["code", "message"], "additionalProperties": false,
        "properties": {
          "code": { "type": "string" }, "message": { "type": "string" }, "blockId": { "type": "string" }
        }
      },
      "privateAsset": {
        "oneOf": [
          {
            "type": "object", "required": ["kind", "path", "mediaType", "size", "blobRead"], "additionalProperties": false,
            "properties": {
              "kind": { "const": "blob" }, "path": { "type": "string" }, "mediaType": { "type": "string" },
              "size": { "type": "integer", "minimum": 0 },
              "blobRead": { "$ref": "#/$defs/blobRead" }
            }
          },
          {
            "type": "object", "required": ["kind", "url"], "additionalProperties": false,
            "properties": { "kind": { "const": "external" }, "url": { "type": "string" } }
          }
        ]
      }
    }
  })
}
