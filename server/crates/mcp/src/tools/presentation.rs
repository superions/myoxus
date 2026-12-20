// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! MCP tool handlers for native Myoxus presentations:
//! - `presentation_template_list`
//! - `presentation_create`
//! - `presentation_get` (+ Copilot `native_read` via `get_for_user`)
//! - `presentation_slide_get` (+ Copilot `native_read` via `slide_get_for_user`)
//! - `presentation_patch`
//! - `presentation_preview`
//! - `presentation_import_pptx`
//! - `presentation_export_pptx`

use std::collections::BTreeMap;
use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use myoxus_application::organizer::{CreateOrganizerLink, OrganizerLinkType};
use myoxus_application::pptx::{
  CreatePresentationRequest, PresentationPatchOp, PresentationService, PresentationServiceError, SlideMediaSlot,
  SlideSelectionRequest, SlideSlotContent, SlideTableSlot, markdown_to_edgeless_rich_blocks,
};
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;
use yjs::YjsTextSegment;
use yjs::edgeless::{
  DeckRole, EdgelessBound, EdgelessBpmnSpec, EdgelessCodeSpec, EdgelessConnectorEndpoint, EdgelessConnectorSpec,
  EdgelessImageSpec, EdgelessLatexSpec, EdgelessMermaidSpec, EdgelessRichBlock, EdgelessShapeSpec,
  EdgelessSurfaceTextSpec, EdgelessTableCellSpec, EdgelessTableSpec, EdgelessTextSpec, PresentationDeckMeta,
  PresentationDeckSlideSize, PresentationDeckTheme, SlideTransition,
};
use yjs::edgeless_mutation::{EdgelessElementPatch, EdgelessSlideElementInput};

use crate::auth::McpAuthContext;

use super::{
  McpToolState, assert_doc_permission, assert_workspace_permission, begin_mcp_idempotency_with_payload,
  check_workspace_membership, finish_or_abort_mcp_write, folder, map_workspace_content_link_error, mcp_json_response,
  require_mcp_scope, resolve_external_document_for_mcp, with_internal_document_identity,
  workspace_content_link_service,
};

type HandlerError = (i32, String);

fn service(state: &McpToolState) -> Result<Arc<PresentationService>, HandlerError> {
  state
    .presentation_service
    .clone()
    .ok_or_else(|| (-32002, "Presentation service is not configured".to_string()))
}

fn map_error(err: PresentationServiceError) -> HandlerError {
  match err {
    PresentationServiceError::Forbidden => (-32003, "Permission denied".to_string()),
    PresentationServiceError::NotFound(what) => (-32004, format!("{what} not found")),
    PresentationServiceError::InvalidInput(msg) => (-32602, msg),
    PresentationServiceError::RevisionConflict { expected, current } => (
      -32009,
      format!("MIX_MCP_PRESENTATION_REVISION_CONFLICT: expected={expected}, current={current}"),
    ),
    PresentationServiceError::Busy(msg) => (-32002, msg),
    PresentationServiceError::TooLarge(msg) => (-32009, format!("RESULT_TOO_LARGE: {msg}")),
    PresentationServiceError::Unavailable(msg) => (-32002, msg),
    PresentationServiceError::Internal(msg) => (-32002, msg),
  }
}

// ─── Typed Input DTOs (strict `deny_unknown_fields`) ──────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct BoundInput {
  x: f64,
  y: f64,
  w: f64,
  h: f64,
}

impl BoundInput {
  fn into_bound(self) -> Result<EdgelessBound, HandlerError> {
    if !self.x.is_finite()
      || !self.y.is_finite()
      || !self.w.is_finite()
      || !self.h.is_finite()
      || self.w <= 0.0
      || self.h <= 0.0
    {
      return Err((
        -32602,
        "bound coordinates must be finite and width/height must be positive".to_string(),
      ));
    }
    Ok(EdgelessBound::new(self.x, self.y, self.w, self.h))
  }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TextSegmentInput {
  text: String,
  #[serde(default)]
  bold: bool,
  #[serde(default)]
  italic: bool,
  #[serde(default)]
  underline: bool,
  #[serde(default)]
  strike: bool,
  #[serde(default)]
  code: bool,
  link: Option<String>,
  color: Option<String>,
  font_size: Option<u16>,
}

impl TextSegmentInput {
  fn into_segment(self) -> YjsTextSegment {
    let mut seg = YjsTextSegment::default();
    seg.text = self.text;
    seg.bold = self.bold;
    seg.italic = self.italic;
    seg.underline = self.underline;
    seg.strike = self.strike;
    seg.code = self.code;
    seg.link = self.link;
    seg.color = self.color;
    seg.font_size = self.font_size;
    seg
  }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct TableInput {
  #[serde(default)]
  columns: Vec<String>,
  #[serde(default)]
  rows: Vec<Vec<String>>,
  header_row: Option<bool>,
  striped: Option<bool>,
}

impl TableInput {
  fn into_slot(self) -> SlideTableSlot {
    SlideTableSlot {
      header_row: self.header_row.unwrap_or(!self.columns.is_empty()),
      striped: self.striped.unwrap_or(true),
      columns: self.columns,
      rows: self.rows,
    }
  }

