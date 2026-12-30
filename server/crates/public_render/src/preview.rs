// SPDX-License-Identifier: AGPL-3.0-or-later
//! Bounded browser-free Page preview rendering.
//!
//! The module consumes an already bounded [`PublicDocIr`] excerpt plus explicit
//! media and prepared fonts. It performs no storage, network, host-font or
//! configuration lookup, so API and future native adapters can share the same
//! deterministic render kernel without inheriting server state.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use image::ImageFormat;
use myoxus_mermaid_render::{MermaidPreviewTheme, MermanSvgRenderer};
use skrifa::{
  FontRef, MetadataProvider,
  instance::{LocationRef, Size},
  raw::TableProvider,
};
use thiserror::Error;
use tiny_skia::Pixmap;
use usvg::fontdb::{Database, Family, Query, Stretch, Style, Weight};
use usvg::{Options, Tree, WriteOptions};

use crate::ir::{TableAppearance, TableDensity};
use crate::{Block, InlineText, PreviewProjectionLimits, PublicDocIr, PublicListKind, RenderDiagnostic};

pub const PREVIEW_WIDTH: u32 = 640;
pub const PREVIEW_HEIGHT: u32 = 400;

// These are intrinsic image units: normal desktop cards display about half
// this width. Prefer a readable excerpt over miniature full-page typography.
const BODY_SIZE: f32 = 24.0;
const TABLE_SIZE: f32 = 22.0;
const CODE_SIZE: f32 = 20.0;
const LABEL_SIZE: f32 = 18.0;
const INDENT: usize = 32;

