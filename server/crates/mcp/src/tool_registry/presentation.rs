// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! MCP presentation tool definitions and strict output schemas (`MCP-FC-06` through `MCP-FC-08`).

use serde_json::{Value, json};

fn bound_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["x", "y", "w", "h"],
    "properties": {
      "x": { "type": "number" },
      "y": { "type": "number" },
      "w": { "type": "number", "exclusiveMinimum": 0 },
      "h": { "type": "number", "exclusiveMinimum": 0 }
    }
  })
}

fn transition_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "required": ["type", "durationMs"],
    "properties": {
      "type": { "type": "string", "enum": ["none", "fade", "slide", "zoom", "morph"] },
      "durationMs": { "type": "integer", "minimum": 0, "maximum": 10000 },
      "direction": { "type": ["string", "null"], "enum": ["left", "right", "up", "down", null] }
    }
  })
}

fn deck_theme_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "properties": {
      "primaryColor": { "type": ["string", "null"] },
      "accentColor": { "type": ["string", "null"] },
      "backgroundColor": { "type": ["string", "null"] },
      "textColor": { "type": ["string", "null"] },
      "headingFont": { "type": ["string", "null"] },
      "bodyFont": { "type": ["string", "null"] }
    }
  })
}

fn deck_meta_output_schema() -> Value {
  json!({
    "type": "object",
    "properties": {
      "templateId": { "type": ["string", "null"] },
      "templateVersion": { "type": ["string", "null"] },
      "aspectRatio": { "type": ["string", "null"], "enum": ["16:9", "4:3", "custom", null] },
      "slideSize": {
        "type": ["object", "null"],
        "properties": {
          "width": { "type": "number" },
          "height": { "type": "number" }
        }
      },
      "theme": { "type": ["object", "null"] },
      "defaultTransition": { "type": ["object", "null"] }
    }
  })
}

fn table_input_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "properties": {
      "columns": { "type": "array", "items": { "type": "string" } },
      "rows": { "type": "array", "items": { "type": "array", "items": { "type": "string" } } },
      "header_row": { "type": ["boolean", "null"] },
      "striped": { "type": ["boolean", "null"] }
    }
  })
}

fn slide_element_input_schema() -> Value {
  json!({
    "type": "object",
    "required": ["kind"],
    "properties": {
      "kind": {
        "type": "string",
        "enum": [
          "edgeless_text",
          "surface_text",
          "shape",
          "image",
          "table",
          "connector",
          "code",
          "latex",
          "mermaid",
          "bpmn"
        ]
      }
    }
  })
}

fn slide_create_input_schema() -> Value {
  json!({
    "type": "object",
    "additionalProperties": false,
    "properties": {
      "layout": { "type": ["string", "null"], "description": "Layout ID or semantic role (title, section, content, two-column, media-text, table, blank)." },
      "title": { "type": ["string", "null"] },
      "frame_title": { "type": ["string", "null"] },
      "subtitle": { "type": ["string", "null"] },
      "body_markdown": { "type": ["string", "null"] },
      "body_blocks": { "type": ["array", "null"], "items": { "type": "object" } },
      "left_column_markdown": { "type": ["string", "null"] },
      "left_column_blocks": { "type": ["array", "null"], "items": { "type": "object" } },
      "right_column_markdown": { "type": ["string", "null"] },
      "right_column_blocks": { "type": ["array", "null"], "items": { "type": "object" } },
      "media": {
        "type": ["object", "null"],
        "additionalProperties": false,
        "required": ["blob_key"],
        "properties": {
          "blob_key": { "type": "string", "minLength": 1 },
          "caption": { "type": ["string", "null"] },
          "width": { "type": ["integer", "null"], "minimum": 1 },
          "height": { "type": ["integer", "null"], "minimum": 1 }
        }
      },
      "table": { "oneOf": [table_input_schema(), { "type": "null" }] },
      "elements": { "type": "array", "items": slide_element_input_schema() },
      "notes": { "type": ["string", "null"] },
      "transition": { "oneOf": [transition_schema(), { "type": "null" }] },
      "background": { "type": ["string", "null"] },
      "hidden": { "type": "boolean", "default": false },
      "morph_key": { "type": ["string", "null"] }
    }
  })
}

