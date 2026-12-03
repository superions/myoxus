// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP PDF export tool definitions and output schemas.

use serde_json::{Value, json};

pub(super) fn pdf_export_tool_definitions() -> Vec<Value> {
  vec![
    json!({
      "name":"pdf_export_create",
      "description":"Creates a PDF for an external workspace document through the existing export pipeline. Omit template_id to consume the assigned workspace default. The required idempotency_key owns one immutable history source and job: retry the same arguments/key after interruption; use pdf_export_get for current state. Delivery uses the normal authenticated download endpoint with the same user and read:docs scope, never a bearer link.",
      "inputSchema":{"type":"object","additionalProperties":false,"required":["workspace_id","external_id","idempotency_key"],
        "properties":{
          "workspace_id":{"type":"string","format":"uuid"}, "external_id":{"type":"string","minLength":1},
          "idempotency_key":{"type":"string","minLength":1,"maxLength":160},
          "template_id":{"type":["string","null"],"minLength":1}, "locale":{"type":["string","null"]},
          "paper_size":{"type":["string","null"],"enum":["A4","Letter","A3","A5","16:9",null]},
          "orientation":{"type":["string","null"],"enum":["portrait","landscape",null]},
          "image_quality":{"type":["string","null"],"enum":["low","med","high","lossless",null]},
          "compliance_profile":{"type":["string","null"],"enum":["standard","pdfa-1b","pdfa-2b","pdfa-3b","pdfua-1",null]},
          "cover_page":{"type":["boolean","null"]},
          "toc_behavior":{"type":["string","null"],"enum":["off","auto","force",null]},
          "footer_style":{"type":["string","null"]},"page_numbering":{"type":["string","null"]},
          "color_variant":{"type":["string","null"]},"confidentiality_label":{"type":["string","null"]},
          "document_version_id":{"type":["string","null"],"description":"latest or a named version UUID, using the canonical export version policy"},
          "typed_inputs":{}
        }}
    }),
    json!({
      "name":"pdf_export_get", "description":"Polls one PDF job with current workspace/document Read permission. Returns the actual pinned source, renderer findings and an authenticated download URL when usable. artifactExpiresAt describes artifact retention, not a signed-link lifetime. Inspect the downloaded PDF; these findings do not promise universal content readiness.",
      "inputSchema":{"type":"object","additionalProperties":false,"required":["job_id"],"properties":{"job_id":{"type":"string","format":"uuid"}}}
    }),
  ]
}

pub(super) fn pdf_export_output_schema() -> Value {
  json!({"type":"object","additionalProperties":false,
  "required":["jobId","workspaceId","externalId","templateId","status","execution","createdAt","startedAt","finishedAt","artifactExpiresAt","pageCount","errorClass","source","delivery","diagnostics"],
  "properties":{
    "jobId":{"type":"string","format":"uuid"},"workspaceId":{"type":"string","format":"uuid"},
    "externalId":{"type":"string"},"templateId":{"type":"string"},"status":{"type":"string"},"execution":{"type":"string"},
    "createdAt":{"type":"string"},"startedAt":{"type":["string","null"]},"finishedAt":{"type":["string","null"]},
    "artifactExpiresAt":{"type":["string","null"]},"pageCount":{"type":["integer","null"]},"errorClass":{"type":["string","null"]},
    "source":{"type":"object","additionalProperties":false,"required":["documentVersionId","versionLabel","historyId","revision"],"properties":{
      "documentVersionId":{"type":["string","null"]},"versionLabel":{"type":["string","null"]},"historyId":{"type":["integer","null"]},
      "revision":{"type":["object","null"],"additionalProperties":false,"required":["kind","value"],"properties":{"kind":{"const":"yjs_sha256"},"value":{"type":"string","pattern":"^[a-f0-9]{64}$"}}}
    }},
    "delivery":{"type":"object","additionalProperties":false,"required":["available","url","authentication","apiKeyScope"],"properties":{
      "available":{"type":"boolean"},"url":{"type":["string","null"]},"authentication":{"const":"session_or_api_key"},"apiKeyScope":{"const":"read:docs"}
    }},
    "diagnostics":{"type":"object","additionalProperties":false,"required":["unmappedFontFamilies","findings","coverage"],"properties":{
      "unmappedFontFamilies":{"type":"array","maxItems":32,"items":{"type":"string","maxLength":256}},
      "findings":{"type":"array","maxItems":3,"items":{"type":"object","additionalProperties":false,"required":["code","count"],"properties":{
        "code":{"enum":["missing_asset","unsupported_block","missing_canvas_snapshot"]},"count":{"type":"integer","minimum":0}}}},
      "coverage":{"enum":["pending","pipeline_reported","unavailable"]}
    }}
  }})
}