/// Operator-owned limits resolved before entering the render kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewPolicy {
  pub projection: PreviewProjectionLimits,
  pub max_font_bytes: usize,
  pub max_media_bytes: usize,
  pub max_decoded_image_pixels: u64,
  pub max_svg_input_bytes: usize,
  pub max_mermaid_source_bytes: usize,
  pub max_mermaid_elements: usize,
  pub max_outlined_paths: usize,
  pub max_output_svg_bytes: usize,
  pub max_png_pixels: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewTheme {
  pub background: String,
  pub surface: String,
  pub text: String,
  pub muted: String,
  pub border: String,
  pub accent: String,
  pub body_font_family: String,
  pub heading_font_family: String,
  pub mono_font_family: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewFont {
  pub bytes: Vec<u8>,
}

/// Parsed fonts and validated visual roles reused for every render at a theme
/// revision. The API host owns revision-keyed caching of this immutable value.
#[derive(Debug, Clone)]
pub struct PreparedPreviewContext {
  pub revision: String,
  theme: PreviewTheme,
  fontdb: Arc<Database>,
}

impl PreparedPreviewContext {
  pub fn theme(&self) -> &PreviewTheme {
    &self.theme
  }

  /// Rasterize one document figure with the same prepared fonts, SVG limits
  /// and disabled external-resource resolver as Page previews. This is not a
  /// preview crop: the entire figure keeps its intrinsic aspect ratio.
  pub fn rasterize_svg(&self, bytes: &[u8], policy: &PreviewPolicy) -> Result<Vec<u8>, RenderDiagnostic> {
    let tree = bounded_svg_tree(bytes, self, policy, "figure")?;
    let size = tree.size();
    if !size.width().is_finite() || !size.height().is_finite() || size.width() < 0.01 || size.height() < 0.01 {
      return Err(media_diagnostic(
        "figure",
        "preview_svg_invalid",
        "Figure dimensions are out of bounds.",
      ));
    }
    let scale = (1200.0 / size.width())
      .min(1600.0 / size.height())
      .min(1.0)
      .min((policy.max_png_pixels as f32 / (size.width() * size.height())).sqrt());
    let width = (size.width() * scale).floor().max(1.0) as u32;
    let height = (size.height() * scale).floor().max(1.0) as u32;
    // Quantized output dimensions must not crop even a fractional edge pixel.
    let scale = (width as f32 / size.width()).min(height as f32 / size.height());
    if !scale.is_finite()
      || scale <= 0.0
      || scale > 256.0
      || u64::from(width) * u64::from(height) > policy.max_png_pixels
    {
      return Err(media_diagnostic(
        "figure",
        "preview_media_pixel_limit",
        "Figure exceeds the configured pixel limit.",
      ));
    }
    let max_nodes = policy.max_outlined_paths.saturating_mul(2).clamp(20_000, 100_000);
    if verify_bounded_usvg_tree_for_render(&tree, scale, width, height, max_nodes, 500_000).is_err() {
      return Err(media_diagnostic(
        "figure",
        "preview_svg_path_limit",
        "Figure filter or pattern exceeds the configured rendering limits.",
      ));
    }
    let mut pixmap = Pixmap::new(width, height)
      .ok_or_else(|| media_diagnostic("figure", "preview_media_pixel_limit", "Figure allocation failed."))?;
    resvg::render(
      &tree,
      tiny_skia::Transform::from_scale(scale, scale),
      &mut pixmap.as_mut(),
    );
    if !pixmap.pixels().iter().any(|pixel| pixel.alpha() > 0) {
      return Err(media_diagnostic(
        "figure",
        "preview_svg_invalid",
        "Figure has no renderable content.",
      ));
    }
    pixmap
      .encode_png()
      .map_err(|_| media_diagnostic("figure", "preview_svg_invalid", "Figure PNG encoding failed."))
  }

  /// Canonical font-outlined figure for Office SVG, using the same bounded
  /// parser and approved font inventory as its PNG fallback. External resources
  /// are disabled by that parser; source XML is never copied into the package.
  pub fn outline_svg(&self, bytes: &[u8], policy: &PreviewPolicy) -> Result<Vec<u8>, RenderDiagnostic> {
    let tree = bounded_svg_tree(bytes, self, policy, "figure")?;
    let svg = serialize_usvg_tree_with_viewbox(
      &tree,
      &WriteOptions {
        preserve_text: false,
        ..Default::default()
      },
    );
    if svg.len() > policy.max_output_svg_bytes {
      return Err(media_diagnostic(
        "figure",
        "preview_svg_invalid",
        "Figure SVG exceeds the configured limit.",
      ));
    }
    Ok(svg.into_bytes())
  }

  pub fn prepare(
    revision: impl Into<String>,
    theme: PreviewTheme,
    fonts: Vec<PreviewFont>,
    policy: &PreviewPolicy,
  ) -> Result<Self, PreviewRenderError> {
    validate_theme(&theme)?;
    let total_bytes = fonts
      .iter()
      .try_fold(0usize, |sum, font| sum.checked_add(font.bytes.len()))
      .ok_or(PreviewRenderError::FontLimit)?;
    if fonts.is_empty() || total_bytes == 0 || total_bytes > policy.max_font_bytes {
      return Err(PreviewRenderError::FontLimit);
    }

    let mut fontdb = Database::new();
    for font in fonts {
      fontdb.load_font_data(font.bytes);
    }
    if fontdb.is_empty() {
      return Err(PreviewRenderError::InvalidFont);
    }
    for family in [
      &theme.body_font_family,
      &theme.heading_font_family,
      &theme.mono_font_family,
    ] {
      if !font_family_exists(&fontdb, family) {
        return Err(PreviewRenderError::MissingFontFamily(family.clone()));
      }
    }
    fontdb.set_sans_serif_family(theme.body_font_family.clone());
    fontdb.set_serif_family(theme.heading_font_family.clone());
    fontdb.set_monospace_family(theme.mono_font_family.clone());
    Ok(Self {
      revision: revision.into(),
      theme,
      fontdb: Arc::new(fontdb),
    })
  }

  fn options(&self) -> Options<'static> {
    Options {
      resources_dir: None,
      // A missing resource directory does not disable usvg's file resolver.
      // Only caller-supplied image data may enter the preview render kernel.
      image_href_resolver: usvg::ImageHrefResolver {
        resolve_string: Box::new(|_, _| None),
        ..usvg::ImageHrefResolver::default()
      },
      font_family: self.theme.body_font_family.clone(),
      fontdb: Arc::clone(&self.fontdb),
      ..Options::default()
    }
  }

  fn text_width(&self, text: &str, family: &str, size: f32, bold: bool, italic: bool) -> f32 {
    let query = Query {
      families: &[Family::Name(family)],
      weight: if bold { Weight::BOLD } else { Weight::NORMAL },
      stretch: Stretch::Normal,
      style: if italic { Style::Italic } else { Style::Normal },
    };
    let Some(id) = self.fontdb.query(&query) else {
      return f32::INFINITY;
    };
    self
      .fontdb
      .with_face_data(id, |bytes, index| {
        let Ok(face) = FontRef::from_index(bytes, index) else {
          return f32::INFINITY;
        };
        let Ok(head) = face.head() else {
          return f32::INFINITY;
        };
        if !(16..=16384).contains(&head.units_per_em()) || face.hmtx().is_err() {
          return f32::INFINITY;
        }
        let units = f32::from(head.units_per_em());
        let charmap = face.charmap();
        let metrics = face.glyph_metrics(Size::unscaled(), LocationRef::default());
        text
          .chars()
          .map(|character| {
            charmap
              .map(character)
              .and_then(|glyph| metrics.advance_width(glyph))
              .unwrap_or(units * 0.6)
          })
          .sum::<f32>()
          * size
          / units
      })
      .unwrap_or(f32::INFINITY)
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewAssetKind {
  Raster,
  Svg,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewAsset {
  pub source: String,
  pub revision: String,
  pub kind: PreviewAssetKind,
  pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewOutputFormat {
  Svg,
  Png,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewOutput {
  pub bytes: Vec<u8>,
  pub mime_type: &'static str,
  pub width: u32,
  pub height: u32,
  /// Painted content bottom in intrinsic pixels, excluding the full-page background.
  pub content_height: u32,
  /// Content was omitted or simplified beyond the bounded excerpt.
  pub partial: bool,
  /// A projection or viewport budget cut off the excerpt.
  pub truncated: bool,
  pub diagnostics: Vec<RenderDiagnostic>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewOutputPair {
  pub svg: PreviewOutput,
  pub png: Option<PreviewOutput>,
}

#[derive(Debug, Error)]
pub enum PreviewRenderError {
  #[error("preview requires explicit valid theme colors")]
  InvalidTheme,
  #[error("preview font payload is empty or exceeds its configured byte limit")]
  FontLimit,
  #[error("preview font payload contains no usable face")]
  InvalidFont,
  #[error("preview font family is unavailable: {0}")]
  MissingFontFamily(String),
  #[error("only Page documents support generated previews")]
  UnsupportedMode,
  #[error("preview SVG normalization failed: {0}")]
  Svg(String),
  #[error("preview output exceeds its configured limit")]
  OutputLimit,
  #[error("preview PNG exceeds its configured pixel limit")]
  PngPixelLimit,
  #[error("preview PNG encoding failed: {0}")]
  Png(String),
}

/// Render one bounded Page excerpt to self-contained SVG or an optional PNG.
pub fn render_page_preview(
  ir: &PublicDocIr,
  assets: &[PreviewAsset],
  context: &PreparedPreviewContext,
  policy: &PreviewPolicy,
  format: PreviewOutputFormat,
) -> Result<PreviewOutput, PreviewRenderError> {
  let pair = render_page_preview_pair(ir, assets, context, policy, format == PreviewOutputFormat::Png)?;
  match format {
    PreviewOutputFormat::Svg => Ok(pair.svg),
    PreviewOutputFormat::Png => pair.png.ok_or(PreviewRenderError::PngPixelLimit),
  }
}

/// Render SVG and, when requested, its PNG derivative from one finalized tree.
/// This is the server cache entry point; it avoids repeating projection,
/// Mermaid layout, font outlining or SVG normalization for PNG requests.
pub fn render_page_preview_pair(
  ir: &PublicDocIr,
  assets: &[PreviewAsset],
  context: &PreparedPreviewContext,
  policy: &PreviewPolicy,
  include_png: bool,
) -> Result<PreviewOutputPair, PreviewRenderError> {
  if !ir.document.public_mode.eq_ignore_ascii_case("page") {
    return Err(PreviewRenderError::UnsupportedMode);
  }
  let assets = assets
    .iter()
    .map(|asset| (asset.source.as_str(), asset))
    .collect::<HashMap<_, _>>();
  let mut renderer = PageSvgRenderer {
    context,
    policy,
    assets,
    diagnostics: ir.diagnostics.clone(),
    backgrounds: String::new(),
    body: String::new(),
    y: BODY_SIZE + 2.0,
    viewport_truncated: false,
    outlined_glyphs: 0,
    visual_time: Duration::ZERO,
  };
  let layout_started = Instant::now();
  let mut blocks = ir.document.blocks.as_slice();
  // The card already names the document. Keep its excerpt for content rather
  // than repeating metadata and an identical opening heading inside the image.
  if let Some(Block::Heading { text, .. }) = blocks.first() {
    let heading: String = text.iter().map(|part| part.text.as_str()).collect();
    if heading.trim() == ir.document.title.trim() {
      blocks = &blocks[1..];
    }
  }
  if blocks.is_empty() {
    renderer.render_title(&ir.document.title);
  } else {
    renderer.render_blocks(blocks, 0);
  }
  let layout_time = layout_started.elapsed().saturating_sub(renderer.visual_time);
  let (svg, tree) = renderer.finish(ir.document.workspace_id, ir.document.doc_id)?;
  let content_height = tree
    .node_by_id("preview-content")
    .and_then(usvg::Node::abs_layer_bounding_box)
    .map(|bounds| bounds.bottom().ceil().clamp(1.0, PREVIEW_HEIGHT as f32) as u32)
    .ok_or_else(|| PreviewRenderError::Svg("finalized content bounds are unavailable".to_string()))?;
  tracing::debug!(
    target: "myoxus_preview_perf",
    workspace_id = %ir.document.workspace_id,
    doc_id = %ir.document.doc_id,
    layout_us = layout_time.as_micros() as u64,
    visual_us = renderer.visual_time.as_micros() as u64,
    output_bytes = svg.len(),
    "laid out preview content"
  );
  let diagnostics = renderer.diagnostics;
  // Diagnostic codes are renderer-owned; messages are not a transport contract.
  let truncated = diagnostics.iter().any(|diagnostic| {
    matches!(
      diagnostic.code.as_str(),
      "preview_viewport_truncated"
        | "preview_excerpt_truncated"
        | "preview_table_truncated"
        | "preview_depth_limit"
        | "preview_visual_limit"
    )
  });
  let partial = !diagnostics.is_empty();

  let svg_output = PreviewOutput {
    bytes: svg.into_bytes(),
    mime_type: "image/svg+xml",
    width: PREVIEW_WIDTH,
    height: PREVIEW_HEIGHT,
    content_height,
    partial,
    truncated,
    diagnostics: diagnostics.clone(),
  };
  let png_output = if include_png {
    let pixels = u64::from(PREVIEW_WIDTH) * u64::from(PREVIEW_HEIGHT);
    if pixels > policy.max_png_pixels {
      return Err(PreviewRenderError::PngPixelLimit);
    }
    let max_nodes = policy.max_outlined_paths.saturating_mul(2).clamp(20_000, 100_000);
    if verify_bounded_usvg_tree_for_render(&tree, 1.0, PREVIEW_WIDTH, PREVIEW_HEIGHT, max_nodes, 500_000).is_err() {
      return Err(PreviewRenderError::Png("SVG render bounds exceeded".into()));
    }
    let mut pixmap = Pixmap::new(PREVIEW_WIDTH, PREVIEW_HEIGHT).ok_or(PreviewRenderError::PngPixelLimit)?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    let bytes = pixmap
      .encode_png()
      .map_err(|error| PreviewRenderError::Png(error.to_string()))?;
    Some(PreviewOutput {
      bytes,
      mime_type: "image/png",
      width: PREVIEW_WIDTH,
      height: PREVIEW_HEIGHT,
      content_height,
      partial,
      truncated,
      diagnostics,
    })
  } else {
    None
  };
  Ok(PreviewOutputPair {
    svg: svg_output,
    png: png_output,
  })
}

#[derive(Clone, Copy)]
struct PreviewTableMetrics {
  columns: usize,
  headers: usize,
  appearance: TableAppearance,
  x: f32,
  width: f32,
  column_width: f32,
  padding: f32,
  size: f32,
  line_height: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PreviewCellSlot {
  Single,
  Anchor { colspan: u16, rowspan: u16 },
  Covered,
}

/// Build a flat dense occupancy grid for bounded preview tables (`O(rows * cols)`,
/// zero `HashMap`/`HashSet`). Returns `None` when no valid span remains after clamping.
fn build_preview_span_grid(
  row_count: usize,
  col_count: usize,
  spans: &[yjs::TableCellSpan],
) -> Option<Vec<PreviewCellSlot>> {
  let total = row_count.checked_mul(col_count)?;
  let mut grid = vec![PreviewCellSlot::Single; total];
  let mut any_merged = false;
  for span in spans {
    if span.row >= row_count || span.column >= col_count {
      continue;
    }
    let cs = span.colspan.min(col_count - span.column);
    let rs = span.rowspan.min(row_count - span.row);
    if cs <= 1 && rs <= 1 {
      continue;
    }
    let mut overlaps = false;
    'check: for dr in 0..rs {
      let base = (span.row + dr) * col_count + span.column;
      for dc in 0..cs {
        if grid[base + dc] != PreviewCellSlot::Single {
          overlaps = true;
          break 'check;
        }
      }
    }
    if overlaps {
      continue;
    }
    for dr in 0..rs {
      let base = (span.row + dr) * col_count + span.column;
      for dc in 0..cs {
        grid[base + dc] = if dr == 0 && dc == 0 {
          PreviewCellSlot::Anchor {
            colspan: cs.min(u16::MAX as usize) as u16,
            rowspan: rs.min(u16::MAX as usize) as u16,
          }
        } else {
          PreviewCellSlot::Covered
        };
      }
    }
    any_merged = true;
  }
  any_merged.then_some(grid)
}

struct PageSvgRenderer<'a> {
  context: &'a PreparedPreviewContext,
  policy: &'a PreviewPolicy,
  assets: HashMap<&'a str, &'a PreviewAsset>,
  diagnostics: Vec<RenderDiagnostic>,
  backgrounds: String,
  body: String,
  y: f32,
  viewport_truncated: bool,
  outlined_glyphs: usize,
  visual_time: Duration,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct InlineStyle {
  bold: bool,
  italic: bool,
  strike: bool,
  code: bool,
  link: bool,
}

impl InlineStyle {
  fn plain() -> Self {
    Self {
      bold: false,
      italic: false,
      strike: false,
      code: false,
      link: false,
    }
  }
}

struct StyledText {
  text: String,
  style: InlineStyle,
}

struct NormalizedVisual {
  width: f32,
  height: f32,
  inner: String,
}

fn append_styled(line: &mut Vec<StyledText>, text: &str, style: InlineStyle) {
  if let Some(last) = line.last_mut()
    && last.style == style
  {
    last.text.push_str(text);
    return;
  }
  line.push(StyledText {
    text: text.to_string(),
    style,
  });
}

impl PageSvgRenderer<'_> {
  fn render_title(&mut self, title: &str) {
    self.y = 34.0;
    self.render_text_lines(title, 32.0, true, 600.0, 20.0, "heading");
    self.y += 8.0;
  }

  fn render_blocks(&mut self, blocks: &[Block], indent: usize) {
    for block in blocks {
      if self.y >= 390.0 {
        self.mark_viewport_truncated();
        break;
      }
      match block {
        Block::Paragraph { text, .. } => self.render_inline(text, BODY_SIZE, false, indent, None),
        Block::Heading { level, text, .. } => {
          let size = match level {
            1 => 30.0,
            2 => 27.0,
            _ => BODY_SIZE,
          };
          self.render_inline(text, size, true, indent, Some("heading"));
        }
        Block::Quote { text, .. } => {
          self.body.push_str(&format!(
            "<path d=\"M{} {}V{}\" stroke=\"{}\" stroke-width=\"3\"/>",
            20 + indent * INDENT,
            self.y - BODY_SIZE,
            (self.y + BODY_SIZE * 0.42).min(390.0),
            esc_attr(&self.context.theme.accent)
          ));
          self.render_inline(text, BODY_SIZE, false, indent + 1, None);
        }
        Block::Callout {
          title, text, children, ..
        } => {
          let start = self.y;
          let background_offset = self.backgrounds.len();
          if let Some(title) = title {
            self.render_inline(
              &[InlineText::plain(if title.is_empty() { "Note" } else { title })],
              BODY_SIZE,
              true,
              indent + 1,
              None,
            );
          }
          self.render_inline(text, BODY_SIZE, true, indent + 1, None);
          self.render_blocks(children, indent + 1);
          let height = (self.y - start + 6.0).max(26.0);
          self.backgrounds.insert_str(
            background_offset,
            &format!(
              "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"6\" fill=\"{}\" stroke=\"{}\"/>",
              16 + indent * INDENT,
              start - BODY_SIZE - 2.0,
              608usize.saturating_sub(indent * INDENT),
              height,
              esc_attr(&self.context.theme.surface),
              esc_attr(&self.context.theme.border)
            ),
          );
          self.y += 6.0;
        }
        Block::FootnoteDefinition {
          placement,
          number,
          children,
          ..
        } => {
          let name = crate::ir::local_note_name(*placement, *number, "en");
          self.render_text_lines(
            &name,
            LABEL_SIZE,
            true,
            580.0,
            28.0 + indent as f32 * INDENT as f32,
            "ui",
          );
          self.render_blocks(children, indent);
        }
        Block::List { list, .. } => {
          for (index, item) in list.items.iter().enumerate() {
            if self.y + BODY_SIZE * 0.42 > 390.0 {
              self.mark_viewport_truncated();
              break;
            }
            self.render_list_marker(list.kind, index, item.todo_checked.unwrap_or(false), indent);
            self.render_inline(&item.text, BODY_SIZE, false, indent + 1, None);
            self.render_blocks(&item.children, indent + 1);
          }
        }
        Block::Code { language, text, .. } => {
          let start = self.y;
          if let Some(language) = language {
            self.render_text_lines(
              language,
              LABEL_SIZE,
              true,
              580.0,
              28.0 + indent as f32 * INDENT as f32,
              "mono",
            );
          }
          for line in text.lines().take(5) {
            self.render_text_lines(
              line,
              CODE_SIZE,
              false,
              576.0,
              32.0 + indent as f32 * INDENT as f32,
              "mono",
            );
          }
          let height = (self.y - start + 8.0).max(28.0);
          self.backgrounds.push_str(&format!(
            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"5\" fill=\"{}\"/>",
            16 + indent * INDENT,
            start - CODE_SIZE - 2.0,
            608usize.saturating_sub(indent * INDENT),
            height,
            esc_attr(&self.context.theme.surface)
          ));
        }
        Block::Table {
          block_id,
          rows,
          header_rows,
          appearance,
          density,
          cell_spans,
        } => self.render_table(block_id, rows, *header_rows, *appearance, *density, cell_spans, indent),
        Block::TablePlaceholder { block_id } => {
          self.diagnostics.push(RenderDiagnostic {
            code: "preview_table_placeholder".to_string(),
            message: "A table could not be represented in the bounded preview.".to_string(),
            block_id: Some(block_id.clone()),
          });
          self.render_placeholder(indent);
        }
        Block::OpaqueReference { .. } => {
          self.render_placeholder(indent);
        }
        Block::Divider { .. } => {
          self.body.push_str(&format!(
            "<path d=\"M20 {}H620\" stroke=\"{}\"/>",
            self.y,
            esc_attr(&self.context.theme.border)
          ));
          self.y += 12.0;
        }
        Block::TableOfContents { title, .. } => {
          let label = if title.trim().is_empty() {
            "Table of contents"
          } else {
            title.trim()
          };
          self.render_text_lines(
            label,
            BODY_SIZE,
            true,
            570.0,
            28.0 + indent as f32 * INDENT as f32,
            "body",
          );
        }
        Block::Image { block_id, asset } => self.render_asset(block_id, &asset.source, indent),
        Block::Mermaid {
          block_id,
          source,
          title,
          caption,
        } => self.render_mermaid(block_id, source, title, caption, indent),
        Block::BookmarkCard { title, url, .. } => {
          let label = if title.trim().is_empty() { url } else { title };
          self.render_text_lines(
            label,
            BODY_SIZE,
            true,
            570.0,
            28.0 + indent as f32 * INDENT as f32,
            "body",
          );
        }
        Block::Bpmn { title, .. } => {
          let label = format!(
            "BPMN: {}",
            if title.trim().is_empty() {
              "BPMN Diagram"
            } else {
              title.trim()
            }
          );
          self.render_text_lines(
            &label,
            BODY_SIZE,
            false,
            570.0,
            28.0 + indent as f32 * INDENT as f32,
            "body",
          );
        }
        Block::Attachment { name, source_id, .. } => {
          let label = if name.trim().is_empty() { source_id } else { name };
          self.render_text_lines(
            label,
            BODY_SIZE,
            true,
            570.0,
            28.0 + indent as f32 * INDENT as f32,
            "body",
          );
        }
        Block::EmbedSyncedDoc { .. } | Block::DocumentIndex { .. } | Block::Event { .. } => {
          self.render_placeholder(indent);
        }
        Block::UnsupportedBlock { block_id, flavour } => {
          if !self
            .diagnostics
            .iter()
            .any(|item| item.block_id.as_deref() == Some(block_id))
          {
            self.diagnostics.push(RenderDiagnostic {
              code: "preview_unsupported_block".to_string(),
              message: format!("Block flavour '{flavour}' was omitted from the preview."),
              block_id: Some(block_id.clone()),
            });
          }
          self.render_placeholder(indent);
        }
      }
    }
  }

  fn render_inline(&mut self, text: &[InlineText], size: f32, bold: bool, indent: usize, role: Option<&str>) {
    // A distinct opening heading can be taller than the body-text baseline.
    self.y = self.y.max(size + 2.0);
    let x = 20.0 + indent as f32 * INDENT as f32;
    let width = 600.0 - indent as f32 * INDENT as f32;
    let family = if role == Some("heading") {
      &self.context.theme.heading_font_family
    } else {
      &self.context.theme.body_font_family
    };
    let Some(lines) = self.wrap_inline(text, size, bold, family, width) else {
      self.mark_viewport_truncated();
      return;
    };
    for line in &lines {
      if !self.push_inline_line(line, x, size, family) {
        self.mark_viewport_truncated();
        return;
      }
    }
  }

  // Layout is shared by paragraphs and cells so both preserve attributed word
  // boundaries and can be measured before a table row is admitted to the image.
  fn wrap_inline(
    &self,
    text: &[InlineText],
    size: f32,
    bold: bool,
    family: &str,
    width: f32,
  ) -> Option<Vec<Vec<StyledText>>> {
    let chars: Vec<_> = text
      .iter()
      .flat_map(|part| {
        let style = InlineStyle {
          bold: bold || part.bold,
          italic: part.italic,
          strike: part.strike,
          code: part.code,
          link: part.link.is_some(),
        };
        part.text.chars().map(move |character| (character, style))
      })
      .collect();
    let mut lines = Vec::new();
    let mut line = Vec::new();
    let mut line_width = 0.0;
    let mut index = 0;
    while index < chars.len() {
      let (character, style) = chars[index];
      if character == '\n' {
        lines.push(std::mem::take(&mut line));
        line_width = 0.0;
        index += 1;
        continue;
      }
      if character.is_whitespace() {
        // Collapsible whitespace at a wrap edge is layout, not part of a mark.
        if !line.is_empty() {
          let space = self.inline_width(" ", style, family, size);
          if line_width + space <= width {
            append_styled(&mut line, " ", style);
            line_width += space;
          }
        }
        index += 1;
        continue;
      }
      let start = index;
      let mut word = Vec::new();
      let mut word_width = 0.0;
      while index < chars.len() && !chars[index].0.is_whitespace() {
        let (character, style) = chars[index];
        append_styled(&mut word, &character.to_string(), style);
        index += 1;
      }
      for part in &word {
        word_width += self.inline_width(&part.text, part.style, family, size);
      }
      if line_width + word_width > width && !line.is_empty() {
        lines.push(std::mem::take(&mut line));
        line_width = 0.0;
      }
      if word_width <= width {
        for part in word {
          append_styled(&mut line, &part.text, part.style);
        }
        line_width += word_width;
      } else {
        // Long unbroken tokens wrap at characters; never silently replace the suffix.
        for &(character, style) in &chars[start..index] {
          let character_width = self.inline_width(&character.to_string(), style, family, size);
          if line_width + character_width > width && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            line_width = 0.0;
          }
          if character_width > width {
            // A glyph wider than the available cell is not silently discarded.
            return None;
          }
          append_styled(&mut line, &character.to_string(), style);
          line_width += character_width;
        }
      }
    }
    if !line.is_empty() {
      lines.push(line);
    }
    Some(lines)
  }

  fn inline_width(&self, text: &str, style: InlineStyle, family: &str, size: f32) -> f32 {
    let family = if style.code {
      &self.context.theme.mono_font_family
    } else {
      family
    };
    self.context.text_width(text, family, size, style.bold, style.italic)
  }

  fn push_inline_line(&mut self, line: &[StyledText], x: f32, size: f32, family: &str) -> bool {
    if self.y + size * 0.42 > 390.0 {
      return false;
    }
    self.paint_inline_line(line, x, self.y, size, family);
    self.y += size * 1.42;
    true
  }

  fn paint_inline_line(&mut self, line: &[StyledText], x: f32, baseline: f32, size: f32, family: &str) {
    let mut cursor = x;
    for part in line {
      let font = if part.style.code {
        &self.context.theme.mono_font_family
      } else {
        family
      };
      let width = self.inline_width(&part.text, part.style, family, size);
      if part.style.code {
        self.backgrounds.push_str(&format!(
          "<rect x=\"{cursor}\" y=\"{}\" width=\"{width}\" height=\"{}\" fill=\"{}\"/>",
          baseline - size,
          size * 1.25,
          esc_attr(&self.context.theme.surface)
        ));
      }
      self.outlined_glyphs = self.outlined_glyphs.saturating_add(part.text.chars().count());
      self.body.push_str(&format!(
        "<text x=\"{cursor}\" y=\"{}\" font-family=\"{}\" font-size=\"{size}\" font-weight=\"{}\" font-style=\"{}\" fill=\"{}\">{}</text>",
        baseline,
        esc_attr(font),
        if part.style.bold { 700 } else { 400 },
        if part.style.italic { "italic" } else { "normal" },
        esc_attr(if part.style.link { &self.context.theme.accent } else { &self.context.theme.text }),
        esc(&part.text)
      ));
      if part.style.strike || part.style.link {
        let rule_y = if part.style.strike {
          baseline - size * 0.3
        } else {
          baseline + size * 0.1
        };
        self.body.push_str(&format!(
          "<path d=\"M{cursor} {rule_y}h{width}\" stroke=\"{}\" stroke-width=\"1\"/>",
          esc_attr(if part.style.link {
            &self.context.theme.accent
          } else {
            &self.context.theme.text
          })
        ));
      }
      cursor += width;
    }
  }

  fn render_list_marker(&mut self, kind: PublicListKind, index: usize, checked: bool, indent: usize) {
    let x = 22.0 + indent as f32 * INDENT as f32;
    match kind {
      PublicListKind::Bulleted => self.body.push_str(&format!(
        "<circle cx=\"{}\" cy=\"{}\" r=\"4\" fill=\"{}\"/>",
        x + 8.0,
        self.y - 8.0,
        esc_attr(&self.context.theme.text)
      )),
      PublicListKind::Todo => {
        self.body.push_str(&format!(
          "<rect x=\"{x}\" y=\"{}\" width=\"18\" height=\"18\" rx=\"2\" fill=\"{}\" stroke=\"{}\"/>",
          self.y - 19.0,
          if checked {
            esc_attr(&self.context.theme.accent)
          } else {
            "none".to_string()
          },
          esc_attr(&self.context.theme.border)
        ));
        if checked {
          self.body.push_str(&format!(
            "<path d=\"M{} {}l4 4 8-9\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\"/>",
            x + 3.0,
            self.y - 10.0,
            esc_attr(&self.context.theme.background)
          ));
        }
      }
      PublicListKind::Numbered => {
        let marker = format!("{}.", index + 1);
        self.outlined_glyphs = self.outlined_glyphs.saturating_add(marker.chars().count());
        self.body.push_str(&format!(
          "<text x=\"{x}\" y=\"{}\" font-family=\"{}\" font-size=\"{CODE_SIZE}\" fill=\"{}\">{marker}</text>",
          self.y,
          esc_attr(&self.context.theme.body_font_family),
          esc_attr(&self.context.theme.text),
        ));
      }
    }
  }

  fn render_text_lines(&mut self, text: &str, size: f32, bold: bool, max_width: f32, x: f32, role: &str) {
    let max_width = max_width.min(620.0 - x);
    if max_width <= 0.0 {
      self.mark_viewport_truncated();
      return;
    }
    let family = match role {
      "heading" => &self.context.theme.heading_font_family,
      "mono" => &self.context.theme.mono_font_family,
      _ => &self.context.theme.body_font_family,
    };
    let mut line = String::new();
    let mut emitted = false;
    let mut words = text.split_whitespace().peekable();
    while let Some(word) = words.next() {
      if line.is_empty() && self.context.text_width(word, family, size, bold, false) > max_width {
        let clipped = clip_to_width(self.context, word, family, size, max_width);
        self.push_text(&clipped, x, size, bold, family);
        self.mark_viewport_truncated();
        emitted = true;
        if self.y >= 390.0 {
          return;
        }
        continue;
      }
      let candidate = if line.is_empty() {
        word.to_string()
      } else {
        format!("{line} {word}")
      };
      if !line.is_empty() && self.context.text_width(&candidate, family, size, bold, false) > max_width {
        self.push_text(&line, x, size, bold, family);
        emitted = true;
        line = word.to_string();
        if self.y >= 390.0 {
          if words.peek().is_some() || !line.is_empty() {
            self.mark_viewport_truncated();
          }
          return;
        }
      } else {
        line = candidate;
      }
    }
    if !line.is_empty() {
      if self.context.text_width(&line, family, size, bold, false) > max_width {
        line = clip_to_width(self.context, &line, family, size, max_width);
        self.mark_viewport_truncated();
      }
      self.push_text(&line, x, size, bold, family);
    } else if !emitted && !text.is_empty() {
      self.push_text(text, x, size, bold, family);
    }
  }

  fn push_text(&mut self, text: &str, x: f32, size: f32, bold: bool, family: &str) {
    if self.y + size * 0.42 > 390.0 {
      self.mark_viewport_truncated();
      return;
    }
    self.outlined_glyphs = self.outlined_glyphs.saturating_add(text.chars().count());
    self.body.push_str(&format!(
      "<text x=\"{x}\" y=\"{}\" font-family=\"{}\" font-size=\"{size}\" font-weight=\"{}\" fill=\"{}\">{}</text>",
      self.y,
      esc_attr(family),
      if bold { 700 } else { 400 },
      esc_attr(&self.context.theme.text),
      esc(text)
    ));
    self.y += size * 1.42;
  }

  fn paint_table_truncation_mark(&mut self, metrics: &PreviewTableMetrics, top: f32, family: &str) {
    // Preserve the table position when the first data row cannot fit.
    if top < 390.0 {
      let mark_height = metrics.line_height;
      let corner_width = metrics.size + metrics.padding * 2.0;
      let (mark_x, mark_y, mark_width) = if top + mark_height <= 390.0 {
        (metrics.x, top, metrics.width)
      } else {
        // The header reaches the edge: use its trailing corner rather
        // than painting a partial row over the next block.
        (
          metrics.x + metrics.width - corner_width,
          (top - mark_height).max(0.0),
          corner_width,
        )
      };
      self.backgrounds.push_str(&format!(
        "<rect x=\"{mark_x}\" y=\"{mark_y}\" width=\"{mark_width}\" height=\"{mark_height}\" fill=\"{}\"/>",
        esc_attr(&self.context.theme.surface)
      ));
      self.paint_inline_line(
        &[StyledText {
          text: "…".to_string(),
          style: InlineStyle::plain(),
        }],
        mark_x + metrics.padding,
        mark_y + metrics.size,
        metrics.size,
        family,
      );
    }
  }

  #[allow(clippy::too_many_arguments)]
  fn render_table(
    &mut self,
    block_id: &str,
    rows: &[Vec<Vec<InlineText>>],
    header_rows: Option<usize>,
    appearance: Option<TableAppearance>,
    density: Option<TableDensity>,
    cell_spans: &[yjs::TableCellSpan],
    indent: usize,
  ) {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if columns == 0 {
      return;
    }
    let x = 20.0 + indent as f32 * INDENT as f32;
    let width = 600.0 - indent as f32 * INDENT as f32;
    let size = TABLE_SIZE;
    let metrics = PreviewTableMetrics {
      columns,
      headers: header_rows.unwrap_or(0).min(rows.len()),
      appearance: appearance.unwrap_or(TableAppearance::Grid),
      x,
      width,
      column_width: width / columns as f32,
      padding: if density == Some(TableDensity::Compact) {
        4.0
      } else {
        6.0
      },
      size,
      line_height: size * 1.42,
    };
    let family = self.context.theme.body_font_family.as_str();

    // Fast path for non-merged tables: zero occupancy grid or extra allocations.
    if !cell_spans.is_empty()
      && let Some(grid) = build_preview_span_grid(rows.len(), columns, cell_spans)
    {
      self.render_merged_table(block_id, rows, &grid, &metrics, family);
      return;
    }

    for (row_index, row) in rows.iter().enumerate() {
      // Measure every admitted cell before painting any part of this row.
      let mut cells = Vec::with_capacity(metrics.columns);
      for column in 0..metrics.columns {
        let Some(lines) = self.wrap_inline(
          row.get(column).map(Vec::as_slice).unwrap_or_default(),
          metrics.size,
          row_index < metrics.headers,
          family,
          metrics.column_width - metrics.padding * 2.0,
        ) else {
          self.mark_table_truncated(block_id);
          self.y = 390.0;
          return;
        };
        cells.push(lines);
      }
      let lines = cells.iter().map(Vec::len).max().unwrap_or(0).max(1);
      let height = lines as f32 * metrics.line_height + metrics.padding * 2.0;
      let baseline_offset = metrics.size + 1.0;
      let top = self.y - baseline_offset;
      if top + height > 390.0 {
        self.mark_table_truncated(block_id);
        self.paint_table_truncation_mark(&metrics, top, family);
        self.y = 390.0;
        break;
      }
      for (column, cell) in cells.iter().enumerate() {
        let left = metrics.x + column as f32 * metrics.column_width;
        if row_index < metrics.headers {
          self.backgrounds.push_str(&format!(
            "<rect x=\"{left}\" y=\"{top}\" width=\"{}\" height=\"{height}\" fill=\"{}\"/>",
            metrics.column_width,
            esc_attr(&self.context.theme.surface)
          ));
        }
        match metrics.appearance {
          TableAppearance::Grid => self.body.push_str(&format!(
            "<rect x=\"{left}\" y=\"{top}\" width=\"{}\" height=\"{height}\" fill=\"none\" stroke=\"{}\"/>",
            metrics.column_width,
            esc_attr(&self.context.theme.border)
          )),
          TableAppearance::Ruled => self.body.push_str(&format!(
            "<path d=\"M{left} {}h{}\" stroke=\"{}\"/>",
            top + height,
            metrics.column_width,
            esc_attr(&self.context.theme.border)
          )),
          TableAppearance::Plain => {}
        }
        for (line_index, line) in cell.iter().enumerate() {
          self.paint_inline_line(
            line,
            left + metrics.padding,
            top + metrics.padding + metrics.size + line_index as f32 * metrics.line_height,
            metrics.size,
            family,
          );
        }
      }
      self.y = top + height + baseline_offset;
    }
    self.y += 6.0;
  }

  /// Span-aware preview table layout using a flat L1-friendly occupancy grid.
  /// Stops measuring on the first row overflowing `390.0`, clamps active
  /// vertical spans at `admitted_rows`, and omits covered SVG cells entirely.
  fn render_merged_table(
    &mut self,
    block_id: &str,
    rows: &[Vec<Vec<InlineText>>],
    grid: &[PreviewCellSlot],
    metrics: &PreviewTableMetrics,
    family: &str,
  ) {
    struct MeasuredCell {
      row: usize,
      column: usize,
      colspan: usize,
      rowspan: usize,
      lines: Vec<Vec<StyledText>>,
    }

    let baseline_offset = metrics.size + 1.0;
    let start_top = self.y - baseline_offset;
    let min_row_height = metrics.line_height + metrics.padding * 2.0;

    let mut row_tops = Vec::with_capacity(rows.len() + 1);
    row_tops.push(start_top);
    let mut row_heights = Vec::with_capacity(rows.len());
    let mut measured = Vec::with_capacity(rows.len().saturating_mul(metrics.columns));
    // Track indices in `measured` whose `rowspan > 1` so we only inspect active vertical spans.
    let mut vertical_spans: Vec<usize> = Vec::new();
    let mut truncated_at_top: Option<f32> = None;

    for (row_index, row) in rows.iter().enumerate() {
      let row_offset = row_index * metrics.columns;
      let mut row_height = min_row_height;
      let row_start_idx = measured.len();

      for column in 0..metrics.columns {
        let (colspan, rowspan) = match grid[row_offset + column] {
          PreviewCellSlot::Covered => continue,
          PreviewCellSlot::Single => (1usize, 1usize),
          PreviewCellSlot::Anchor { colspan, rowspan } => (colspan as usize, rowspan as usize),
        };
        let cell_width = colspan as f32 * metrics.column_width;
        let Some(lines) = self.wrap_inline(
          row.get(column).map(Vec::as_slice).unwrap_or_default(),
          metrics.size,
          row_index < metrics.headers,
          family,
          (cell_width - metrics.padding * 2.0).max(1.0),
        ) else {
          // Budget exhausted before this row was admitted: discard partial row measurements.
          measured.truncate(row_start_idx);
          truncated_at_top = Some(*row_tops.last().unwrap_or(&start_top));
          break;
        };
        if rowspan == 1 {
          let cell_h = lines.len().max(1) as f32 * metrics.line_height + metrics.padding * 2.0;
          if cell_h > row_height {
            row_height = cell_h;
          }
        } else {
          vertical_spans.push(measured.len());
        }
        measured.push(MeasuredCell {
          row: row_index,
          column,
          colspan,
          rowspan,
          lines,
        });
      }

      if truncated_at_top.is_some() {
        break;
      }

      // Grow the final row of any vertical span whose wrapped text needs more height
      // than the sum of its spanned rows.
      for &span_idx in &vertical_spans {
        let cell = &measured[span_idx];
        if cell.row + cell.rowspan - 1 == row_index {
          let needed = cell.lines.len().max(1) as f32 * metrics.line_height + metrics.padding * 2.0;
          let existing: f32 = row_heights[cell.row..row_index].iter().sum::<f32>() + row_height;
          if needed > existing {
            row_height += needed - existing;
          }
        }
      }

      let cur_top = *row_tops.last().unwrap_or(&start_top);
      if cur_top + row_height > 390.0 {
        measured.truncate(row_start_idx);
        truncated_at_top = Some(cur_top);
        break;
      }

      row_heights.push(row_height);
      row_tops.push(cur_top + row_height);
    }

    let admitted_rows = row_heights.len();
    let surface_fill = esc_attr(&self.context.theme.surface);
    let border_stroke = esc_attr(&self.context.theme.border);

    for cell in &measured {
      if cell.row >= admitted_rows {
        continue;
      }
      let eff_rowspan = (cell.row + cell.rowspan).min(admitted_rows) - cell.row;
      let left = metrics.x + cell.column as f32 * metrics.column_width;
      let cell_width = cell.colspan as f32 * metrics.column_width;
      let cell_top = row_tops[cell.row];
      let cell_height = row_tops[cell.row + eff_rowspan] - cell_top;

      if cell.row < metrics.headers {
        let header_end = (cell.row + eff_rowspan).min(metrics.headers);
        let fill_height = row_tops[header_end] - cell_top;
        self.backgrounds.push_str(&format!(
          "<rect x=\"{left}\" y=\"{cell_top}\" width=\"{cell_width}\" height=\"{fill_height}\" fill=\"{surface_fill}\"/>"
        ));
      }
      match metrics.appearance {
        TableAppearance::Grid => self.body.push_str(&format!(
          "<rect x=\"{left}\" y=\"{cell_top}\" width=\"{cell_width}\" height=\"{cell_height}\" fill=\"none\" stroke=\"{border_stroke}\"/>"
        )),
        TableAppearance::Ruled => self.body.push_str(&format!(
          "<path d=\"M{left} {}h{cell_width}\" stroke=\"{border_stroke}\"/>",
          cell_top + cell_height
        )),
        TableAppearance::Plain => {}
      }

      let max_lines = if eff_rowspan < cell.rowspan {
        (((cell_height - metrics.padding * 2.0) / metrics.line_height)
          .floor()
          .max(1.0)) as usize
      } else {
        cell.lines.len()
      };
      for (line_index, line) in cell.lines.iter().take(max_lines).enumerate() {
        self.paint_inline_line(
          line,
          left + metrics.padding,
          cell_top + metrics.padding + metrics.size + line_index as f32 * metrics.line_height,
          metrics.size,
          family,
        );
      }
    }

    if let Some(trunc_top) = truncated_at_top {
      self.mark_table_truncated(block_id);
      self.paint_table_truncation_mark(metrics, trunc_top, family);
      self.y = 390.0;
    } else if admitted_rows > 0 {
      self.y = row_tops[admitted_rows] + baseline_offset;
    }
    self.y += 6.0;
  }

  fn mark_table_truncated(&mut self, block_id: &str) {
    self.diagnostics.push(RenderDiagnostic {
      code: "preview_table_truncated".to_string(),
      message: "A complete table row did not fit in the preview viewport.".to_string(),
      block_id: Some(block_id.to_string()),
    });
  }

  fn mark_viewport_truncated(&mut self) {
    if self.viewport_truncated {
      return;
    }
    self.viewport_truncated = true;
    self.diagnostics.push(RenderDiagnostic {
      code: "preview_viewport_truncated".to_string(),
      message: "Remaining Page content was omitted after the preview viewport was filled.".to_string(),
      block_id: None,
    });
  }

  fn render_placeholder(&mut self, indent: usize) {
    if self.y + 24.0 > 390.0 {
      self.mark_viewport_truncated();
      return;
    }
    let x = 20 + indent * INDENT;
    let width = 600usize.saturating_sub(indent * INDENT);
    self.backgrounds.push_str(&format!(
      "<rect x=\"{x}\" y=\"{}\" width=\"{width}\" height=\"32\" rx=\"4\" fill=\"{}\" stroke=\"{}\" stroke-dasharray=\"4 3\"/>",
      self.y - 14.0,
      esc_attr(&self.context.theme.surface),
      esc_attr(&self.context.theme.border)
    ));
    self.outlined_glyphs += 1;
    self.body.push_str(&format!(
      "<text x=\"{}\" y=\"{}\" font-family=\"{}\" font-size=\"{LABEL_SIZE}\" fill=\"{}\">…</text>",
      x + 12,
      self.y + 5.0,
      esc_attr(&self.context.theme.body_font_family),
      esc_attr(&self.context.theme.muted)
    ));
    self.y += 40.0;
  }

  fn render_asset(&mut self, block_id: &str, source: &str, indent: usize) {
    let Some(asset) = self.assets.get(source).copied() else {
      self.diagnostics.push(RenderDiagnostic {
        code: "preview_media_missing".to_string(),
        message: "Referenced image bytes were not resolved for preview.".to_string(),
        block_id: Some(block_id.to_string()),
      });
      self.render_placeholder(indent);
      return;
    };
    let started = Instant::now();
    match normalized_visual(asset, self.context, self.policy, block_id) {
      Ok(visual) => self.embed_visual(&visual, indent),
      Err(diagnostic) => {
        self.diagnostics.push(diagnostic);
        self.render_placeholder(indent);
      }
    }
    self.visual_time += started.elapsed();
  }

  fn render_mermaid(&mut self, block_id: &str, source: &str, title: &str, caption: &str, indent: usize) {
    if source.len() > self.policy.max_mermaid_source_bytes
      || mermaid_element_count(source) > self.policy.max_mermaid_elements
    {
      self.diagnostics.push(RenderDiagnostic {
        code: "preview_mermaid_limit".to_string(),
        message: "Mermaid source exceeds the configured preview complexity limit.".to_string(),
        block_id: Some(block_id.to_string()),
      });
      self.render_placeholder(indent);
      return;
    }
    if !title.trim().is_empty() {
      self.render_text_lines(
        title,
        TABLE_SIZE,
        true,
        590.0,
        24.0 + indent as f32 * INDENT as f32,
        "body",
      );
    }
    let started = Instant::now();
    let svg = match MermanSvgRenderer.render_svg_with_preview_theme(
      source,
      &format!("preview-{block_id}"),
      MermaidPreviewTheme {
        font_family: &self.context.theme.body_font_family,
        background: &self.context.theme.background,
        text_color: &self.context.theme.text,
        primary_color: &self.context.theme.surface,
        primary_border_color: &self.context.theme.border,
        line_color: &self.context.theme.muted,
      },
    ) {
      Ok(svg) => svg,
      Err(error) => {
        self.visual_time += started.elapsed();
        self.diagnostics.push(RenderDiagnostic {
          code: "preview_mermaid_unsupported".to_string(),
          message: error.to_string(),
          block_id: Some(block_id.to_string()),
        });
        self.render_placeholder(indent);
        return;
      }
    };
    match normalized_svg(svg.as_bytes(), self.context, self.policy, block_id) {
      Ok(visual) => {
        let before = self.y;
        self.embed_visual(&visual, indent);
        if self.y > before {
          let marker_x = 600usize.saturating_sub(indent * INDENT);
          self.outlined_glyphs += 1;
          self.body.push_str(&format!(
            "<text x=\"{marker_x}\" y=\"{}\" font-family=\"{}\" font-size=\"13\" fill=\"{}\">≈</text>",
            before,
            esc_attr(&self.context.theme.body_font_family),
            esc_attr(&self.context.theme.muted)
          ));
          self.diagnostics.push(RenderDiagnostic {
            code: "preview_mermaid_simplified".to_string(),
            message: "Server-rendered diagram omits native editor presentation.".to_string(),
            block_id: Some(block_id.to_string()),
          });
        }
      }
      Err(diagnostic) => {
        self.diagnostics.push(diagnostic);
        self.render_placeholder(indent);
      }
    }
    self.visual_time += started.elapsed();
    if !caption.trim().is_empty() && self.y < 385.0 {
      self.render_text_lines(
        caption,
        LABEL_SIZE,
        false,
        590.0,
        24.0 + indent as f32 * INDENT as f32,
        "body",
      );
    }
  }

  fn embed_visual(&mut self, visual: &NormalizedVisual, indent: usize) {
    let available_height = (392.0 - self.y).max(0.0);
    if available_height <= 0.0 || visual.width <= 0.0 || visual.height <= 0.0 {
      self.mark_viewport_truncated();
      return;
    }
    let x = 20 + indent * INDENT;
    let width = 600usize.saturating_sub(indent * INDENT);
    // Fit once inside the remaining Page budget. The source dimensions, not a
    // pre-scaled 180-unit thumbnail, determine the visible diagram proportions.
    let scale = (width as f32 / visual.width).min(available_height / visual.height);
    let height = visual.height * scale;
    let drawn_width = visual.width * scale;
    self.body.push_str(&format!(
      "<svg x=\"{x}\" y=\"{}\" width=\"{drawn_width}\" height=\"{height}\" viewBox=\"0 0 {} {}\" preserveAspectRatio=\"xMinYMin meet\">{}</svg>",
      self.y - 14.0,
      visual.width,
      visual.height,
      visual.inner
    ));
    self.y += height + 8.0;
  }

  fn finish(&self, workspace_id: uuid::Uuid, doc_id: uuid::Uuid) -> Result<(String, Tree), PreviewRenderError> {
    let started = Instant::now();
    let raw = format!(
      // Normalized embedded images use xlink:href after their source SVG root
      // has been removed. Bind the prefix on the composed document as well.
      "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"{PREVIEW_WIDTH}\" height=\"{PREVIEW_HEIGHT}\" viewBox=\"0 0 {PREVIEW_WIDTH} {PREVIEW_HEIGHT}\"><rect width=\"{PREVIEW_WIDTH}\" height=\"{PREVIEW_HEIGHT}\" fill=\"{}\"/><g id=\"preview-content\">{}{}</g></svg>",
      esc_attr(&self.context.theme.background),
      self.backgrounds,
      self.body
    );
    if raw.len() > self.policy.max_output_svg_bytes {
      return Err(PreviewRenderError::OutputLimit);
    }
    if raw.matches("<path").count().saturating_add(self.outlined_glyphs) > self.policy.max_outlined_paths {
      return Err(PreviewRenderError::OutputLimit);
    }
    let options = self.context.options();
    let outline_started = Instant::now();
    let tree = Tree::from_str(&raw, &options).map_err(|error| PreviewRenderError::Svg(error.to_string()))?;
    let outline_time = outline_started.elapsed();
    let mut svg = tree.to_string(&WriteOptions {
      id_prefix: Some("preview-".to_string()),
      preserve_text: false,
      ..WriteOptions::default()
    });
    if !svg.starts_with("<svg ") {
      return Err(PreviewRenderError::Svg("normalized output has no SVG root".to_string()));
    }
    if !svg[..svg.find('>').unwrap_or(svg.len())].contains("viewBox=") {
      svg.insert_str(4, " viewBox=\"0 0 640 400\"");
    }
    validate_final_svg(&svg, self.policy)?;
    tracing::debug!(
      target: "myoxus_preview_perf",
      %workspace_id,
      %doc_id,
      outline_us = outline_time.as_micros() as u64,
      serialization_us = started.elapsed().saturating_sub(outline_time).as_micros() as u64,
      "finalized preview SVG"
    );
    Ok((svg, tree))
  }
}

fn normalized_visual(
  asset: &PreviewAsset,
  context: &PreparedPreviewContext,
  policy: &PreviewPolicy,
  block_id: &str,
) -> Result<NormalizedVisual, RenderDiagnostic> {
  if asset.bytes.len() > policy.max_media_bytes {
    return Err(media_diagnostic(
      block_id,
      "preview_media_limit",
      "Image exceeds the configured byte limit.",
    ));
  }
  match asset.kind {
    PreviewAssetKind::Svg => normalized_svg(&asset.bytes, context, policy, block_id),
    PreviewAssetKind::Raster => {
      let reader = image::ImageReader::new(Cursor::new(&asset.bytes))
        .with_guessed_format()
        .map_err(|_| media_diagnostic(block_id, "preview_media_invalid", "Image format could not be detected."))?;
      let detected_format = reader.format();
      let (width, height) = reader
        .into_dimensions()
        .map_err(|_| media_diagnostic(block_id, "preview_media_invalid", "Image dimensions could not be read."))?;
      let pixels = u64::from(width).saturating_mul(u64::from(height));
      if pixels > policy.max_decoded_image_pixels {
        return Err(media_diagnostic(
          block_id,
          "preview_media_pixel_limit",
          "Image dimensions exceed the configured decoded-pixel limit.",
        ));
      }
      if detected_format == Some(ImageFormat::Gif)
        && gif_first_frame_pixels(&asset.bytes, width, height, policy.max_decoded_image_pixels).is_none()
      {
        return Err(media_diagnostic(
          block_id,
          "preview_media_pixel_limit",
          "GIF frame dimensions exceed the configured decoded-pixel limit.",
        ));
      }
      if detected_format == Some(ImageFormat::WebP)
        && validate_webp_dimensions(&asset.bytes, policy.max_decoded_image_pixels)
          .is_none_or(|(ww, wh)| ww != width || wh != height)
      {
        return Err(media_diagnostic(
          block_id,
          "preview_media_pixel_limit",
          "WebP frame dimensions are invalid or exceed the configured decoded-pixel limit.",
        ));
      }
      let mut limits = image::Limits::default();
      limits.max_alloc = Some(policy.max_decoded_image_pixels.saturating_mul(8).max(4 * 1024 * 1024));
      let mut dec_reader = image::ImageReader::new(Cursor::new(&asset.bytes))
        .with_guessed_format()
        .map_err(|_| media_diagnostic(block_id, "preview_media_invalid", "Image format could not be detected."))?;
      dec_reader.limits(limits);
      let image = dec_reader
        .decode()
        .map_err(|_| media_diagnostic(block_id, "preview_media_invalid", "Image could not be decoded."))?;
      let image = image.thumbnail(600, 1200);
      let mut png = Cursor::new(Vec::new());
      image
        .write_to(&mut png, ImageFormat::Png)
        .map_err(|_| media_diagnostic(block_id, "preview_media_invalid", "Image could not be normalized."))?;
      let encoded = base64::engine::general_purpose::STANDARD.encode(png.into_inner());
      let inner = format!(
        "<image width=\"{}\" height=\"{}\" href=\"data:image/png;base64,{encoded}\"/>",
        image.width(),
        image.height()
      );
      Ok(NormalizedVisual {
        width: image.width() as f32,
        height: image.height() as f32,
        inner,
      })
    }
  }
}

fn normalized_svg(
  bytes: &[u8],
  context: &PreparedPreviewContext,
  policy: &PreviewPolicy,
  block_id: &str,
) -> Result<NormalizedVisual, RenderDiagnostic> {
  let tree = bounded_svg_tree(bytes, context, policy, block_id)?;
  let size = tree.size();
  if !size.width().is_finite() || !size.height().is_finite() || size.width() < 0.01 || size.height() < 0.01 {
    return Err(media_diagnostic(
      block_id,
      "preview_svg_invalid",
      "SVG has invalid intrinsic dimensions.",
    ));
  }
  let svg = tree.to_string(&WriteOptions {
    id_prefix: Some(format!("preview-{block_id}-")),
    preserve_text: false,
    ..WriteOptions::default()
  });
  let inner = svg
    .split_once('>')
    .and_then(|(_, rest)| rest.rsplit_once("</svg>").map(|(inner, _)| inner.to_string()))
    .ok_or_else(|| media_diagnostic(block_id, "preview_svg_invalid", "Normalized SVG has no valid root."))?;
  Ok(NormalizedVisual {
    width: size.width(),
    height: size.height(),
    inner,
  })
}

/// Maximum reference chain depth (`<use>` / `url(#...)`) allowed during SVG DAG analysis.
const MAX_SVG_REF_DEPTH: usize = 16;

/// Strip subset-free `<!DOCTYPE ...>` headers so standard W3C SVG 1.1 files
/// continue to parse under `roxmltree::ParsingOptions { allow_dtd: false }`,
/// while rejecting internal DTD subsets (`[...]` / `<!ENTITY`) fail-closed to
/// prevent XML entity expansion bombs and pre-parse cap bypasses.
fn strip_subset_free_doctype(text: &str) -> Result<std::borrow::Cow<'_, str>, &'static str> {
  if text.to_ascii_lowercase().contains("<!entity") {
    return Err("internal XML entity declarations are forbidden");
  }
  let bytes = text.as_bytes();
  let mut i = if text.starts_with('\u{feff}') { 3 } else { 0 };
  for _ in 0..32 {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
      i += 1;
    }
    if bytes.get(i..).is_some_and(|s| s.starts_with(b"<?")) {
      let Some(rel) = text.get(i + 2..).and_then(|s| s.find("?>")) else {
        return Err("unterminated XML processing instruction");
      };
      i += 2 + rel + 2;
    } else if bytes.get(i..).is_some_and(|s| s.starts_with(b"<!--")) {
      let Some(rel) = text.get(i + 4..).and_then(|s| s.find("-->")) else {
        return Err("unterminated XML comment");
      };
      i += 4 + rel + 3;
    } else if bytes
      .get(i..i + 9)
      .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"<!doctype"))
    {
      let start = i;
      i += 9;
      let mut quote: Option<u8> = None;
      let mut end = None;
      while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
          if b == q {
            quote = None;
          }
        } else {
          match b {
            b'"' | b'\'' => quote = Some(b),
            b'[' => return Err("internal DTD subsets are forbidden"),
            b'>' => {
              end = Some(i + 1);
              break;
            }
            _ => {}
          }
        }
        i += 1;
      }
      let Some(end) = end else {
        return Err("unterminated DOCTYPE declaration");
      };
      let mut stripped = String::with_capacity(text.len().saturating_sub(end - start));
      stripped.push_str(&text[..start]);
      stripped.push_str(&text[end..]);
      return Ok(std::borrow::Cow::Owned(stripped));
    } else {
      break;
    }
  }
  Ok(std::borrow::Cow::Borrowed(text))
}