fn patch_operation_input_schema() -> Value {
  json!({
    "type": "object",
    "required": ["op"],
    "properties": {
      "op": {
        "type": "string",
        "enum": [
          "update_deck_meta",
          "apply_template",
          "add_slide",
          "update_slide",
          "duplicate_slide",
          "reorder_slides",
          "delete_slide",
          "add_element",
          "update_element",
          "delete_element",
          "group_elements",
          "ungroup_elements"
        ]
      }
    }
  })
}

fn conversion_warning_output_schema() -> Value {
  json!({
    "type": "object",
    "required": ["code", "count"],
    "properties": {
      "code": { "type": "string" },
      "count": { "type": "integer", "minimum": 0 }
    }
  })
}

/// Returns MCP tool definitions (`name`, `description`, `inputSchema`) for all 8 presentation tools.
pub(super) fn tools() -> Vec<Value> {
  vec![
    json!({
      "name": "presentation_template_list",
      "description": "Lists workspace-authorized presentation templates with effective dynamically projected theme colors/fonts and layout placeholder slot metadata.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "locale": { "type": ["string", "null"], "maxLength": 32 }
        }
      }
    }),
    json!({
      "name": "presentation_create",
      "description": "Creates a native presentation with primary_mode='presentation' from an authorized workspace template (defaulting to enabled myoxus-clean-16x9 or a workspace-themed 16:9 canvas) or custom dimensions, populating semantic slide slots without overlapping locked master chrome.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "title", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "title": { "type": "string", "minLength": 1, "maxLength": 255 },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 },
          "template_id": { "type": ["string", "null"], "minLength": 1, "description": "Optional presentation template UUID or slug." },
          "template_revision_id": { "type": ["string", "null"], "format": "uuid" },
          "custom_canvas": { "type": "boolean", "default": false },
          "aspect_ratio": { "type": ["string", "null"], "enum": ["16:9", "4:3", "16:10", "custom", null] },
          "slide_width": { "type": ["number", "null"], "minimum": 200, "maximum": 4096 },
          "slide_height": { "type": ["number", "null"], "minimum": 200, "maximum": 4096 },
          "background": { "type": ["string", "null"] },
          "theme": { "oneOf": [deck_theme_schema(), { "type": "null" }] },
          "default_transition": { "oneOf": [transition_schema(), { "type": "null" }] },
          "slides": {
            "type": "array",
            "maxItems": 64,
            "items": slide_create_input_schema()
          },
          "folder_id": { "type": ["string", "null"], "minLength": 1 }
        }
      }
    }),
    json!({
      "name": "presentation_get",
      "description": "Reads deck metadata, canonical revision, and paginated slide outlines (titles, layouts, hidden flags, speaker-note presence, transitions, and element counts) for a readable presentation.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "offset": { "type": "integer", "minimum": 0, "default": 0 },
          "limit": { "type": ["integer", "null"], "minimum": 1, "maximum": 100, "default": 50 }
        }
      }
    }),
    json!({
      "name": "presentation_slide_get",
      "description": "Reads full details for 1 to 10 selected slides (by frame_ids or 1-based slide_numbers) including speaker notes, transitions, both slide-local and world bounds, rich blocks with Markdown previews, and locked master deckRole tags.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "frame_ids": {
            "type": "array",
            "maxItems": 10,
            "items": { "type": "string", "minLength": 1 }
          },
          "slide_numbers": {
            "type": "array",
            "maxItems": 10,
            "items": { "type": "integer", "minimum": 1 }
          }
        }
      }
    }),
    json!({
      "name": "presentation_patch",
      "description": "Applies 1 to 32 atomic in-place presentation edits (slides, elements, groups, deck metadata, or lossless template switching preserving user content) with optional optimistic expected_revision check and incremental live sync.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id", "idempotency_key", "operations"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 },
          "expected_revision": { "type": ["string", "null"], "pattern": "^[a-f0-9]{64}$" },
          "operations": {
            "type": "array",
            "minItems": 1,
            "maxItems": 32,
            "items": patch_operation_input_schema()
          }
        }
      }
    }),
    json!({
      "name": "presentation_preview",
      "description": "Renders 1 to 4 selected presentation slides into bounded WebP preview images (max width 1280px) alongside structured layout diagnostics (out-of-frame bounds, element overlaps, text overflow risk, and missing blob references).",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "frame_ids": {
            "type": "array",
            "maxItems": 4,
            "items": { "type": "string", "minLength": 1 }
          },
          "slide_numbers": {
            "type": "array",
            "maxItems": 4,
            "items": { "type": "integer", "minimum": 1 }
          },
          "max_width": { "type": ["integer", "null"], "minimum": 160, "maximum": 1280, "default": 960 }
        }
      }
    }),
    json!({
      "name": "presentation_import_pptx",
      "description": "Imports a completed workspace attachment PowerPoint file (.pptx, .potx, .ppsx, .ppt, .pot, .pps) into a new native presentation with primary_mode='presentation' and optional folder placement.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "blob_key", "idempotency_key"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "blob_key": { "type": "string", "minLength": 1 },
          "idempotency_key": { "type": "string", "minLength": 1, "maxLength": 160 },
          "filename": { "type": ["string", "null"], "maxLength": 255 },
          "title": { "type": ["string", "null"], "minLength": 1, "maxLength": 255 },
          "folder_id": { "type": ["string", "null"], "minLength": 1 }
        }
      }
    }),
    json!({
      "name": "presentation_export_pptx",
      "description": "Builds an authorized PowerPoint (.pptx) export using the presentation's bound or explicitly requested template master and approved server fonts, returning metadata, an authenticated download endpoint (read:docs), and optional inline Base64 up to 2 MiB.",
      "inputSchema": {
        "type": "object",
        "additionalProperties": false,
        "required": ["workspace_id", "external_id"],
        "properties": {
          "workspace_id": { "type": "string", "format": "uuid" },
          "external_id": { "type": "string", "minLength": 1 },
          "template_id": { "type": ["string", "null"], "minLength": 1 },
          "template_revision_id": { "type": ["string", "null"], "format": "uuid" },
          "inline_base64": { "type": "boolean", "default": false }
        }
      }
    }),
  ]
}