  fn into_edgeless_spec(self) -> EdgelessTableSpec {
    let mut rows: Vec<Vec<EdgelessTableCellSpec>> = Vec::new();
    let col_count = self
      .columns
      .len()
      .max(self.rows.iter().map(Vec::len).max().unwrap_or(0));
    if !self.columns.is_empty() {
      rows.push(
        (0..col_count)
          .map(|c| {
            let mut seg = YjsTextSegment::default();
            seg.text = self.columns.get(c).cloned().unwrap_or_default();
            seg.bold = true;
            EdgelessTableCellSpec {
              segments: vec![seg],
              ..Default::default()
            }
          })
          .collect(),
      );
    }
    for row in &self.rows {
      rows.push(
        (0..col_count)
          .map(|c| {
            let mut seg = YjsTextSegment::default();
            seg.text = row.get(c).cloned().unwrap_or_default();
            EdgelessTableCellSpec {
              segments: vec![seg],
              ..Default::default()
            }
          })
          .collect(),
      );
    }
    EdgelessTableSpec {
      rows,
      header_rows: Some(u32::from(self.header_row.unwrap_or(!self.columns.is_empty()))),
      striped: Some(self.striped.unwrap_or(true)),
      ..Default::default()
    }
  }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum RichBlockInput {
  Paragraph {
    #[serde(default = "default_paragraph_kind")]
    paragraph_type: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    segments: Option<Vec<TextSegmentInput>>,
    text_align: Option<String>,
  },
  List {
    #[serde(default = "default_list_kind")]
    list_type: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    segments: Option<Vec<TextSegmentInput>>,
    #[serde(default)]
    checked: bool,
    order: Option<u32>,
    bullet_style: Option<String>,
    #[serde(default)]
    children: Vec<RichBlockInput>,
  },
  Table {
    table: TableInput,
  },
}

fn default_paragraph_kind() -> String {
  "text".to_string()
}

fn default_list_kind() -> String {
  "bulleted".to_string()
}

fn convert_rich_blocks(blocks: Vec<RichBlockInput>) -> Vec<EdgelessRichBlock> {
  blocks
    .into_iter()
    .map(|b| match b {
      RichBlockInput::Paragraph {
        paragraph_type,
        text,
        segments,
        text_align,
      } => {
        let segs = match segments {
          Some(list) => list.into_iter().map(TextSegmentInput::into_segment).collect(),
          None => {
            let mut seg = YjsTextSegment::default();
            seg.text = text.unwrap_or_default();
            vec![seg]
          }
        };
        EdgelessRichBlock::Paragraph {
          kind: paragraph_type,
          segments: segs,
          text_align,
        }
      }
      RichBlockInput::List {
        list_type,
        text,
        segments,
        checked,
        order,
        bullet_style,
        children,
      } => {
        let segs = match segments {
          Some(list) => list.into_iter().map(TextSegmentInput::into_segment).collect(),
          None => {
            let mut seg = YjsTextSegment::default();
            seg.text = text.unwrap_or_default();
            vec![seg]
          }
        };
        EdgelessRichBlock::List {
          kind: list_type,
          segments: segs,
          checked,
          order,
          bullet_style,
          children: convert_rich_blocks(children),
        }
      }
      RichBlockInput::Table { table } => EdgelessRichBlock::Table(table.into_edgeless_spec()),
    })
    .collect()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ConnectorEndpointInput {
  id: Option<String>,
  position: Option<[f64; 2]>,
}

impl ConnectorEndpointInput {
  fn into_endpoint(self) -> Result<EdgelessConnectorEndpoint, HandlerError> {
    if let Some([x, y]) = self.position
      && (!x.is_finite() || !y.is_finite())
    {
      return Err((-32602, "connector endpoint coordinates must be finite".to_string()));
    }
    if self.id.is_none() && self.position.is_none() {
      return Err((-32602, "connector endpoint requires either id or position".to_string()));
    }
    Ok(EdgelessConnectorEndpoint {
      id: self.id,
      position: self.position,
    })
  }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum SlideElementInput {
  EdgelessText {
    id: Option<String>,
    bound: BoundInput,
    markdown: Option<String>,
    blocks: Option<Vec<RichBlockInput>>,
    color: Option<String>,
    font_family: Option<String>,
    font_style: Option<String>,
    font_weight: Option<String>,
    text_align: Option<String>,
    has_max_width: Option<bool>,
    scale: Option<f64>,
    rotate: Option<f64>,
    morph_key: Option<String>,
  },
  SurfaceText {
    id: Option<String>,
    bound: BoundInput,
    text: String,
    color: Option<String>,
    font_family: Option<String>,
    font_size: Option<f64>,
    font_weight: Option<String>,
    font_style: Option<String>,
    text_align: Option<String>,
    rotate: Option<f64>,
    has_max_width: Option<bool>,
    morph_key: Option<String>,
  },
  Shape {
    id: Option<String>,
    bound: BoundInput,
    shape_type: Option<String>,
    shape_style: Option<String>,
    filled: Option<bool>,
    fill_color: Option<String>,
    stroke_color: Option<String>,
    stroke_width: Option<f64>,
    stroke_style: Option<String>,
    radius: Option<f64>,
    rotate: Option<f64>,
    opacity: Option<f64>,
    text: Option<String>,
    color: Option<String>,
    font_family: Option<String>,
    font_size: Option<f64>,
    font_weight: Option<String>,
    font_style: Option<String>,
    text_align: Option<String>,
    text_vertical_align: Option<String>,
    morph_key: Option<String>,
  },
  Image {
    id: Option<String>,
    bound: BoundInput,
    source_id: String,
    caption: Option<String>,
    rotate: Option<f64>,
    morph_key: Option<String>,
  },
  Table {
    id: Option<String>,
    bound: BoundInput,
    table: TableInput,
    color: Option<String>,
    font_family: Option<String>,
    morph_key: Option<String>,
  },
  Connector {
    id: Option<String>,
    bound: Option<BoundInput>,
    source: ConnectorEndpointInput,
    target: ConnectorEndpointInput,
    mode: Option<u8>,
    stroke: Option<String>,
    stroke_width: Option<f64>,
    stroke_style: Option<String>,
    rough: Option<bool>,
    front_endpoint_style: Option<String>,
    rear_endpoint_style: Option<String>,
    morph_key: Option<String>,
  },
  Code {
    id: Option<String>,
    bound: BoundInput,
    code: String,
    language: Option<String>,
    wrap: Option<bool>,
    caption: Option<String>,
    preview: Option<bool>,
    line_number: Option<bool>,
    rotate: Option<f64>,
    morph_key: Option<String>,
  },
  Latex {
    id: Option<String>,
    bound: BoundInput,
    latex: String,
    scale: Option<f64>,
    rotate: Option<f64>,
    morph_key: Option<String>,
  },
  Mermaid {
    id: Option<String>,
    bound: BoundInput,
    source: String,
    title: Option<String>,
    caption: Option<String>,
    diagram_type: Option<String>,
    display_mode: Option<String>,
    template_id: Option<String>,
    morph_key: Option<String>,
  },
  Bpmn {
    id: Option<String>,
    bound: BoundInput,
    title: Option<String>,
    caption: Option<String>,
    xml: String,
    selected_head: Option<String>,
    morph_key: Option<String>,
  },
}

impl SlideElementInput {
  fn into_mutation_input(self) -> Result<EdgelessSlideElementInput, HandlerError> {
    match self {
      Self::EdgelessText {
        id,
        bound,
        markdown,
        blocks,
        color,
        font_family,
        font_style,
        font_weight,
        text_align,
        has_max_width,
        scale,
        rotate,
        morph_key,
      } => {
        let mut spec = EdgelessTextSpec::default();
        spec.id = id;
        spec.bound = bound.into_bound()?;
        if let Some(c) = color {
          spec.color = c;
        }
        if let Some(f) = font_family {
          spec.font_family = f;
        }
        if let Some(fs) = font_style {
          spec.font_style = fs;
        }
        if let Some(fw) = font_weight {
          spec.font_weight = fw;
        }
        if let Some(ta) = text_align {
          spec.text_align = ta;
        }
        if let Some(hmw) = has_max_width {
          spec.has_max_width = hmw;
        }
        if let Some(s) = scale {
          spec.scale = s;
        }
        if let Some(r) = rotate {
          spec.rotate = r;
        }
        spec.morph_key = morph_key;
        spec.blocks = if let Some(b) = blocks {
          convert_rich_blocks(b)
        } else if let Some(md) = markdown {
          markdown_to_edgeless_rich_blocks(&md, Some(&spec.color), None).map_err(|err| (-32602, err.to_string()))?
        } else {
          return Err((
            -32602,
            "edgeless_text element requires either markdown or blocks".to_string(),
          ));
        };
        Ok(EdgelessSlideElementInput::EdgelessText(spec))
      }
      Self::SurfaceText {
        id,
        bound,
        text,
        color,
        font_family,
        font_size,
        font_weight,
        font_style,
        text_align,
        rotate,
        has_max_width,
        morph_key,
      } => {
        let mut spec = EdgelessSurfaceTextSpec::default();
        spec.id = id;
        spec.bound = bound.into_bound()?;
        spec.text = text;
        if let Some(c) = color {
          spec.color = c;
        }
        if let Some(f) = font_family {
          spec.font_family = f;
        }
        if let Some(fs) = font_size {
          spec.font_size = fs;
        }
        if let Some(fw) = font_weight {
          spec.font_weight = fw;
        }
        if let Some(fst) = font_style {
          spec.font_style = fst;
        }
        if let Some(ta) = text_align {
          spec.text_align = ta;
        }
        if let Some(r) = rotate {
          spec.rotate = r;
        }
        if let Some(hmw) = has_max_width {
          spec.has_max_width = hmw;
        }
        spec.morph_key = morph_key;
        Ok(EdgelessSlideElementInput::SurfaceText(spec))
      }
      Self::Shape {
        id,
        bound,
        shape_type,
        shape_style,
        filled,
        fill_color,
        stroke_color,
        stroke_width,
        stroke_style,
        radius,
        rotate,
        opacity,
        text,
        color,
        font_family,
        font_size,
        font_weight,
        font_style,
        text_align,
        text_vertical_align,
        morph_key,
      } => {
        let mut spec = EdgelessShapeSpec::default();
        spec.id = id;
        spec.bound = bound.into_bound()?;
        if let Some(v) = shape_type {
          spec.shape_type = v;
        }
        if let Some(v) = shape_style {
          spec.shape_style = v;
        }
        if let Some(v) = filled {
          spec.filled = v;
        }
        if let Some(v) = fill_color {
          spec.fill_color = v;
        }
        if let Some(v) = stroke_color {
          spec.stroke_color = v;
        }
        if let Some(v) = stroke_width {
          spec.stroke_width = v;
        }
        if let Some(v) = stroke_style {
          spec.stroke_style = v;
        }
        if let Some(v) = radius {
          spec.radius = v;
        }
        if let Some(v) = rotate {
          spec.rotate = v;
        }
        if let Some(v) = opacity {
          spec.opacity = v;
        }
        spec.text = text;
        if let Some(v) = color {
          spec.color = v;
        }
        if let Some(v) = font_family {
          spec.font_family = v;
        }
        if let Some(v) = font_size {
          spec.font_size = v;
        }
        if let Some(v) = font_weight {
          spec.font_weight = v;
        }
        if let Some(v) = font_style {
          spec.font_style = v;
        }
        if let Some(v) = text_align {
          spec.text_align = v;
        }
        if let Some(v) = text_vertical_align {
          spec.text_vertical_align = v;
        }
        spec.morph_key = morph_key;
        Ok(EdgelessSlideElementInput::Shape(spec))
      }
      Self::Image {
        id,
        bound,
        source_id,
        caption,
        rotate,
        morph_key,
      } => {
        let b = bound.into_bound()?;
        let mut spec = EdgelessImageSpec::default();
        spec.id = id;
        spec.bound = b;
        spec.width = b.w;
        spec.height = b.h;
        spec.source_id = source_id;
        spec.caption = caption.unwrap_or_default();
        spec.rotate = rotate.unwrap_or(0.0);
        spec.morph_key = morph_key;
        Ok(EdgelessSlideElementInput::Image(spec))
      }
      Self::Table {
        id,
        bound,
        table,
        color,
        font_family,
        morph_key,
      } => {
        let mut spec = EdgelessTextSpec::default();
        spec.id = id;
        spec.bound = bound.into_bound()?;
        spec.blocks = vec![EdgelessRichBlock::Table(table.into_edgeless_spec())];
        if let Some(c) = color {
          spec.color = c;
        }
        if let Some(f) = font_family {
          spec.font_family = f;
        }
        spec.morph_key = morph_key;
        Ok(EdgelessSlideElementInput::EdgelessText(spec))
      }
      Self::Connector {
        id,
        bound,
        source,
        target,
        mode,
        stroke,
        stroke_width,
        stroke_style,
        rough,
        front_endpoint_style,
        rear_endpoint_style,
        morph_key,
      } => {
        let mut spec = EdgelessConnectorSpec::default();
        spec.id = id;
        if let Some(b) = bound {
          spec.bound = b.into_bound()?;
        }
        spec.source = source.into_endpoint()?;
        spec.target = target.into_endpoint()?;
        if let Some(v) = mode {
          spec.mode = v;
        }
        if let Some(v) = stroke {
          spec.stroke = v;
        }
        if let Some(v) = stroke_width {
          spec.stroke_width = v;
        }
        if let Some(v) = stroke_style {
          spec.stroke_style = v;
        }
        if let Some(v) = rough {
          spec.rough = v;
        }
        if let Some(v) = front_endpoint_style {
          spec.front_endpoint_style = v;
        }
        if let Some(v) = rear_endpoint_style {
          spec.rear_endpoint_style = v;
        }
        spec.morph_key = morph_key;
        Ok(EdgelessSlideElementInput::Connector(spec))
      }
      Self::Code {
        id,
        bound,
        code,
        language,
        wrap,
        caption,
        preview,
        line_number,
        rotate,
        morph_key,
      } => {
        let mut spec = EdgelessCodeSpec::default();
        spec.id = id;
        spec.bound = bound.into_bound()?;
        spec.code = code;
        spec.language = language;
        if let Some(v) = wrap {
          spec.wrap = v;
        }
        if let Some(v) = caption {
          spec.caption = v;
        }
        spec.preview = preview;
        spec.line_number = line_number;
        if let Some(v) = rotate {
          spec.rotate = v;
        }
        spec.morph_key = morph_key;
        Ok(EdgelessSlideElementInput::Code(spec))
      }
      Self::Latex {
        id,
        bound,
        latex,
        scale,
        rotate,
        morph_key,
      } => {
        let mut spec = EdgelessLatexSpec::default();
        spec.id = id;
        spec.bound = bound.into_bound()?;
        spec.latex = latex;
        if let Some(v) = scale {
          spec.scale = v;
        }
        if let Some(v) = rotate {
          spec.rotate = v;
        }
        spec.morph_key = morph_key;
        Ok(EdgelessSlideElementInput::Latex(spec))
      }
      Self::Mermaid {
        id,
        bound,
        source,
        title,
        caption,
        diagram_type,
        display_mode,
        template_id,
        morph_key,
      } => {
        let mut spec = EdgelessMermaidSpec::default();
        spec.id = id;
        spec.bound = bound.into_bound()?;
        spec.source = source;
        if let Some(v) = title {
          spec.title = v;
        }
        if let Some(v) = caption {
          spec.caption = v;
        }
        spec.diagram_type = diagram_type;
        if let Some(v) = display_mode {
          spec.display_mode = v;
        }
        spec.template_id = template_id;
        spec.morph_key = morph_key;
        Ok(EdgelessSlideElementInput::Mermaid(spec))
      }
      Self::Bpmn {
        id,
        bound,
        title,
        caption,
        xml,
        selected_head,
        morph_key,
      } => {
        let mut spec = EdgelessBpmnSpec::default();
        spec.id = id;
        spec.bound = bound.into_bound()?;
        if let Some(v) = title {
          spec.title = v;
        }
        if let Some(v) = caption {
          spec.caption = v;
        }
        spec.xml = xml;
        spec.selected_head = selected_head;
        spec.morph_key = morph_key;
        Ok(EdgelessSlideElementInput::Bpmn(spec))
      }
    }
  }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SlideMediaInput {
  blob_key: String,
  caption: Option<String>,
  width: Option<u32>,
  height: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SlideCreateInput {
  layout: Option<String>,
  title: Option<String>,
  frame_title: Option<String>,
  subtitle: Option<String>,
  body_markdown: Option<String>,
  body_blocks: Option<Vec<RichBlockInput>>,
  left_column_markdown: Option<String>,
  left_column_blocks: Option<Vec<RichBlockInput>>,
  right_column_markdown: Option<String>,
  right_column_blocks: Option<Vec<RichBlockInput>>,
  media: Option<SlideMediaInput>,
  table: Option<TableInput>,
  #[serde(default)]
  elements: Vec<SlideElementInput>,
  notes: Option<String>,
  transition: Option<SlideTransition>,
  background: Option<String>,
  #[serde(default)]
  hidden: bool,
  morph_key: Option<String>,
}

impl SlideCreateInput {
  fn into_slot_content(self) -> Result<SlideSlotContent, HandlerError> {
    let elements = self
      .elements
      .into_iter()
      .map(SlideElementInput::into_mutation_input)
      .collect::<Result<Vec<_>, _>>()?;
    Ok(SlideSlotContent {
      layout: self.layout,
      title: self.title,
      frame_title: self.frame_title,
      subtitle: self.subtitle,
      body_markdown: self.body_markdown,
      body_blocks: self.body_blocks.map(convert_rich_blocks),
      left_column_markdown: self.left_column_markdown,
      left_column_blocks: self.left_column_blocks.map(convert_rich_blocks),
      right_column_markdown: self.right_column_markdown,
      right_column_blocks: self.right_column_blocks.map(convert_rich_blocks),
      media: self.media.map(|m| SlideMediaSlot {
        blob_key: m.blob_key,
        caption: m.caption,
        width: m.width,
        height: m.height,
      }),
      table: self.table.map(TableInput::into_slot),
      elements,
      notes: self.notes,
      transition: self.transition,
      background: self.background,
      hidden: self.hidden,
      morph_key: self.morph_key,
    })
  }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct DeckMetaInput {
  template_id: Option<String>,
  template_version: Option<String>,
  aspect_ratio: Option<String>,
  slide_width: Option<f64>,
  slide_height: Option<f64>,
  theme: Option<PresentationDeckTheme>,
  default_transition: Option<SlideTransition>,
}

impl DeckMetaInput {
  fn into_deck_meta(self) -> PresentationDeckMeta {
    let slide_size = match (self.slide_width, self.slide_height) {
      (Some(width), Some(height)) if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 => {
        Some(PresentationDeckSlideSize { width, height })
      }
      _ => None,
    };
    PresentationDeckMeta {
      template_id: self.template_id,
      template_version: self.template_version,
      aspect_ratio: self.aspect_ratio,
      slide_size,
      theme: self.theme,
      default_transition: self.default_transition,
    }
  }
}

/// Optional nullable patch field: distinguishes omitted (`None`) from explicit `null` (`Some(None)`)
/// vs new value (`Some(Some(T))`).
fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
  T: Deserialize<'de>,
  D: serde::Deserializer<'de>,
{
  Deserialize::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ElementPatchInput {
  bound: Option<BoundInput>,
  #[serde(default = "default_true")]
  relative_to_slide: bool,
  text: Option<String>,
  markdown: Option<String>,
  blocks: Option<Vec<RichBlockInput>>,
  color: Option<String>,
  fill_color: Option<String>,
  filled: Option<bool>,
  stroke_color: Option<String>,
  stroke_width: Option<f64>,
  stroke_style: Option<String>,
  opacity: Option<f64>,
  radius: Option<f64>,
  rotate: Option<f64>,
  scale: Option<f64>,
  font_family: Option<String>,
  font_size: Option<f64>,
  font_weight: Option<String>,
  font_style: Option<String>,
  text_align: Option<String>,
  text_vertical_align: Option<String>,
  has_max_width: Option<bool>,
  shape_type: Option<String>,
  source_id: Option<String>,
  caption: Option<String>,
  #[serde(default, deserialize_with = "deserialize_double_option")]
  language: Option<Option<String>>,
  wrap: Option<bool>,
  #[serde(default, deserialize_with = "deserialize_double_option")]
  preview: Option<Option<bool>>,
  #[serde(default, deserialize_with = "deserialize_double_option")]
  line_number: Option<Option<bool>>,
  latex: Option<String>,
  mermaid_source: Option<String>,
  title: Option<String>,
  #[serde(default, deserialize_with = "deserialize_double_option")]
  diagram_type: Option<Option<String>>,
  display_mode: Option<String>,
  #[serde(default, deserialize_with = "deserialize_double_option")]
  template_id: Option<Option<String>>,
  bpmn_xml: Option<String>,
  source: Option<ConnectorEndpointInput>,
  target: Option<ConnectorEndpointInput>,
  mode: Option<u8>,
  rough: Option<bool>,
  front_endpoint_style: Option<String>,
  rear_endpoint_style: Option<String>,
  locked_by_self: Option<bool>,
  #[serde(default, deserialize_with = "deserialize_double_option")]
  deck_role: Option<Option<DeckRole>>,
  #[serde(default, deserialize_with = "deserialize_double_option")]
  morph_key: Option<Option<String>>,
  index: Option<String>,
}

fn default_true() -> bool {
  true
}

impl ElementPatchInput {
  fn into_patch(self) -> Result<EdgelessElementPatch, HandlerError> {
    let blocks = if let Some(b) = self.blocks {
      Some(convert_rich_blocks(b))
    } else if let Some(md) = self.markdown {
      Some(
        markdown_to_edgeless_rich_blocks(&md, self.color.as_deref(), self.font_size)
          .map_err(|err| (-32602, err.to_string()))?,
      )
    } else {
      None
    };

    Ok(EdgelessElementPatch {
      bound: self.bound.map(BoundInput::into_bound).transpose()?,
      relative_to_slide: self.relative_to_slide,
      text: self.text,
      blocks,
      color: self.color,
      fill_color: self.fill_color,
      filled: self.filled,
      stroke_color: self.stroke_color,
      stroke_width: self.stroke_width,
      stroke_style: self.stroke_style,
      opacity: self.opacity,
      radius: self.radius,
      rotate: self.rotate,
      scale: self.scale,
      font_family: self.font_family,
      font_size: self.font_size,
      font_weight: self.font_weight,
      font_style: self.font_style,
      text_align: self.text_align,
      text_vertical_align: self.text_vertical_align,
      has_max_width: self.has_max_width,
      shape_type: self.shape_type,
      contour: None,
      source_id: self.source_id,
      caption: self.caption,
      language: self.language,
      wrap: self.wrap,
      preview: self.preview,
      line_number: self.line_number,
      latex: self.latex,
      mermaid_source: self.mermaid_source,
      title: self.title,
      diagram_type: self.diagram_type,
      display_mode: self.display_mode,
      template_id: self.template_id,
      bpmn_xml: self.bpmn_xml,
      source: self.source.map(ConnectorEndpointInput::into_endpoint).transpose()?,
      target: self.target.map(ConnectorEndpointInput::into_endpoint).transpose()?,
      mode: self.mode,
      rough: self.rough,
      front_endpoint_style: self.front_endpoint_style,
      rear_endpoint_style: self.rear_endpoint_style,
      locked_by_self: self.locked_by_self,
      deck_role: self.deck_role,
      morph_key: self.morph_key,
      index: self.index,
    })
  }
}

/// Strict tagged operation enum for `presentation_patch` (`#[serde(deny_unknown_fields)]` per
/// `LRN-20261004-TYPED-REMOVAL-MUST-REJECT-IGNORED-FIELDS`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum PatchOpInput {
  UpdateDeckMeta {
    page_title: Option<String>,
    deck_meta: DeckMetaInput,
    #[serde(default = "default_true")]
    merge: bool,
  },
  ApplyTemplate {
    template_id: Option<String>,
    template_revision_id: Option<String>,
    layout_overrides: Option<BTreeMap<String, String>>,
  },
  AddSlide {
    id: Option<String>,
    title: String,
    insert_at: Option<usize>,
    bound: Option<BoundInput>,
    background: Option<String>,
    notes: Option<String>,
    #[serde(default)]
    hidden: bool,
    slide_layout: Option<String>,
    transition: Option<SlideTransition>,
    morph_key: Option<String>,
    #[serde(default)]
    elements: Vec<SlideElementInput>,
    #[serde(default = "default_true")]
    reflow_horizontal: bool,
  },
  UpdateSlide {
    frame_id: String,
    title: Option<String>,
    background: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    notes: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    slide_layout: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    transition: Option<Option<SlideTransition>>,
    hidden: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    morph_key: Option<Option<String>>,
    bound: Option<BoundInput>,
    #[serde(default = "default_true")]
    move_children_with_bound: bool,
  },
  DuplicateSlide {
    source_frame_id: String,
    insert_at: Option<usize>,
    title: Option<String>,
    #[serde(default = "default_true")]
    reflow_horizontal: bool,
  },
  ReorderSlides {
    frame_ids: Vec<String>,
    #[serde(default = "default_true")]
    reflow_horizontal: bool,
  },
  DeleteSlide {
    frame_id: String,
  },
  AddElement {
    frame_id: Option<String>,
    element: SlideElementInput,
    #[serde(default = "default_true")]
    relative_to_slide: bool,
  },
  UpdateElement {
    element_id: String,
    frame_id: Option<String>,
    patch: ElementPatchInput,
  },
  DeleteElement {
    element_id: String,
  },
  GroupElements {
    frame_id: String,
    element_ids: Vec<String>,
    title: Option<String>,
    id: Option<String>,
  },
  UngroupElements {
    group_id: String,
  },
}

impl PatchOpInput {
  fn into_service_op(self) -> Result<PresentationPatchOp, HandlerError> {
    match self {
      Self::UpdateDeckMeta {
        page_title,
        deck_meta,
        merge,
      } => Ok(PresentationPatchOp::UpdateDeckMeta {
        page_title,
        deck_meta: deck_meta.into_deck_meta(),
        merge,
      }),
      Self::ApplyTemplate {
        template_id,
        template_revision_id,
        layout_overrides,
      } => Ok(PresentationPatchOp::ApplyTemplate {
        template_id,
        template_revision_id,
        layout_overrides,
      }),
      Self::AddSlide {
        id,
        title,
        insert_at,
        bound,
        background,
        notes,
        hidden,
        slide_layout,
        transition,
        morph_key,
        elements,
        reflow_horizontal,
      } => Ok(PresentationPatchOp::AddSlide {
        id,
        title,
        insert_at,
        bound: bound.map(BoundInput::into_bound).transpose()?,
        background,
        notes,
        hidden,
        slide_layout,
        transition,
        morph_key,
        elements: elements
          .into_iter()
          .map(SlideElementInput::into_mutation_input)
          .collect::<Result<Vec<_>, _>>()?,
        reflow_horizontal,
      }),
      Self::UpdateSlide {
        frame_id,
        title,
        background,
        notes,
        slide_layout,
        transition,
        hidden,
        morph_key,
        bound,
        move_children_with_bound,
      } => Ok(PresentationPatchOp::UpdateSlide {
        frame_id,
        title,
        background,
        notes,
        slide_layout,
        transition,
        hidden,
        morph_key,
        bound: bound.map(BoundInput::into_bound).transpose()?,
        move_children_with_bound,
      }),
      Self::DuplicateSlide {
        source_frame_id,
        insert_at,
        title,
        reflow_horizontal,
      } => Ok(PresentationPatchOp::DuplicateSlide {
        source_frame_id,
        insert_at,
        title,
        reflow_horizontal,
      }),
      Self::ReorderSlides {
        frame_ids,
        reflow_horizontal,
      } => Ok(PresentationPatchOp::ReorderSlides {
        frame_ids,
        reflow_horizontal,
      }),
      Self::DeleteSlide { frame_id } => Ok(PresentationPatchOp::DeleteSlide { frame_id }),
      Self::AddElement {
        frame_id,
        element,
        relative_to_slide,
      } => Ok(PresentationPatchOp::AddElement {
        frame_id,
        element: element.into_mutation_input()?,
        relative_to_slide,
      }),
      Self::UpdateElement {
        element_id,
        frame_id,
        patch,
      } => Ok(PresentationPatchOp::UpdateElement {
        element_id,
        frame_id,
        patch: patch.into_patch()?,
      }),
      Self::DeleteElement { element_id } => Ok(PresentationPatchOp::DeleteElement { element_id }),
      Self::GroupElements {
        frame_id,
        element_ids,
        title,
        id,
      } => Ok(PresentationPatchOp::GroupElements {
        frame_id,
        element_ids,
        title,
        id,
      }),
      Self::UngroupElements { group_id } => Ok(PresentationPatchOp::UngroupElements { group_id }),
    }
  }
}

// ─── Tool Request Structs ────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TemplateListRequest {
  workspace_id: Uuid,
  locale: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PresentationCreateRequest {
  workspace_id: Uuid,
  title: String,
  idempotency_key: String,
  template_id: Option<String>,
  template_revision_id: Option<String>,
  #[serde(default)]
  custom_canvas: bool,
  aspect_ratio: Option<String>,
  slide_width: Option<f64>,
  slide_height: Option<f64>,
  background: Option<String>,
  theme: Option<PresentationDeckTheme>,
  default_transition: Option<SlideTransition>,
  #[serde(default)]
  slides: Vec<SlideCreateInput>,
  folder_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PresentationGetRequest {
  workspace_id: Uuid,
  external_id: String,
  #[serde(default)]
  offset: usize,
  limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PresentationSlideGetRequest {
  workspace_id: Uuid,
  external_id: String,
  #[serde(default)]
  frame_ids: Vec<String>,
  #[serde(default)]
  slide_numbers: Vec<usize>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PresentationPatchRequest {
  workspace_id: Uuid,
  external_id: String,
  idempotency_key: String,
  expected_revision: Option<String>,
  operations: Vec<PatchOpInput>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PresentationPreviewRequest {
  workspace_id: Uuid,
  external_id: String,
  #[serde(default)]
  frame_ids: Vec<String>,
  #[serde(default)]
  slide_numbers: Vec<usize>,
  max_width: Option<u32>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PresentationImportPptxRequest {
  workspace_id: Uuid,
  blob_key: String,
  idempotency_key: String,
  filename: Option<String>,
  title: Option<String>,
  folder_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PresentationExportPptxRequest {
  workspace_id: Uuid,
  external_id: String,
  template_id: Option<String>,
  template_revision_id: Option<String>,
  #[serde(default)]
  inline_base64: bool,
}

// ─── Tool Handlers ───────────────────────────────────────────────────────────

/// `presentation_template_list`: lists workspace-authorized presentation templates with projected
/// themes and extracted layout placeholder slots.
pub(super) async fn template_list(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:workspaces")?;
  let req: TemplateListRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid presentation_template_list arguments: {err}")))?;

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::Read).await?;

  let svc = service(state)?;
  let templates = svc
    .list_templates(auth.user_id, req.workspace_id, req.locale.as_deref())
    .await
    .map_err(map_error)?;

  Ok(mcp_json_response(json!({
    "workspaceId": req.workspace_id,
    "count": templates.len(),
    "templates": templates,
  })))
}

/// `presentation_create`: creates a new Edgeless presentation with `primary_mode = "presentation"`,
/// optional template materialization, semantic slide slots, and optional folder placement.
pub(super) async fn create(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  let req: PresentationCreateRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid presentation_create arguments: {err}")))?;

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::CreateDoc).await?;

  let folder_id_opt = req
    .folder_id
    .as_deref()
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_string);
  let destination = if let Some(fid) = folder_id_opt.as_deref() {
    assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::OrganizeUpdate).await?;
    Some(folder::resolve_existing_destination(state, req.workspace_id, Some(fid), None).await?)
  } else {
    None
  };

  let mut semantic = serde_json::to_value(&req).map_err(|_| {
    (
      -32602,
      "presentation_create arguments could not be normalized".to_string(),
    )
  })?;
  if let Some(obj) = semantic.as_object_mut() {
    obj.remove("idempotency_key");
  }

  let guard =
    match begin_mcp_idempotency_with_payload("presentation_create", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(response) => {
        verify_replay_document_read_access(state, auth.user_id, req.workspace_id, &response).await?;
        return Ok(response);
      }
    };

  let svc = service(state)?;
  let outcome = async {
    let slides = req
      .slides
      .into_iter()
      .map(SlideCreateInput::into_slot_content)
      .collect::<Result<Vec<_>, _>>()?;
    let created = svc
      .create_presentation(
        auth.user_id,
        req.workspace_id,
        CreatePresentationRequest {
          title: req.title,
          template_id: req.template_id,
          template_revision_id: req.template_revision_id,
          custom_canvas: req.custom_canvas,
          aspect_ratio: req.aspect_ratio,
          slide_width: req.slide_width,
          slide_height: req.slide_height,
          background: req.background,
          theme: req.theme,
          default_transition: req.default_transition,
          slides,
        },
      )
      .await
      .map_err(map_error)?;

    let mut folder_entry_id: Option<String> = None;
    let mut placed_folder_id: Option<String> = None;
    if let Some(dest) = destination {
      let links = workspace_content_link_service(state);
      let entry_id = Uuid::new_v4().to_string();
      let entry = links
        .create(
          auth.user_id,
          req.workspace_id,
          CreateOrganizerLink {
            id: entry_id,
            parent_id: dest.folder_id.clone(),
            link_type: OrganizerLinkType::Doc,
            target_id: created.external_id.clone(),
            target_workspace_id: None,
            index: None,
          },
        )
        .await
        .map_err(map_workspace_content_link_error)?;
      folder_entry_id = Some(entry.id);
      placed_folder_id = Some(dest.folder_id);
    }

    Ok(with_internal_document_identity(
      mcp_json_response(json!({
        "workspaceId": req.workspace_id,
        "externalId": created.external_id,
        "title": created.title,
        "revision": created.revision,
        "slideCount": created.slide_count,
        "frameIds": created.frame_ids,
        "deckMeta": created.deck_meta,
        "primaryMode": created.primary_mode,
        "folderId": placed_folder_id,
        "folderEntryId": folder_entry_id,
      })),
      created.doc_id,
    ))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

/// `presentation_get`: returns deck metadata, canonical revision, and paginated slide outlines.
pub(super) async fn get(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  get_for_user(params, auth.user_id, state).await
}

/// Copilot `native_read` entrypoint for `presentation_get`.
pub(super) async fn get_for_user(params: &Value, user_id: Uuid, state: &McpToolState) -> Result<Value, HandlerError> {
  let req: PresentationGetRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid presentation_get arguments: {err}")))?;

  check_workspace_membership(&state.workspace_service, user_id, req.workspace_id).await?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, req.workspace_id, &req.external_id).await?;
  assert_doc_permission(state, user_id, req.workspace_id, resolved.internal_id, DocAction::Read).await?;

  let svc = service(state)?;
  let deck = svc
    .get_deck(user_id, req.workspace_id, resolved.internal_id, req.offset, req.limit)
    .await
    .map_err(map_error)?;

  Ok(with_internal_document_identity(
    mcp_json_response(json!({
      "workspaceId": req.workspace_id,
      "externalId": deck.external_id,
      "title": deck.title,
      "revision": deck.revision,
      "deckMeta": deck.deck_meta,
      "totalSlides": deck.total_slides,
      "visibleSlides": deck.visible_slides,
      "offset": deck.offset,
      "limit": deck.limit,
      "hasMore": deck.has_more,
      "unframedElementCount": deck.unframed_element_count,
      "slides": deck.slides,
    })),
    resolved.internal_id,
  ))
}

/// `presentation_slide_get`: returns detailed contents (including both `slideBound` and `worldBound`)
/// for 1–10 selected slides.
pub(super) async fn slide_get(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  slide_get_for_user(params, auth.user_id, state).await
}

/// Copilot `native_read` entrypoint for `presentation_slide_get`.
pub(super) async fn slide_get_for_user(
  params: &Value,
  user_id: Uuid,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  let req: PresentationSlideGetRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid presentation_slide_get arguments: {err}")))?;

  check_workspace_membership(&state.workspace_service, user_id, req.workspace_id).await?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, req.workspace_id, &req.external_id).await?;
  assert_doc_permission(state, user_id, req.workspace_id, resolved.internal_id, DocAction::Read).await?;

  let svc = service(state)?;
  let detail = svc
    .get_slides(
      user_id,
      req.workspace_id,
      resolved.internal_id,
      SlideSelectionRequest {
        frame_ids: req.frame_ids,
        slide_numbers: req.slide_numbers,
      },
    )
    .await
    .map_err(map_error)?;

  Ok(with_internal_document_identity(
    mcp_json_response(json!({
      "workspaceId": req.workspace_id,
      "externalId": detail.external_id,
      "title": detail.title,
      "revision": detail.revision,
      "totalSlides": detail.total_slides,
      "slides": detail.slides,
    })),
    resolved.internal_id,
  ))
}

/// `presentation_patch`: executes 1–32 atomic in-place Edgeless CRDT operations with required
/// `idempotency_key` and optional optimistic `expected_revision`.
pub(super) async fn patch(params: &Value, auth: &McpAuthContext, state: &McpToolState) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  let req: PresentationPatchRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid presentation_patch arguments: {err}")))?;

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, req.workspace_id, &req.external_id).await?;
  assert_doc_permission(
    state,
    auth.user_id,
    req.workspace_id,
    resolved.internal_id,
    DocAction::Update,
  )
  .await?;

  let mut semantic = serde_json::to_value(&req).map_err(|_| {
    (
      -32602,
      "presentation_patch arguments could not be normalized".to_string(),
    )
  })?;
  if let Some(obj) = semantic.as_object_mut() {
    obj.remove("idempotency_key");
    obj.insert("external_id".to_string(), json!(resolved.internal_id));
  }

  let guard =
    match begin_mcp_idempotency_with_payload("presentation_patch", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(response) => return Ok(response),
    };

  let svc = service(state)?;
  let outcome = async {
    let ops = req
      .operations
      .into_iter()
      .map(PatchOpInput::into_service_op)
      .collect::<Result<Vec<_>, _>>()?;
    let patched = svc
      .patch_presentation(
        auth.user_id,
        req.workspace_id,
        resolved.internal_id,
        req.expected_revision,
        ops,
      )
      .await
      .map_err(map_error)?;

    Ok(with_internal_document_identity(
      mcp_json_response(json!({
        "workspaceId": req.workspace_id,
        "externalId": patched.external_id,
        "previousRevision": patched.previous_revision,
        "revision": patched.revision,
        "sequence": patched.sequence,
        "slideCount": patched.slide_count,
        "receipts": patched.receipts,
        "createdFrameIds": patched.created_frame_ids,
        "updatedFrameIds": patched.updated_frame_ids,
        "deletedFrameIds": patched.deleted_frame_ids,
        "createdElementIds": patched.created_element_ids,
        "updatedElementIds": patched.updated_element_ids,
        "deletedElementIds": patched.deleted_element_ids,
      })),
      patched.doc_id,
    ))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

/// `presentation_preview`: renders 1–4 selected slides into bounded WebP images (`image/webp`)
/// alongside structured layout diagnostics. Attaches `_mcpImages` on the outer envelope so
/// `tools.rs::call_known_tool` emits MCP `ImageContent` blocks while `structuredContent` remains
/// strictly schema-valid.
pub(super) async fn preview(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  let req: PresentationPreviewRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid presentation_preview arguments: {err}")))?;

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, req.workspace_id, &req.external_id).await?;
  assert_doc_permission(
    state,
    auth.user_id,
    req.workspace_id,
    resolved.internal_id,
    DocAction::Read,
  )
  .await?;

  let svc = service(state)?;
  let preview = svc
    .preview_slides(
      auth.user_id,
      req.workspace_id,
      resolved.internal_id,
      SlideSelectionRequest {
        frame_ids: req.frame_ids,
        slide_numbers: req.slide_numbers,
      },
      req.max_width,
    )
    .await
    .map_err(map_error)?;

  let mut rendered_slides = Vec::with_capacity(preview.slides.len());
  let mut mcp_images = Vec::with_capacity(preview.slides.len());
  for slide in &preview.slides {
    rendered_slides.push(json!({
      "slideNumber": slide.slide_number,
      "frameId": slide.frame_id,
      "title": slide.title,
      "hidden": slide.hidden,
      "width": slide.webp.width,
      "height": slide.webp.height,
      "mimeType": slide.webp.content_type,
      "sizeBytes": slide.webp.bytes.len(),
      "diagnostics": slide.diagnostics.diagnostics,
      "diagnosticsTruncated": slide.diagnostics.truncated,
    }));
    mcp_images.push(json!({
      "dataBase64": BASE64.encode(&slide.webp.bytes),
      "mimeType": slide.webp.content_type,
    }));
  }

  let mut response = with_internal_document_identity(
    mcp_json_response(json!({
      "workspaceId": req.workspace_id,
      "externalId": preview.external_id,
      "title": preview.title,
      "revision": preview.revision,
      "totalSlides": preview.total_slides,
      "renderedSlides": rendered_slides,
      "warnings": preview.warnings,
    })),
    resolved.internal_id,
  );
  if let Some(obj) = response.as_object_mut() {
    obj.insert("_mcpImages".to_string(), Value::Array(mcp_images));
  }
  Ok(response)
}

/// `presentation_import_pptx`: imports a workspace attachment PowerPoint blob into a native
/// Edgeless presentation with `primary_mode = "presentation"` and optional folder placement.
pub(super) async fn import_pptx(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "write:docs")?;
  let req: PresentationImportPptxRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid presentation_import_pptx arguments: {err}")))?;

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::CreateDoc).await?;
  assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::BlobsRead).await?;

  let folder_id_opt = req
    .folder_id
    .as_deref()
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_string);
  let destination = if let Some(fid) = folder_id_opt.as_deref() {
    assert_workspace_permission(state, auth.user_id, req.workspace_id, WorkspaceAction::OrganizeUpdate).await?;
    Some(folder::resolve_existing_destination(state, req.workspace_id, Some(fid), None).await?)
  } else {
    None
  };

  let mut semantic = serde_json::to_value(&req).map_err(|_| {
    (
      -32602,
      "presentation_import_pptx arguments could not be normalized".to_string(),
    )
  })?;
  if let Some(obj) = semantic.as_object_mut() {
    obj.remove("idempotency_key");
  }

  let guard =
    match begin_mcp_idempotency_with_payload("presentation_import_pptx", params, Some(&semantic), auth, state).await? {
      Ok(guard) => guard,
      Err(response) => {
        verify_replay_document_read_access(state, auth.user_id, req.workspace_id, &response).await?;
        return Ok(response);
      }
    };

  let svc = service(state)?;
  let outcome = async {
    let imported = svc
      .import_pptx_from_blob(
        auth.user_id,
        req.workspace_id,
        &req.blob_key,
        req.filename.as_deref(),
        req.title.as_deref(),
      )
      .await
      .map_err(map_error)?;

    let mut folder_entry_id: Option<String> = None;
    let mut placed_folder_id: Option<String> = None;
    if let Some(dest) = destination {
      let links = workspace_content_link_service(state);
      let entry_id = Uuid::new_v4().to_string();
      let entry = links
        .create(
          auth.user_id,
          req.workspace_id,
          CreateOrganizerLink {
            id: entry_id,
            parent_id: dest.folder_id.clone(),
            link_type: OrganizerLinkType::Doc,
            target_id: imported.external_id.clone(),
            target_workspace_id: None,
            index: None,
          },
        )
        .await
        .map_err(map_workspace_content_link_error)?;
      folder_entry_id = Some(entry.id);
      placed_folder_id = Some(dest.folder_id);
    }

    Ok(with_internal_document_identity(
      mcp_json_response(json!({
        "workspaceId": req.workspace_id,
        "externalId": imported.external_id,
        "title": imported.title,
        "revision": imported.revision,
        "slideCount": imported.slide_count,
        "warnings": imported.warnings,
        "bestEffort": imported.best_effort,
        "folderId": placed_folder_id,
        "folderEntryId": folder_entry_id,
      })),
      imported.doc_id,
    ))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

/// `presentation_export_pptx`: builds an authorized `.pptx` file and returns metadata,
/// authenticated `downloadPath` / `downloadUrl`, and optional bounded `dataBase64` (`<= 2 MiB`).
pub(super) async fn export_pptx(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, HandlerError> {
  require_mcp_scope(auth, "read:docs")?;
  let req: PresentationExportPptxRequest = serde_json::from_value(params.clone())
    .map_err(|err| (-32602, format!("Invalid presentation_export_pptx arguments: {err}")))?;

  check_workspace_membership(&state.workspace_service, auth.user_id, req.workspace_id).await?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, req.workspace_id, &req.external_id).await?;
  assert_doc_permission(
    state,
    auth.user_id,
    req.workspace_id,
    resolved.internal_id,
    DocAction::Read,
  )
  .await?;

  let svc = service(state)?;
  let exported = svc
    .export_pptx(
      auth.user_id,
      req.workspace_id,
      resolved.internal_id,
      req.template_id.as_deref(),
      req.template_revision_id.as_deref(),
      req.inline_base64,
    )
    .await
    .map_err(map_error)?;

  let download_url = format!(
    "{}{}",
    state.server_origin.trim_end_matches('/'),
    exported.download_path
  );
  Ok(with_internal_document_identity(
    mcp_json_response(json!({
      "workspaceId": req.workspace_id,
      "externalId": exported.external_id,
      "filename": exported.filename,
      "mimeType": exported.mime_type,
      "sizeBytes": exported.size_bytes,
      "sha256": exported.sha256,
      "warnings": exported.warnings,
      "downloadPath": exported.download_path,
      "downloadUrl": download_url,
      "authentication": "session_or_api_key",
      "apiKeyScope": "read:docs",
      "dataBase64": exported.data_base64,
      "inlineBase64Omitted": exported.inline_base64_omitted,
    })),
    resolved.internal_id,
  ))
}

/// Compact human-readable text summaries for payload-heavy presentation read/preview responses.
pub(super) fn summary(tool_name: &str, value: &Value) -> String {
  let title = value.get("title").and_then(Value::as_str).unwrap_or("Presentation");
  let external_id = value.get("externalId").and_then(Value::as_str).unwrap_or("");
  match tool_name {
    "presentation_get" => {
      let total = value.get("totalSlides").and_then(Value::as_u64).unwrap_or(0);
      let visible = value.get("visibleSlides").and_then(Value::as_u64).unwrap_or(0);
      let returned = value.get("slides").and_then(Value::as_array).map(Vec::len).unwrap_or(0);
      format!(
        "Presentation '{title}' ({external_id}): {total} total slides ({visible} visible); returned {returned} slide outline(s)."
      )
    }
    "presentation_slide_get" => {
      let returned = value.get("slides").and_then(Value::as_array).map(Vec::len).unwrap_or(0);
      let total = value.get("totalSlides").and_then(Value::as_u64).unwrap_or(0);
      format!("Presentation '{title}' ({external_id}): returned detailed state for {returned} of {total} slide(s).")
    }
    "presentation_preview" => {
      let slides = value
        .get("renderedSlides")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
      let diag_count: usize = slides
        .iter()
        .filter_map(|s| s.get("diagnostics").and_then(Value::as_array))
        .map(Vec::len)
        .sum();
      format!(
        "Rendered {} WebP slide preview(s) for '{title}' ({external_id}); {diag_count} layout diagnostic finding(s).",
        slides.len()
      )
    }
    _ => format!("Presentation '{title}' ({external_id})"),
  }
}

async fn verify_replay_document_read_access(
  state: &McpToolState,
  user_id: Uuid,
  workspace_id: Uuid,
  response: &Value,
) -> Result<(), HandlerError> {
  let Some(doc_id) = response
    .get("_mcpInternalDocumentId")
    .and_then(Value::as_str)
    .and_then(|raw| Uuid::parse_str(raw).ok())
  else {
    return Ok(());
  };
  assert_doc_permission(state, user_id, workspace_id, doc_id, DocAction::Read).await
}