const SVG_NS: &str = "http://www.w3.org/2000/svg";
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";
const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

fn is_svg_or_xlink_attr(attr: &usvg::roxmltree::Attribute<'_, '_>) -> bool {
  matches!(attr.namespace(), None | Some(SVG_NS) | Some(XLINK_NS) | Some(XML_NS))
}

fn svg_attr<'a, 'input>(node: usvg::roxmltree::Node<'a, 'input>, local_name: &str) -> Option<&'a str> {
  let mut fallback: Option<&'a str> = None;
  for attr in node.attributes() {
    if !is_svg_or_xlink_attr(&attr) {
      continue;
    }
    if attr.name() == local_name {
      if attr.namespace().is_none() {
        return Some(attr.value());
      }
      if fallback.is_none() {
        fallback = Some(attr.value());
      }
    }
  }
  fallback
}

fn extract_fragment_ref(value: &str) -> Option<&str> {
  let trimmed = value.trim();
  trimmed.strip_prefix('#').filter(|id| !id.is_empty())
}

/// Reject CSS `/*` / `*/` comments in SVG `<style>` and inline `style="..."`
/// attributes. `usvg-0.47.0` passes raw CSS bytes directly to `simplecss-0.2.2`,
/// whose `consume_term`, `consume_at_rule`, `consume_until_block_end`, and `:lang`
/// skip routines scan raw delimiters without skipping comments; stripping comments
/// only in the pre-validator would allow complete desynchronization bypasses.
fn strip_css_comments(raw: &str) -> Result<String, &'static str> {
  if raw.contains("/*") || raw.contains("*/") {
    return Err("CSS comments inside SVG styles are not supported");
  }
  Ok(raw.to_string())
}

/// Reject unclosed CSS quotes and `{`, `}`, `;`, or `)` inside quoted strings
/// so `preview.rs` cannot desynchronize from `simplecss-0.2.2`'s recovery and
/// function-term tokenizers (`consume_until_block_end`, `consume_term`).
fn reject_unsafe_css_quotes(stripped: &str) -> Result<(), &'static str> {
  let mut in_quote: Option<u8> = None;
  for &b in stripped.as_bytes() {
    if let Some(q) = in_quote {
      if b == q {
        in_quote = None;
      } else if matches!(b, b'{' | b'}' | b';' | b')') {
        return Err("unsafe punctuation inside CSS string literal");
      }
    } else if b == b'\'' || b == b'"' {
      in_quote = Some(b);
    }
  }
  if in_quote.is_some() {
    return Err("unterminated CSS string literal");
  }
  Ok(())
}

/// Returns true when a CSS property value starts with the `inherit` keyword
/// (including `inherit !important` or `inherit=x`, which `simplecss` truncates
/// back to `inherit`).
fn is_css_inherit_value(val: &str) -> bool {
  let trimmed = val.trim();
  if trimmed.len() < 7 || !trimmed.as_bytes()[..7].eq_ignore_ascii_case(b"inherit") {
    return false;
  }
  trimmed
    .as_bytes()
    .get(7)
    .is_none_or(|b| !(b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-'))
}

/// Split a comment-stripped, quote-validated CSS declaration block on `;`,
/// rejecting `simplecss-0.2.2` semicolon-free declaration smuggling (`*` outside
/// quotes and any `!` outside quotes other than a single trailing `!important`).
fn split_css_declarations(stripped: &str) -> Result<Vec<&str>, &'static str> {
  let bytes = stripped.as_bytes();
  let mut out = Vec::new();
  let mut start = 0usize;
  let mut i = 0usize;
  let mut in_quote: Option<u8> = None;
  while i < bytes.len() {
    let b = bytes[i];
    if let Some(q) = in_quote {
      if b == b'\\' && i + 1 < bytes.len() {
        i += 2;
        continue;
      }
      if b == q {
        in_quote = None;
      }
      i += 1;
      continue;
    }
    if b == b'\'' || b == b'"' {
      in_quote = Some(b);
    } else if b == b'*' {
      return Err("SVG CSS star-hack or unquoted wildcard inside declaration block is not supported");
    } else if b == b'{' || b == b'}' {
      return Err("unexpected brace inside SVG CSS declaration block");
    } else if b == b';' {
      out.push(&stripped[start..i]);
      start = i + 1;
    }
    i += 1;
  }
  if start <= stripped.len() {
    out.push(&stripped[start..]);
  }
  for &decl in &out {
    let mut dq: Option<u8> = None;
    let dbytes = decl.as_bytes();
    let mut j = 0usize;
    while j < dbytes.len() {
      let b = dbytes[j];
      if let Some(q) = dq {
        if b == b'\\' && j + 1 < dbytes.len() {
          j += 2;
          continue;
        }
        if b == q {
          dq = None;
        }
        j += 1;
        continue;
      }
      if b == b'\'' || b == b'"' {
        dq = Some(b);
      } else if b == b'!' {
        if !decl[j + 1..].trim().eq_ignore_ascii_case("important") {
          return Err("SVG CSS declaration contains unsupported '!' token");
        }
        break;
      }
      j += 1;
    }
  }
  Ok(out)
}

fn collect_url_refs(stripped: &str, out: &mut Vec<String>) -> Result<(), &'static str> {
  let bytes = stripped.as_bytes();
  let mut i = 0usize;
  let mut in_quote: Option<u8> = None;
  while i < bytes.len() {
    let b = bytes[i];
    if let Some(q) = in_quote {
      if b == b'\\' && i + 1 < bytes.len() {
        i += 2;
        continue;
      }
      if b == q {
        in_quote = None;
      }
      i += 1;
      continue;
    }
    if b == b'\'' || b == b'"' {
      in_quote = Some(b);
      i += 1;
      continue;
    }
    if i + 4 <= bytes.len() && bytes[i..i + 3].eq_ignore_ascii_case(b"url") {
      // Avoid matching identifiers like `curl(` by ensuring preceding byte is not ASCII alphanumeric/underscore/hyphen.
      let boundary_ok = i == 0 || {
        let prev = bytes[i - 1];
        !(prev.is_ascii_alphanumeric() || prev == b'_' || prev == b'-')
      };
      if boundary_ok {
        let mut j = i + 3;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
          j += 1;
        }
        if bytes.get(j) == Some(&b'(') {
          let mut k = j + 1;
          while k < bytes.len() && bytes[k].is_ascii_whitespace() {
            k += 1;
          }
          if k >= bytes.len() {
            return Err("unterminated SVG url() reference");
          }
          let (raw_inner, next_i) = if bytes[k] == b'\'' || bytes[k] == b'"' {
            let quote = bytes[k];
            let content_start = k + 1;
            let mut m = content_start;
            let mut found_end = None;
            while m < bytes.len() {
              if bytes[m] == b'\\' && m + 1 < bytes.len() {
                return Err("escaped SVG url() reference is not supported");
              }
              if bytes[m] == quote {
                found_end = Some(m);
                break;
              }
              m += 1;
            }
            let Some(quote_end) = found_end else {
              return Err("unterminated quoted SVG url() reference");
            };
            let mut close = quote_end + 1;
            while close < bytes.len() && bytes[close].is_ascii_whitespace() {
              close += 1;
            }
            if bytes.get(close) != Some(&b')') {
              return Err("malformed quoted SVG url() reference");
            }
            (&stripped[content_start..quote_end], close + 1)
          } else {
            let Some(rel_close) = stripped[k..].find(')') else {
              return Err("unterminated SVG url() reference");
            };
            (&stripped[k..k + rel_close], k + rel_close + 1)
          };
          if raw_inner.contains('\\') {
            return Err("escaped SVG url() reference is not supported");
          }
          let inner = raw_inner.trim();
          if let Some(id) = inner.strip_prefix('#').filter(|id| !id.is_empty()) {
            out.push(id.to_string());
          }
          i = next_i;
          continue;
        }
      }
    }
    i += 1;
  }
  Ok(())
}

/// Count SVG numeric tokens including compact sign-separated (`1-1-1`) and
/// decimal-separated (`.5.5`) runs used in path `d` and `points` data.
fn count_compact_svg_numbers(raw: &str) -> usize {
  let mut count = 0usize;
  let mut in_num = false;
  let mut has_dot = false;
  let mut in_exp = false;
  let mut prev_was_e = false;
  for &b in raw.as_bytes() {
    if b.is_ascii_digit() {
      if !in_num {
        count = count.saturating_add(1);
        in_num = true;
        has_dot = false;
        in_exp = false;
      }
      prev_was_e = false;
    } else if b == b'.' {
      if !in_num || has_dot || in_exp {
        count = count.saturating_add(1);
        in_num = true;
        has_dot = true;
        in_exp = false;
      } else {
        has_dot = true;
      }
      prev_was_e = false;
    } else if b == b'-' || b == b'+' {
      if prev_was_e {
        prev_was_e = false;
      } else {
        count = count.saturating_add(1);
        in_num = true;
        has_dot = false;
        in_exp = false;
      }
    } else if (b == b'e' || b == b'E') && in_num && !in_exp {
      in_exp = true;
      prev_was_e = true;
    } else {
      in_num = false;
      has_dot = false;
      in_exp = false;
      prev_was_e = false;
    }
  }
  count
}

/// Parse every compact SVG numeric literal in `raw` and verify it is finite,
/// within `[-max_abs, max_abs]`, and (when `min_positive` is set) never a
/// positive sub-epsilon value that could underflow `f32` products to `0.0`.
fn validate_svg_numeric_attr(raw: &str, max_abs: f64, min_positive: Option<f64>) -> Result<(), &'static str> {
  let bytes = raw.as_bytes();
  let mut i = 0usize;
  while i < bytes.len() {
    let b = bytes[i];
    let starts_num = b.is_ascii_digit()
      || (b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit))
      || (matches!(b, b'+' | b'-')
        && bytes
          .get(i + 1)
          .is_some_and(|n| n.is_ascii_digit() || (*n == b'.' && bytes.get(i + 2).is_some_and(u8::is_ascii_digit))));
    if !starts_num {
      i += 1;
      continue;
    }
    let start = i;
    if matches!(bytes[i], b'+' | b'-') {
      i += 1;
    }
    while i < bytes.len() && bytes[i].is_ascii_digit() {
      i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
      i += 1;
      while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
      }
    }
    if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
      let mut exp_i = i + 1;
      if exp_i < bytes.len() && matches!(bytes[exp_i], b'+' | b'-') {
        exp_i += 1;
      }
      if exp_i < bytes.len() && bytes[exp_i].is_ascii_digit() {
        i = exp_i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
          i += 1;
        }
      }
    }
    let token = &raw[start..i];
    let val = token.parse::<f64>().map_err(|_| "malformed SVG numeric literal")?;
    if !val.is_finite() || val.abs() > max_abs {
      return Err("SVG numeric value exceeds safe bounds");
    }
    if let Some(min_pos) = min_positive
      && val != 0.0
      && val.abs() < min_pos
    {
      return Err("SVG numeric value underflows safe bounds");
    }
  }
  Ok(())
}

/// Conservative upper bound on the number of rendered path vertices for a single
/// SVG geometry element, used to bound `marker-mid` vertex multiplication.
fn estimate_element_vertices(node: usvg::roxmltree::Node<'_, '_>) -> usize {
  let tag = node.tag_name().name();
  if tag.eq_ignore_ascii_case("path") {
    let Some(d) = svg_attr(node, "d") else {
      return 1;
    };
    let cmds = d
      .bytes()
      .filter(|&b| b.is_ascii_alphabetic() && !matches!(b, b'e' | b'E'))
      .count();
    // Single-argument `H`/`V` commands produce one vertex per number, and with radii
    // bounded to <= 1e6 each 7-arg `A`/`a` arc emits at most 15 cubic segments (<= 3 * 7).
    let nums = count_compact_svg_numbers(d);
    let num_weight = if d.bytes().any(|b| matches!(b, b'A' | b'a')) {
      nums.saturating_mul(3)
    } else {
      nums
    };
    return cmds.saturating_add(num_weight).saturating_add(2);
  }
  if tag.eq_ignore_ascii_case("polyline") || tag.eq_ignore_ascii_case("polygon") {
    let Some(pts) = svg_attr(node, "points") else {
      return 1;
    };
    return count_compact_svg_numbers(pts).div_ceil(2).saturating_add(2);
  }
  if tag.eq_ignore_ascii_case("line") {
    return 2;
  }
  if tag.eq_ignore_ascii_case("rect") || tag.eq_ignore_ascii_case("circle") || tag.eq_ignore_ascii_case("ellipse") {
    return 6;
  }
  0
}

fn parse_strict_svg_number_list(raw: &str, max_items: usize) -> Result<Vec<f64>, &'static str> {
  let mut values = Vec::new();
  for tok in raw
    .split(|c: char| c.is_ascii_whitespace() || c == ',')
    .filter(|tok| !tok.is_empty())
  {
    let val = tok
      .parse::<f64>()
      .map_err(|_| "malformed SVG filter numeric attribute")?;
    if !val.is_finite() {
      return Err("non-finite SVG filter numeric attribute");
    }
    values.push(val);
    if values.len() > max_items {
      return Err("SVG filter numeric attribute has too many values");
    }
  }
  if values.is_empty() {
    return Err("empty SVG filter numeric attribute");
  }
  Ok(values)
}

const MAX_SVG_XML_DEPTH: usize = 64;
const MAX_SVG_STYLE_BYTES: usize = 64 * 1024;
const MAX_SVG_STYLE_DECL_VALUE_BYTES: usize = 1024;
const MAX_SVG_STYLE_RULES: usize = 1024;
const MAX_SVG_STYLE_RULE_ENTRIES: usize = 4096;
const MAX_SVG_SELECTOR_COMPOUNDS: usize = 10;
const MAX_SVG_SELECTOR_DESCENDANTS: usize = 5;
const MAX_SVG_SELECTOR_MATCH_WORK: u64 = 10_000_000;
const MAX_SVG_NUM_ABS: f64 = 1_000_000.0;
const MAX_SVG_DASHARRAY_ENTRIES: usize = 64;
const MIN_SVG_NONZERO_SCALE: f64 = 1e-6;
const MAX_SVG_FONT_SIZE: f64 = 10_000.0;
const MIN_SVG_FONT_SIZE: f64 = 0.01;
const MAX_SVG_FONT_REL_MULT: f64 = 100.0;
const MIN_SVG_FONT_REL_MULT: f64 = 0.01;
const MAX_SVG_TRANSFORM_SCALE: f64 = 10_000.0;
const MIN_SVG_TRANSFORM_SCALE: f64 = 1e-4;
const MAX_SVG_TRANSFORM_TRANSLATE: f64 = 10_000_000.0;
const MAX_SVG_STROKE_SCALE: f32 = 2048.0;
const MAX_SVG_TOTAL_DASHES: u64 = 100_000;
const MAX_SVG_STROKED_LEN_PX: f64 = 10_000_000.0;
const MAX_SVG_FILTER_PRIMITIVES: usize = 64;
const MAX_SVG_EXPANDED_TEXT_CHARS: usize = 8_192;
const MAX_SVG_TEXT_LENGTH_BYTES: usize = 1_024;
const MAX_SVG_TEXT_PATH_WORK: usize = 100_000;
const MAX_SVG_TEXT_LENGTH_VALUE: f64 = 100_000.0;
const MAX_SVG_TURBULENCE_OCTAVES: u32 = 10;
const MAX_SVG_MORPHOLOGY_RADIUS: f32 = 32.0;
const MAX_SVG_SCALED_MORPHOLOGY_RADIUS: f32 = 8.0;
const MAX_SVG_MORPHOLOGY_WORK: u64 = 25_000_000;
const MAX_SVG_CONVOLVE_ORDER: u32 = 9;
const MAX_SVG_BLUR_STD_DEV: f32 = 64.0;
const MAX_SVG_FILTER_REGION_DIM: u32 = 4096;
const MAX_SVG_FILTER_REGION_PIXELS: u64 = 4_000_000;
const MAX_SVG_FILTER_RETAINED_PIXELS: u64 = 16_000_000;
const MAX_SVG_PATTERN_TILE_DIM: f32 = 4096.0;
const MAX_SVG_PATTERN_TILE_PIXELS: f32 = 4_000_000.0;
const MAX_SVG_LAYER_PIXELS: u64 = 8_000_000;
const MAX_SVG_TOTAL_LAYER_PIXELS: u64 = 64_000_000;
const MAX_USVG_CLIP_MASK_CHAIN: usize = 8;
const MAX_SVG_COORD_ABS: i32 = 1_000_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum StyleRefKind {
  Marker,
  ClipOrMask,
  Filter,
  Paint,
}

struct ParsedStyleRule {
  selectors: Vec<String>,
  refs: Vec<(String, StyleRefKind)>,
  filter_calls: usize,
  font_steps: Vec<FontSizeStep>,
  ts_scale_bounds: (f64, f64),
}

#[derive(Default)]
struct StyleRuleIndex {
  rules: Vec<ParsedStyleRule>,
  by_id: HashMap<String, Vec<usize>>,
  by_class: HashMap<String, Vec<usize>>,
  by_tag: HashMap<String, Vec<usize>>,
  wildcards: Vec<usize>,
  all_targets: Vec<String>,
}

/// Split a CSS selector list on top-level commas (outside quotes, `(...)`, and `[...]`).
fn split_css_top_level_commas(raw: &str) -> Vec<&str> {
  let bytes = raw.as_bytes();
  let mut out = Vec::new();
  let mut start = 0usize;
  let mut i = 0usize;
  let mut in_quote: Option<u8> = None;
  let mut paren = 0usize;
  let mut bracket = 0usize;
  while i < bytes.len() {
    let b = bytes[i];
    if let Some(q) = in_quote {
      if b == q {
        in_quote = None;
      }
      i += 1;
      continue;
    }
    match b {
      b'\'' | b'"' => in_quote = Some(b),
      b'(' => paren += 1,
      b')' => paren = paren.saturating_sub(1),
      b'[' => bracket += 1,
      b']' => bracket = bracket.saturating_sub(1),
      b',' if paren == 0 && bracket == 0 => {
        out.push(&raw[start..i]);
        start = i + 1;
      }
      _ => {}
    }
    i += 1;
  }
  if start <= raw.len() {
    out.push(&raw[start..]);
  }
  out
}

fn is_css_simple_ident_byte(b: u8) -> bool {
  b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_') || b >= 0x80
}

/// Return `false` only when a top-level `#id`, `.class`, or `[attr]` prerequisite
/// in `selector` is guaranteed absent from the entire SVG document.
fn selector_prerequisites_present(
  selector: &str,
  by_id: &HashMap<&str, Vec<usvg::roxmltree::NodeId>>,
  present_classes: &HashSet<&str>,
  present_attrs_lower: &HashSet<String>,
) -> bool {
  let bytes = selector.as_bytes();
  let mut i = 0usize;
  let mut in_quote: Option<u8> = None;
  let mut paren = 0usize;
  while i < bytes.len() {
    let b = bytes[i];
    if let Some(q) = in_quote {
      if b == q {
        in_quote = None;
      }
      i += 1;
      continue;
    }
    match b {
      b'\'' | b'"' => {
        in_quote = Some(b);
        i += 1;
      }
      b'(' => {
        paren += 1;
        i += 1;
      }
      b')' => {
        paren = paren.saturating_sub(1);
        i += 1;
      }
      b'#' if paren == 0 => {
        let start = i + 1;
        let mut end = start;
        while end < bytes.len() && is_css_simple_ident_byte(bytes[end]) {
          end += 1;
        }
        if end > start && !by_id.contains_key(&selector[start..end]) {
          return false;
        }
        i = end.max(start);
      }
      b'.' if paren == 0 => {
        let start = i + 1;
        let mut end = start;
        while end < bytes.len() && is_css_simple_ident_byte(bytes[end]) {
          end += 1;
        }
        if end > start && !present_classes.contains(&selector[start..end]) {
          return false;
        }
        i = end.max(start);
      }
      b'[' if paren == 0 => {
        let mut j = i + 1;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
          j += 1;
        }
        let name_start = j;
        while j < bytes.len() && is_css_simple_ident_byte(bytes[j]) {
          j += 1;
        }
        let name_end = j;
        let mut has_ns_pipe = false;
        while j < bytes.len() && bytes[j] != b']' {
          if bytes[j] == b'\'' || bytes[j] == b'"' {
            let q = bytes[j];
            j += 1;
            while j < bytes.len() && bytes[j] != q {
              j += 1;
            }
          } else if j == name_end && bytes[j] == b'|' {
            has_ns_pipe = true;
          }
          j += 1;
        }
        if !has_ns_pipe && name_end > name_start {
          let attr_lower = selector[name_start..name_end].to_ascii_lowercase();
          if !present_attrs_lower.contains(&attr_lower) {
            return false;
          }
        }
        i = (j + 1).min(bytes.len());
      }
      _ => i += 1,
    }
  }
  true
}

enum SelectorBucket {
  Id(String),
  Class(String),
  Tag(String),
  Wildcard,
}

/// Extract a sound over-approximating lookup bucket from the rightmost compound
/// selector of `selector`. Unknown/complex selectors fall back to `Wildcard`.
fn classify_selector_bucket(selector: &str) -> SelectorBucket {
  let trimmed = selector.trim();
  if trimmed.is_empty() {
    return SelectorBucket::Wildcard;
  }
  let bytes = trimmed.as_bytes();
  let mut last_comb_end = 0usize;
  let mut i = 0usize;
  let mut in_quote: Option<u8> = None;
  let mut paren = 0usize;
  let mut bracket = 0usize;
  while i < bytes.len() {
    let b = bytes[i];
    if let Some(q) = in_quote {
      if b == q {
        in_quote = None;
      }
      i += 1;
      continue;
    }
    match b {
      b'\'' | b'"' => in_quote = Some(b),
      b'(' => paren += 1,
      b')' => paren = paren.saturating_sub(1),
      b'[' => bracket += 1,
      b']' => bracket = bracket.saturating_sub(1),
      b' ' | b'\t' | b'\n' | b'\r' | b'>' | b'+' | b'~' if paren == 0 && bracket == 0 => {
        last_comb_end = i + 1;
      }
      _ => {}
    }
    i += 1;
  }
  let compound = trimmed[last_comb_end..].trim();
  if compound.is_empty() || compound.contains(['*', ':', '[', ']', '(', ')', '\\']) {
    return SelectorBucket::Wildcard;
  }
  let cbytes = compound.as_bytes();
  let mut idx = 0usize;
  let mut tag: Option<&str> = None;
  let mut first_id: Option<&str> = None;
  let mut first_class: Option<&str> = None;
  if !matches!(cbytes[0], b'#' | b'.') {
    while idx < cbytes.len() && is_css_simple_ident_byte(cbytes[idx]) {
      idx += 1;
    }
    if idx == 0 {
      return SelectorBucket::Wildcard;
    }
    tag = Some(&compound[..idx]);
  }
  while idx < cbytes.len() {
    let prefix = cbytes[idx];
    if !matches!(prefix, b'#' | b'.') {
      return SelectorBucket::Wildcard;
    }
    let start = idx + 1;
    let mut end = start;
    while end < cbytes.len() && is_css_simple_ident_byte(cbytes[end]) {
      end += 1;
    }
    if end == start {
      return SelectorBucket::Wildcard;
    }
    let ident = &compound[start..end];
    if prefix == b'#' && first_id.is_none() {
      first_id = Some(ident);
    } else if prefix == b'.' && first_class.is_none() {
      first_class = Some(ident);
    }
    idx = end;
  }
  if let Some(id) = first_id {
    SelectorBucket::Id(id.to_string())
  } else if let Some(cls) = first_class {
    SelectorBucket::Class(cls.to_string())
  } else if let Some(tag_name) = tag {
    SelectorBucket::Tag(tag_name.to_ascii_lowercase())
  } else {
    SelectorBucket::Wildcard
  }
}

/// Count top-level `(compound_segments, descendant_combinators)` in one CSS
/// selector to bound `simplecss::Selector::matches_impl` recursive backtracking.
fn count_selector_combinators(selector: &str) -> (usize, usize) {
  let bytes = selector.trim().as_bytes();
  let mut i = 0usize;
  let mut in_quote: Option<u8> = None;
  let mut paren = 0usize;
  let mut bracket = 0usize;
  let mut compounds = 0usize;
  let mut descendants = 0usize;
  let mut in_compound = false;
  let mut saw_space = false;
  let mut saw_explicit_comb = false;

  while i < bytes.len() {
    let b = bytes[i];
    if let Some(q) = in_quote {
      if b == q {
        in_quote = None;
      }
      i += 1;
      continue;
    }
    match b {
      b'\'' | b'"' => {
        in_quote = Some(b);
        if !in_compound {
          if compounds > 0 && saw_space && !saw_explicit_comb {
            descendants = descendants.saturating_add(1);
          }
          compounds = compounds.saturating_add(1);
          in_compound = true;
          saw_space = false;
          saw_explicit_comb = false;
        }
      }
      b'(' => {
        paren += 1;
        if !in_compound {
          if compounds > 0 && saw_space && !saw_explicit_comb {
            descendants = descendants.saturating_add(1);
          }
          compounds = compounds.saturating_add(1);
          in_compound = true;
          saw_space = false;
          saw_explicit_comb = false;
        }
      }
      b')' => paren = paren.saturating_sub(1),
      b'[' => {
        bracket += 1;
        if !in_compound {
          if compounds > 0 && saw_space && !saw_explicit_comb {
            descendants = descendants.saturating_add(1);
          }
          compounds = compounds.saturating_add(1);
          in_compound = true;
          saw_space = false;
          saw_explicit_comb = false;
        }
      }
      b']' => bracket = bracket.saturating_sub(1),
      b' ' | b'\t' | b'\n' | b'\r' if paren == 0 && bracket == 0 => {
        if in_compound {
          in_compound = false;
          saw_space = true;
        }
      }
      b'>' | b'+' | b'~' if paren == 0 && bracket == 0 => {
        in_compound = false;
        saw_explicit_comb = true;
        saw_space = false;
      }
      _ => {
        if !in_compound {
          if compounds > 0 && saw_space && !saw_explicit_comb {
            descendants = descendants.saturating_add(1);
          }
          compounds = compounds.saturating_add(1);
          in_compound = true;
          saw_space = false;
          saw_explicit_comb = false;
        }
      }
    }
    i += 1;
  }
  (compounds, descendants)
}

fn saturating_binomial(n: usize, k: usize) -> u64 {
  if k == 0 || k > n {
    return 1;
  }
  let k = k.min(n - k);
  let mut acc = 1u64;
  for i in 0..k {
    acc = acc.saturating_mul((n - i) as u64) / ((i + 1) as u64);
  }
  acc
}

#[derive(Clone, Copy)]
enum FontSizeStep {
  Inherit,
  Zero,
  Abs(f64),
  Rel(f64),
}

fn strip_css_important(raw: &str) -> &str {
  let t = raw.trim();
  if t.len() >= 9 && t.as_bytes()[t.len() - 9..].eq_ignore_ascii_case(b"important") {
    let prefix = t[..t.len() - 9].trim_end();
    if let Some(before_bang) = prefix.strip_suffix('!') {
      return before_bang.trim();
    }
  }
  t
}