/// Returns strict JSON Schema `outputSchema` definitions for all 8 presentation tools.
pub(super) fn output_schema(name: &str) -> Option<Value> {
  Some(match name {
    "presentation_template_list" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "count", "templates"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "count": { "type": "integer", "minimum": 0 },
        "templates": {
          "type": "array",
          "items": {
            "type": "object",
            "required": [
              "templateId",
              "slug",
              "revisionId",
              "version",
              "title",
              "tags",
              "themeAdaptive",
              "aspectRatio",
              "slideSize",
              "theme",
              "layouts"
            ],
            "properties": {
              "templateId": { "type": "string", "format": "uuid" },
              "slug": { "type": "string" },
              "revisionId": { "type": "string", "format": "uuid" },
              "version": { "type": "string" },
              "title": { "type": "string" },
              "description": { "type": ["string", "null"] },
              "category": { "type": ["string", "null"] },
              "tags": { "type": "array", "items": { "type": "string" } },
              "themeAdaptive": { "type": "boolean" },
              "aspectRatio": { "type": "string", "enum": ["16:9", "4:3", "custom"] },
              "slideSize": {
                "type": "object",
                "required": ["width", "height"],
                "properties": {
                  "width": { "type": "number" },
                  "height": { "type": "number" }
                }
              },
              "theme": { "type": "object" },
              "defaultTransition": { "type": ["object", "null"] },
              "layouts": {
                "type": "array",
                "items": {
                  "type": "object",
                  "required": ["id", "role", "title", "safeZone", "slots", "background"],
                  "properties": {
                    "id": { "type": "string" },
                    "role": { "type": "string" },
                    "title": { "type": "string" },
                    "safeZone": bound_schema(),
                    "slots": { "type": "array", "items": { "type": "object" } },
                    "background": { "type": "string" }
                  }
                }
              }
            }
          }
        }
      }
    }),
    "presentation_create" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId",
        "externalId",
        "title",
        "revision",
        "slideCount",
        "frameIds",
        "deckMeta",
        "primaryMode",
        "folderId",
        "folderEntryId"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string", "minLength": 1 },
        "title": { "type": "string" },
        "revision": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
        "slideCount": { "type": "integer", "minimum": 0 },
        "frameIds": { "type": "array", "items": { "type": "string" } },
        "deckMeta": deck_meta_output_schema(),
        "primaryMode": { "const": "presentation" },
        "folderId": { "type": ["string", "null"] },
        "folderEntryId": { "type": ["string", "null"] }
      }
    }),
    "presentation_get" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId",
        "externalId",
        "title",
        "revision",
        "deckMeta",
        "totalSlides",
        "visibleSlides",
        "offset",
        "limit",
        "hasMore",
        "unframedElementCount",
        "slides"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string", "minLength": 1 },
        "title": { "type": "string" },
        "revision": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
        "deckMeta": { "oneOf": [deck_meta_output_schema(), { "type": "null" }] },
        "totalSlides": { "type": "integer", "minimum": 0 },
        "visibleSlides": { "type": "integer", "minimum": 0 },
        "offset": { "type": "integer", "minimum": 0 },
        "limit": { "type": "integer", "minimum": 1 },
        "hasMore": { "type": "boolean" },
        "unframedElementCount": { "type": "integer", "minimum": 0 },
        "slides": {
          "type": "array",
          "items": {
            "type": "object",
            "required": [
              "slideNumber",
              "frameId",
              "title",
              "hidden",
              "hasNotes",
              "background",
              "bound",
              "elementCount",
              "userElementCount",
              "masterLayerCount"
            ],
            "properties": {
              "slideNumber": { "type": "integer", "minimum": 1 },
              "visibleSlideNumber": { "type": ["integer", "null"], "minimum": 1 },
              "frameId": { "type": "string" },
              "title": { "type": "string" },
              "slideLayout": { "type": ["string", "null"] },
              "hidden": { "type": "boolean" },
              "hasNotes": { "type": "boolean" },
              "notesPreview": { "type": ["string", "null"] },
              "transition": { "type": ["object", "null"] },
              "background": { "type": "string" },
              "bound": bound_schema(),
              "elementCount": { "type": "integer", "minimum": 0 },
              "userElementCount": { "type": "integer", "minimum": 0 },
              "masterLayerCount": { "type": "integer", "minimum": 0 },
              "morphKey": { "type": ["string", "null"] }
            }
          }
        }
      }
    }),
    "presentation_slide_get" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": ["workspaceId", "externalId", "title", "revision", "totalSlides", "slides"],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string", "minLength": 1 },
        "title": { "type": "string" },
        "revision": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
        "totalSlides": { "type": "integer", "minimum": 0 },
        "slides": {
          "type": "array",
          "items": {
            "type": "object",
            "required": ["slideNumber", "frameId", "title", "background", "hidden", "bound", "elements"],
            "properties": {
              "slideNumber": { "type": "integer", "minimum": 1 },
              "visibleSlideNumber": { "type": ["integer", "null"], "minimum": 1 },
              "frameId": { "type": "string" },
              "title": { "type": "string" },
              "slideLayout": { "type": ["string", "null"] },
              "background": { "type": "string" },
              "notes": { "type": ["string", "null"] },
              "hidden": { "type": "boolean" },
              "transition": { "type": ["object", "null"] },
              "morphKey": { "type": ["string", "null"] },
              "bound": bound_schema(),
              "elements": {
                "type": "array",
                "items": {
                  "type": "object",
                  "required": ["id", "kind", "index", "slideBound", "worldBound", "lockedBySelf", "properties"],
                  "properties": {
                    "id": { "type": "string" },
                    "kind": { "type": "string" },
                    "index": { "type": "string" },
                    "slideBound": bound_schema(),
                    "worldBound": bound_schema(),
                    "lockedBySelf": { "type": "boolean" },
                    "deckRole": { "type": ["string", "null"] },
                    "morphKey": { "type": ["string", "null"] },
                    "markdownPreview": { "type": ["string", "null"] },
                    "properties": { "type": "object" }
                  }
                }
              }
            }
          }
        }
      }
    }),
    "presentation_patch" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId",
        "externalId",
        "previousRevision",
        "revision",
        "sequence",
        "slideCount",
        "receipts",
        "createdFrameIds",
        "updatedFrameIds",
        "deletedFrameIds",
        "createdElementIds",
        "updatedElementIds",
        "deletedElementIds"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string", "minLength": 1 },
        "previousRevision": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
        "revision": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
        "sequence": { "type": "integer", "minimum": 0 },
        "slideCount": { "type": "integer", "minimum": 0 },
        "receipts": {
          "type": "array",
          "items": {
            "type": "object",
            "required": ["opIndex", "kind"],
            "properties": {
              "opIndex": { "type": "integer", "minimum": 0 },
              "kind": { "type": "string" },
              "frameId": { "type": ["string", "null"] },
              "elementId": { "type": ["string", "null"] },
              "affectedIds": { "type": "array", "items": { "type": "string" } }
            }
          }
        },
        "createdFrameIds": { "type": "array", "items": { "type": "string" } },
        "updatedFrameIds": { "type": "array", "items": { "type": "string" } },
        "deletedFrameIds": { "type": "array", "items": { "type": "string" } },
        "createdElementIds": { "type": "array", "items": { "type": "string" } },
        "updatedElementIds": { "type": "array", "items": { "type": "string" } },
        "deletedElementIds": { "type": "array", "items": { "type": "string" } }
      }
    }),
    "presentation_preview" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId",
        "externalId",
        "title",
        "revision",
        "totalSlides",
        "renderedSlides",
        "warnings"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string", "minLength": 1 },
        "title": { "type": "string" },
        "revision": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
        "totalSlides": { "type": "integer", "minimum": 0 },
        "renderedSlides": {
          "type": "array",
          "items": {
            "type": "object",
            "required": [
              "slideNumber",
              "frameId",
              "title",
              "hidden",
              "width",
              "height",
              "mimeType",
              "sizeBytes",
              "diagnostics",
              "diagnosticsTruncated"
            ],
            "properties": {
              "slideNumber": { "type": "integer", "minimum": 1 },
              "frameId": { "type": "string" },
              "title": { "type": "string" },
              "hidden": { "type": "boolean" },
              "width": { "type": "integer", "minimum": 1 },
              "height": { "type": "integer", "minimum": 1 },
              "mimeType": { "const": "image/webp" },
              "sizeBytes": { "type": "integer", "minimum": 1 },
              "diagnostics": {
                "type": "array",
                "items": {
                  "type": "object",
                  "required": ["kind", "severity", "elementId", "message"],
                  "properties": {
                    "kind": { "type": "string", "enum": ["out_of_frame", "element_overlap", "text_overflow_risk", "missing_blob_reference"] },
                    "severity": { "type": "string", "enum": ["warning", "error"] },
                    "elementId": { "type": "string" },
                    "relatedElementId": { "type": ["string", "null"] },
                    "message": { "type": "string" }
                  }
                }
              },
              "diagnosticsTruncated": { "type": "boolean" }
            }
          }
        },
        "warnings": { "type": "array", "items": conversion_warning_output_schema() }
      }
    }),
    "presentation_import_pptx" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId",
        "externalId",
        "title",
        "revision",
        "slideCount",
        "warnings",
        "bestEffort",
        "folderId",
        "folderEntryId"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string", "minLength": 1 },
        "title": { "type": "string" },
        "revision": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
        "slideCount": { "type": "integer", "minimum": 1 },
        "warnings": { "type": "array", "items": conversion_warning_output_schema() },
        "bestEffort": { "type": "boolean" },
        "folderId": { "type": ["string", "null"] },
        "folderEntryId": { "type": ["string", "null"] }
      }
    }),
    "presentation_export_pptx" => json!({
      "type": "object",
      "additionalProperties": false,
      "required": [
        "workspaceId",
        "externalId",
        "filename",
        "mimeType",
        "sizeBytes",
        "sha256",
        "warnings",
        "downloadPath",
        "downloadUrl",
        "authentication",
        "apiKeyScope",
        "dataBase64",
        "inlineBase64Omitted"
      ],
      "properties": {
        "workspaceId": { "type": "string", "format": "uuid" },
        "externalId": { "type": "string", "minLength": 1 },
        "filename": { "type": "string", "minLength": 1 },
        "mimeType": { "const": "application/vnd.openxmlformats-officedocument.presentationml.presentation" },
        "sizeBytes": { "type": "integer", "minimum": 1 },
        "sha256": { "type": "string", "pattern": "^[a-f0-9]{64}$" },
        "warnings": { "type": "array", "items": conversion_warning_output_schema() },
        "downloadPath": { "type": "string", "minLength": 1 },
        "downloadUrl": { "type": "string", "minLength": 1 },
        "authentication": { "const": "session_or_api_key" },
        "apiKeyScope": { "const": "read:docs" },
        "dataBase64": { "type": ["string", "null"] },
        "inlineBase64Omitted": { "type": "boolean" }
      }
    }),
    _ => return None,
  })
}