fn parse_svg_font_size_step(raw: &str) -> Result<FontSizeStep, &'static str> {
  let val = strip_css_important(raw);
  if val.is_empty() {
    return Ok(FontSizeStep::Inherit);
  }
  let lower = val.to_ascii_lowercase();
  // Match `usvg::parser::units::convert_named_font_size`, where named sizes
  // scale relative to the inherited parent font size by `1.2^factor`.
  match lower.as_str() {
    "inherit" | "medium" => return Ok(FontSizeStep::Inherit),
    "xx-small" => return Ok(FontSizeStep::Rel(1.2_f64.powi(-3))),
    "x-small" => return Ok(FontSizeStep::Rel(1.2_f64.powi(-2))),
    "small" | "smaller" => return Ok(FontSizeStep::Rel(1.2_f64.powi(-1))),
    "large" | "larger" => return Ok(FontSizeStep::Rel(1.2_f64)),
    "x-large" => return Ok(FontSizeStep::Rel(1.2_f64.powi(2))),
    "xx-large" => return Ok(FontSizeStep::Rel(1.2_f64.powi(3))),
    _ => {}
  }
  let (num_str, unit) = if let Some(s) = lower.strip_suffix('%') {
    (s.trim(), "%")
  } else if let Some(s) = lower.strip_suffix("rem") {
    (s.trim(), "rem")
  } else if let Some(s) = lower.strip_suffix("em") {
    (s.trim(), "em")
  } else if let Some(s) = lower.strip_suffix("ex") {
    (s.trim(), "ex")
  } else if let Some(s) = lower.strip_suffix("px") {
    (s.trim(), "px")
  } else if let Some(s) = lower.strip_suffix("pt") {
    (s.trim(), "pt")
  } else if let Some(s) = lower.strip_suffix("pc") {
    (s.trim(), "pc")
  } else if let Some(s) = lower.strip_suffix("in") {
    (s.trim(), "in")
  } else if let Some(s) = lower.strip_suffix("cm") {
    (s.trim(), "cm")
  } else if let Some(s) = lower.strip_suffix("mm") {
    (s.trim(), "mm")
  } else {
    (lower.as_str(), "")
  };
  let Ok(v) = num_str.parse::<f64>() else {
    return Err("invalid SVG font-size value");
  };
  if !v.is_finite() || v < 0.0 {
    return Err("SVG font-size out of safe bounds");
  }
  if v == 0.0 {
    return Ok(FontSizeStep::Zero);
  }
  match unit {
    "%" => {
      let factor = v / 100.0;
      if !(MIN_SVG_FONT_REL_MULT..=MAX_SVG_FONT_REL_MULT).contains(&factor) {
        return Err("SVG relative font-size out of safe bounds");
      }
      Ok(FontSizeStep::Rel(factor))
    }
    "em" => {
      if !(MIN_SVG_FONT_REL_MULT..=MAX_SVG_FONT_REL_MULT).contains(&v) {
        return Err("SVG relative font-size out of safe bounds");
      }
      Ok(FontSizeStep::Rel(v))
    }
    "ex" => {
      let factor = v * 0.5;
      if !(MIN_SVG_FONT_REL_MULT..=MAX_SVG_FONT_REL_MULT).contains(&factor) {
        return Err("SVG relative font-size out of safe bounds");
      }
      Ok(FontSizeStep::Rel(factor))
    }
    "rem" => {
      let px = v * 12.0;
      if !(MIN_SVG_FONT_SIZE..=MAX_SVG_FONT_SIZE).contains(&px) {
        return Err("SVG font-size out of safe bounds");
      }
      Ok(FontSizeStep::Abs(px))
    }
    _ => {
      let scale = match unit {
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        _ => 1.0,
      };
      let px = v * scale;
      if !(MIN_SVG_FONT_SIZE..=MAX_SVG_FONT_SIZE).contains(&px) {
        return Err("SVG font-size out of safe bounds");
      }
      Ok(FontSizeStep::Abs(px))
    }
  }
}

/// Parse the `font-size` component from a CSS `font` shorthand (matching
/// `svgtypes::FontShorthand`) and fail closed on invalid or out-of-bounds sizes.
fn parse_svg_font_shorthand_step(raw: &str) -> Result<FontSizeStep, &'static str> {
  let mut rest = strip_css_important(raw);
  if rest.is_empty() || is_css_inherit_value(rest) {
    return Ok(FontSizeStep::Inherit);
  }
  for _ in 0..4 {
    let end = rest.bytes().position(|b| b.is_ascii_whitespace()).unwrap_or(rest.len());
    let tok = &rest[..end];
    let is_prefix_kw = tok.eq_ignore_ascii_case("normal")
      || tok.eq_ignore_ascii_case("small-caps")
      || tok.eq_ignore_ascii_case("italic")
      || tok.eq_ignore_ascii_case("oblique")
      || tok.eq_ignore_ascii_case("bold")
      || tok.eq_ignore_ascii_case("bolder")
      || tok.eq_ignore_ascii_case("lighter")
      || matches!(
        tok,
        "100" | "200" | "300" | "400" | "500" | "600" | "700" | "800" | "900"
      )
      || tok.eq_ignore_ascii_case("ultra-condensed")
      || tok.eq_ignore_ascii_case("extra-condensed")
      || tok.eq_ignore_ascii_case("condensed")
      || tok.eq_ignore_ascii_case("semi-condensed")
      || tok.eq_ignore_ascii_case("semi-expanded")
      || tok.eq_ignore_ascii_case("expanded")
      || tok.eq_ignore_ascii_case("extra-expanded")
      || tok.eq_ignore_ascii_case("ultra-expanded");
    if !is_prefix_kw {
      break;
    }
    rest = rest[end..].trim_start();
    if rest.is_empty() {
      return Err("invalid SVG font shorthand");
    }
  }
  let size_end = rest
    .bytes()
    .position(|b| b.is_ascii_whitespace() || b == b'/')
    .unwrap_or(rest.len());
  let size_tok = &rest[..size_end];
  if size_tok.is_empty() {
    return Err("invalid SVG font shorthand");
  }
  parse_svg_font_size_step(size_tok)
}

fn validate_svg_dasharray(raw: &str) -> Result<(), &'static str> {
  validate_svg_numeric_attr(raw, MAX_SVG_NUM_ABS, None)?;
  if count_compact_svg_numbers(raw) > MAX_SVG_DASHARRAY_ENTRIES {
    return Err("SVG stroke-dasharray entry count exceeds limit");
  }
  Ok(())
}

#[derive(Clone, Copy)]
struct Affine2d {
  a: f64,
  b: f64,
  c: f64,
  d: f64,
  e: f64,
  f: f64,
}

impl Affine2d {
  const IDENTITY: Affine2d = Affine2d {
    a: 1.0,
    b: 0.0,
    c: 0.0,
    d: 1.0,
    e: 0.0,
    f: 0.0,
  };

  fn mul(self, rhs: Affine2d) -> Result<Affine2d, &'static str> {
    let out = Affine2d {
      a: self.a * rhs.a + self.c * rhs.b,
      b: self.b * rhs.a + self.d * rhs.b,
      c: self.a * rhs.c + self.c * rhs.d,
      d: self.b * rhs.c + self.d * rhs.d,
      e: self.a * rhs.e + self.c * rhs.f + self.e,
      f: self.b * rhs.e + self.d * rhs.f + self.f,
    };
    out.verify_bounded()?;
    Ok(out)
  }

  fn scale_factors(self) -> (f64, f64) {
    (
      (self.a * self.a + self.b * self.b).sqrt(),
      (self.c * self.c + self.d * self.d).sqrt(),
    )
  }

  fn verify_bounded(self) -> Result<(), &'static str> {
    if !self.a.is_finite()
      || !self.b.is_finite()
      || !self.c.is_finite()
      || !self.d.is_finite()
      || !self.e.is_finite()
      || !self.f.is_finite()
    {
      return Err("SVG transform matrix is non-finite");
    }
    if self.e.abs() > MAX_SVG_TRANSFORM_TRANSLATE || self.f.abs() > MAX_SVG_TRANSFORM_TRANSLATE {
      return Err("SVG transform translation exceeds safe bounds");
    }
    let (sx, sy) = self.scale_factors();
    if !sx.is_finite()
      || !sy.is_finite()
      || sx > MAX_SVG_TRANSFORM_SCALE
      || sy > MAX_SVG_TRANSFORM_SCALE
      || (sx > 0.0 && sx < MIN_SVG_TRANSFORM_SCALE)
      || (sy > 0.0 && sy < MIN_SVG_TRANSFORM_SCALE)
    {
      return Err("SVG transform scale exceeds safe bounds");
    }
    Ok(())
  }
}

fn parse_compact_svg_transform_args(args_str: &str) -> Result<Vec<f64>, &'static str> {
  let bytes = args_str.as_bytes();
  let mut i = 0usize;
  let mut nums = Vec::new();
  while i < bytes.len() {
    while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
      i += 1;
    }
    if i >= bytes.len() {
      break;
    }
    let start = i;
    if bytes[i] == b'+' || bytes[i] == b'-' {
      i += 1;
    }
    let mut has_digit = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
      has_digit = true;
      i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
      i += 1;
      while i < bytes.len() && bytes[i].is_ascii_digit() {
        has_digit = true;
        i += 1;
      }
    }
    if !has_digit {
      return Err("invalid SVG transform numeric argument");
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
      let exp_start = i;
      i += 1;
      if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
      }
      let digits_start = i;
      while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
      }
      if i == digits_start {
        i = exp_start;
      }
    }
    let num_end = i;
    let unit_start = i;
    while i < bytes.len() && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'%') {
      i += 1;
    }
    let unit = &args_str[unit_start..i];
    let mut val = args_str[start..num_end]
      .parse::<f64>()
      .map_err(|_| "invalid SVG transform numeric argument")?;
    if unit.eq_ignore_ascii_case("rad") {
      val = val.to_degrees();
    } else if unit.eq_ignore_ascii_case("grad") {
      val *= 0.9;
    } else if unit.eq_ignore_ascii_case("turn") {
      val *= 360.0;
    }
    if !val.is_finite() || val.abs() > MAX_SVG_NUM_ABS {
      return Err("SVG transform numeric argument exceeds safe bounds");
    }
    nums.push(val);
    if nums.len() > 8 {
      return Err("SVG transform argument list exceeds limit");
    }
  }
  Ok(nums)
}

fn parse_svg_transform_list(raw: &str) -> Result<Affine2d, &'static str> {
  let bytes = raw.as_bytes();
  let mut i = 0usize;
  let mut acc = Affine2d::IDENTITY;
  let mut ops = 0usize;
  while i < bytes.len() {
    while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
      i += 1;
    }
    if i >= bytes.len() {
      break;
    }
    let name_start = i;
    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
      i += 1;
    }
    let name = &raw[name_start..i];
    if name.is_empty() {
      return Err("malformed SVG transform function");
    }
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
      i += 1;
    }
    if bytes.get(i) != Some(&b'(') {
      return Err("malformed SVG transform function");
    }
    i += 1;
    let args_start = i;
    while i < bytes.len() && bytes[i] != b')' {
      i += 1;
    }
    if i >= bytes.len() {
      return Err("unterminated SVG transform function");
    }
    let args_str = &raw[args_start..i];
    i += 1;
    ops = ops.saturating_add(1);
    if ops > 64 {
      return Err("SVG transform function list exceeds limit");
    }
    let nums = parse_compact_svg_transform_args(args_str)?;
    let step = if name.eq_ignore_ascii_case("matrix") && nums.len() == 6 {
      Affine2d {
        a: nums[0],
        b: nums[1],
        c: nums[2],
        d: nums[3],
        e: nums[4],
        f: nums[5],
      }
    } else if name.eq_ignore_ascii_case("translate") && (nums.len() == 1 || nums.len() == 2) {
      Affine2d {
        e: nums[0],
        f: nums.get(1).copied().unwrap_or(0.0),
        ..Affine2d::IDENTITY
      }
    } else if name.eq_ignore_ascii_case("scale") && (nums.len() == 1 || nums.len() == 2) {
      let sx = nums[0];
      let sy = nums.get(1).copied().unwrap_or(sx);
      Affine2d {
        a: sx,
        d: sy,
        ..Affine2d::IDENTITY
      }
    } else if name.eq_ignore_ascii_case("rotate") && (nums.len() == 1 || nums.len() == 3) {
      let rad = nums[0].to_radians();
      let (sin, cos) = rad.sin_cos();
      let rot = Affine2d {
        a: cos,
        b: sin,
        c: -sin,
        d: cos,
        e: 0.0,
        f: 0.0,
      };
      if nums.len() == 3 {
        let (cx, cy) = (nums[1], nums[2]);
        let t1 = Affine2d {
          e: cx,
          f: cy,
          ..Affine2d::IDENTITY
        };
        let t2 = Affine2d {
          e: -cx,
          f: -cy,
          ..Affine2d::IDENTITY
        };
        t1.mul(rot)?.mul(t2)?
      } else {
        rot
      }
    } else if name.eq_ignore_ascii_case("skewX") && nums.len() == 1 {
      let t = nums[0].to_radians().tan();
      if !t.is_finite() || t.abs() > MAX_SVG_TRANSFORM_SCALE {
        return Err("SVG skewX angle exceeds safe bounds");
      }
      Affine2d {
        c: t,
        ..Affine2d::IDENTITY
      }
    } else if name.eq_ignore_ascii_case("skewY") && nums.len() == 1 {
      let t = nums[0].to_radians().tan();
      if !t.is_finite() || t.abs() > MAX_SVG_TRANSFORM_SCALE {
        return Err("SVG skewY angle exceeds safe bounds");
      }
      Affine2d {
        b: t,
        ..Affine2d::IDENTITY
      }
    } else {
      return Err("unsupported SVG transform function");
    };
    step.verify_bounded()?;
    acc = acc.mul(step)?;
  }
  acc.verify_bounded()?;
  Ok(acc)
}

/// Trim only ASCII CSS whitespace (` `, `\t`, `\n`, `\r`, `\x0C`) matching `simplecss`.
fn trim_ascii_css_ws(raw: &str) -> &str {
  raw.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C'))
}

fn is_valid_at_rule_prelude(raw: &str) -> bool {
  let t = raw.trim_start_matches([' ', '\t', '\n', '\r', '\x0C']);
  let bytes = t.as_bytes();
  if bytes.first() != Some(&b'@') {
    return false;
  }
  let mut i = 1usize;
  if bytes.get(i) == Some(&b'-') {
    i += 1;
  }
  if !bytes.get(i).is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_') {
    return false;
  }
  i += 1;
  while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-')) {
    i += 1;
  }
  bytes
    .get(i)
    .is_none_or(|b| matches!(*b, b' ' | b'\t' | b'\n' | b'\r' | 0x0C | b'(' | b'"' | b'\''))
}

/// Reject selector syntax that triggers `simplecss-0.2.2` silent truncation or
/// error-recovery divergences (e.g. bare `/`, `@`, `;`, nested `(` or quotes
/// inside `:lang(...)`, or unquoted commas / nested brackets inside `[...]`).
fn validate_css_selector_syntax(sel: &str) -> Result<(), &'static str> {
  let bytes = sel.as_bytes();
  let mut i = 0usize;
  let mut bracket_depth = 0usize;
  let mut paren_depth = 0usize;
  let mut in_quote: Option<u8> = None;
  while i < bytes.len() {
    let b = bytes[i];
    if let Some(q) = in_quote {
      if b == q {
        in_quote = None;
      }
      i += 1;
      continue;
    }
    if paren_depth > 0 {
      if b == b')' {
        paren_depth -= 1;
      } else if !(b.is_ascii_alphanumeric()
        || matches!(
          b,
          b'_'
            | b'-'
            | b'+'
            | b'.'
            | b'#'
            | b'['
            | b']'
            | b':'
            | b'='
            | b'~'
            | b'|'
            | b'^'
            | b'$'
            | b'*'
            | b' '
            | b'\t'
        ))
      {
        return Err("unsupported character inside SVG <style> selector parenthesis");
      }
      i += 1;
      continue;
    }
    if b == b'"' || b == b'\'' {
      if bracket_depth == 0 {
        return Err("unexpected quote in SVG <style> selector");
      }
      in_quote = Some(b);
      i += 1;
      continue;
    }
    match b {
      b'[' => {
        if bracket_depth > 0 {
          return Err("nested bracket in SVG <style> selector");
        }
        bracket_depth = 1;
      }
      b']' => {
        if bracket_depth == 0 {
          return Err("unmatched bracket in SVG <style> selector");
        }
        bracket_depth = 0;
      }
      b'(' => {
        if bracket_depth > 0 {
          return Err("unexpected parenthesis inside SVG <style> attribute selector");
        }
        paren_depth = 1;
      }
      b')' => {
        return Err("unmatched parenthesis in SVG <style> selector");
      }
      _ if bracket_depth > 0 => {
        if matches!(b, b',' | b'{' | b'}' | b';') {
          return Err("unsupported punctuation inside SVG <style> attribute selector");
        }
      }
      _ => {
        let allowed = b.is_ascii_alphanumeric()
          || !b.is_ascii()
          || b.is_ascii_whitespace()
          || matches!(b, b'_' | b'-' | b'.' | b'#' | b'*' | b':' | b'>' | b'+' | b'~');
        if !allowed {
          return Err("unsupported character in SVG <style> selector");
        }
      }
    }
    i += 1;
  }
  if in_quote.is_some() || bracket_depth != 0 || paren_depth != 0 {
    return Err("unterminated SVG <style> selector");
  }
  Ok(())
}

fn validate_css_numeric_property(prop: &str, val: &str) -> Result<(), &'static str> {
  if prop.eq_ignore_ascii_case("stroke-width") {
    validate_svg_numeric_attr(val, MAX_SVG_NUM_ABS, Some(MIN_SVG_NONZERO_SCALE))?;
  } else if prop.eq_ignore_ascii_case("font-size") {
    let _ = parse_svg_font_size_step(val)?;
  } else if prop.eq_ignore_ascii_case("font") {
    let _ = parse_svg_font_shorthand_step(val)?;
  } else if prop.eq_ignore_ascii_case("transform") {
    let stripped = strip_css_important(val);
    if !stripped.is_empty() && !stripped.eq_ignore_ascii_case("none") {
      let _ = parse_svg_transform_list(stripped)?;
    }
  } else if prop.eq_ignore_ascii_case("stroke-dasharray") {
    validate_svg_dasharray(val)?;
  } else if prop.eq_ignore_ascii_case("letter-spacing") || prop.eq_ignore_ascii_case("word-spacing") {
    let trimmed = strip_css_important(val);
    validate_svg_numeric_attr(trimmed, MAX_SVG_NUM_ABS, None)?;
    if let Some((v, unit)) = parse_leading_svg_f64(trimmed) {
      let scale = if unit.eq_ignore_ascii_case("in") {
        96.0
      } else if unit.eq_ignore_ascii_case("cm") {
        96.0 / 2.54
      } else if unit.eq_ignore_ascii_case("mm") {
        96.0 / 25.4
      } else if unit.eq_ignore_ascii_case("pt") {
        96.0 / 72.0
      } else if unit.eq_ignore_ascii_case("pc") {
        16.0
      } else if unit.eq_ignore_ascii_case("em") {
        MAX_SVG_FONT_SIZE
      } else if unit.eq_ignore_ascii_case("ex") {
        0.5 * MAX_SVG_FONT_SIZE
      } else {
        1.0
      };
      let resolved = v.abs() * scale;
      if !resolved.is_finite() || resolved > MAX_SVG_NUM_ABS {
        return Err("SVG CSS text spacing exceeds safe bounds");
      }
    }
  } else if prop.eq_ignore_ascii_case("stroke-miterlimit")
    || prop.eq_ignore_ascii_case("stroke-dashoffset")
    || prop.eq_ignore_ascii_case("width")
    || prop.eq_ignore_ascii_case("height")
    || prop.eq_ignore_ascii_case("r")
    || prop.eq_ignore_ascii_case("rx")
    || prop.eq_ignore_ascii_case("ry")
  {
    validate_svg_numeric_attr(val, MAX_SVG_NUM_ABS, None)?;
  }
  Ok(())
}

fn affine_scale_bounds(ts: Affine2d) -> (f64, f64) {
  let (sx, sy) = ts.scale_factors();
  let max_s = sx.max(sy).max(1.0);
  let min_nz = match (sx > 0.0, sy > 0.0) {
    (true, true) => sx.min(sy),
    (true, false) => sx,
    (false, true) => sy,
    (false, false) => 1.0,
  };
  (min_nz.min(1.0), max_s)
}

/// Validate an SVG `<style>` stylesheet before `usvg`/`simplecss` parses it and
/// collect any rules that declare `url(#...)`, CSS `filter`, `font-size`/`font`,
/// or `transform` so they are modeled during expansion and scaling analysis.
fn validate_svg_style_css(
  css: &str,
  parsed_rules: &mut Vec<ParsedStyleRule>,
  all_selector_descendants: &mut Vec<usize>,
) -> Result<(), &'static str> {
  if css.contains('\\') {
    return Err("SVG <style> escape sequences are not supported");
  }
  let stripped = strip_css_comments(css)?;
  reject_unsafe_css_quotes(&stripped)?;

  type ParsedDeclBlock = (usize, Vec<(String, StyleRefKind)>, usize, Vec<FontSizeStep>, (f64, f64));
  let parse_decl_block = |block: &str| -> Result<ParsedDeclBlock, &'static str> {
    let mut decls = 0usize;
    let mut refs: Vec<(String, StyleRefKind)> = Vec::new();
    let mut filter_calls = 0usize;
    let mut font_steps: Vec<FontSizeStep> = Vec::new();
    let mut ts_scale_bounds = (1.0f64, 1.0f64);
    for decl in split_css_declarations(block)? {
      let trimmed = decl.trim();
      if trimmed.is_empty() {
        continue;
      }
      decls = decls.saturating_add(1);
      if let Some((prop, val)) = trimmed.split_once(':') {
        let prop = prop.trim();
        let val = val.trim();
        if val.len() > MAX_SVG_STYLE_DECL_VALUE_BYTES {
          return Err("SVG <style> declaration value exceeds length limit");
        }
        if prop.starts_with('*') {
          return Err("SVG <style> star-hack CSS property is not supported");
        }
        if (prop.eq_ignore_ascii_case("clip-path")
          || prop.eq_ignore_ascii_case("mask")
          || prop.eq_ignore_ascii_case("filter"))
          && is_css_inherit_value(val)
        {
          return Err("SVG <style> inherit on clip-path/mask/filter is not supported");
        }
        validate_css_numeric_property(prop, val)?;
        if prop.eq_ignore_ascii_case("font-size") {
          font_steps.push(parse_svg_font_size_step(val)?);
        } else if prop.eq_ignore_ascii_case("font") {
          font_steps.push(parse_svg_font_shorthand_step(val)?);
        } else if prop.eq_ignore_ascii_case("transform") {
          let stripped_t = strip_css_important(val);
          if !stripped_t.is_empty() && !stripped_t.eq_ignore_ascii_case("none") {
            let ts = parse_svg_transform_list(stripped_t)?;
            let (smin, smax) = affine_scale_bounds(ts);
            ts_scale_bounds.0 = ts_scale_bounds.0.min(smin);
            ts_scale_bounds.1 = ts_scale_bounds.1.max(smax);
          }
        }
        let mut url_ids = Vec::new();
        collect_url_refs(val, &mut url_ids)?;
        if prop.eq_ignore_ascii_case("filter") {
          filter_calls = filter_calls.saturating_add(val.bytes().filter(|&b| b == b'(').count());
          if filter_calls > MAX_SVG_FILTER_PRIMITIVES {
            return Err("SVG <style> filter call count exceeds limit");
          }
          for target in url_ids {
            refs.push((target, StyleRefKind::Filter));
          }
        } else if prop.eq_ignore_ascii_case("clip-path") || prop.eq_ignore_ascii_case("mask") {
          for target in url_ids {
            refs.push((target, StyleRefKind::ClipOrMask));
          }
        } else if prop.eq_ignore_ascii_case("marker")
          || prop.eq_ignore_ascii_case("marker-start")
          || prop.eq_ignore_ascii_case("marker-mid")
          || prop.eq_ignore_ascii_case("marker-end")
        {
          for target in url_ids {
            refs.push((target, StyleRefKind::Marker));
          }
        } else {
          for target in url_ids {
            refs.push((target, StyleRefKind::Paint));
          }
        }
      }
    }
    Ok((decls, refs, filter_calls, font_steps, ts_scale_bounds))
  };

  let mut rules = 0usize;
  let mut rule_entries = 0usize;
  let mut selector_stack: Vec<(usize, Vec<String>, bool)> = Vec::new();
  let mut current = String::new();
  let mut in_quote: Option<u8> = None;
  let mut paren_depth = 0usize;
  let mut bracket_depth = 0usize;

  for ch in stripped.chars() {
    if let Some(q) = in_quote {
      if ch as u32 <= 0x7f && ch as u8 == q {
        in_quote = None;
      }
      current.push(ch);
      continue;
    }
    if (!ch.is_ascii() && ch.is_whitespace())
      || (ch.is_control() && !matches!(ch, '\t' | '\n' | '\r' | '\x0C'))
      || matches!(ch, '\u{FEFF}' | '\u{200B}')
    {
      return Err("unsupported whitespace or control character in SVG <style>");
    }
    if ch == '\'' || ch == '"' {
      in_quote = Some(ch as u8);
      current.push(ch);
      continue;
    }
    match ch {
      '(' => {
        paren_depth = paren_depth.saturating_add(1);
        if paren_depth > 16 {
          return Err("SVG <style> parenthesis nesting exceeds limit");
        }
        current.push(ch);
      }
      ')' => {
        if paren_depth == 0 {
          return Err("unmatched closing parenthesis in SVG <style>");
        }
        paren_depth -= 1;
        current.push(ch);
      }
      '[' => {
        bracket_depth = bracket_depth.saturating_add(1);
        if bracket_depth > 16 {
          return Err("SVG <style> bracket nesting exceeds limit");
        }
        current.push(ch);
      }
      ']' => {
        if bracket_depth == 0 {
          return Err("unmatched closing bracket in SVG <style>");
        }
        bracket_depth -= 1;
        current.push(ch);
      }
      '{' => {
        if paren_depth > 0 || bracket_depth > 0 {
          return Err("brace inside parenthesis or bracket in SVG <style> is not supported");
        }
        let parent_is_at_rule = selector_stack.last().is_some_and(|(_, _, is_at)| *is_at);
        if !selector_stack.is_empty() && !parent_is_at_rule {
          return Err("nested brace inside SVG <style> rule is not supported");
        }
        rules = rules.saturating_add(1);
        if rules > MAX_SVG_STYLE_RULES || selector_stack.len() >= 4 {
          return Err("SVG <style> rule count or nesting exceeds limit");
        }
        let trimmed_current = trim_ascii_css_ws(&current);
        let starts_at = trimmed_current.starts_with('@');
        if starts_at {
          if !selector_stack.is_empty()
            || !is_valid_at_rule_prelude(trimmed_current)
            || trimmed_current[1..].contains('@')
          {
            return Err("malformed SVG <style> at-rule");
          }
          selector_stack.push((1, vec![trimmed_current.to_string()], true));
          current.clear();
          continue;
        }
        if trimmed_current.contains('@') {
          return Err("malformed SVG <style> selector");
        }
        let selectors: Vec<String> = split_css_top_level_commas(&current)
          .into_iter()
          .map(|s| trim_ascii_css_ws(s).to_string())
          .filter(|s| !s.is_empty())
          .collect();
        for sel in &selectors {
          validate_css_selector_syntax(sel)?;
          let (compounds, descendants) = count_selector_combinators(sel);
          if compounds > MAX_SVG_SELECTOR_COMPOUNDS || descendants > MAX_SVG_SELECTOR_DESCENDANTS {
            return Err("SVG <style> selector complexity exceeds limit");
          }
          all_selector_descendants.push(descendants);
        }
        let sel_count = selectors.len().max(1);
        let combined = selector_stack
          .last()
          .map_or(1, |(c, _, _)| *c)
          .saturating_mul(sel_count);
        if combined > MAX_SVG_STYLE_RULE_ENTRIES {
          return Err("SVG <style> selector expansion exceeds limit");
        }
        selector_stack.push((combined, selectors, false));
        current.clear();
      }
      '}' => {
        if paren_depth > 0 || bracket_depth > 0 {
          return Err("closing brace inside parenthesis or bracket in SVG <style> is not supported");
        }
        let Some((mult, selectors, is_at_rule)) = selector_stack.pop() else {
          return Err("unmatched closing brace in SVG <style>");
        };
        let (decls, refs, filter_calls, font_steps, ts_scale_bounds) = parse_decl_block(&current)?;
        rule_entries = rule_entries.saturating_add(mult.saturating_mul(decls.max(1)));
        if rule_entries > MAX_SVG_STYLE_RULE_ENTRIES {
          return Err("SVG <style> rule expansion exceeds limit");
        }
        if !is_at_rule
          && (!refs.is_empty() || filter_calls > 0 || !font_steps.is_empty() || ts_scale_bounds != (1.0, 1.0))
        {
          parsed_rules.push(ParsedStyleRule {
            selectors,
            refs,
            filter_calls,
            font_steps,
            ts_scale_bounds,
          });
        }
        current.clear();
      }
      ';' if paren_depth > 0 || bracket_depth > 0 => {
        return Err("semicolon inside parenthesis or bracket in SVG <style> is not supported");
      }
      ';' if selector_stack.is_empty() => {
        // Only statement at-rules (e.g. `@charset "..."`) terminate with top-level `;`;
        // reject `@ ` or comma-separated selector lists that trigger `simplecss` recovery.
        let trimmed_current = trim_ascii_css_ws(&current);
        if !is_valid_at_rule_prelude(trimmed_current)
          || trimmed_current.contains(',')
          || trimmed_current[1..].contains('@')
        {
          return Err("malformed top-level semicolon in SVG <style>");
        }
        current.clear();
      }
      _ => current.push(ch),
    }
  }
  if in_quote.is_some() || paren_depth != 0 || bracket_depth != 0 {
    return Err("unterminated delimiter in SVG <style>");
  }
  if !trim_ascii_css_ws(&current).is_empty() && !selector_stack.is_empty() {
    let (decls, refs, filter_calls, font_steps, ts_scale_bounds) = parse_decl_block(&current)?;
    let (mult, selectors, is_at_rule) = selector_stack.pop().unwrap_or((1, Vec::new(), false));
    rule_entries = rule_entries.saturating_add(mult.saturating_mul(decls.max(1)));
    if rule_entries > MAX_SVG_STYLE_RULE_ENTRIES {
      return Err("SVG <style> rule expansion exceeds limit");
    }
    if !is_at_rule && (!refs.is_empty() || filter_calls > 0 || !font_steps.is_empty() || ts_scale_bounds != (1.0, 1.0))
    {
      parsed_rules.push(ParsedStyleRule {
        selectors,
        refs,
        filter_calls,
        font_steps,
        ts_scale_bounds,
      });
    }
  }
  Ok(())
}

fn parse_leading_svg_f64(raw: &str) -> Option<(f64, &str)> {
  let t = raw.trim();
  let bytes = t.as_bytes();
  let mut i = 0usize;
  if bytes.get(i).is_some_and(|b| matches!(b, b'+' | b'-')) {
    i += 1;
  }
  let mut has_digit = false;
  while i < bytes.len() && bytes[i].is_ascii_digit() {
    has_digit = true;
    i += 1;
  }
  if bytes.get(i) == Some(&b'.') {
    i += 1;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
      has_digit = true;
      i += 1;
    }
  }
  if !has_digit {
    return None;
  }
  if bytes.get(i).is_some_and(|b| matches!(b, b'e' | b'E')) {
    let exp_start = i;
    i += 1;
    if bytes.get(i).is_some_and(|b| matches!(b, b'+' | b'-')) {
      i += 1;
    }
    let d0 = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
      i += 1;
    }
    if i == d0 {
      i = exp_start;
    }
  }
  let val = t[..i].parse::<f64>().ok()?;
  if !val.is_finite() {
    return None;
  }
  Some((val, t[i..].trim()))
}

/// Parse an SVG `viewBox="x y w h"` attribute using compact SVG number rules
/// (matching `svgtypes::ViewBox`, where sign/dot boundaries separate numbers
/// without whitespace/commas) and fail closed on malformed or out-of-bounds dims.
fn parse_compact_svg_viewbox(raw: &str) -> Result<(f64, f64, f64, f64), &'static str> {
  let bytes = raw.as_bytes();
  let mut i = 0usize;
  let mut nums = [0.0f64; 4];
  let mut count = 0usize;
  while i < bytes.len() {
    while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
      i += 1;
    }
    if i >= bytes.len() {
      break;
    }
    if count >= 4 {
      return Err("SVG viewBox has too many numeric components");
    }
    let start = i;
    if bytes[i] == b'+' || bytes[i] == b'-' {
      i += 1;
    }
    let mut has_digit = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
      has_digit = true;
      i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
      i += 1;
      while i < bytes.len() && bytes[i].is_ascii_digit() {
        has_digit = true;
        i += 1;
      }
    }
    if !has_digit {
      return Err("invalid SVG viewBox numeric component");
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
      let exp_start = i;
      i += 1;
      if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
      }
      let digits_start = i;
      while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
      }
      if i == digits_start {
        i = exp_start;
      }
    }
    let v = raw[start..i]
      .parse::<f64>()
      .map_err(|_| "invalid SVG viewBox numeric component")?;
    if !v.is_finite() || v.abs() > MAX_SVG_NUM_ABS {
      return Err("SVG viewBox numeric component exceeds safe bounds");
    }
    nums[count] = v;
    count += 1;
  }
  if count != 4 {
    return Err("SVG viewBox must contain exactly 4 numeric components");
  }
  if nums[2] < 0.0 || nums[3] < 0.0 {
    return Err("SVG viewBox dimensions must be non-negative");
  }
  if (nums[2] != 0.0 && nums[2].abs() < MIN_SVG_NONZERO_SCALE)
    || (nums[3] != 0.0 && nums[3].abs() < MIN_SVG_NONZERO_SCALE)
  {
    return Err("SVG viewBox dimension underflows safe bounds");
  }
  Ok((nums[0], nums[1], nums[2], nums[3]))
}

fn validate_svg_element_numeric_attrs(node: usvg::roxmltree::Node<'_, '_>) -> Result<(), &'static str> {
  let tag = node.tag_name().name();
  let is_bbox_region_el = tag.eq_ignore_ascii_case("mask")
    || tag.eq_ignore_ascii_case("pattern")
    || tag.eq_ignore_ascii_case("filter")
    || (tag.len() >= 2 && tag.as_bytes()[..2].eq_ignore_ascii_case(b"fe"));
  let mut attr_x: Option<f64> = None;
  let mut attr_y: Option<f64> = None;
  let mut attr_w: Option<f64> = None;
  let mut attr_h: Option<f64> = None;

  for attr in node.attributes() {
    if !is_svg_or_xlink_attr(&attr) {
      continue;
    }
    let name = attr.name();
    let val = attr.value();
    if name.eq_ignore_ascii_case("markerWidth")
      || name.eq_ignore_ascii_case("markerHeight")
      || name.eq_ignore_ascii_case("stroke-width")
      || (tag.eq_ignore_ascii_case("feConvolveMatrix") && name.eq_ignore_ascii_case("divisor"))
    {
      validate_svg_numeric_attr(val, MAX_SVG_NUM_ABS, Some(MIN_SVG_NONZERO_SCALE))?;
    } else if name.eq_ignore_ascii_case("font-size") {
      let _ = parse_svg_font_size_step(val)?;
    } else if name.eq_ignore_ascii_case("font") {
      let _ = parse_svg_font_shorthand_step(val)?;
    } else if name.eq_ignore_ascii_case("textLength") {
      validate_svg_numeric_attr(val, MAX_SVG_TEXT_LENGTH_VALUE, Some(MIN_SVG_NONZERO_SCALE))?;
      if let Some((v, _)) = parse_leading_svg_f64(val)
        && v < 0.0
      {
        return Err("SVG textLength must be non-negative");
      }
    } else if name.eq_ignore_ascii_case("startOffset")
      || name.eq_ignore_ascii_case("letter-spacing")
      || name.eq_ignore_ascii_case("word-spacing")
      || name.eq_ignore_ascii_case("rotate")
    {
      validate_svg_numeric_attr(val, MAX_SVG_NUM_ABS, None)?;
    } else if name.eq_ignore_ascii_case("stroke-dasharray") {
      validate_svg_dasharray(val)?;
    } else if name.eq_ignore_ascii_case("transform")
      || name.eq_ignore_ascii_case("gradientTransform")
      || name.eq_ignore_ascii_case("patternTransform")
    {
      validate_svg_numeric_attr(val, MAX_SVG_NUM_ABS, None)?;
      if !val.trim().is_empty() && !val.trim().eq_ignore_ascii_case("none") {
        let _ = parse_svg_transform_list(val)?;
      }
    } else if name.eq_ignore_ascii_case("viewBox") {
      if !val.trim().is_empty() {
        let _ = parse_compact_svg_viewbox(val)?;
      }
    } else if name.eq_ignore_ascii_case("d")
      || name.eq_ignore_ascii_case("points")
      || name.eq_ignore_ascii_case("x")
      || name.eq_ignore_ascii_case("y")
      || name.eq_ignore_ascii_case("x1")
      || name.eq_ignore_ascii_case("y1")
      || name.eq_ignore_ascii_case("x2")
      || name.eq_ignore_ascii_case("y2")
      || name.eq_ignore_ascii_case("cx")
      || name.eq_ignore_ascii_case("cy")
      || name.eq_ignore_ascii_case("r")
      || name.eq_ignore_ascii_case("rx")
      || name.eq_ignore_ascii_case("ry")
      || name.eq_ignore_ascii_case("width")
      || name.eq_ignore_ascii_case("height")
      || name.eq_ignore_ascii_case("dx")
      || name.eq_ignore_ascii_case("dy")
      || name.eq_ignore_ascii_case("refX")
      || name.eq_ignore_ascii_case("refY")
      || name.eq_ignore_ascii_case("fx")
      || name.eq_ignore_ascii_case("fy")
      || name.eq_ignore_ascii_case("fr")
      || name.eq_ignore_ascii_case("stroke-miterlimit")
      || name.eq_ignore_ascii_case("stroke-dashoffset")
      || name.eq_ignore_ascii_case("stroke-dasharray")
      || name.eq_ignore_ascii_case("baseFrequency")
      || name.eq_ignore_ascii_case("kernelMatrix")
      || name.eq_ignore_ascii_case("scale")
      || name.eq_ignore_ascii_case("surfaceScale")
      || name.eq_ignore_ascii_case("diffuseConstant")
      || name.eq_ignore_ascii_case("specularConstant")
      || name.eq_ignore_ascii_case("specularExponent")
      || name.eq_ignore_ascii_case("limitingConeAngle")
      || name.eq_ignore_ascii_case("azimuth")
      || name.eq_ignore_ascii_case("elevation")
      || name.eq_ignore_ascii_case("pointsAtX")
      || name.eq_ignore_ascii_case("pointsAtY")
      || name.eq_ignore_ascii_case("pointsAtZ")
      || name.eq_ignore_ascii_case("z")
      || name.eq_ignore_ascii_case("k1")
      || name.eq_ignore_ascii_case("k2")
      || name.eq_ignore_ascii_case("k3")
      || name.eq_ignore_ascii_case("k4")
      || name.eq_ignore_ascii_case("bias")
      || name.eq_ignore_ascii_case("slope")
      || name.eq_ignore_ascii_case("intercept")
      || name.eq_ignore_ascii_case("amplitude")
      || name.eq_ignore_ascii_case("exponent")
      || name.eq_ignore_ascii_case("offset")
      || name.eq_ignore_ascii_case("seed")
    {
      validate_svg_numeric_attr(val, MAX_SVG_NUM_ABS, None)?;
      if is_bbox_region_el && (name.eq_ignore_ascii_case("width") || name.eq_ignore_ascii_case("height")) {
        // Prevent sub-epsilon objectBoundingBox mask/pattern/filter dimensions from
        // collapsing to `left >= right` in `f32` inside `NonZeroRect::bbox_transform`.
        if let Some((v, unit)) = parse_leading_svg_f64(val)
          && v > 0.0
        {
          let effective = if unit == "%" { v / 100.0 } else { v };
          if effective < 1e-2 {
            return Err("SVG mask/pattern/filter dimension underflows safe bounds");
          }
        }
      }
      if name.eq_ignore_ascii_case("x") {
        attr_x = parse_leading_svg_f64(val).map(|(v, _)| v);
      } else if name.eq_ignore_ascii_case("y") {
        attr_y = parse_leading_svg_f64(val).map(|(v, _)| v);
      } else if name.eq_ignore_ascii_case("width") {
        attr_w = parse_leading_svg_f64(val).map(|(v, _)| v);
      } else if name.eq_ignore_ascii_case("height") {
        attr_h = parse_leading_svg_f64(val).map(|(v, _)| v);
      }
    }
  }
  if let (Some(x), Some(w)) = (attr_x, attr_w)
    && w > 0.0
  {
    let x32 = x as f32;
    let w32 = (w as f32) * 0.01;
    if (x32 + w32).partial_cmp(&x32) != Some(std::cmp::Ordering::Greater) {
      return Err("SVG element x/width precision collapses in f32");
    }
  }
  if let (Some(y), Some(h)) = (attr_y, attr_h)
    && h > 0.0
  {
    let y32 = y as f32;
    let h32 = (h as f32) * 0.01;
    if (y32 + h32).partial_cmp(&y32) != Some(std::cmp::Ordering::Greater) {
      return Err("SVG element y/height precision collapses in f32");
    }
  }
  Ok(())
}

fn validate_svg_filter_xml_node(node: usvg::roxmltree::Node<'_, '_>) -> Result<(), &'static str> {
  let tag = node.tag_name().name();
  for attr in node.attributes() {
    if !is_svg_or_xlink_attr(&attr) {
      continue;
    }
    let name = attr.name();
    let val = attr.value();
    if tag.eq_ignore_ascii_case("feConvolveMatrix") && name.eq_ignore_ascii_case("order") {
      for v in parse_strict_svg_number_list(val, 2)? {
        if v <= 0.0 || v > f64::from(MAX_SVG_CONVOLVE_ORDER) {
          return Err("SVG feConvolveMatrix order exceeds limit");
        }
      }
    } else if tag.eq_ignore_ascii_case("feMorphology") && name.eq_ignore_ascii_case("radius") {
      for v in parse_strict_svg_number_list(val, 2)? {
        if v < 0.0 || v > f64::from(MAX_SVG_MORPHOLOGY_RADIUS) {
          return Err("SVG feMorphology radius exceeds limit");
        }
      }
    } else if tag.eq_ignore_ascii_case("feTurbulence") && name.eq_ignore_ascii_case("numOctaves") {
      for v in parse_strict_svg_number_list(val, 1)? {
        if v < 0.0 || v > f64::from(MAX_SVG_TURBULENCE_OCTAVES) {
          return Err("SVG feTurbulence numOctaves exceeds limit");
        }
      }
    } else if (tag.eq_ignore_ascii_case("feGaussianBlur") || tag.eq_ignore_ascii_case("feDropShadow"))
      && name.eq_ignore_ascii_case("stdDeviation")
    {
      for v in parse_strict_svg_number_list(val, 2)? {
        if v < 0.0 || v > f64::from(MAX_SVG_BLUR_STD_DEV) {
          return Err("SVG blur stdDeviation exceeds limit");
        }
      }
    }
  }
  Ok(())
}

#[derive(Clone, Copy)]
struct SvgNodeBudget {
  nodes: usize,
  payload: usize,
  vertices: usize,
  filter_calls: usize,
  text_chars: usize,
  text_bytes: usize,
  text_path_work: usize,
  has_text_length: bool,
  max_sub_depth: usize,
  max_scale: f64,
  min_nonzero_scale: f64,
  max_font_mult: f64,
  min_font_mult: f64,
}

fn collect_matching_style_rules(node: usvg::roxmltree::Node<'_, '_>, style_index: &StyleRuleIndex) -> Vec<usize> {
  if style_index.rules.is_empty() {
    return Vec::new();
  }
  let mut matched: Vec<usize> = Vec::new();
  matched.extend_from_slice(&style_index.wildcards);
  if let Some(bucket) = style_index.by_tag.get(&node.tag_name().name().to_ascii_lowercase()) {
    matched.extend_from_slice(bucket);
  }
  for attr in node.attributes() {
    if !is_svg_or_xlink_attr(&attr) {
      continue;
    }
    if attr.name() == "id"
      && let Some(bucket) = style_index.by_id.get(attr.value())
    {
      matched.extend_from_slice(bucket);
    } else if attr.name() == "class" {
      for cls in attr.value().split_ascii_whitespace() {
        if let Some(bucket) = style_index.by_class.get(cls) {
          matched.extend_from_slice(bucket);
        }
      }
    }
  }
  matched.sort_unstable();
  matched.dedup();
  matched
}

/// Linear `O(V + E)` memoized DAG expansion and filter-parameter pre-check on
/// the parsed XML document BEFORE `usvg::Tree::from_xmltree` runs, preventing
/// `<use>`, `<marker>`, `<pattern>`, `<style>`, CSS filter lists, duplicate-ID
/// shadowing, and `url(#...)` DAGs from causing multi-GiB OOM or CPU hangs
/// inside `usvg`/`resvg`.
fn check_svg_dag_expansion(
  doc: &usvg::roxmltree::Document<'_>,
  max_expanded_nodes: usize,
  max_expanded_payload_bytes: usize,
) -> Result<(), &'static str> {
  let mut by_id: HashMap<&str, Vec<usvg::roxmltree::NodeId>> = HashMap::new();
  let mut present_classes: HashSet<&str> = HashSet::new();
  let mut present_attrs_lower: HashSet<String> = HashSet::new();
  let mut all_use_nodes: Vec<usvg::roxmltree::NodeId> = Vec::new();
  let mut parsed_style_rules: Vec<ParsedStyleRule> = Vec::new();
  let mut all_selector_descendants: Vec<usize> = Vec::new();
  let mut element_count = 0usize;
  let mut max_xml_depth = 0usize;
  let mut total_style_bytes = 0usize;
  let mut filter_primitives = 0usize;

  for node in doc.descendants() {
    if !node.is_element() {
      continue;
    }
    element_count = element_count.saturating_add(1);
    let depth = node.ancestors().filter(|a| a.is_element()).count();
    if depth > MAX_SVG_XML_DEPTH {
      return Err("SVG XML nesting depth exceeds limit");
    }
    max_xml_depth = max_xml_depth.max(depth);
    let tag = node.tag_name().name();
    if tag.eq_ignore_ascii_case("tref") {
      return Err("SVG <tref> is not supported");
    }
    validate_svg_element_numeric_attrs(node)?;
    if tag.len() >= 2 && tag.as_bytes()[..2].eq_ignore_ascii_case(b"fe") {
      filter_primitives = filter_primitives.saturating_add(1);
      if filter_primitives > MAX_SVG_FILTER_PRIMITIVES {
        return Err("SVG filter primitive count exceeds limit");
      }
      validate_svg_filter_xml_node(node)?;
    }
    if tag.eq_ignore_ascii_case("use") {
      all_use_nodes.push(node.id());
    }
    // Index all SVG/XML `id`, `class`, and attribute names while ignoring foreign-namespace `x:id`.
    for attr in node.attributes() {
      present_attrs_lower.insert(attr.name().to_ascii_lowercase());
      if is_svg_or_xlink_attr(&attr) {
        if attr.name() == "id" && !attr.value().is_empty() {
          let entry = by_id.entry(attr.value()).or_default();
          if entry.last().copied() != Some(node.id()) {
            entry.push(node.id());
          }
        } else if attr.name() == "class" {
          for cls in attr.value().split_ascii_whitespace() {
            if !cls.is_empty() {
              present_classes.insert(cls);
            }
          }
        }
      }
    }
    if tag.eq_ignore_ascii_case("style") {
      for child in node.children() {
        if let Some(css) = child.text() {
          total_style_bytes = total_style_bytes.saturating_add(css.len());
          if total_style_bytes > MAX_SVG_STYLE_BYTES {
            return Err("SVG <style> exceeds size limit");
          }
          validate_svg_style_css(css, &mut parsed_style_rules, &mut all_selector_descendants)?;
        }
      }
    }
  }

  // Bound total recursive descendant-combinator backtracking work in `simplecss::Selector::matches_impl`.
  if !all_selector_descendants.is_empty() {
    let mut total_match_work = 0u64;
    let elems = element_count as u64;
    for descendants in all_selector_descendants {
      let combos = saturating_binomial(max_xml_depth, descendants);
      total_match_work = total_match_work.saturating_add(elems.saturating_mul(combos));
      if total_match_work > MAX_SVG_SELECTOR_MATCH_WORK {
        return Err("SVG <style> selector matching complexity exceeds limit");
      }
    }
  }

  // Build an O(1)-lookup index of `<style>` rules whose selectors can match elements in `doc`.
  let mut style_index = StyleRuleIndex {
    rules: parsed_style_rules,
    ..Default::default()
  };
  let mut seen_style_targets: HashSet<String> = HashSet::new();
  for (rule_idx, rule) in style_index.rules.iter().enumerate() {
    let mut rule_active = false;
    if rule.selectors.is_empty() {
      style_index.wildcards.push(rule_idx);
      rule_active = true;
    } else {
      for sel in &rule.selectors {
        if !selector_prerequisites_present(sel, &by_id, &present_classes, &present_attrs_lower) {
          continue;
        }
        rule_active = true;
        match classify_selector_bucket(sel) {
          SelectorBucket::Id(id) => {
            let bucket = style_index.by_id.entry(id).or_default();
            if bucket.last().copied() != Some(rule_idx) {
              bucket.push(rule_idx);
            }
          }
          SelectorBucket::Class(cls) => {
            let bucket = style_index.by_class.entry(cls).or_default();
            if bucket.last().copied() != Some(rule_idx) {
              bucket.push(rule_idx);
            }
          }
          SelectorBucket::Tag(tag) => {
            let bucket = style_index.by_tag.entry(tag).or_default();
            if bucket.last().copied() != Some(rule_idx) {
              bucket.push(rule_idx);
            }
          }
          SelectorBucket::Wildcard => {
            if style_index.wildcards.last().copied() != Some(rule_idx) {
              style_index.wildcards.push(rule_idx);
            }
          }
        }
      }
    }
    if rule_active {
      for (target, _) in &rule.refs {
        if seen_style_targets.insert(target.clone()) {
          style_index.all_targets.push(target.clone());
        }
      }
    }
  }

  fn parse_viewbox_dims(raw: &str) -> Option<(f64, f64)> {
    let (_, _, w, h) = parse_compact_svg_viewbox(raw).ok()?;
    (w > 0.0 && h > 0.0).then_some((w, h))
  }

  fn resolve_svg_length_px(val: &str, pct_base: f64, cur_font_max: f64) -> Option<f64> {
    let (v, unit) = parse_leading_svg_f64(val)?;
    if !v.is_finite() {
      return None;
    }
    let px = if unit == "%" {
      v * 0.01 * pct_base
    } else if unit.eq_ignore_ascii_case("em") {
      v * cur_font_max
    } else if unit.eq_ignore_ascii_case("ex") {
      v * 0.5 * cur_font_max
    } else if unit.eq_ignore_ascii_case("pt") {
      v * (96.0 / 72.0)
    } else if unit.eq_ignore_ascii_case("pc") {
      v * 16.0
    } else if unit.eq_ignore_ascii_case("in") {
      v * 96.0
    } else if unit.eq_ignore_ascii_case("cm") {
      v * (96.0 / 2.54)
    } else if unit.eq_ignore_ascii_case("mm") {
      v * (96.0 / 25.4)
    } else {
      v
    };
    px.is_finite().then_some(px)
  }

  // Top-down pass bounding cumulative inherited `font-size` (`em`/`ex`/`%`/named/`font`
  // shorthand chaining), cumulative `transform` + nested `<svg>`/`<symbol>` viewport/`viewBox`
  // scales across ancestors and matching `<style>` rules (unioning all candidate declarations
  // so attribute/CSS precedence or `!important` can never shadow a larger font/transform),
  // and resolved `em`/`ex`/`%` lengths.
  #[allow(clippy::too_many_arguments)]
  fn verify_inherited_fonts_and_transforms(
    node: usvg::roxmltree::Node<'_, '_>,
    parent_font_min: f64,
    parent_font_max: f64,
    parent_ts: Affine2d,
    parent_scale_bounds: (f64, f64),
    parent_vb: (f64, f64),
    style_index: &StyleRuleIndex,
    node_font_max: &mut HashMap<usvg::roxmltree::NodeId, f64>,
  ) -> Result<(), &'static str> {
    if !node.is_element() {
      return Ok(());
    }
    let tag = node.tag_name().name();
    let is_viewport_el = tag.eq_ignore_ascii_case("svg") || tag.eq_ignore_ascii_case("symbol");
    let is_bbox_region_el = tag.eq_ignore_ascii_case("mask")
      || tag.eq_ignore_ascii_case("pattern")
      || tag.eq_ignore_ascii_case("filter")
      || (tag.len() >= 2 && tag.as_bytes()[..2].eq_ignore_ascii_case(b"fe"));
    let mut font_steps: Vec<FontSizeStep> = Vec::new();
    let mut local_transforms: Vec<Affine2d> = Vec::new();
    let mut raw_width: Option<&str> = None;
    let mut raw_height: Option<&str> = None;
    let mut raw_viewbox: Option<&str> = None;
    for attr in node.attributes() {
      if !is_svg_or_xlink_attr(&attr) {
        continue;
      }
      let name = attr.name();
      let val = attr.value();
      if name.eq_ignore_ascii_case("font-size") {
        font_steps.push(parse_svg_font_size_step(val)?);
      } else if name.eq_ignore_ascii_case("font") {
        font_steps.push(parse_svg_font_shorthand_step(val)?);
      } else if name.eq_ignore_ascii_case("width") {
        raw_width = Some(val);
      } else if name.eq_ignore_ascii_case("height") {
        raw_height = Some(val);
      } else if name.eq_ignore_ascii_case("viewBox") {
        raw_viewbox = Some(val);
      } else if name.eq_ignore_ascii_case("transform") {
        let trimmed = val.trim();
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("none") {
          local_transforms.push(parse_svg_transform_list(trimmed)?);
        }
      } else if name.eq_ignore_ascii_case("style") {
        if val.contains('\\') {
          return Err("escaped SVG style attribute is not supported");
        }
        let stripped = strip_css_comments(val)?;
        reject_unsafe_css_quotes(&stripped)?;
        for decl in split_css_declarations(&stripped)? {
          let Some((prop, prop_val)) = decl.split_once(':') else {
            continue;
          };
          let prop = prop.trim();
          let prop_val = prop_val.trim();
          if prop.starts_with('*') {
            return Err("SVG inline star-hack CSS property is not supported");
          }
          if prop.eq_ignore_ascii_case("font-size") {
            font_steps.push(parse_svg_font_size_step(prop_val)?);
          } else if prop.eq_ignore_ascii_case("font") {
            font_steps.push(parse_svg_font_shorthand_step(prop_val)?);
          } else if prop.eq_ignore_ascii_case("transform") {
            let trimmed = strip_css_important(prop_val);
            if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("none") {
              local_transforms.push(parse_svg_transform_list(trimmed)?);
            }
          }
        }
      }
    }
    let apply_font_step = |step: FontSizeStep| -> (f64, f64) {
      match step {
        FontSizeStep::Zero => (0.0, 0.0),
        FontSizeStep::Abs(px) => (px, px),
        FontSizeStep::Rel(f) => (parent_font_min * f, parent_font_max * f),
        FontSizeStep::Inherit => (parent_font_min, parent_font_max),
      }
    };
    let matching_rules = collect_matching_style_rules(node, style_index);
    for &rule_idx in &matching_rules {
      font_steps.extend_from_slice(&style_index.rules[rule_idx].font_steps);
    }
    let (cur_font_min, cur_font_max) = if font_steps.is_empty() {
      (parent_font_min, parent_font_max)
    } else {
      let mut f_min = f64::INFINITY;
      let mut f_max = 0.0f64;
      for step in font_steps {
        let (r_min, r_max) = apply_font_step(step);
        if r_min > 0.0 {
          f_min = f_min.min(r_min);
        }
        f_max = f_max.max(r_max);
      }
      (if f_min.is_finite() { f_min } else { 0.0 }, f_max)
    };
    if !cur_font_max.is_finite()
      || cur_font_max > MAX_SVG_FONT_SIZE
      || (cur_font_min > 0.0 && cur_font_min < MIN_SVG_FONT_SIZE)
    {
      return Err("SVG cumulative font-size exceeds safe bounds");
    }
    node_font_max.insert(node.id(), cur_font_max);
    let mut node_scale_min = 1.0f64;
    let mut node_scale_max = 1.0f64;
    let mut worst_ts = Affine2d::IDENTITY;
    let mut worst_mag = 0.0f64;
    for &ts in &local_transforms {
      let (smin, smax) = affine_scale_bounds(ts);
      node_scale_min = node_scale_min.min(smin);
      node_scale_max = node_scale_max.max(smax);
      let composed = parent_ts.mul(ts)?;
      let mag = smax.max(ts.e.abs()).max(ts.f.abs());
      if mag >= worst_mag {
        worst_mag = mag;
        worst_ts = composed;
      }
    }
    if local_transforms.is_empty() {
      worst_ts = parent_ts;
    }
    for &rule_idx in &matching_rules {
      let rule = &style_index.rules[rule_idx];
      node_scale_min = node_scale_min.min(rule.ts_scale_bounds.0);
      node_scale_max = node_scale_max.max(rule.ts_scale_bounds.1);
    }
    // Bound nested `<svg>`/`<symbol>` viewport compounding (`width="1000000%"`) and
    // `viewBox` scale amplification (`viewBox="0 0 1e-4 1e-4" width="1000"`).
    let mut cur_vb = parent_vb;
    let mut cur_ts = worst_ts;
    if is_viewport_el {
      let vb = raw_viewbox.and_then(parse_viewbox_dims);
      let resolved_w = if let Some(raw) = raw_width {
        let w =
          resolve_svg_length_px(raw, parent_vb.0, cur_font_max).ok_or("SVG viewport width exceeds safe bounds")?;
        if w.abs() > MAX_SVG_NUM_ABS || (w != 0.0 && w.abs() < MIN_SVG_NONZERO_SCALE) {
          return Err("SVG viewport width exceeds safe bounds");
        }
        Some(w)
      } else {
        None
      };
      let resolved_h = if let Some(raw) = raw_height {
        let h =
          resolve_svg_length_px(raw, parent_vb.1, cur_font_max).ok_or("SVG viewport height exceeds safe bounds")?;
        if h.abs() > MAX_SVG_NUM_ABS || (h != 0.0 && h.abs() < MIN_SVG_NONZERO_SCALE) {
          return Err("SVG viewport height exceeds safe bounds");
        }
        Some(h)
      } else {
        None
      };
      let eff_w = resolved_w.unwrap_or_else(|| vb.map_or(parent_vb.0, |(w, _)| w));
      let eff_h = resolved_h.unwrap_or_else(|| vb.map_or(parent_vb.1, |(_, h)| h));
      if let Some((vb_w, vb_h)) = vb {
        if eff_w > 0.0 && eff_h > 0.0 {
          let sx = eff_w / vb_w;
          let sy = eff_h / vb_h;
          let vb_ts = Affine2d {
            a: sx,
            b: 0.0,
            c: 0.0,
            d: sy,
            e: 0.0,
            f: 0.0,
          };
          cur_ts = cur_ts.mul(vb_ts)?;
          node_scale_min = node_scale_min.min(sx.min(sy));
          node_scale_max = node_scale_max.max(sx.max(sy));
        }
        cur_vb = (vb_w, vb_h);
      } else {
        cur_vb = (eff_w.abs().max(1.0), eff_h.abs().max(1.0));
      }
    }
    let cur_scale_min = parent_scale_bounds.0 * node_scale_min;
    let cur_scale_max = parent_scale_bounds.1 * node_scale_max;
    if !cur_scale_max.is_finite()
      || cur_scale_max > MAX_SVG_TRANSFORM_SCALE
      || !cur_scale_min.is_finite()
      || cur_scale_min < MIN_SVG_TRANSFORM_SCALE
    {
      return Err("SVG cumulative transform scale exceeds safe bounds");
    }
    // Verify `em`/`ex`, `%`, and physical units against resolved cumulative font-size and viewport.
    let vb_diag = (cur_vb.0.hypot(cur_vb.1) / std::f64::consts::SQRT_2).max(1.0);
    for attr in node.attributes() {
      if !is_svg_or_xlink_attr(&attr) {
        continue;
      }
      let name = attr.name();
      if name.eq_ignore_ascii_case("textLength") {
        if let Some(px) = resolve_svg_length_px(attr.value(), vb_diag, cur_font_max)
          && (px < 0.0 || px > MAX_SVG_TEXT_LENGTH_VALUE || (px > 0.0 && px < MIN_SVG_NONZERO_SCALE))
        {
          return Err("SVG resolved textLength exceeds safe bounds");
        }
        continue;
      }
      if name.eq_ignore_ascii_case("startOffset")
        || name.eq_ignore_ascii_case("letter-spacing")
        || name.eq_ignore_ascii_case("word-spacing")
      {
        if let Some(px) = resolve_svg_length_px(attr.value(), vb_diag, cur_font_max)
          && px.abs() > MAX_SVG_NUM_ABS
        {
          return Err("SVG resolved text spacing or offset exceeds safe bounds");
        }
        continue;
      }
      if name.eq_ignore_ascii_case("style") {
        let stripped = strip_css_comments(attr.value())?;
        for decl in split_css_declarations(&stripped)? {
          let Some((prop, prop_val)) = decl.split_once(':') else {
            continue;
          };
          let prop = prop.trim();
          if prop.eq_ignore_ascii_case("letter-spacing") || prop.eq_ignore_ascii_case("word-spacing") {
            let trimmed = strip_css_important(prop_val.trim());
            if let Some(px) = resolve_svg_length_px(trimmed, vb_diag, cur_font_max)
              && px.abs() > MAX_SVG_NUM_ABS
            {
              return Err("SVG resolved CSS text spacing exceeds safe bounds");
            }
          }
        }
        continue;
      }
      if !(name.eq_ignore_ascii_case("r")
        || name.eq_ignore_ascii_case("rx")
        || name.eq_ignore_ascii_case("ry")
        || name.eq_ignore_ascii_case("width")
        || name.eq_ignore_ascii_case("height")
        || name.eq_ignore_ascii_case("x")
        || name.eq_ignore_ascii_case("y")
        || name.eq_ignore_ascii_case("x1")
        || name.eq_ignore_ascii_case("y1")
        || name.eq_ignore_ascii_case("x2")
        || name.eq_ignore_ascii_case("y2")
        || name.eq_ignore_ascii_case("cx")
        || name.eq_ignore_ascii_case("cy")
        || name.eq_ignore_ascii_case("stroke-width"))
      {
        continue;
      }
      if let Some((v, unit)) = parse_leading_svg_f64(attr.value()) {
        if unit.eq_ignore_ascii_case("em") || unit.eq_ignore_ascii_case("ex") {
          let mult = if unit.eq_ignore_ascii_case("ex") { 0.5 } else { 1.0 };
          let resolved_max = (v.abs() * mult) * cur_font_max;
          if !resolved_max.is_finite() || resolved_max > MAX_SVG_NUM_ABS {
            return Err("SVG em/ex length exceeds safe bounds");
          }
          if name.eq_ignore_ascii_case("stroke-width") && v != 0.0 {
            let resolved_min = (v.abs() * mult) * cur_font_min;
            if resolved_min > 0.0 && resolved_min < MIN_SVG_NONZERO_SCALE {
              return Err("SVG em/ex stroke-width underflows safe bounds");
            }
          }
        } else if unit == "%" && !is_bbox_region_el && !is_viewport_el {
          let pct_base = if name.eq_ignore_ascii_case("x")
            || name.eq_ignore_ascii_case("x1")
            || name.eq_ignore_ascii_case("x2")
            || name.eq_ignore_ascii_case("cx")
            || name.eq_ignore_ascii_case("rx")
            || name.eq_ignore_ascii_case("width")
          {
            cur_vb.0
          } else if name.eq_ignore_ascii_case("y")
            || name.eq_ignore_ascii_case("y1")
            || name.eq_ignore_ascii_case("y2")
            || name.eq_ignore_ascii_case("cy")
            || name.eq_ignore_ascii_case("ry")
            || name.eq_ignore_ascii_case("height")
          {
            cur_vb.1
          } else {
            vb_diag
          };
          let resolved = v.abs() * 0.01 * pct_base;
          if !resolved.is_finite() || resolved > MAX_SVG_NUM_ABS {
            return Err("SVG percentage length exceeds safe bounds");
          }
        }
      }
    }
    for child in node.children() {
      if child.is_element() {
        verify_inherited_fonts_and_transforms(
          child,
          cur_font_min,
          cur_font_max,
          cur_ts,
          (cur_scale_min, cur_scale_max),
          cur_vb,
          style_index,
          node_font_max,
        )?;
      }
    }
    Ok(())
  }
  let mut node_font_max: HashMap<usvg::roxmltree::NodeId, f64> = HashMap::new();
  verify_inherited_fonts_and_transforms(
    doc.root_element(),
    12.0,
    12.0,
    Affine2d::IDENTITY,
    (1.0, 1.0),
    (100.0, 100.0),
    &style_index,
    &mut node_font_max,
  )?;

  // Memo caches expanded budget keyed by `(NodeId, in_marker, in_text)`.
  let mut memo: HashMap<(usvg::roxmltree::NodeId, bool, bool), SvgNodeBudget> = HashMap::new();
  let mut visiting: HashSet<usvg::roxmltree::NodeId> = HashSet::new();

  #[allow(clippy::too_many_arguments)]
  fn eval_node<'a>(
    doc: &'a usvg::roxmltree::Document<'a>,
    id: usvg::roxmltree::NodeId,
    ref_depth: usize,
    is_ref_target: bool,
    in_marker: bool,
    in_text: bool,
    by_id: &HashMap<&'a str, Vec<usvg::roxmltree::NodeId>>,
    style_index: &StyleRuleIndex,
    node_font_max: &HashMap<usvg::roxmltree::NodeId, f64>,
    memo: &mut HashMap<(usvg::roxmltree::NodeId, bool, bool), SvgNodeBudget>,
    visiting: &mut HashSet<usvg::roxmltree::NodeId>,
    max_nodes: usize,
    max_payload: usize,
  ) -> Result<SvgNodeBudget, &'static str> {
    if ref_depth > MAX_SVG_REF_DEPTH {
      return Err("SVG reference nesting exceeds limit");
    }
    if is_ref_target && let Some(&cached) = memo.get(&(id, in_marker, in_text)) {
      if ref_depth.saturating_add(cached.max_sub_depth) > MAX_SVG_REF_DEPTH {
        return Err("SVG reference nesting exceeds limit");
      }
      return Ok(cached);
    }
    if !visiting.insert(id) {
      return Err("cyclic SVG reference detected");
    }

    let node = doc.get_node(id).ok_or("missing XML node")?;
    let tag = node.tag_name().name();
    // Non-rendering definition containers only contribute when referenced via `<use>`/`url(#...)`
    // (unreferenced `<use>` inside `<defs>` is audited separately below).
    if !is_ref_target
      && matches!(
        tag,
        "defs" | "symbol" | "clipPath" | "mask" | "pattern" | "marker" | "filter"
      )
    {
      visiting.remove(&id);
      return Ok(SvgNodeBudget {
        nodes: 0,
        payload: 0,
        vertices: 0,
        filter_calls: 0,
        text_chars: 0,
        text_bytes: 0,
        text_path_work: 0,
        has_text_length: false,
        max_sub_depth: 0,
        max_scale: 1.0,
        min_nonzero_scale: 1.0,
        max_font_mult: 1.0,
        min_font_mult: 1.0,
      });
    }

    let child_in_marker = in_marker || tag.eq_ignore_ascii_case("marker");
    let is_text_path = tag.eq_ignore_ascii_case("textPath");
    let child_in_text =
      in_text || tag.eq_ignore_ascii_case("text") || tag.eq_ignore_ascii_case("tspan") || is_text_path;
    let has_text_length = node
      .attributes()
      .any(|attr| is_svg_or_xlink_attr(&attr) && attr.name().eq_ignore_ascii_case("textLength"));
    let mut nodes = 1usize;
    let mut payload = 0usize;
    let mut vertices = estimate_element_vertices(node);
    let mut filter_calls = usize::from(tag.len() >= 2 && tag.as_bytes()[..2].eq_ignore_ascii_case(b"fe"));
    let mut text_chars = 0usize;
    let mut text_bytes = 0usize;
    let mut text_path_work = 0usize;
    let mut text_path_vertices = 0usize;
    let mut any_text_length = has_text_length;
    let mut max_sub_depth = 0usize;
    let mut self_scale_max = 1.0f64;
    let mut self_scale_min = 1.0f64;
    let mut self_font_rel_max = 1.0f64;
    let mut self_font_rel_min = 1.0f64;
    let mut self_font_abs_max: Option<f64> = None;
    let mut self_font_abs_min: Option<f64> = None;

    let mut record_font_step = |step: FontSizeStep| match step {
      FontSizeStep::Rel(f) => {
        self_font_rel_max = self_font_rel_max.max(f);
        self_font_rel_min = self_font_rel_min.min(f);
      }
      FontSizeStep::Abs(px) => {
        self_font_abs_max = Some(self_font_abs_max.map_or(px, |cur| cur.max(px)));
        self_font_abs_min = Some(self_font_abs_min.map_or(px, |cur| cur.min(px)));
      }
      FontSizeStep::Inherit | FontSizeStep::Zero => {}
    };

    // Charge ALL attribute values (including `d`, `points`, `style`, `stroke-dasharray`, `DATA:` URIs)
    // and collect local `transform` / `font-size` / `font` scaling (XML attrs + inline `style`).
    for attr in node.attributes() {
      payload = payload.saturating_add(attr.value().len());
      if !is_svg_or_xlink_attr(&attr) {
        continue;
      }
      let name = attr.name();
      let val = attr.value();
      if name.eq_ignore_ascii_case("transform") {
        let trimmed = val.trim();
        if !trimmed.is_empty()
          && !trimmed.eq_ignore_ascii_case("none")
          && let Ok(ts) = parse_svg_transform_list(trimmed)
        {
          let (smin, smax) = affine_scale_bounds(ts);
          self_scale_max = self_scale_max.max(smax);
          self_scale_min = self_scale_min.min(smin);
        }
      } else if name.eq_ignore_ascii_case("font-size") {
        if let Ok(step) = parse_svg_font_size_step(val) {
          record_font_step(step);
        }
      } else if name.eq_ignore_ascii_case("font") {
        if let Ok(step) = parse_svg_font_shorthand_step(val) {
          record_font_step(step);
        }
      } else if name.eq_ignore_ascii_case("style") {
        if val.contains('\\') {
          visiting.remove(&id);
          return Err("escaped SVG style attribute is not supported");
        }
        let stripped = strip_css_comments(val).inspect_err(|_| {
          visiting.remove(&id);
        })?;
        reject_unsafe_css_quotes(&stripped).inspect_err(|_| {
          visiting.remove(&id);
        })?;
        let decls = split_css_declarations(&stripped).inspect_err(|_| {
          visiting.remove(&id);
        })?;
        for decl in decls {
          let Some((prop, prop_val)) = decl.split_once(':') else {
            continue;
          };
          let prop = prop.trim();
          let prop_val = prop_val.trim();
          if prop.eq_ignore_ascii_case("transform") {
            let trimmed = strip_css_important(prop_val);
            if !trimmed.is_empty()
              && !trimmed.eq_ignore_ascii_case("none")
              && let Ok(ts) = parse_svg_transform_list(trimmed)
            {
              let (smin, smax) = affine_scale_bounds(ts);
              self_scale_max = self_scale_max.max(smax);
              self_scale_min = self_scale_min.min(smin);
            }
          } else if prop.eq_ignore_ascii_case("font-size") {
            if let Ok(step) = parse_svg_font_size_step(prop_val) {
              record_font_step(step);
            }
          } else if prop.eq_ignore_ascii_case("font")
            && let Ok(step) = parse_svg_font_shorthand_step(prop_val)
          {
            record_font_step(step);
          }
        }
      }
    }
    // Fold viewport `viewBox` scale on `<svg>`/`<symbol>` so `<use>` chains through
    // tiny `viewBox` definitions cannot amplify transforms past safe bounds.
    let node_font = node_font_max.get(&id).copied().unwrap_or(12.0).max(12.0);
    if (tag.eq_ignore_ascii_case("svg") || tag.eq_ignore_ascii_case("symbol"))
      && let Some((vb_w, vb_h)) = node.attribute("viewBox").and_then(parse_viewbox_dims)
    {
      let root_el = doc.root_element();
      let root_vb = root_el
        .attribute("viewBox")
        .and_then(parse_viewbox_dims)
        .unwrap_or((100.0, 100.0));
      let w = node
        .attribute("width")
        .and_then(|v| resolve_svg_length_px(v, root_vb.0, node_font))
        .unwrap_or(vb_w);
      let h = node
        .attribute("height")
        .and_then(|v| resolve_svg_length_px(v, root_vb.1, node_font))
        .unwrap_or(vb_h);
      if w > 0.0 && h > 0.0 {
        let sx = w / vb_w;
        let sy = h / vb_h;
        self_scale_max = self_scale_max.max(sx.max(sy));
        self_scale_min = self_scale_min.min(sx.min(sy));
      }
    }
    let matched_style_rules = collect_matching_style_rules(node, style_index);
    for &rule_idx in &matched_style_rules {
      let rule = &style_index.rules[rule_idx];
      self_scale_min = self_scale_min.min(rule.ts_scale_bounds.0);
      self_scale_max = self_scale_max.max(rule.ts_scale_bounds.1);
      for &step in &rule.font_steps {
        record_font_step(step);
      }
    }
    let mut sub_scale_max = 1.0f64;
    let mut sub_scale_min = 1.0f64;
    let mut sub_font_mult_max = 1.0f64;
    let mut sub_font_mult_min = 1.0f64;

    // 1. Expand direct XML children first so ancestor presentation refs see expanded child counts.
    for child in node.children() {
      if child.is_text() {
        let text_str = child.text().unwrap_or("");
        payload = payload.saturating_add(text_str.len());
        if child_in_text {
          text_chars = text_chars.saturating_add(text_str.chars().count());
          text_bytes = text_bytes.saturating_add(text_str.len());
          if text_chars > MAX_SVG_EXPANDED_TEXT_CHARS {
            visiting.remove(&id);
            return Err("expanded SVG text exceeds character limit");
          }
        }
      } else if child.is_element() {
        let cb = eval_node(
          doc,
          child.id(),
          ref_depth,
          false,
          child_in_marker,
          child_in_text,
          by_id,
          style_index,
          node_font_max,
          memo,
          visiting,
          max_nodes,
          max_payload,
        )?;
        nodes = nodes.saturating_add(cb.nodes);
        payload = payload.saturating_add(cb.payload);
        vertices = vertices.saturating_add(cb.vertices);
        filter_calls = filter_calls.saturating_add(cb.filter_calls);
        text_chars = text_chars.saturating_add(cb.text_chars);
        text_bytes = text_bytes.saturating_add(cb.text_bytes);
        text_path_work = text_path_work.saturating_add(cb.text_path_work);
        any_text_length |= cb.has_text_length;
        max_sub_depth = max_sub_depth.max(cb.max_sub_depth);
        sub_scale_max = sub_scale_max.max(cb.max_scale);
        sub_scale_min = sub_scale_min.min(cb.min_nonzero_scale);
        sub_font_mult_max = sub_font_mult_max.max(cb.max_font_mult);
        sub_font_mult_min = sub_font_mult_min.min(cb.min_font_mult);
        if nodes > max_nodes
          || payload > max_payload
          || filter_calls > MAX_SVG_FILTER_PRIMITIVES
          || text_chars > MAX_SVG_EXPANDED_TEXT_CHARS
          || text_path_work > MAX_SVG_TEXT_PATH_WORK
        {
          visiting.remove(&id);
          return Err("expanded SVG exceeds complexity or payload limit");
        }
      }
    }

    if any_text_length
      && (has_text_length || tag.eq_ignore_ascii_case("text"))
      && text_bytes > MAX_SVG_TEXT_LENGTH_BYTES
    {
      visiting.remove(&id);
      return Err("SVG textLength element exceeds text byte limit");
    }
    if is_text_path && text_chars > MAX_SVG_TEXT_LENGTH_BYTES {
      visiting.remove(&id);
      return Err("SVG <textPath> exceeds character limit");
    }

    // 2. Expand `href` / `xlink:href` before presentation `url(#...)` so `<use>` targets
    //    contribute their expanded nodes and vertices to presentation multipliers on this node.
    for attr in node.attributes() {
      if !is_svg_or_xlink_attr(&attr) || !attr.name().eq_ignore_ascii_case("href") {
        continue;
      }
      if let Some(target_id) = extract_fragment_ref(attr.value())
        && let Some(candidates) = by_id.get(target_id)
      {
        for &target_node in candidates {
          if tag.eq_ignore_ascii_case("use")
            && let Some(t_el) = doc.get_node(target_node)
            && (t_el.tag_name().name().eq_ignore_ascii_case("symbol")
              || t_el.tag_name().name().eq_ignore_ascii_case("svg"))
            && let Some((vb_w, vb_h)) = t_el.attribute("viewBox").and_then(parse_viewbox_dims)
          {
            let root_el = doc.root_element();
            let root_vb = root_el
              .attribute("viewBox")
              .and_then(parse_viewbox_dims)
              .unwrap_or((100.0, 100.0));
            let use_w = node
              .attribute("width")
              .or_else(|| t_el.attribute("width"))
              .and_then(|v| resolve_svg_length_px(v, root_vb.0, node_font))
              .unwrap_or(root_vb.0);
            let use_h = node
              .attribute("height")
              .or_else(|| t_el.attribute("height"))
              .and_then(|v| resolve_svg_length_px(v, root_vb.1, node_font))
              .unwrap_or(root_vb.1);
            if use_w > 0.0 && use_h > 0.0 {
              let sx = use_w / vb_w;
              let sy = use_h / vb_h;
              self_scale_max = self_scale_max.max(sx.max(sy));
              self_scale_min = self_scale_min.min(sx.min(sy));
            }
          }
          let rb = eval_node(
            doc,
            target_node,
            ref_depth + 1,
            true,
            child_in_marker,
            if is_text_path { false } else { child_in_text },
            by_id,
            style_index,
            node_font_max,
            memo,
            visiting,
            max_nodes,
            max_payload,
          )?;
          max_sub_depth = max_sub_depth.max(rb.max_sub_depth.saturating_add(1));
          if ref_depth.saturating_add(max_sub_depth) > MAX_SVG_REF_DEPTH {
            visiting.remove(&id);
            return Err("SVG reference nesting exceeds limit");
          }
          nodes = nodes.saturating_add(rb.nodes);
          payload = payload.saturating_add(rb.payload);
          vertices = vertices.saturating_add(rb.vertices);
          filter_calls = filter_calls.saturating_add(rb.filter_calls);
          text_chars = text_chars.saturating_add(rb.text_chars);
          text_bytes = text_bytes.saturating_add(rb.text_bytes);
          text_path_work = text_path_work.saturating_add(rb.text_path_work);
          any_text_length |= rb.has_text_length;
          if is_text_path {
            text_path_vertices = text_path_vertices.saturating_add(rb.vertices.max(1));
            text_path_work = text_path_work.saturating_add(text_chars.saturating_mul(text_path_vertices));
          }
          sub_scale_max = sub_scale_max.max(rb.max_scale);
          sub_scale_min = sub_scale_min.min(rb.min_nonzero_scale);
          sub_font_mult_max = sub_font_mult_max.max(rb.max_font_mult);
          sub_font_mult_min = sub_font_mult_min.min(rb.min_font_mult);
          if nodes > max_nodes
            || payload > max_payload
            || filter_calls > MAX_SVG_FILTER_PRIMITIVES
            || text_chars > MAX_SVG_EXPANDED_TEXT_CHARS
            || text_path_work > MAX_SVG_TEXT_PATH_WORK
          {
            visiting.remove(&id);
            return Err("expanded SVG exceeds complexity or payload limit");
          }
        }
      }
    }

    // 3. Collect presentation `url(#...)` references using EXPANDED subtree node and vertex counts.
    let desc_mult = nodes.max(1);
    let vert_mult = vertices.max(1);
    let mut refs: Vec<(String, usize, bool)> = Vec::new();
    for attr in node.attributes() {
      if !is_svg_or_xlink_attr(&attr) {
        continue;
      }
      let name = attr.name();
      let val = attr.value();
      if name.eq_ignore_ascii_case("marker")
        || name.eq_ignore_ascii_case("marker-start")
        || name.eq_ignore_ascii_case("marker-mid")
        || name.eq_ignore_ascii_case("marker-end")
      {
        if val.contains('\\') {
          visiting.remove(&id);
          return Err("escaped SVG marker attribute is not supported");
        }
        let stripped = strip_css_comments(val).inspect_err(|_| {
          visiting.remove(&id);
        })?;
        let mut url_ids = Vec::new();
        collect_url_refs(&stripped, &mut url_ids).inspect_err(|_| {
          visiting.remove(&id);
        })?;
        for target in url_ids {
          refs.push((target, vert_mult, true));
        }
      } else if name.eq_ignore_ascii_case("fill") || name.eq_ignore_ascii_case("stroke") {
        if val.contains('\\') {
          visiting.remove(&id);
          return Err("escaped SVG paint attribute is not supported");
        }
        let stripped = strip_css_comments(val).inspect_err(|_| {
          visiting.remove(&id);
        })?;
        let mut url_ids = Vec::new();
        collect_url_refs(&stripped, &mut url_ids).inspect_err(|_| {
          visiting.remove(&id);
        })?;
        for target in url_ids {
          refs.push((target, desc_mult, false));
        }
      } else if name.eq_ignore_ascii_case("clip-path")
        || name.eq_ignore_ascii_case("mask")
        || name.eq_ignore_ascii_case("filter")
      {
        if val.contains('\\') {
          visiting.remove(&id);
          return Err("escaped SVG presentation attribute is not supported");
        }
        let stripped = strip_css_comments(val).inspect_err(|_| {
          visiting.remove(&id);
        })?;
        if is_css_inherit_value(&stripped) {
          visiting.remove(&id);
          return Err("SVG inherit on clip-path/mask/filter is not supported");
        }
        if name.eq_ignore_ascii_case("filter") {
          let calls = stripped.bytes().filter(|&b| b == b'(').count();
          filter_calls = filter_calls.saturating_add(calls);
          if filter_calls > MAX_SVG_FILTER_PRIMITIVES {
            visiting.remove(&id);
            return Err("SVG filter call count exceeds limit");
          }
        }
        let mut url_ids = Vec::new();
        collect_url_refs(&stripped, &mut url_ids).inspect_err(|_| {
          visiting.remove(&id);
        })?;
        for target in url_ids {
          refs.push((target, 1, false));
        }
      } else if name.eq_ignore_ascii_case("style") {
        if val.contains('\\') {
          visiting.remove(&id);
          return Err("escaped SVG style attribute is not supported");
        }
        let stripped = strip_css_comments(val).inspect_err(|_| {
          visiting.remove(&id);
        })?;
        reject_unsafe_css_quotes(&stripped).inspect_err(|_| {
          visiting.remove(&id);
        })?;
        let decls = split_css_declarations(&stripped).inspect_err(|_| {
          visiting.remove(&id);
        })?;
        for decl in decls {
          let Some((prop, prop_val)) = decl.split_once(':') else {
            continue;
          };
          let prop = prop.trim();
          let prop_val = prop_val.trim();
          if prop.starts_with('*') {
            visiting.remove(&id);
            return Err("SVG inline star-hack CSS property is not supported");
          }
          validate_css_numeric_property(prop, prop_val).inspect_err(|_| {
            visiting.remove(&id);
          })?;
          let mut url_ids = Vec::new();
          collect_url_refs(prop_val, &mut url_ids).inspect_err(|_| {
            visiting.remove(&id);
          })?;
          if prop.eq_ignore_ascii_case("clip-path")
            || prop.eq_ignore_ascii_case("mask")
            || prop.eq_ignore_ascii_case("filter")
          {
            if is_css_inherit_value(prop_val) {
              visiting.remove(&id);
              return Err("SVG inherit on clip-path/mask/filter is not supported");
            }
            if prop.eq_ignore_ascii_case("filter") {
              let calls = prop_val.bytes().filter(|&b| b == b'(').count();
              filter_calls = filter_calls.saturating_add(calls);
              if filter_calls > MAX_SVG_FILTER_PRIMITIVES {
                visiting.remove(&id);
                return Err("SVG filter call count exceeds limit");
              }
            }
            for target in url_ids {
              refs.push((target, 1, false));
            }
          } else if prop.eq_ignore_ascii_case("marker")
            || prop.eq_ignore_ascii_case("marker-start")
            || prop.eq_ignore_ascii_case("marker-mid")
            || prop.eq_ignore_ascii_case("marker-end")
          {
            for target in url_ids {
              refs.push((target, vert_mult, true));
            }
          } else {
            for target in url_ids {
              refs.push((target, desc_mult, false));
            }
          }
        }
      }
    }

    // 4. Include matching `<style>` rules as real DAG/filter edges on this element.
    for rule_idx in matched_style_rules {
      let rule = &style_index.rules[rule_idx];
      filter_calls = filter_calls.saturating_add(rule.filter_calls);
      if filter_calls > MAX_SVG_FILTER_PRIMITIVES {
        visiting.remove(&id);
        return Err("SVG <style> filter call count exceeds limit");
      }
      for (target, kind) in &rule.refs {
        match kind {
          StyleRefKind::Marker => refs.push((target.clone(), vert_mult, true)),
          StyleRefKind::ClipOrMask | StyleRefKind::Filter => refs.push((target.clone(), 1, false)),
          StyleRefKind::Paint => refs.push((target.clone(), desc_mult, false)),
        }
      }
    }

    // 5. Referenced definition targets (`<pattern>`, `<marker>`, `<g>` inside `<defs>`) still
    //    inherit `fill`, `stroke`, and `marker*` from enclosing ancestor `<g>`/`<defs>` in `usvg`.
    if is_ref_target {
      for anc in node.ancestors().skip(1) {
        if !anc.is_element() {
          continue;
        }
        let anc_tag = anc.tag_name().name();
        for attr in anc.attributes() {
          if !is_svg_or_xlink_attr(&attr) {
            continue;
          }
          let name = attr.name();
          let val = attr.value();
          if name.eq_ignore_ascii_case("marker")
            || name.eq_ignore_ascii_case("marker-start")
            || name.eq_ignore_ascii_case("marker-mid")
            || name.eq_ignore_ascii_case("marker-end")
          {
            if val.contains('\\') {
              visiting.remove(&id);
              return Err("escaped SVG ancestor marker attribute is not supported");
            }
            let stripped = strip_css_comments(val).inspect_err(|_| {
              visiting.remove(&id);
            })?;
            let mut url_ids = Vec::new();
            collect_url_refs(&stripped, &mut url_ids).inspect_err(|_| {
              visiting.remove(&id);
            })?;
            for target in url_ids {
              refs.push((target, vert_mult, true));
            }
          } else if name.eq_ignore_ascii_case("fill") || name.eq_ignore_ascii_case("stroke") {
            if val.contains('\\') {
              visiting.remove(&id);
              return Err("escaped SVG ancestor paint attribute is not supported");
            }
            let stripped = strip_css_comments(val).inspect_err(|_| {
              visiting.remove(&id);
            })?;
            let mut url_ids = Vec::new();
            collect_url_refs(&stripped, &mut url_ids).inspect_err(|_| {
              visiting.remove(&id);
            })?;
            for target in url_ids {
              refs.push((target, desc_mult, false));
            }
          } else if name.eq_ignore_ascii_case("style") {
            if val.contains('\\') {
              visiting.remove(&id);
              return Err("escaped SVG ancestor style attribute is not supported");
            }
            let stripped = strip_css_comments(val).inspect_err(|_| {
              visiting.remove(&id);
            })?;
            reject_unsafe_css_quotes(&stripped).inspect_err(|_| {
              visiting.remove(&id);
            })?;
            let decls = split_css_declarations(&stripped).inspect_err(|_| {
              visiting.remove(&id);
            })?;
            for decl in decls {
              let Some((prop, prop_val)) = decl.split_once(':') else {
                continue;
              };
              let prop = prop.trim();
              let prop_val = prop_val.trim();
              if prop.starts_with('*') {
                visiting.remove(&id);
                return Err("SVG ancestor star-hack CSS property is not supported");
              }
              validate_css_numeric_property(prop, prop_val).inspect_err(|_| {
                visiting.remove(&id);
              })?;
              let mut url_ids = Vec::new();
              collect_url_refs(prop_val, &mut url_ids).inspect_err(|_| {
                visiting.remove(&id);
              })?;
              if prop.eq_ignore_ascii_case("marker")
                || prop.eq_ignore_ascii_case("marker-start")
                || prop.eq_ignore_ascii_case("marker-mid")
                || prop.eq_ignore_ascii_case("marker-end")
              {
                for target in url_ids {
                  refs.push((target, vert_mult, true));
                }
              } else if prop.eq_ignore_ascii_case("fill") || prop.eq_ignore_ascii_case("stroke") {
                for target in url_ids {
                  refs.push((target, desc_mult, false));
                }
              }
            }
          }
        }
        if !style_index.rules.is_empty() {
          let mut anc_rules: Vec<usize> = Vec::new();
          anc_rules.extend_from_slice(&style_index.wildcards);
          if let Some(bucket) = style_index.by_tag.get(&anc_tag.to_ascii_lowercase()) {
            anc_rules.extend_from_slice(bucket);
          }
          for attr in anc.attributes() {
            if !is_svg_or_xlink_attr(&attr) {
              continue;
            }
            if attr.name() == "id"
              && let Some(bucket) = style_index.by_id.get(attr.value())
            {
              anc_rules.extend_from_slice(bucket);
            } else if attr.name() == "class" {
              for cls in attr.value().split_ascii_whitespace() {
                if let Some(bucket) = style_index.by_class.get(cls) {
                  anc_rules.extend_from_slice(bucket);
                }
              }
            }
          }
          anc_rules.sort_unstable();
          anc_rules.dedup();
          for rule_idx in anc_rules {
            for (target, kind) in &style_index.rules[rule_idx].refs {
              match kind {
                StyleRefKind::Marker => refs.push((target.clone(), vert_mult, true)),
                StyleRefKind::Paint => refs.push((target.clone(), desc_mult, false)),
                StyleRefKind::ClipOrMask | StyleRefKind::Filter => {}
              }
            }
          }
        }
      }
    }

    for (target_id, mult, is_marker_ref) in refs {
      if is_marker_ref && child_in_marker {
        visiting.remove(&id);
        return Err("nested SVG marker references are not supported");
      }
      if let Some(candidates) = by_id.get(target_id.as_str()) {
        // Evaluate ALL nodes sharing `target_id` to prevent first-vs-last duplicate-ID shadowing.
        for &target_node in candidates {
          let target_is_marker = doc
            .get_node(target_node)
            .is_some_and(|n| n.tag_name().name().eq_ignore_ascii_case("marker"));
          if target_is_marker && child_in_marker {
            visiting.remove(&id);
            return Err("nested SVG marker references are not supported");
          }
          let effective_mult = if target_is_marker { mult.max(vert_mult) } else { mult };
          let rb = eval_node(
            doc,
            target_node,
            ref_depth + 1,
            true,
            child_in_marker || target_is_marker,
            false,
            by_id,
            style_index,
            node_font_max,
            memo,
            visiting,
            max_nodes,
            max_payload,
          )?;
          max_sub_depth = max_sub_depth.max(rb.max_sub_depth.saturating_add(1));
          if ref_depth.saturating_add(max_sub_depth) > MAX_SVG_REF_DEPTH {
            visiting.remove(&id);
            return Err("SVG reference nesting exceeds limit");
          }
          nodes = nodes.saturating_add(rb.nodes.saturating_mul(effective_mult));
          payload = payload.saturating_add(rb.payload.saturating_mul(effective_mult));
          vertices = vertices.saturating_add(rb.vertices.saturating_mul(effective_mult));
          filter_calls = filter_calls.saturating_add(rb.filter_calls.saturating_mul(effective_mult));
          text_chars = text_chars.saturating_add(rb.text_chars.saturating_mul(effective_mult));
          text_bytes = text_bytes.saturating_add(rb.text_bytes.saturating_mul(effective_mult));
          text_path_work = text_path_work.saturating_add(rb.text_path_work.saturating_mul(effective_mult));
          if nodes > max_nodes
            || payload > max_payload
            || filter_calls > MAX_SVG_FILTER_PRIMITIVES
            || text_chars > MAX_SVG_EXPANDED_TEXT_CHARS
            || text_path_work > MAX_SVG_TEXT_PATH_WORK
          {
            visiting.remove(&id);
            return Err("expanded SVG exceeds complexity or payload limit");
          }
        }
      }
    }

    let max_scale = self_scale_max * sub_scale_max;
    let min_nonzero_scale = self_scale_min * sub_scale_min;
    if !max_scale.is_finite()
      || max_scale > MAX_SVG_TRANSFORM_SCALE
      || !min_nonzero_scale.is_finite()
      || min_nonzero_scale < MIN_SVG_TRANSFORM_SCALE
    {
      visiting.remove(&id);
      return Err("SVG referenced transform scale exceeds safe bounds");
    }
    let max_font_mult = self_font_rel_max * sub_font_mult_max;
    let min_font_mult = self_font_rel_min * sub_font_mult_min;
    let eff_max_font = self_font_abs_max.unwrap_or(12.0).max(12.0 * self_font_rel_max) * sub_font_mult_max;
    let eff_min_font = self_font_abs_min.unwrap_or(12.0).min(12.0 * self_font_rel_min) * sub_font_mult_min;
    if !max_font_mult.is_finite()
      || !min_font_mult.is_finite()
      || !eff_max_font.is_finite()
      || !eff_min_font.is_finite()
      || eff_max_font > MAX_SVG_FONT_SIZE
      || eff_min_font < MIN_SVG_FONT_SIZE
    {
      visiting.remove(&id);
      return Err("SVG referenced cumulative font-size exceeds safe bounds");
    }

    visiting.remove(&id);
    let budget = SvgNodeBudget {
      nodes,
      payload,
      vertices,
      filter_calls,
      text_chars,
      text_bytes,
      text_path_work,
      has_text_length: any_text_length,
      max_sub_depth,
      max_scale,
      min_nonzero_scale,
      max_font_mult,
      min_font_mult,
    };
    if is_ref_target {
      memo.insert((id, in_marker, in_text), budget);
    }
    Ok(budget)
  }

  let root_budget = eval_node(
    doc,
    doc.root_element().id(),
    0,
    false,
    false,
    false,
    &by_id,
    &style_index,
    &node_font_max,
    &mut memo,
    &mut visiting,
    max_expanded_nodes,
    max_expanded_payload_bytes,
  )?;

  // `usvg` eagerly expands every `<use>` element inside `<defs>` even when unreferenced.
  let mut defs_use_nodes = 0usize;
  let mut defs_use_payload = 0usize;
  let mut defs_use_filters = 0usize;
  let mut defs_use_text_chars = 0usize;
  let mut defs_use_text_path_work = 0usize;
  for use_id in all_use_nodes {
    let ub = eval_node(
      doc,
      use_id,
      0,
      true,
      false,
      false,
      &by_id,
      &style_index,
      &node_font_max,
      &mut memo,
      &mut visiting,
      max_expanded_nodes,
      max_expanded_payload_bytes,
    )?;
    defs_use_nodes = defs_use_nodes.saturating_add(ub.nodes);
    defs_use_payload = defs_use_payload.saturating_add(ub.payload);
    defs_use_filters = defs_use_filters.saturating_add(ub.filter_calls);
    defs_use_text_chars = defs_use_text_chars.saturating_add(ub.text_chars);
    defs_use_text_path_work = defs_use_text_path_work.saturating_add(ub.text_path_work);
    if defs_use_nodes > max_expanded_nodes
      || defs_use_payload > max_expanded_payload_bytes
      || defs_use_filters > MAX_SVG_FILTER_PRIMITIVES
      || defs_use_text_chars > MAX_SVG_EXPANDED_TEXT_CHARS
      || defs_use_text_path_work > MAX_SVG_TEXT_PATH_WORK
    {
      return Err("expanded SVG <use> graph exceeds complexity or payload limit");
    }
  }

  // Also audit any `<style>` `url(#...)` targets directly so cycles between defs fail closed.
  for target_id in &style_index.all_targets {
    if let Some(candidates) = by_id.get(target_id.as_str()) {
      for &target_node in candidates {
        eval_node(
          doc,
          target_node,
          1,
          true,
          false,
          false,
          &by_id,
          &style_index,
          &node_font_max,
          &mut memo,
          &mut visiting,
          max_expanded_nodes,
          max_expanded_payload_bytes,
        )?;
      }
    }
  }

  // Account for `<style>` CSS declaration cloning across all matching/expanded elements.
  if total_style_bytes > 0 {
    let style_fanout =
      total_style_bytes.saturating_mul(root_budget.nodes.max(defs_use_nodes).max(element_count).max(1));
    if root_budget.payload.saturating_add(style_fanout) > max_expanded_payload_bytes {
      return Err("expanded SVG <style> payload exceeds limit");
    }
  }
  Ok(())
}

/// Parse untrusted SVG bytes with DTD/entity expansion disabled and verify the
/// `<use>`/`url(#...)` DAG expansion budget before constructing a `usvg::Tree`.
pub fn parse_bounded_svg_tree(
  bytes: &[u8],
  options: &usvg::Options<'_>,
  max_xml_nodes: usize,
  max_expanded_nodes: usize,
  max_expanded_payload_bytes: usize,
) -> Result<Tree, &'static str> {
  let text = std::str::from_utf8(bytes).map_err(|_| "SVG is not valid UTF-8")?;
  let cleaned = strip_subset_free_doctype(text)?;
  let xml_opt = usvg::roxmltree::ParsingOptions {
    allow_dtd: false,
    nodes_limit: u32::try_from(max_xml_nodes).unwrap_or(u32::MAX),
    ..Default::default()
  };
  let doc = usvg::roxmltree::Document::parse_with_options(cleaned.as_ref(), xml_opt)
    .map_err(|_| "SVG XML could not be parsed safely")?;
  check_svg_dag_expansion(&doc, max_expanded_nodes, max_expanded_payload_bytes)?;
  // Defense-in-depth against residual `f32` ULP `.unwrap()` panics inside third-party `usvg`
  // (e.g. `NonZeroRect::bbox_transform` on extreme curve bounding boxes).
  std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Tree::from_xmltree(&doc, options)))
    .map_err(|_| "SVG tree conversion rejected degenerate geometry")?
    .map_err(|_| "SVG tree conversion failed")
}

fn safe_rect_to_int_rect(rect: usvg::NonZeroRect) -> Result<tiny_skia::IntRect, &'static str> {
  let limit = MAX_SVG_COORD_ABS as f32;
  if !rect.left().is_finite()
    || !rect.top().is_finite()
    || !rect.right().is_finite()
    || !rect.bottom().is_finite()
    || rect.left().abs() > limit
    || rect.top().abs() > limit
    || rect.right().abs() > limit
    || rect.bottom().abs() > limit
  {
    return Err("SVG rect coordinates exceed safe bounds");
  }
  let x = rect.x().floor() as i32;
  let y = rect.y().floor() as i32;
  let w = (rect.width().ceil() as u32).max(1);
  let h = (rect.height().ceil() as u32).max(1);
  tiny_skia::IntRect::from_xywh(x, y, w, h).ok_or("SVG rect integer conversion overflow")
}

fn fit_to_int_rect(r: tiny_skia::IntRect, bounds: tiny_skia::IntRect) -> Option<tiny_skia::IntRect> {
  let left = r.left().max(bounds.left());
  let top = r.top().max(bounds.top());
  let right = r.right().min(bounds.right());
  let bottom = r.bottom().min(bounds.bottom());
  tiny_skia::IntRect::from_ltrb(left, top, right, bottom)
}

fn verify_bounded_rect_coords(rect: usvg::NonZeroRect) -> Result<tiny_skia::IntRect, &'static str> {
  let ireg = safe_rect_to_int_rect(rect).map_err(|_| "SVG filter region coordinates exceed limit")?;
  if ireg.width() > MAX_SVG_FILTER_REGION_DIM
    || ireg.height() > MAX_SVG_FILTER_REGION_DIM
    || u64::from(ireg.width()) * u64::from(ireg.height()) > MAX_SVG_FILTER_REGION_PIXELS
    || ireg.left().abs() > MAX_SVG_COORD_ABS
    || ireg.top().abs() > MAX_SVG_COORD_ABS
    || ireg.right().abs() > MAX_SVG_COORD_ABS
    || ireg.bottom().abs() > MAX_SVG_COORD_ABS
  {
    return Err("SVG filter region exceeds limit");
  }
  Ok(ireg)
}

struct UsvgWalkCounters {
  total_nodes: usize,
  total_verbs: usize,
  total_filter_primitives: usize,
  total_layer_pixels: u64,
  total_dashes: u64,
  max_nodes: usize,
  max_path_verbs: usize,
}

/// Bound `tiny-skia` `stroke-dasharray` flattening and high-scale curve stroking
/// across all stroked paths before `resvg::render` executes.
fn verify_usvg_stroked_path(
  path: &usvg::Path,
  stroke: &usvg::Stroke,
  active_ts: tiny_skia::Transform,
  counters: &mut UsvgWalkCounters,
) -> Result<(), &'static str> {
  let (sx, sy) = active_ts.get_scale();
  let max_scale = sx.max(sy);
  if !sx.is_finite() || !sy.is_finite() || max_scale > MAX_SVG_STROKE_SCALE {
    return Err("SVG stroked path transform scale exceeds limit");
  }
  // Control-polygon Manhattan length is a guaranteed O(verbs) upper bound on arc length.
  let data = path.data();
  let points = data.points();
  let mut pt_idx = 0usize;
  let mut cur = (0.0f64, 0.0f64);
  let mut sub_start = (0.0f64, 0.0f64);
  let mut local_len = 0.0f64;
  let mut has_curves = false;
  for verb in data.verbs() {
    match verb {
      usvg::tiny_skia_path::PathVerb::Move => {
        if let Some(p) = points.get(pt_idx) {
          cur = (f64::from(p.x), f64::from(p.y));
          sub_start = cur;
        }
        pt_idx += 1;
      }
      usvg::tiny_skia_path::PathVerb::Line => {
        if let Some(p) = points.get(pt_idx) {
          let next = (f64::from(p.x), f64::from(p.y));
          local_len += (next.0 - cur.0).abs() + (next.1 - cur.1).abs();
          cur = next;
        }
        pt_idx += 1;
      }
      usvg::tiny_skia_path::PathVerb::Quad => {
        has_curves = true;
        for step in 0..2 {
          if let Some(p) = points.get(pt_idx + step) {
            let next = (f64::from(p.x), f64::from(p.y));
            local_len += (next.0 - cur.0).abs() + (next.1 - cur.1).abs();
            cur = next;
          }
        }
        pt_idx += 2;
      }
      usvg::tiny_skia_path::PathVerb::Cubic => {
        has_curves = true;
        for step in 0..3 {
          if let Some(p) = points.get(pt_idx + step) {
            let next = (f64::from(p.x), f64::from(p.y));
            local_len += (next.0 - cur.0).abs() + (next.1 - cur.1).abs();
            cur = next;
          }
        }
        pt_idx += 3;
      }
      usvg::tiny_skia_path::PathVerb::Close => {
        local_len += (sub_start.0 - cur.0).abs() + (sub_start.1 - cur.1).abs();
        cur = sub_start;
      }
    }
  }
  if !local_len.is_finite() {
    return Err("SVG stroked path length is non-finite");
  }
  let scaled_len = local_len * f64::from(max_scale.max(1.0));
  if !scaled_len.is_finite() || (has_curves && scaled_len > MAX_SVG_STROKED_LEN_PX) {
    return Err("SVG stroked curve extent exceeds limit");
  }
  if let Some(dasharray) = stroke.dasharray()
    && !dasharray.is_empty()
  {
    let period: f64 = dasharray.iter().map(|&d| f64::from(d)).sum();
    if !period.is_finite() || period <= 1e-4 {
      return Err("SVG stroke-dasharray period underflows safe bounds");
    }
    let dashes_per_period = dasharray.len() as f64;
    let est_dashes = (local_len / period).ceil().max(1.0) * dashes_per_period;
    if !est_dashes.is_finite() || est_dashes > MAX_SVG_TOTAL_DASHES as f64 {
      return Err("SVG stroke-dasharray segment count exceeds limit");
    }
    counters.total_dashes = counters.total_dashes.saturating_add(est_dashes as u64);
    if counters.total_dashes > MAX_SVG_TOTAL_DASHES {
      return Err("SVG cumulative stroke-dasharray segments exceed limit");
    }
  }
  Ok(())
}

fn verify_usvg_pattern(
  pattern: &usvg::Pattern,
  active_ts: tiny_skia::Transform,
  max_bbox: Option<tiny_skia::IntRect>,
  depth: usize,
  counters: &mut UsvgWalkCounters,
) -> Result<(), &'static str> {
  let (sx, sy) = active_ts.pre_concat(pattern.transform()).get_scale();
  let rect = pattern.rect();
  let tile_w = (rect.width() * sx).round();
  let tile_h = (rect.height() * sy).round();
  if !tile_w.is_finite()
    || !tile_h.is_finite()
    || tile_w > MAX_SVG_PATTERN_TILE_DIM
    || tile_h > MAX_SVG_PATTERN_TILE_DIM
    || (tile_w * tile_h) > MAX_SVG_PATTERN_TILE_PIXELS
  {
    return Err("SVG pattern tile dimensions exceed limit");
  }
  // `resvg` allocates a fresh tile pixmap on every pattern draw without caching.
  let tile_pixels = ((tile_w * tile_h).ceil() as u64).max(64);
  counters.total_layer_pixels = counters.total_layer_pixels.saturating_add(tile_pixels);
  if counters.total_layer_pixels > MAX_SVG_TOTAL_LAYER_PIXELS {
    return Err("SVG cumulative pattern tiles exceed pixel limit");
  }
  walk_usvg_group(
    pattern.root(),
    depth + 1,
    tiny_skia::Transform::from_scale(sx, sy),
    max_bbox,
    None,
    0,
    counters,
  )
}

fn verify_usvg_filter(
  filter: &usvg::filter::Filter,
  filter_ts: tiny_skia::Transform,
  layer_ibbox: Option<tiny_skia::IntRect>,
  depth: usize,
  counters: &mut UsvgWalkCounters,
) -> Result<(), &'static str> {
  let region_opt = match filter.rect().transform(filter_ts) {
    Some(rect) => Some(verify_bounded_rect_coords(rect)?),
    None => None,
  };
  let (sx, sy) = filter_ts.get_scale();
  let (region_w, region_h) = region_opt.map_or((0u64, 0u64), |r| (u64::from(r.width()), u64::from(r.height())));
  let mut filter_retained_pixels = 0u64;

  for prim in filter.primitives() {
    counters.total_filter_primitives = counters.total_filter_primitives.saturating_add(1);
    if counters.total_filter_primitives > MAX_SVG_FILTER_PRIMITIVES {
      return Err("SVG filter primitive count exceeds limit");
    }
    if region_opt.is_some() {
      let prim_pixels = region_w.saturating_mul(region_h);
      filter_retained_pixels = filter_retained_pixels.saturating_add(prim_pixels);
      if filter_retained_pixels > MAX_SVG_FILTER_RETAINED_PIXELS {
        return Err("SVG filter retained buffers exceed pixel limit");
      }
      counters.total_layer_pixels = counters.total_layer_pixels.saturating_add(prim_pixels);
      if counters.total_layer_pixels > MAX_SVG_TOTAL_LAYER_PIXELS {
        return Err("SVG cumulative filter buffers exceed pixel limit");
      }
    }
    let subregion_opt = match prim.rect().transform(filter_ts) {
      Some(rect) => Some(verify_bounded_rect_coords(rect)?),
      None => None,
    };
    if let Some(region) = region_opt {
      let neg_x = region
        .x()
        .checked_neg()
        .ok_or("SVG filter region coordinate overflow")?;
      let neg_y = region
        .y()
        .checked_neg()
        .ok_or("SVG filter region coordinate overflow")?;
      if let Some(subregion) = subregion_opt
        && subregion.translate(neg_x, neg_y).is_none()
      {
        return Err("SVG filter subregion translation overflow");
      }
      // `resvg` asserts `src.width == dest.width && src.height == dest.height` in these
      // primitives; reject when `max_bbox` clamping or mismatched rects cause divergence.
      let requires_exact_layer_size = matches!(
        prim.kind(),
        usvg::filter::Kind::DiffuseLighting(_)
          | usvg::filter::Kind::SpecularLighting(_)
          | usvg::filter::Kind::DisplacementMap(_)
      ) || matches!(
        prim.kind(),
        usvg::filter::Kind::Composite(c)
          if matches!(c.operator(), usvg::filter::CompositeOperator::Arithmetic { .. })
      );
      if requires_exact_layer_size
        && let Some(ibbox) = layer_ibbox
        && (region.width() != ibbox.width() || region.height() != ibbox.height())
      {
        return Err("SVG filter region does not match group layer bounds");
      }
      if matches!(prim.kind(), usvg::filter::Kind::Tile(_))
        && tiny_skia::IntRect::from_xywh(0, 0, region.width(), region.height())
          .and_then(|r| r.translate(neg_x, neg_y))
          .is_none()
      {
        return Err("SVG feTile region translation overflow");
      }
    }

    let verify_scaled_offset = |dx: f32, dy: f32| -> Result<(), &'static str> {
      let sdx = f64::from(dx) * f64::from(sx);
      let sdy = f64::from(dy) * f64::from(sy);
      let limit = f64::from(MAX_SVG_COORD_ABS);
      if !sdx.is_finite() || !sdy.is_finite() || sdx.abs() > limit || sdy.abs() > limit {
        return Err("SVG filter offset exceeds safe bounds");
      }
      if let Some(region) = region_opt {
        let ox = (dx * sx) as i32;
        let oy = (dy * sy) as i32;
        if tiny_skia::IntRect::from_xywh(ox, oy, region.width(), region.height()).is_none() {
          return Err("SVG filter offset integer conversion overflow");
        }
      }
      Ok(())
    };

    match prim.kind() {
      usvg::filter::Kind::Offset(o) => {
        verify_scaled_offset(o.dx(), o.dy())?;
      }
      usvg::filter::Kind::Turbulence(t) => {
        if t.num_octaves() > MAX_SVG_TURBULENCE_OCTAVES {
          return Err("SVG feTurbulence numOctaves exceeds limit");
        }
      }
      usvg::filter::Kind::Morphology(m) => {
        let rx = m.radius_x().get() * sx;
        let ry = m.radius_y().get() * sy;
        if !rx.is_finite()
          || !ry.is_finite()
          || m.radius_x().get() > MAX_SVG_MORPHOLOGY_RADIUS
          || m.radius_y().get() > MAX_SVG_MORPHOLOGY_RADIUS
          || rx > MAX_SVG_SCALED_MORPHOLOGY_RADIUS
          || ry > MAX_SVG_SCALED_MORPHOLOGY_RADIUS
        {
          return Err("SVG feMorphology radius exceeds limit");
        }
        let cols = (rx.ceil() as u64).saturating_mul(2).max(1).min(region_w.max(1));
        let rows = (ry.ceil() as u64).saturating_mul(2).max(1).min(region_h.max(1));
        let work = region_w
          .saturating_mul(region_h)
          .saturating_mul(cols)
          .saturating_mul(rows);
        if work > MAX_SVG_MORPHOLOGY_WORK {
          return Err("SVG feMorphology kernel work exceeds limit");
        }
      }
      usvg::filter::Kind::ConvolveMatrix(c) => {
        if c.matrix().columns() > MAX_SVG_CONVOLVE_ORDER || c.matrix().rows() > MAX_SVG_CONVOLVE_ORDER {
          return Err("SVG feConvolveMatrix order exceeds limit");
        }
      }
      usvg::filter::Kind::GaussianBlur(g) => {
        let sdx = g.std_dev_x().get() * sx;
        let sdy = g.std_dev_y().get() * sy;
        if !sdx.is_finite()
          || !sdy.is_finite()
          || g.std_dev_x().get() > MAX_SVG_BLUR_STD_DEV
          || g.std_dev_y().get() > MAX_SVG_BLUR_STD_DEV
          || sdx > MAX_SVG_BLUR_STD_DEV
          || sdy > MAX_SVG_BLUR_STD_DEV
        {
          return Err("SVG feGaussianBlur stdDeviation exceeds limit");
        }
      }
      usvg::filter::Kind::DropShadow(d) => {
        verify_scaled_offset(d.dx(), d.dy())?;
        let sdx = d.std_dev_x().get() * sx;
        let sdy = d.std_dev_y().get() * sy;
        if !sdx.is_finite()
          || !sdy.is_finite()
          || d.std_dev_x().get() > MAX_SVG_BLUR_STD_DEV
          || d.std_dev_y().get() > MAX_SVG_BLUR_STD_DEV
          || sdx > MAX_SVG_BLUR_STD_DEV
          || sdy > MAX_SVG_BLUR_STD_DEV
        {
          return Err("SVG feDropShadow stdDeviation exceeds limit");
        }
      }
      usvg::filter::Kind::Image(img) => {
        let img_ts = tiny_skia::Transform::from_row(
          sx,
          0.0,
          0.0,
          sy,
          subregion_opt.map_or(0.0, |r| r.x() as f32),
          subregion_opt.map_or(0.0, |r| r.y() as f32),
        );
        let img_max_bbox = region_opt.and_then(|r| tiny_skia::IntRect::from_xywh(0, 0, r.width(), r.height()));
        walk_usvg_group(img.root(), depth + 1, img_ts, img_max_bbox, None, 0, counters)?;
      }
      _ => {}
    }
  }
  Ok(())
}

fn walk_usvg_group(
  group: &usvg::Group,
  depth: usize,
  group_ts: tiny_skia::Transform,
  max_bbox: Option<tiny_skia::IntRect>,
  enclosing_clip_pixels: Option<u64>,
  clip_nest_depth: usize,
  counters: &mut UsvgWalkCounters,
) -> Result<(), &'static str> {
  const MAX_USVG_GROUP_DEPTH: usize = 64;
  if depth > MAX_USVG_GROUP_DEPTH {
    return Err("expanded SVG exceeds nesting limit");
  }

  let mut active_ts = group_ts;
  let mut layer_ibbox: Option<tiny_skia::IntRect> = None;
  if group.should_isolate()
    && let Some(bounds) = max_bbox
    && let Some(bbox) = group.layer_bounding_box().transform(group_ts)
  {
    let ibbox = if group.filters().is_empty() {
      let safe = safe_rect_to_int_rect(bbox)?;
      let x = safe.x().checked_sub(2);
      let y = safe.y().checked_sub(2);
      let w = safe.width().checked_add(4);
      let h = safe.height().checked_add(4);
      x.zip(y)
        .zip(w.zip(h))
        .and_then(|((x, y), (w, h))| tiny_skia::IntRect::from_xywh(x, y, w, h))
        .and_then(|r| fit_to_int_rect(r, bounds))
    } else {
      let safe = safe_rect_to_int_rect(bbox)?;
      fit_to_int_rect(safe, bounds)
    };
    if let Some(ibbox) = ibbox {
      let layer_pixels = u64::from(ibbox.width()).saturating_mul(u64::from(ibbox.height()));
      if layer_pixels > MAX_SVG_LAYER_PIXELS {
        return Err("SVG isolated group layer exceeds pixel limit");
      }
      counters.total_layer_pixels = counters.total_layer_pixels.saturating_add(layer_pixels);
      if counters.total_layer_pixels > MAX_SVG_TOTAL_LAYER_PIXELS {
        return Err("SVG cumulative group layers exceed pixel limit");
      }
      active_ts = tiny_skia::Transform::from_translate(-ibbox.x() as f32, -ibbox.y() as f32).pre_concat(group_ts);
      layer_ibbox = Some(ibbox);
    }
  }

  let chain_layer_pixels = layer_ibbox.map_or(0, |r| u64::from(r.width()).saturating_mul(u64::from(r.height())));

  // Explicitly walk the full clipPath chain (usvg::Group::subroots stops at depth 2).
  // `resvg::clip::apply` allocates a full `ibbox` Pixmap at every chain step simultaneously,
  // and `resvg::clip::clip_group` allocates two enclosing-canvas Pixmaps per nested `<g clip-path>`.
  let mut clip_depth = depth;
  let mut clip_steps = 0usize;
  let mut cur_clip = group.clip_path();
  while let Some(clip) = cur_clip {
    clip_depth = clip_depth.saturating_add(1);
    clip_steps = clip_steps.saturating_add(1);
    let total_clip_nest = clip_nest_depth.saturating_add(clip_steps);
    if clip_depth > MAX_USVG_GROUP_DEPTH || total_clip_nest > MAX_USVG_CLIP_MASK_CHAIN {
      return Err("expanded SVG clipPath nesting exceeds limit");
    }
    let effective_clip_pixels = enclosing_clip_pixels
      .unwrap_or(chain_layer_pixels)
      .max(chain_layer_pixels);
    let step_charge = if enclosing_clip_pixels.is_some() {
      effective_clip_pixels.max(64 * 1024).saturating_mul(2)
    } else {
      effective_clip_pixels
    };
    counters.total_layer_pixels = counters.total_layer_pixels.saturating_add(step_charge);
    if counters.total_layer_pixels > MAX_SVG_TOTAL_LAYER_PIXELS {
      return Err("SVG clipPath buffers exceed pixel limit");
    }
    walk_usvg_group(
      clip.root(),
      clip_depth,
      active_ts.pre_concat(clip.transform()),
      max_bbox,
      Some(effective_clip_pixels),
      total_clip_nest,
      counters,
    )?;
    cur_clip = clip.clip_path();
  }
  // Explicitly walk the full mask chain (usvg::Group::subroots stops at depth 2).
  // `resvg::mask::apply` allocates both a Pixmap and a Mask at every chain step simultaneously.
  let mut mask_depth = depth;
  let mut mask_steps = 0usize;
  let mut cur_mask = group.mask();
  while let Some(mask) = cur_mask {
    mask_depth = mask_depth.saturating_add(1);
    mask_steps = mask_steps.saturating_add(1);
    if mask_depth > MAX_USVG_GROUP_DEPTH || mask_steps > MAX_USVG_CLIP_MASK_CHAIN {
      return Err("expanded SVG mask nesting exceeds limit");
    }
    let mask_pixels = chain_layer_pixels.saturating_add(chain_layer_pixels / 4);
    counters.total_layer_pixels = counters.total_layer_pixels.saturating_add(mask_pixels);
    if counters.total_layer_pixels > MAX_SVG_TOTAL_LAYER_PIXELS {
      return Err("SVG mask buffers exceed pixel limit");
    }
    walk_usvg_group(
      mask.root(),
      mask_depth,
      active_ts,
      max_bbox,
      None,
      clip_nest_depth,
      counters,
    )?;
    cur_mask = mask.mask();
  }
  // Verify all filter primitives attached to this group before resvg rasterization.
  for filter in group.filters() {
    verify_usvg_filter(filter, active_ts, layer_ibbox, depth, counters)?;
  }
  for node in group.children() {
    counters.total_nodes = counters.total_nodes.saturating_add(1);
    if counters.total_nodes > counters.max_nodes {
      return Err("expanded SVG exceeds node limit");
    }
    match node {
      usvg::Node::Group(child) => {
        walk_usvg_group(
          child,
          depth + 1,
          active_ts.pre_concat(child.transform()),
          max_bbox,
          enclosing_clip_pixels,
          clip_nest_depth,
          counters,
        )?;
      }
      usvg::Node::Path(path) => {
        counters.total_verbs = counters.total_verbs.saturating_add(path.data().verbs().len());
        if counters.total_verbs > counters.max_path_verbs {
          return Err("expanded SVG exceeds path-segment limit");
        }
        if let Some(stroke) = path.stroke() {
          verify_usvg_stroked_path(path, stroke, active_ts, counters)?;
          if let usvg::Paint::Pattern(pattern) = stroke.paint() {
            verify_usvg_pattern(pattern, active_ts, max_bbox, depth, counters)?;
          }
        }
        if let Some(usvg::Paint::Pattern(pattern)) = path.fill().map(|f| f.paint()) {
          verify_usvg_pattern(pattern, active_ts, max_bbox, depth, counters)?;
        }
      }
      usvg::Node::Text(text) => {
        walk_usvg_group(
          text.flattened(),
          depth + 1,
          active_ts.pre_concat(text.flattened().transform()),
          max_bbox,
          enclosing_clip_pixels,
          clip_nest_depth,
          counters,
        )?;
      }
      usvg::Node::Image(image) => match image.kind() {
        usvg::ImageKind::SVG(sub_tree) => {
          walk_usvg_group(
            sub_tree.root(),
            depth + 1,
            active_ts.pre_concat(sub_tree.root().transform()),
            max_bbox,
            enclosing_clip_pixels,
            clip_nest_depth,
            counters,
          )?;
        }
        usvg::ImageKind::JPEG(_) | usvg::ImageKind::PNG(_) | usvg::ImageKind::GIF(_) | usvg::ImageKind::WEBP(_) => {
          // `resvg` decodes embedded raster images on every painted reference
          // without caching, so charge intrinsic pixels on every visited node.
          let size = image.size();
          let px = (size.width().ceil().max(1.0) as u64)
            .saturating_mul(size.height().ceil().max(1.0) as u64)
            .max(64);
          counters.total_layer_pixels = counters.total_layer_pixels.saturating_add(px);
          if counters.total_layer_pixels > MAX_SVG_TOTAL_LAYER_PIXELS {
            return Err("SVG repeated raster image decode budget exceeds limit");
          }
        }
      },
    }
  }
  Ok(())
}

/// Verify rendered `usvg::Tree` node count, path verbs, clipPath/mask chains,
/// pattern tile dimensions, isolated layer budgets, and scaled filter limits
/// for an explicit rasterization scale and target canvas size.
pub fn verify_bounded_usvg_tree_for_render(
  tree: &Tree,
  scale: f32,
  canvas_width: u32,
  canvas_height: u32,
  max_nodes: usize,
  max_path_verbs: usize,
) -> Result<(), &'static str> {
  let max_bbox = tiny_skia::IntRect::from_xywh(
    -(canvas_width as i32).saturating_mul(2),
    -(canvas_height as i32).saturating_mul(2),
    canvas_width.saturating_mul(5),
    canvas_height.saturating_mul(5),
  )
  .ok_or("SVG render canvas dimensions out of bounds")?;
  let mut counters = UsvgWalkCounters {
    total_nodes: 0,
    total_verbs: 0,
    total_filter_primitives: 0,
    total_layer_pixels: 0,
    total_dashes: 0,
    max_nodes,
    max_path_verbs,
  };
  let root_ts = tiny_skia::Transform::from_scale(scale, scale).pre_concat(tree.root().transform());
  walk_usvg_group(tree.root(), 0, root_ts, Some(max_bbox), None, 0, &mut counters)
}

/// Verify rendered `usvg::Tree` node count, total path verb count, full
/// clipPath/mask chains, pattern tile bounds, and filter primitive limits
/// across all groups and subroots.
pub fn verify_bounded_usvg_tree(tree: &Tree, max_nodes: usize, max_path_verbs: usize) -> Result<(), &'static str> {
  let mut counters = UsvgWalkCounters {
    total_nodes: 0,
    total_verbs: 0,
    total_filter_primitives: 0,
    total_layer_pixels: 0,
    total_dashes: 0,
    max_nodes,
    max_path_verbs,
  };
  walk_usvg_group(tree.root(), 0, tree.root().transform(), None, None, 0, &mut counters)
}

/// Serialize a validated `usvg::Tree` and guarantee the root `<svg ...>` tag
/// carries an explicit `viewBox="0 0 W H"` attribute. `usvg::Tree::to_string`
/// emits `width`/`height` without `viewBox`, which prevents proportional vector
/// scaling whenever an `<img>` or Office consumer renders the SVG at a size
/// different from its intrinsic viewport.
pub fn serialize_usvg_tree_with_viewbox(tree: &Tree, options: &WriteOptions) -> String {
  let svg = tree.to_string(options);
  let size = tree.size();
  let w = size.width();
  let h = size.height();
  if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
    return svg;
  }
  let Some(open_start) = svg.find("<svg") else {
    return svg;
  };
  let Some(rel_end) = svg[open_start..].find('>') else {
    return svg;
  };
  let open_end = open_start + rel_end;
  let open_tag = &svg[open_start..open_end];
  if open_tag.contains("viewBox=") {
    return svg;
  }
  let insert_at = if open_tag.ends_with('/') {
    open_end - 1
  } else {
    open_end
  };
  let fmt_dim = |v: f32| {
    let s = format!("{v:.3}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
      "0".to_string()
    } else {
      trimmed.to_string()
    }
  };
  let vb = format!(r#" viewBox="0 0 {} {}""#, fmt_dim(w), fmt_dim(h));
  let mut out = String::with_capacity(svg.len() + vb.len());
  out.push_str(&svg[..insert_at]);
  out.push_str(&vb);
  out.push_str(&svg[insert_at..]);
  out
}

/// Validate an embedded raster `data:` URI payload against byte, MIME/format-match,
/// and decoded pixel limits (including GIF first-frame Image Descriptor bounds).
pub fn validate_embedded_raster_data(mime: &str, data: &[u8], max_bytes: usize, max_pixels: u64) -> Option<u64> {
  if data.is_empty() || data.len() > max_bytes || data.starts_with(&[0x1f, 0x8b]) {
    return None;
  }
  let mime_base = mime.split(';').next().unwrap_or("").trim();
  let expected = if mime_base.eq_ignore_ascii_case("image/png") {
    image::ImageFormat::Png
  } else if mime_base.eq_ignore_ascii_case("image/jpeg") || mime_base.eq_ignore_ascii_case("image/jpg") {
    image::ImageFormat::Jpeg
  } else if mime_base.eq_ignore_ascii_case("image/gif") {
    image::ImageFormat::Gif
  } else if mime_base.eq_ignore_ascii_case("image/webp") {
    image::ImageFormat::WebP
  } else {
    return None;
  };
  let reader = image::ImageReader::new(Cursor::new(data)).with_guessed_format().ok()?;
  if reader.format() != Some(expected) {
    return None;
  }
  let (width, height) = reader.into_dimensions().ok()?;
  if width == 0 || height == 0 {
    return None;
  }
  let mut pixels = u64::from(width).checked_mul(u64::from(height))?;
  if pixels > max_pixels {
    return None;
  }
  if expected == image::ImageFormat::Gif {
    let frame_pixels = gif_first_frame_pixels(data, width, height, max_pixels)?;
    pixels = pixels.max(frame_pixels);
  }
  if expected == image::ImageFormat::WebP {
    let (ww, wh) = validate_webp_dimensions(data, max_pixels)?;
    if ww != width || wh != height {
      return None;
    }
  }
  Some(pixels)
}

/// Maximum `ANMF` animation frames inspected in a single WebP container.
const MAX_WEBP_ANMF_FRAMES: usize = 64;

/// Fail-closed RIFF/WebP container, header, and `ANMF` subchunk dimension validator protecting
/// WebP decode entry points (`image-0.25.10`, `image-webp-0.2.4`, `resvg-0.47.0`) against:
/// - `image-0.25.10` omitting `ImageDecoder::set_limits` for WebP (`VP8X` `1×1` + `VP8 ` `16383×16383`),
/// - `image-webp-0.2.4` `ANMF` `ALPH` reading an unvalidated next subchunk (`yuv.rs:93` panic / OOM).
pub fn validate_webp_dimensions(bytes: &[u8], max_pixels: u64) -> Option<(u32, u32)> {
  fn read_u24_le(slice: &[u8]) -> Option<u32> {
    if slice.len() < 3 {
      return None;
    }
    Some(u32::from(slice[0]) | (u32::from(slice[1]) << 8) | (u32::from(slice[2]) << 16))
  }

  fn parse_vp8_dims(payload: &[u8], max_pixels: u64) -> Option<(u32, u32)> {
    if payload.len() < 10 {
      return None;
    }
    // Bit 0 must be 0 (keyframe); bytes 3..6 are the mandatory VP8 keyframe start code.
    if payload[0] & 1 != 0 || payload[3..6] != [0x9D, 0x01, 0x2A] {
      return None;
    }
    let w = u32::from(u16::from_le_bytes([payload[6], payload[7]]) & 0x3FFF);
    let h = u32::from(u16::from_le_bytes([payload[8], payload[9]]) & 0x3FFF);
    if w == 0 || h == 0 || u64::from(w).checked_mul(u64::from(h))? > max_pixels {
      return None;
    }
    Some((w, h))
  }

  fn parse_vp8l_dims(payload: &[u8], max_pixels: u64) -> Option<(u32, u32)> {
    if payload.len() < 5 || payload[0] != 0x2F {
      return None;
    }
    let bits = u32::from_le_bytes([payload[1], payload[2], payload[3], payload[4]]);
    let w = (bits & 0x3FFF) + 1;
    let h = ((bits >> 14) & 0x3FFF) + 1;
    let version = (bits >> 29) & 0x07;
    if version != 0 || w == 0 || h == 0 || u64::from(w).checked_mul(u64::from(h))? > max_pixels {
      return None;
    }
    Some((w, h))
  }

  fn validate_alph_payload(payload: &[u8], w: u32, h: u32) -> Option<()> {
    let info = *payload.first()?;
    let preprocessing = (info >> 4) & 0x03;
    let compression = info & 0x03;
    if preprocessing > 1 || compression > 1 {
      return None;
    }
    if compression == 0 {
      let expected = (w as usize).checked_mul(h as usize)?;
      if payload.len() - 1 < expected {
        return None;
      }
    } else if payload.len() < 2 {
      return None;
    }
    Some(())
  }

  if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
    return None;
  }
  let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
  if riff_size < 4 {
    return None;
  }
  let riff_end = 8usize.checked_add(riff_size)?;
  if riff_end > bytes.len() || bytes.len().saturating_sub(riff_end) > 1 {
    return None;
  }

  let mut pos = 12usize;
  let mut chunk_count = 0usize;
  let mut anmf_count = 0usize;
  let mut canvas: Option<(u32, u32)> = None;
  let mut has_anim = false;
  let mut has_alpha = false;
  let mut seen_anim = false;
  let mut seen_alph = false;
  let mut simple_dims: Option<(u32, u32)> = None;
  let mut seen_image = false;

  while pos < riff_end {
    chunk_count += 1;
    if chunk_count > 1024 || pos.checked_add(8)? > riff_end {
      return None;
    }
    let fourcc = &bytes[pos..pos + 4];
    let chunk_size = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]) as usize;
    let payload_start = pos + 8;
    let payload_end = payload_start.checked_add(chunk_size)?;
    if payload_end > riff_end {
      return None;
    }
    let payload = &bytes[payload_start..payload_end];
    let next_pos = payload_end.checked_add(chunk_size & 1)?;
    pos = if next_pos == riff_end + 1 && payload_end == riff_end {
      riff_end
    } else if next_pos <= riff_end {
      next_pos
    } else {
      return None;
    };

    match fourcc {
      b"VP8X" => {
        if chunk_count != 1 || canvas.is_some() || payload.len() != 10 {
          return None;
        }
        has_anim = (payload[0] & 0x02) != 0;
        has_alpha = (payload[0] & 0x10) != 0;
        let cw = read_u24_le(&payload[4..7])?.checked_add(1)?;
        let ch = read_u24_le(&payload[7..10])?.checked_add(1)?;
        if cw == 0 || ch == 0 || u64::from(cw).checked_mul(u64::from(ch))? > max_pixels {
          return None;
        }
        canvas = Some((cw, ch));
      }
      b"ANIM" => {
        if !has_anim || seen_anim || payload.len() != 6 {
          return None;
        }
        seen_anim = true;
      }
      b"ALPH" => {
        let (cw, ch) = canvas?;
        if has_anim || !has_alpha || seen_alph || seen_image {
          return None;
        }
        validate_alph_payload(payload, cw, ch)?;
        seen_alph = true;
      }
      b"VP8 " => {
        if has_anim || seen_image {
          return None;
        }
        let (w, h) = parse_vp8_dims(payload, max_pixels)?;
        if let Some((cw, ch)) = canvas {
          if w != cw || h != ch {
            return None;
          }
        } else if chunk_count != 1 {
          return None;
        } else {
          simple_dims = Some((w, h));
        }
        seen_image = true;
      }
      b"VP8L" => {
        if has_anim || seen_image || seen_alph {
          return None;
        }
        let (w, h) = parse_vp8l_dims(payload, max_pixels)?;
        if let Some((cw, ch)) = canvas {
          if w != cw || h != ch {
            return None;
          }
        } else if chunk_count != 1 {
          return None;
        } else {
          simple_dims = Some((w, h));
        }
        seen_image = true;
      }
      b"ANMF" => {
        anmf_count += 1;
        if anmf_count > MAX_WEBP_ANMF_FRAMES {
          return None;
        }
        let (cw, ch) = canvas?;
        if !has_anim || !seen_anim || payload.len() < 16 {
          return None;
        }
        let fx = read_u24_le(&payload[0..3])?.checked_mul(2)?;
        let fy = read_u24_le(&payload[3..6])?.checked_mul(2)?;
        let fw = read_u24_le(&payload[6..9])?.checked_add(1)?;
        let fh = read_u24_le(&payload[9..12])?.checked_add(1)?;
        if fx.checked_add(fw)? > cw
          || fy.checked_add(fh)? > ch
          || u64::from(fw).checked_mul(u64::from(fh))? > max_pixels
        {
          return None;
        }
        // RFC 9649 §2.7.1.1: ANMF frame bitstream MUST be strictly `[VP8 ]`, `[VP8L]`, or
        // `[ALPH, VP8 ]` with no unknown, interleaved, or trailing subchunks.
        let sub = &payload[16..];
        let mut sub_pos = 0usize;
        let mut seen_frame_alph = false;
        let mut seen_frame_image = false;
        while sub_pos < sub.len() {
          if seen_frame_image || sub_pos.checked_add(8)? > sub.len() {
            return None;
          }
          let s_fourcc = &sub[sub_pos..sub_pos + 4];
          let s_size =
            u32::from_le_bytes([sub[sub_pos + 4], sub[sub_pos + 5], sub[sub_pos + 6], sub[sub_pos + 7]]) as usize;
          let s_start = sub_pos + 8;
          let s_end = s_start.checked_add(s_size)?;
          if s_end > sub.len() {
            return None;
          }
          let s_payload = &sub[s_start..s_end];
          let s_next = s_end.checked_add(s_size & 1)?;
          sub_pos = if s_next == sub.len() + 1 && s_end == sub.len() {
            sub.len()
          } else if s_next <= sub.len() {
            s_next
          } else {
            return None;
          };
          match s_fourcc {
            b"ALPH" => {
              if seen_frame_alph || seen_frame_image {
                return None;
              }
              validate_alph_payload(s_payload, fw, fh)?;
              seen_frame_alph = true;
            }
            b"VP8 " => {
              let (sw, sh) = parse_vp8_dims(s_payload, max_pixels)?;
              if sw != fw || sh != fh {
                return None;
              }
              seen_frame_image = true;
            }
            b"VP8L" => {
              if seen_frame_alph {
                return None;
              }
              let (sw, sh) = parse_vp8l_dims(s_payload, max_pixels)?;
              if sw != fw || sh != fh {
                return None;
              }
              seen_frame_image = true;
            }
            _ => return None,
          }
        }
        if !seen_frame_image {
          return None;
        }
        seen_image = true;
      }
      _ => {}
    }
  }

  if !seen_image || (has_anim && !seen_anim) {
    return None;
  }
  canvas.or(simple_dims)
}

pub(crate) fn gif_first_frame_pixels(data: &[u8], screen_w: u32, screen_h: u32, max_pixels: u64) -> Option<u64> {
  if data.len() < 13 || !(data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")) {
    return None;
  }
  let packed = data[10];
  let mut pos = 13usize;
  if packed & 0x80 != 0 {
    let gct_entries = 1usize << ((packed & 0x07) + 1);
    pos = pos.checked_add(gct_entries.checked_mul(3)?)?;
  }
  for _ in 0..1024 {
    let introducer = *data.get(pos)?;
    pos += 1;
    match introducer {
      0x21 => {
        pos = pos.checked_add(1)?;
        let mut terminated = false;
        for _ in 0..4096 {
          let sub_len = usize::from(*data.get(pos)?);
          pos += 1;
          if sub_len == 0 {
            terminated = true;
            break;
          }
          pos = pos.checked_add(sub_len)?;
        }
        if !terminated {
          return None;
        }
      }
      0x2C => {
        let desc = data.get(pos..pos.checked_add(9)?)?;
        let left = u32::from(u16::from_le_bytes([desc[0], desc[1]]));
        let top = u32::from(u16::from_le_bytes([desc[2], desc[3]]));
        let fw = u32::from(u16::from_le_bytes([desc[4], desc[5]]));
        let fh = u32::from(u16::from_le_bytes([desc[6], desc[7]]));
        if fw == 0 || fh == 0 {
          return None;
        }
        let frame_px = u64::from(fw).checked_mul(u64::from(fh))?;
        if frame_px > max_pixels {
          return None;
        }
        if left.saturating_add(fw) > screen_w || top.saturating_add(fh) > screen_h {
          return None;
        }
        return Some(frame_px);
      }
      _ => return None,
    }
  }
  None
}

fn bounded_svg_tree(
  bytes: &[u8],
  context: &PreparedPreviewContext,
  policy: &PreviewPolicy,
  block_id: &str,
) -> Result<Tree, RenderDiagnostic> {
  const MAX_SVG_USE_TAGS: usize = 512;
  const MAX_SVG_ELEMENTS: usize = 100_000;
  const MAX_EXPANDED_PAYLOAD_BYTES: usize = 8 * 1024 * 1024;
  const MAX_RENDERED_PATH_VERBS: usize = 500_000;
  if bytes.is_empty() || bytes.len() > policy.max_svg_input_bytes || bytes.starts_with(&[0x1f, 0x8b]) {
    return Err(media_diagnostic(
      block_id,
      "preview_svg_limit",
      "SVG exceeds the configured input limit.",
    ));
  }
  let lower = String::from_utf8_lossy(bytes).to_ascii_lowercase();
  if lower
    .matches("<path")
    .count()
    .saturating_add(lower.matches(":path").count())
    > policy.max_outlined_paths
    || lower
      .matches("<use")
      .count()
      .saturating_add(lower.matches(":use").count())
      > MAX_SVG_USE_TAGS
    || lower.matches('<').count() > MAX_SVG_ELEMENTS
  {
    return Err(media_diagnostic(
      block_id,
      "preview_svg_path_limit",
      "SVG exceeds the configured path-complexity limit.",
    ));
  }
  let mut options = context.options();
  let rejected = Arc::new(std::sync::atomic::AtomicBool::new(false));
  let reject_data = Arc::clone(&rejected);
  let embedded_count = std::sync::atomic::AtomicUsize::new(0);
  let embedded_pixels = std::sync::atomic::AtomicU64::new(0);
  let max_pixels = policy.max_decoded_image_pixels;
  let max_bytes = policy.max_svg_input_bytes;
  // Data references must not bypass the ordinary raster decoder's bounds.
  // Reject nested SVG data URIs so `<use>` DAGs cannot multiply across sub-SVGs.
  options.image_href_resolver.resolve_data = Box::new(move |mime, data, options| {
    let valid = embedded_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 32
      && validate_embedded_raster_data(mime, data.as_slice(), max_bytes, max_pixels).is_some_and(|pixels| {
        embedded_pixels
          .fetch_add(pixels, std::sync::atomic::Ordering::Relaxed)
          .saturating_add(pixels)
          <= max_pixels
      });
    if !valid {
      reject_data.store(true, std::sync::atomic::Ordering::Relaxed);
      return None;
    }
    usvg::ImageHrefResolver::default_data_resolver()(mime, data, options)
  });
  let max_nodes = policy.max_outlined_paths.saturating_mul(2).clamp(20_000, 100_000);
  let tree = parse_bounded_svg_tree(bytes, &options, MAX_SVG_ELEMENTS, max_nodes, MAX_EXPANDED_PAYLOAD_BYTES)
    .map_err(|reason| media_diagnostic(block_id, "preview_svg_invalid", reason))?;
  if rejected.load(std::sync::atomic::Ordering::Relaxed) {
    return Err(media_diagnostic(
      block_id,
      "preview_svg_limit",
      "Embedded image exceeds the configured decoding limits.",
    ));
  }
  if verify_bounded_usvg_tree(&tree, max_nodes, MAX_RENDERED_PATH_VERBS).is_err() {
    return Err(media_diagnostic(
      block_id,
      "preview_svg_path_limit",
      "Expanded SVG exceeds the configured complexity limit.",
    ));
  }
  Ok(tree)
}

fn validate_theme(theme: &PreviewTheme) -> Result<(), PreviewRenderError> {
  let valid_color = |value: &str| {
    value
      .strip_prefix('#')
      .is_some_and(|hex| matches!(hex.len(), 6 | 8) && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
  };
  if [
    &theme.background,
    &theme.surface,
    &theme.text,
    &theme.muted,
    &theme.border,
    &theme.accent,
  ]
  .into_iter()
  .all(|value| valid_color(value))
  {
    Ok(())
  } else {
    Err(PreviewRenderError::InvalidTheme)
  }
}

fn font_family_exists(fontdb: &Database, family: &str) -> bool {
  fontdb
    .faces()
    .any(|face| face.families.iter().any(|(name, _)| name.eq_ignore_ascii_case(family)))
}

fn clip_to_width(context: &PreparedPreviewContext, value: &str, family: &str, size: f32, width: f32) -> String {
  if context.text_width(value, family, size, false, false) <= width {
    return value.to_string();
  }
  let mut clipped = String::new();
  for character in value.chars() {
    let candidate = format!("{clipped}{character}…");
    if context.text_width(&candidate, family, size, false, false) > width {
      break;
    }
    clipped.push(character);
  }
  clipped.push('…');
  clipped
}

fn mermaid_element_count(source: &str) -> usize {
  let lines = source
    .lines()
    .filter(|line| {
      let line = line.trim();
      !line.is_empty() && !line.starts_with("%%") && !line.starts_with("flowchart") && !line.starts_with("graph")
    })
    .count();
  let syntax = ["-->", "---", "-.->", "==>", "[[", "[(", "((", "{{", "[/"]
    .into_iter()
    .map(|token| source.matches(token).count())
    .sum::<usize>();
  lines.saturating_add(syntax)
}

fn validate_final_svg(svg: &str, policy: &PreviewPolicy) -> Result<(), PreviewRenderError> {
  if svg.len() > policy.max_output_svg_bytes {
    return Err(PreviewRenderError::OutputLimit);
  }
  let lower = svg.to_ascii_lowercase();
  let has_expected_view_box = usvg::roxmltree::Document::parse(svg)
    .ok()
    .and_then(|document| {
      let root = document.root_element();
      root.attribute("viewBox").map(|value| {
        value
          .split(|character: char| character.is_ascii_whitespace() || character == ',')
          .filter(|part| !part.is_empty())
          .filter_map(|part| part.parse::<f32>().ok())
          .collect::<Vec<_>>()
      })
    })
    .is_some_and(|parts| parts == [0.0, 0.0, PREVIEW_WIDTH as f32, PREVIEW_HEIGHT as f32]);
  let mut violations = Vec::new();
  for (violated, name) in [
    (!has_expected_view_box, "viewBox"),
    (lower.contains("<script"), "script"),
    (lower.contains("<foreignobject"), "foreignObject"),
    (lower.contains("<text"), "text"),
    (lower.contains("file:"), "file URL"),
    (lower.contains("javascript:"), "JavaScript URL"),
    (lower.contains(" onload="), "onload handler"),
    (lower.contains(" onclick="), "onclick handler"),
  ] {
    if violated {
      violations.push(name);
    }
  }
  if !violations.is_empty() {
    return Err(PreviewRenderError::Svg(format!(
      "final output violates: {}",
      violations.join(", ")
    )));
  }
  for fragment in lower.split("href=\"").skip(1) {
    let value = fragment.split('"').next().unwrap_or_default();
    if !value.starts_with("data:image/") && !value.starts_with('#') {
      return Err(PreviewRenderError::Svg(
        "final output contains an external resource".to_string(),
      ));
    }
  }
  if lower.matches("<path").count() > policy.max_outlined_paths {
    return Err(PreviewRenderError::OutputLimit);
  }
  Ok(())
}

fn media_diagnostic(block_id: &str, code: &str, message: &str) -> RenderDiagnostic {
  RenderDiagnostic {
    code: code.to_string(),
    message: message.to_string(),
    block_id: Some(block_id.to_string()),
  }
}

fn esc(value: &str) -> String {
  v_htmlescape::escape_fmt(value).to_string()
}

fn esc_attr(value: &str) -> String {
  v_htmlescape::escape_fmt(value).to_string()
}
