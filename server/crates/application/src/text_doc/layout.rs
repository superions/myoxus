// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Hardened headless Word layout, PNG page preview rendering, and selectable PDF
//! export operating on [`craft_wordmodel::Document`].
//!
//! Security & isolation invariants:
//! - `wordcraft-fonts` runs strictly against Myoxus's centrally managed server
//!   font catalog with zero host OS font scanning.
//! - Embedded `.odttf` fonts in external `.docx` packages are NEVER loaded,
//!   parsed, validated, or executed during layout, preview, or PDF export
//!   (unknown fonts fall back cleanly to matching central server fonts, while
//!   `.odttf` OPC parts remain passively untouched in `passthrough` for `.docx`
//!   downloads).
//! - Untrusted documents and render requests fail closed under explicit page,
//!   work/time, geometry, curve/dash/pattern/clip, pixel, and DPI caps with zero
//!   network fetches.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use myoxus_domain::text_doc::TextDocMarkupViewMode;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tracing::warn;
use wordcraft_doc::fill::Fill;
use wordcraft_doc::graphic::GraphicItem;
use wordcraft_doc::line_dash::LineDash;
use wordcraft_doc::para::{InlineObject, Paragraph};
use wordcraft_doc::props::{CharProps, ParaProps, RowProps, TableProps};
use wordcraft_doc::section::SectionProps;
use wordcraft_doc::wordart::TextFill;
use wordcraft_doc::{Block, Document, StoryRef};
use wordcraft_fonts::FontDb;
use wordcraft_layout::display::{ChangeBar, DeleteMark, DisplayOptions, InsertMark, MarkupOptions};
use wordcraft_layout::para::LineEnd;
use wordcraft_layout::{DocLayout, LayoutCache, LayoutLimitError, LayoutLimits, LayoutOptions, Page};
use wordcraft_pdf::{PdfOptions, WATERMARK_MAX_CHARS};
use wordcraft_render::{RenderOptions, render_page};

use crate::pdf_export::font_validator::validate_font_bytes;

/// Hard cap on laid-out pages to prevent unbounded pagination DoS.
pub const MAX_LAYOUT_PAGES: usize = 2_000;
/// Hard cap on stories (body + headers/footers/notes/textboxes) per layout.
pub const MAX_LAYOUT_STORIES: usize = 2_048;
/// Hard cap on total blocks across all stories.
pub const MAX_LAYOUT_TOTAL_BLOCKS: usize = 100_000;
/// Hard cap on cumulative UTF-8 text bytes across all stories (`32 MiB`).
pub const MAX_LAYOUT_TEXT_BYTES: usize = 32 * 1024 * 1024;
/// Hard cap on pre-layout structural work units (paragraphs, table cells, graphics, curves).
pub const MAX_LAYOUT_WORK_UNITS: usize = 2_000_000;
/// Maximum layout wall-clock budget in milliseconds (`30s`).
pub const MAX_LAYOUT_TIME_MS: u64 = 30_000;

/// Minimum allowed page width/height in points (`1 in`).
pub const MIN_PAGE_SIDE_PT: f32 = 72.0;
/// Maximum allowed page width/height in points (`22 in`, matching Word's hard limit).
pub const MAX_PAGE_SIDE_PT: f32 = 1584.0;
/// Minimum usable content width/height inside margins (`0.25 in`).
pub const MIN_CONTENT_SPAN_PT: f32 = 18.0;

/// Maximum curve/path segments permitted on a single vector shape or graphic.
pub const MAX_CURVE_SEGMENTS_PER_OBJECT: usize = 16_384;
/// Maximum total curve/path segments across a document.
pub const MAX_TOTAL_CURVE_SEGMENTS: usize = 250_000;
/// Maximum dash-pattern entries permitted on a vector item.
pub const MAX_DASH_ELEMENTS: usize = 64;
/// Maximum gradient stops permitted on a vector or text gradient fill.
pub const MAX_GRADIENT_STOPS: usize = 64;
/// Maximum paths permitted on a single freeform shape.
pub const MAX_FREEFORM_PATHS_PER_OBJECT: usize = 256;
/// Maximum cumulative freeform paths permitted across a document.
pub const MAX_TOTAL_FREEFORM_PATHS: usize = 16_384;
/// Maximum nested group / clip depth permitted during layout.
pub const MAX_CLIP_OR_GROUP_DEPTH: usize = 16;
/// Maximum outline heading entries returned in layout metrics.
pub const MAX_OUTLINE_TARGETS: usize = 1_000;

/// Minimum supported preview DPI.
pub const MIN_PREVIEW_DPI: f32 = 36.0;
/// Default preview DPI (`2x` retina over `72 pt/in`).
pub const DEFAULT_PREVIEW_DPI: f32 = 144.0;
/// Maximum supported preview DPI.
pub const MAX_PREVIEW_DPI: f32 = 300.0;
/// Maximum preview raster width in pixels.
pub const MAX_PREVIEW_WIDTH_PX: u32 = 4_096;
/// Maximum preview raster height in pixels.
pub const MAX_PREVIEW_HEIGHT_PX: u32 = 4_096;
/// Maximum total pixels in a rendered preview surface (`16 MP`).
pub const MAX_PREVIEW_PIXELS: u64 = 16_000_000;

/// Regular central server font filenames loaded at runtime from `static/fonts/`
/// (matching the central server bundle used by DeckCraft and Typst PDF export,
/// without baking duplicate font bytes into compiled Rust binaries).
const BASELINE_SERVER_FONT_FILES: &[&str] = &[
  "source-sans-3-vf.ttf",
  "source-serif-4-word-400.ttf",
  "source-serif-4-word-700.ttf",
  "inter-word-400.ttf",
  "inter-word-700.ttf",
  "jetbrains-mono-word-400.ttf",
];

fn resolve_bundled_static_fonts_dir() -> Option<PathBuf> {
  let relative = PathBuf::from("static/fonts");
  if relative.is_dir() {
    return Some(relative);
  }
  let manifest_relative = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    .parent()
    .and_then(|path| path.parent())
    .map(|server_root| server_root.join("static/fonts"));
  if let Some(path) = manifest_relative
    && path.is_dir()
  {
    return Some(path);
  }
  let container_default = PathBuf::from("/opt/myoxus/static/fonts");
  if container_default.is_dir() {
    return Some(container_default);
  }
  None
}

/// Registers Myoxus's baseline server fonts into the isolated `wordcraft-fonts`
/// catalog exactly once from the regular central `static/fonts/` bundle without
/// scanning host OS font directories. Falls back to the crate's existing
/// embedded Inter baseline only if `static/fonts/` is unavailable.
fn ensure_baseline_server_fonts() {
  static INIT: OnceLock<()> = OnceLock::new();
  INIT.get_or_init(|| {
    let db = FontDb::global();
    let mut loaded_any = false;
    if let Some(fonts_dir) = resolve_bundled_static_fonts_dir() {
      for filename in BASELINE_SERVER_FONT_FILES {
        let path = fonts_dir.join(filename);
        match std::fs::read(&path) {
          Ok(bytes) if !bytes.is_empty() => match validate_font_bytes(&bytes) {
            Ok(_) => {
              if db.add_font(bytes) > 0 {
                loaded_any = true;
              }
            }
            Err(err) => {
              warn!(file = filename, error = %err, "text_doc::layout: skipping invalid baseline server font");
            }
          },
          Ok(_) => {}
          Err(err) => {
            warn!(file = filename, error = %err, "text_doc::layout: baseline server font unreadable");
          }
        }
      }
    }
    if !loaded_any || !db.has_family("Inter") {
      let _ = db.add_font(crate::svg_sanitizer::BUNDLED_INTER_REGULAR.to_vec());
      let _ = db.add_font(crate::svg_sanitizer::BUNDLED_INTER_BOLD.to_vec());
    }
  });
}

/// Validates and registers approved Myoxus central server font binaries (raw
/// SFNT TTF/OTF) into the isolated `wordcraft-fonts` catalog.
///
/// Rejects invalid fonts and webfont containers (`WOFF`/`WOFF2`/`TTC`).
/// Returns the number of newly registered faces.
pub fn register_approved_server_fonts(font_blobs: &[Vec<u8>]) -> usize {
  ensure_baseline_server_fonts();
  let db = FontDb::global();
  let mut added = 0usize;
  for bytes in font_blobs {
    if bytes.is_empty() {
      continue;
    }
    match validate_font_bytes(bytes) {
      Ok(_) => {
        added = added.saturating_add(db.add_font(bytes.clone()));
      }
      Err(err) => {
        warn!(error = %err, "text_doc::layout: skipping unapproved server font");
      }
    }
  }
  added
}

/// Page orientation derived from laid-out physical page dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextDocOrientation {
  Portrait,
  Landscape,
}

/// Physical dimensions and orientation for a single laid-out page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDocPageMetrics {
  pub page_index: usize,
  pub page_number: usize,
  /// Physical page width in points (`1/72 in`), excluding any comment-balloon strip.
  pub width_pt: f32,
  /// Physical page height in points (`1/72 in`).
  pub height_pt: f32,
  /// Width of the comment-balloon markup strip (`0.0` when `show_comments` is false or unused).
  pub markup_width_pt: f32,
  pub orientation: TextDocOrientation,
}

/// Heading outline entry resolved to its laid-out page target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDocOutlineTarget {
  /// Heading outline level (`1..=9`).
  pub level: u8,
  pub title: String,
  pub page_index: usize,
  pub page_number: usize,
}

/// Laid-out document metrics returned by [`inspect_layout_metrics`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDocLayoutMetrics {
  pub page_count: usize,
  pub pages: Vec<TextDocPageMetrics>,
  pub outline: Vec<TextDocOutlineTarget>,
}

/// Options for rendering an on-demand PNG page preview.
#[derive(Debug, Clone, PartialEq)]
pub struct TextDocPreviewOptions {
  pub markup_mode: TextDocMarkupViewMode,
  pub show_comments: bool,
  /// Render DPI (`36.0..=300.0`, default `144.0`).
  pub dpi: f32,
  pub dark_mode: bool,
}

impl Default for TextDocPreviewOptions {
  fn default() -> Self {
    Self {
      markup_mode: TextDocMarkupViewMode::NoMarkup,
      show_comments: false,
      dpi: DEFAULT_PREVIEW_DPI,
      dark_mode: false,
    }
  }
}

/// Rendered PNG preview bytes and geometry for a single page.
#[derive(Debug, Clone, PartialEq)]
pub struct TextDocRenderedPage {
  pub page_index: usize,
  pub width_px: u32,
  pub height_px: u32,
  pub width_pt: f32,
  pub height_pt: f32,
  pub png_bytes: Vec<u8>,
}

/// Options for selectable native WordCraft PDF export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextDocPdfOptions {
  pub markup_mode: TextDocMarkupViewMode,
  pub show_comments: bool,
  pub title: Option<String>,
  pub author: Option<String>,
  pub tagged: bool,
}

impl Default for TextDocPdfOptions {
  fn default() -> Self {
    Self {
      markup_mode: TextDocMarkupViewMode::NoMarkup,
      show_comments: false,
      title: None,
      author: None,
      tagged: true,
    }
  }
}

/// Fail-closed layout, preview rendering, and PDF export errors.
#[derive(Debug, Error, PartialEq)]
pub enum TextDocLayoutError {
  #[error("failed to bridge shared document model for layout: {0}")]
  ConversionFailed(String),
  #[error("document page count {pages} exceeds cap of {max_pages}")]
  PageCapExceeded { pages: usize, max_pages: usize },
  #[error("document layout work budget exceeded: {reason}")]
  WorkBudgetExceeded { reason: String },
  #[error("document layout exceeded time budget ({elapsed_ms}ms > {max_ms}ms)")]
  TimeBudgetExceeded { elapsed_ms: u64, max_ms: u64 },
  #[error("document page geometry {width_pt}x{height_pt} pt is out of allowed bounds")]
  PageSizeOutOfBounds { width_pt: f32, height_pt: f32 },
  #[error("document vector/geometry cap exceeded: {0}")]
  GeometryCapExceeded(String),
  #[error("preview DPI {dpi} is outside allowed range [{min_dpi}, {max_dpi}]")]
  DpiOutOfRange { dpi: f32, min_dpi: f32, max_dpi: f32 },
  #[error("preview raster {width_px}x{height_px} ({pixels} px) exceeds cap of {max_pixels} px")]
  PixelBudgetExceeded {
    width_px: u32,
    height_px: u32,
    pixels: u64,
    max_pixels: u64,
  },
  #[error("requested page index {page_index} is out of bounds for {page_count} page(s)")]
  PageOutOfBounds { page_index: usize, page_count: usize },
  #[error("failed to rasterize page preview: {0}")]
  RenderFailed(String),
  #[error("failed to export PDF: {0}")]
  PdfExportFailed(String),
}

#[derive(Debug, Clone, Copy)]
struct LayoutBudgets {
  max_pages: usize,
  max_stories: usize,
  max_total_blocks: usize,
  max_text_bytes: usize,
  max_work_units: usize,
  max_time_ms: u64,
  max_curve_segments_per_object: usize,
  max_total_curve_segments: usize,
  max_freeform_paths_per_object: usize,
  max_total_freeform_paths: usize,
  max_dash_elements: usize,
  max_gradient_stops: usize,
  max_group_depth: usize,
}

impl Default for LayoutBudgets {
  fn default() -> Self {
    Self {
      max_pages: MAX_LAYOUT_PAGES,
      max_stories: MAX_LAYOUT_STORIES,
      max_total_blocks: MAX_LAYOUT_TOTAL_BLOCKS,
      max_text_bytes: MAX_LAYOUT_TEXT_BYTES,
      max_work_units: MAX_LAYOUT_WORK_UNITS,
      max_time_ms: MAX_LAYOUT_TIME_MS,
      max_curve_segments_per_object: MAX_CURVE_SEGMENTS_PER_OBJECT,
      max_total_curve_segments: MAX_TOTAL_CURVE_SEGMENTS,
      max_freeform_paths_per_object: MAX_FREEFORM_PATHS_PER_OBJECT,
      max_total_freeform_paths: MAX_TOTAL_FREEFORM_PATHS,
      max_dash_elements: MAX_DASH_ELEMENTS,
      max_gradient_stops: MAX_GRADIENT_STOPS,
      max_group_depth: MAX_CLIP_OR_GROUP_DEPTH,
    }
  }
}

/// Inspect laid-out page metrics (page count, physical sizes/orientations, and heading
/// outline targets) for `&craft_wordmodel::Document`.
pub fn inspect_layout_metrics(
  doc: &craft_wordmodel::Document,
  markup_mode: TextDocMarkupViewMode,
  show_comments: bool,
) -> Result<TextDocLayoutMetrics, TextDocLayoutError> {
  inspect_layout_metrics_with_budgets(doc, markup_mode, show_comments, LayoutBudgets::default())
}

fn inspect_layout_metrics_with_budgets(
  doc: &craft_wordmodel::Document,
  markup_mode: TextDocMarkupViewMode,
  show_comments: bool,
  budgets: LayoutBudgets,
) -> Result<TextDocLayoutMetrics, TextDocLayoutError> {
  ensure_baseline_server_fonts();
  let (wd_doc, layout) = prepare_and_layout(doc, markup_mode, show_comments, budgets)?;
  let pages: Vec<TextDocPageMetrics> = layout
    .pages
    .iter()
    .enumerate()
    .map(|(page_index, page)| page_metrics(page_index, page))
    .collect();
  let outline = extract_outline_targets(&wd_doc, &layout, markup_mode);
  Ok(TextDocLayoutMetrics {
    page_count: pages.len(),
    pages,
    outline,
  })
}

/// Render a single page (`0`-based `page_index`) to PNG bytes honoring DPI and pixel caps.
pub fn render_page_png(
  doc: &craft_wordmodel::Document,
  page_index: usize,
  opts: &TextDocPreviewOptions,
) -> Result<TextDocRenderedPage, TextDocLayoutError> {
  render_page_png_with_budgets(doc, page_index, opts, LayoutBudgets::default())
}

fn render_page_png_with_budgets(
  doc: &craft_wordmodel::Document,
  page_index: usize,
  opts: &TextDocPreviewOptions,
  budgets: LayoutBudgets,
) -> Result<TextDocRenderedPage, TextDocLayoutError> {
  if !opts.dpi.is_finite() || opts.dpi < MIN_PREVIEW_DPI || opts.dpi > MAX_PREVIEW_DPI {
    return Err(TextDocLayoutError::DpiOutOfRange {
      dpi: opts.dpi,
      min_dpi: MIN_PREVIEW_DPI,
      max_dpi: MAX_PREVIEW_DPI,
    });
  }

  ensure_baseline_server_fonts();
  let (wd_doc, layout) = prepare_and_layout(doc, opts.markup_mode, opts.show_comments, budgets)?;
  let page_count = layout.pages.len();
  let Some(page) = layout.pages.get(page_index) else {
    return Err(TextDocLayoutError::PageOutOfBounds { page_index, page_count });
  };

  let scale = opts.dpi / 72.0;
  let width_px_f = (page.w * scale).ceil();
  let height_px_f = (page.h * scale).ceil();
  if !width_px_f.is_finite()
    || !height_px_f.is_finite()
    || width_px_f < 1.0
    || height_px_f < 1.0
    || width_px_f > MAX_PREVIEW_WIDTH_PX as f32
    || height_px_f > MAX_PREVIEW_HEIGHT_PX as f32
  {
    let width_px = if width_px_f.is_finite() && width_px_f >= 1.0 {
      width_px_f.min(u32::MAX as f32) as u32
    } else {
      0
    };
    let height_px = if height_px_f.is_finite() && height_px_f >= 1.0 {
      height_px_f.min(u32::MAX as f32) as u32
    } else {
      0
    };
    return Err(TextDocLayoutError::PixelBudgetExceeded {
      width_px,
      height_px,
      pixels: u64::from(width_px).saturating_mul(u64::from(height_px)),
      max_pixels: MAX_PREVIEW_PIXELS,
    });
  }
  let width_px = width_px_f as u32;
  let height_px = height_px_f as u32;
  let pixels = u64::from(width_px).saturating_mul(u64::from(height_px));
  if pixels > MAX_PREVIEW_PIXELS {
    return Err(TextDocLayoutError::PixelBudgetExceeded {
      width_px,
      height_px,
      pixels,
      max_pixels: MAX_PREVIEW_PIXELS,
    });
  }

  let render_opts = RenderOptions {
    display: display_options_for(opts.markup_mode, opts.show_comments),
    dark: opts.dark_mode,
    hinting: true,
    ..Default::default()
  };
  let rendered = render_page(&wd_doc, page, scale, &render_opts);
  if rendered.width == 0 || rendered.height == 0 {
    return Err(TextDocLayoutError::RenderFailed(
      "rasterizer returned an empty surface".to_owned(),
    ));
  }
  let png_bytes = rendered.to_png();
  if png_bytes.is_empty() {
    return Err(TextDocLayoutError::RenderFailed(
      "PNG encoder returned empty output".to_owned(),
    ));
  }
  let metrics = page_metrics(page_index, page);
  Ok(TextDocRenderedPage {
    page_index,
    width_px: rendered.width,
    height_px: rendered.height,
    width_pt: metrics.width_pt,
    height_pt: metrics.height_pt,
    png_bytes,
  })
}

/// Export selectable PDF bytes for `&craft_wordmodel::Document`, honoring
/// [`TextDocMarkupViewMode`] and `show_comments`.
pub fn export_pdf_bytes(
  doc: &craft_wordmodel::Document,
  opts: &TextDocPdfOptions,
) -> Result<Vec<u8>, TextDocLayoutError> {
  export_pdf_bytes_with_budgets(doc, opts, LayoutBudgets::default())
}

fn export_pdf_bytes_with_budgets(
  doc: &craft_wordmodel::Document,
  opts: &TextDocPdfOptions,
  budgets: LayoutBudgets,
) -> Result<Vec<u8>, TextDocLayoutError> {
  ensure_baseline_server_fonts();
  let (wd_doc, layout) = prepare_and_layout(doc, opts.markup_mode, opts.show_comments, budgets)?;
  let pdf_opts = pdf_options_for(opts);
  wordcraft_pdf::export_layout(&wd_doc, &layout, &pdf_opts)
    .map_err(|err| TextDocLayoutError::PdfExportFailed(err.to_string()))
}

/// Prepare and lay out `&craft_wordmodel::Document` with approved server fonts
/// and standard safety budgets for sibling modules (e.g. dynamic field / TOC refresh).
pub(crate) fn layout_for_fields(
  doc: &craft_wordmodel::Document,
  markup_mode: TextDocMarkupViewMode,
  show_comments: bool,
) -> Result<(Document, DocLayout), TextDocLayoutError> {
  ensure_baseline_server_fonts();
  prepare_and_layout(doc, markup_mode, show_comments, LayoutBudgets::default())
}

fn prepare_and_layout(
  doc: &craft_wordmodel::Document,
  markup_mode: TextDocMarkupViewMode,
  show_comments: bool,
  budgets: LayoutBudgets,
) -> Result<(Document, DocLayout), TextDocLayoutError> {
  let mut wd_doc = wordcraft_docx::from_shared_model(doc.clone())
    .map_err(|err| TextDocLayoutError::ConversionFailed(err.to_string()))?;

  if markup_mode == TextDocMarkupViewMode::Original {
    revert_revisions_for_original_view(&mut wd_doc);
  }
  let pre_work = enforce_document_budgets(&wd_doc, budgets)?;
  let remaining_work = u64::try_from(budgets.max_work_units.saturating_sub(pre_work)).unwrap_or(u64::MAX);

  let layout_opts = layout_options_for(markup_mode, show_comments);
  let limits = LayoutLimits {
    max_pages: Some(budgets.max_pages),
    max_work_units: Some(remaining_work),
    max_time_ms: Some(budgets.max_time_ms),
  };
  let started = Instant::now();
  let mut cache = LayoutCache::new();
  let layout =
    wordcraft_layout::layout_with_limits(&wd_doc, &mut cache, &layout_opts, limits).map_err(|err| match err {
      LayoutLimitError::PageCapExceeded { pages, max_pages } => {
        TextDocLayoutError::PageCapExceeded { pages, max_pages }
      }
      LayoutLimitError::WorkBudgetExceeded { units, max_units } => TextDocLayoutError::WorkBudgetExceeded {
        reason: format!("in-layout work {units} exceeds cap {max_units}"),
      },
      LayoutLimitError::TimeBudgetExceeded { elapsed_ms, max_ms } => {
        TextDocLayoutError::TimeBudgetExceeded { elapsed_ms, max_ms }
      }
    })?;
  let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
  if elapsed_ms > budgets.max_time_ms {
    return Err(TextDocLayoutError::TimeBudgetExceeded {
      elapsed_ms,
      max_ms: budgets.max_time_ms,
    });
  }
  if layout.pages.len() > budgets.max_pages {
    return Err(TextDocLayoutError::PageCapExceeded {
      pages: layout.pages.len(),
      max_pages: budgets.max_pages,
    });
  }
  Ok((wd_doc, layout))
}

fn layout_options_for(markup_mode: TextDocMarkupViewMode, show_comments: bool) -> LayoutOptions {
  match markup_mode {
    TextDocMarkupViewMode::AllMarkup => LayoutOptions {
      hide_deleted: false,
      comment_balloons: show_comments,
      output_page_refs: true,
      ..Default::default()
    },
    TextDocMarkupViewMode::SimpleMarkup => LayoutOptions {
      hide_deleted: true,
      comment_balloons: show_comments,
      output_page_refs: true,
      ..Default::default()
    },
    TextDocMarkupViewMode::NoMarkup => LayoutOptions {
      hide_deleted: true,
      comment_balloons: show_comments,
      output_page_refs: true,
      ..Default::default()
    },
    TextDocMarkupViewMode::Original => LayoutOptions {
      hide_deleted: false,
      comment_balloons: show_comments,
      output_page_refs: true,
      ..Default::default()
    },
  }
}

fn markup_options_for(markup_mode: TextDocMarkupViewMode, show_comments: bool) -> MarkupOptions {
  match markup_mode {
    TextDocMarkupViewMode::AllMarkup => MarkupOptions {
      comments: show_comments,
      ..Default::default()
    },
    TextDocMarkupViewMode::SimpleMarkup => MarkupOptions {
      comments: show_comments,
      insertions_deletions: true,
      formatting: false,
      insert_mark: InsertMark::None,
      delete_mark: DeleteMark::Hidden,
      move_from_mark: DeleteMark::Hidden,
      move_to_mark: InsertMark::None,
      changed_lines: ChangeBar::Outside,
      ..Default::default()
    },
    TextDocMarkupViewMode::NoMarkup | TextDocMarkupViewMode::Original => MarkupOptions {
      comments: show_comments,
      ..Default::default()
    },
  }
}

fn display_options_for(markup_mode: TextDocMarkupViewMode, show_comments: bool) -> DisplayOptions {
  DisplayOptions {
    marks: false,
    dim_header: false,
    dim_body: false,
    markup: matches!(
      markup_mode,
      TextDocMarkupViewMode::AllMarkup | TextDocMarkupViewMode::SimpleMarkup
    ),
    placeholders: false,
    revisions: markup_options_for(markup_mode, show_comments),
    ..Default::default()
  }
}

fn pdf_options_for(opts: &TextDocPdfOptions) -> PdfOptions {
  PdfOptions {
    title: opts.title.clone(),
    author: opts.author.clone(),
    tagged: opts.tagged,
    include_markup: matches!(
      opts.markup_mode,
      TextDocMarkupViewMode::AllMarkup | TextDocMarkupViewMode::SimpleMarkup
    ),
    comments: opts.show_comments,
    revisions: markup_options_for(opts.markup_mode, opts.show_comments),
    ..Default::default()
  }
}

fn page_metrics(page_index: usize, page: &Page) -> TextDocPageMetrics {
  let markup_width_pt = if page.markup.is_finite() && page.markup > 0.0 {
    page.markup
  } else {
    0.0
  };
  let width_pt = if (page.w - markup_width_pt).is_finite() && (page.w - markup_width_pt) > 1.0 {
    page.w - markup_width_pt
  } else {
    page.w.max(1.0)
  };
  let height_pt = page.h.max(1.0);
  let orientation = if width_pt > height_pt {
    TextDocOrientation::Landscape
  } else {
    TextDocOrientation::Portrait
  };
  TextDocPageMetrics {
    page_index,
    page_number: page_index + 1,
    width_pt,
    height_pt,
    markup_width_pt,
    orientation,
  }
}

fn extract_outline_targets(
  doc: &Document,
  layout: &DocLayout,
  markup_mode: TextDocMarkupViewMode,
) -> Vec<TextDocOutlineTarget> {
  let hide_deleted = matches!(
    markup_mode,
    TextDocMarkupViewMode::NoMarkup | TextDocMarkupViewMode::SimpleMarkup
  );
  let mut out = Vec::new();
  for (page_index, page) in layout.pages.iter().enumerate() {
    for item in &page.items {
      let wordcraft_layout::Placed::Lines {
        story: StoryRef::Body,
        path,
        para,
        l0,
        l1,
        ..
      } = item
      else {
        continue;
      };
      let Some(p) = doc.para(StoryRef::Body, path) else {
        continue;
      };
      let Some(level) = doc.styles.resolve_para(&p.props).outline_level else {
        continue;
      };
      let first = para
        .lines
        .iter()
        .take_while(|line| {
          line.end == LineEnd::PageBreak
            && para.clusters.get(line.c0..line.c1).is_some_and(|cs| {
              cs.iter().all(|c| {
                matches!(
                  c.kind,
                  wordcraft_layout::para::ClKind::PageBreak | wordcraft_layout::para::ClKind::Marker
                )
              })
            })
        })
        .count();
      if !(*l0..*l1).contains(&first) {
        continue;
      }
      let mut dropped = para.left_out.clone();
      if hide_deleted {
        dropped.extend(p.deleted_ranges());
      }
      let title: String = p
        .text_without(&dropped)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
        .collect();
      if title.is_empty() {
        continue;
      }
      out.push(TextDocOutlineTarget {
        level: level.min(8) + 1,
        title,
        page_index,
        page_number: page_index + 1,
      });
      if out.len() >= MAX_OUTLINE_TARGETS {
        return out;
      }
    }
  }
  out
}

fn validate_section_geometry(sect: &SectionProps) -> Result<(), TextDocLayoutError> {
  let w = sect.page_w;
  let h = sect.page_h;
  if !w.is_finite()
    || !h.is_finite()
    || !(MIN_PAGE_SIDE_PT..=MAX_PAGE_SIDE_PT).contains(&w)
    || !(MIN_PAGE_SIDE_PT..=MAX_PAGE_SIDE_PT).contains(&h)
  {
    return Err(TextDocLayoutError::PageSizeOutOfBounds {
      width_pt: w,
      height_pt: h,
    });
  }
  let margins = [
    sect.margin_top,
    sect.margin_bottom,
    sect.margin_left,
    sect.margin_right,
    sect.gutter,
    sect.header,
    sect.footer,
  ];
  if margins.iter().any(|m| !m.is_finite() || *m < 0.0) {
    return Err(TextDocLayoutError::PageSizeOutOfBounds {
      width_pt: w,
      height_pt: h,
    });
  }
  let content_w = w - sect.margin_left - sect.margin_right - sect.gutter;
  let content_h = h - sect.margin_top - sect.margin_bottom;
  if content_w < MIN_CONTENT_SPAN_PT || content_h < MIN_CONTENT_SPAN_PT {
    return Err(TextDocLayoutError::PageSizeOutOfBounds {
      width_pt: w,
      height_pt: h,
    });
  }
  Ok(())
}

#[derive(Default)]
struct BudgetCounters {
  blocks: usize,
  text_bytes: usize,
  work_units: usize,
  curve_segments: usize,
  freeform_paths: usize,
}

fn enforce_document_budgets(doc: &Document, budgets: LayoutBudgets) -> Result<usize, TextDocLayoutError> {
  validate_section_geometry(&doc.last_section)?;
  if let Some(wm) = &doc.settings.watermark
    && wm.text.chars().count() > WATERMARK_MAX_CHARS * 4
  {
    return Err(TextDocLayoutError::GeometryCapExceeded(
      "watermark text exceeds cap".to_owned(),
    ));
  }
  let total_stories = 1usize
    .saturating_add(doc.parts.len())
    .saturating_add(3)
    .saturating_add(3);
  if total_stories > budgets.max_stories {
    return Err(TextDocLayoutError::WorkBudgetExceeded {
      reason: format!("story count {total_stories} exceeds cap {}", budgets.max_stories),
    });
  }

  let mut counters = BudgetCounters::default();
  check_blocks(&doc.body, budgets, &mut counters, 0)?;
  for part in doc.parts.values() {
    check_blocks(&part.blocks, budgets, &mut counters, 0)?;
  }
  for sep in [
    &doc.footnote_separators.separator,
    &doc.footnote_separators.continuation_separator,
    &doc.footnote_separators.continuation_notice,
    &doc.endnote_separators.separator,
    &doc.endnote_separators.continuation_separator,
    &doc.endnote_separators.continuation_notice,
  ]
  .into_iter()
  .flatten()
  {
    check_blocks(sep, budgets, &mut counters, 0)?;
  }
  Ok(counters.work_units)
}

fn add_work(counters: &mut BudgetCounters, units: usize, budgets: LayoutBudgets) -> Result<(), TextDocLayoutError> {
  counters.work_units = counters.work_units.saturating_add(units);
  if counters.work_units > budgets.max_work_units {
    return Err(TextDocLayoutError::WorkBudgetExceeded {
      reason: format!(
        "estimated layout work {} exceeds cap {}",
        counters.work_units, budgets.max_work_units
      ),
    });
  }
  Ok(())
}

fn check_blocks(
  blocks: &[Arc<Block>],
  budgets: LayoutBudgets,
  counters: &mut BudgetCounters,
  table_depth: usize,
) -> Result<(), TextDocLayoutError> {
  if table_depth > 18 {
    return Err(TextDocLayoutError::WorkBudgetExceeded {
      reason: format!("table nesting depth {table_depth} exceeds cap 18"),
    });
  }
  for block in blocks {
    counters.blocks = counters.blocks.saturating_add(1);
    if counters.blocks > budgets.max_total_blocks {
      return Err(TextDocLayoutError::WorkBudgetExceeded {
        reason: format!(
          "block count {} exceeds cap {}",
          counters.blocks, budgets.max_total_blocks
        ),
      });
    }
    match block.as_ref() {
      Block::Para(p) => {
        if let Some(sect) = &p.section {
          validate_section_geometry(sect)?;
        }
        counters.text_bytes = counters.text_bytes.saturating_add(p.text.len());
        if counters.text_bytes > budgets.max_text_bytes {
          return Err(TextDocLayoutError::WorkBudgetExceeded {
            reason: format!(
              "cumulative text bytes {} exceeds cap {}",
              counters.text_bytes, budgets.max_text_bytes
            ),
          });
        }
        let line_est = p.text.len().div_ceil(40).max(1);
        add_work(counters, line_est, budgets)?;
        check_char_props(&p.mark, budgets, counters)?;
        for run in &p.runs {
          check_char_props(&run.props, budgets, counters)?;
        }
        for obj in &p.objects {
          check_inline_object(obj, budgets, counters, 0)?;
        }
      }
      Block::Table(t) => {
        add_work(counters, t.rows.len().max(1), budgets)?;
        for row in &t.rows {
          add_work(counters, row.cells.len().max(1), budgets)?;
          for cell in &row.cells {
            check_blocks(&cell.blocks, budgets, counters, table_depth + 1)?;
          }
        }
      }
    }
  }
  Ok(())
}

fn check_stroke_width(stroke_width: f32, context: &str) -> Result<(), TextDocLayoutError> {
  if !stroke_width.is_finite() || stroke_width < 0.0 || stroke_width > 2000.0 {
    return Err(TextDocLayoutError::GeometryCapExceeded(format!(
      "{context} stroke width out of bounds"
    )));
  }
  Ok(())
}

fn check_line_dash(
  dash: &LineDash,
  budgets: LayoutBudgets,
  counters: &mut BudgetCounters,
) -> Result<(), TextDocLayoutError> {
  if let LineDash::Custom(stops) = dash {
    if stops.len() > budgets.max_dash_elements {
      return Err(TextDocLayoutError::GeometryCapExceeded(format!(
        "custom dash elements {} exceeds cap {}",
        stops.len(),
        budgets.max_dash_elements
      )));
    }
    add_work(counters, stops.len().max(1), budgets)?;
  }
  Ok(())
}

fn check_fill(
  fill: Option<&Fill>,
  budgets: LayoutBudgets,
  counters: &mut BudgetCounters,
) -> Result<(), TextDocLayoutError> {
  if let Some(Fill::Gradient(grad)) = fill {
    if grad.stops.len() > budgets.max_gradient_stops {
      return Err(TextDocLayoutError::GeometryCapExceeded(format!(
        "gradient stops {} exceeds cap {}",
        grad.stops.len(),
        budgets.max_gradient_stops
      )));
    }
    add_work(counters, grad.stops.len().max(1), budgets)?;
  }
  Ok(())
}

fn check_char_props(
  props: &CharProps,
  budgets: LayoutBudgets,
  counters: &mut BudgetCounters,
) -> Result<(), TextDocLayoutError> {
  if let Some(effects) = props.text_effects.as_deref()
    && let Some(TextFill::Gradient { stops, .. }) = effects.fill.as_ref()
  {
    if stops.len() > budgets.max_gradient_stops {
      return Err(TextDocLayoutError::GeometryCapExceeded(format!(
        "text gradient stops {} exceeds cap {}",
        stops.len(),
        budgets.max_gradient_stops
      )));
    }
    add_work(counters, stops.len().max(1), budgets)?;
  }
  Ok(())
}

fn check_inline_object(
  obj: &InlineObject,
  budgets: LayoutBudgets,
  counters: &mut BudgetCounters,
  group_depth: usize,
) -> Result<(), TextDocLayoutError> {
  if group_depth > budgets.max_group_depth {
    return Err(TextDocLayoutError::GeometryCapExceeded(format!(
      "group/clip nesting depth {group_depth} exceeds cap {}",
      budgets.max_group_depth
    )));
  }
  match obj {
    InlineObject::Shape {
      fill,
      freeform,
      stroke_width,
      extra,
      ..
    } => {
      check_stroke_width(*stroke_width, "shape")?;
      check_fill(fill.as_ref(), budgets, counters)?;
      check_fill(extra.outline_fill.as_ref(), budgets, counters)?;
      check_line_dash(&extra.dash, budgets, counters)?;
      if let Some(ff) = freeform {
        if ff.paths.len() > budgets.max_freeform_paths_per_object {
          return Err(TextDocLayoutError::GeometryCapExceeded(format!(
            "freeform path count {} exceeds cap {}",
            ff.paths.len(),
            budgets.max_freeform_paths_per_object
          )));
        }
        counters.freeform_paths = counters.freeform_paths.saturating_add(ff.paths.len());
        if counters.freeform_paths > budgets.max_total_freeform_paths {
          return Err(TextDocLayoutError::GeometryCapExceeded(format!(
            "cumulative freeform path count {} exceeds cap {}",
            counters.freeform_paths, budgets.max_total_freeform_paths
          )));
        }
        add_work(counters, ff.paths.len(), budgets)?;
        let segs: usize = ff.paths.iter().map(|p| p.pts.len()).sum();
        record_curve_segments(segs, budgets, counters)?;
      }
      add_work(counters, 4, budgets)?;
    }
    InlineObject::Graphic { graphic, .. } => {
      let mut segs = 0usize;
      for item in &graphic.items {
        match item {
          GraphicItem::Path {
            segs: path_segs,
            stroke_width,
            ..
          } => {
            check_stroke_width(*stroke_width, "graphic path")?;
            segs = segs.saturating_add(path_segs.len());
          }
          GraphicItem::Shape { stroke_width, .. } => {
            check_stroke_width(*stroke_width, "graphic shape")?;
          }
          GraphicItem::Text { .. } | GraphicItem::Image { .. } => {}
        }
      }
      record_curve_segments(segs, budgets, counters)?;
      add_work(counters, graphic.items.len().max(1), budgets)?;
    }
    InlineObject::Group { children, canvas, .. } => {
      if let Some(canvas) = canvas {
        check_stroke_width(canvas.stroke_width, "canvas")?;
        check_fill(canvas.fill.as_ref(), budgets, counters)?;
      }
      add_work(counters, children.len().max(1), budgets)?;
      for child in children {
        check_inline_object(&child.obj, budgets, counters, group_depth + 1)?;
      }
    }
    _ => {
      add_work(counters, 1, budgets)?;
    }
  }
  Ok(())
}

fn record_curve_segments(
  segs: usize,
  budgets: LayoutBudgets,
  counters: &mut BudgetCounters,
) -> Result<(), TextDocLayoutError> {
  if segs > budgets.max_curve_segments_per_object {
    return Err(TextDocLayoutError::GeometryCapExceeded(format!(
      "object curve/point count {segs} exceeds cap {}",
      budgets.max_curve_segments_per_object
    )));
  }
  counters.curve_segments = counters.curve_segments.saturating_add(segs);
  if counters.curve_segments > budgets.max_total_curve_segments {
    return Err(TextDocLayoutError::GeometryCapExceeded(format!(
      "cumulative curve/point count {} exceeds cap {}",
      counters.curve_segments, budgets.max_total_curve_segments
    )));
  }
  add_work(counters, segs, budgets)
}

fn revert_revisions_for_original_view(doc: &mut Document) {
  {
    let styles = Arc::make_mut(&mut doc.styles);
    revert_para_props(&mut styles.default_para);
    revert_char_props(&mut styles.default_chr);
    for style in &mut styles.styles {
      if let Some(change) = style.para_change.take() {
        style.para = change.old;
      }
      revert_para_props(&mut style.para);
      if let Some(change) = style.chr_change.take() {
        style.chr = change.old;
      }
      revert_char_props(&mut style.chr);
    }
  }
  revert_section_props(&mut doc.last_section);
  revert_blocks(&mut doc.body);
  for part in doc.parts.values_mut() {
    revert_blocks(&mut part.blocks);
  }
  for sep in [
    &mut doc.footnote_separators.separator,
    &mut doc.footnote_separators.continuation_separator,
    &mut doc.footnote_separators.continuation_notice,
    &mut doc.endnote_separators.separator,
    &mut doc.endnote_separators.continuation_separator,
    &mut doc.endnote_separators.continuation_notice,
  ]
  .into_iter()
  .flatten()
  {
    revert_blocks(sep);
  }
  doc.revisions.clear();
}

fn revert_section_props(sect: &mut SectionProps) {
  if let Some(change) = sect.fmt_change.take() {
    *sect = change.old;
    sect.fmt_change = None;
  }
}

fn revert_char_props(props: &mut CharProps) {
  if let Some(change) = props.fmt_change.take() {
    *props = change.old;
  }
  props.ins = None;
  props.del = None;
  props.fmt_change = None;
}

fn revert_para_props(props: &mut ParaProps) {
  if let Some(change) = props.fmt_change.take() {
    *props = change.old;
  }
  props.fmt_change = None;
  props.num_change = None;
}

fn revert_table_props(props: &mut TableProps) {
  if let Some(change) = props.fmt_change.take() {
    *props = change.old;
  }
  props.fmt_change = None;
}

fn revert_row_props(props: &mut RowProps) {
  if let Some(change) = props.fmt_change.take() {
    *props = change.old;
  }
  props.del = None;
  props.fmt_change = None;
}

fn revert_blocks(blocks: &mut Vec<Arc<Block>>) {
  let mut out: Vec<Arc<Block>> = Vec::with_capacity(blocks.len());
  let mut merge_next = false;

  for mut block_arc in blocks.drain(..) {
    let block = Arc::make_mut(&mut block_arc);
    match block {
      Block::Para(p) => {
        let mark_inserted = p.mark.ins.is_some();
        revert_paragraph(p);
        if merge_next
          && let Some(prev_arc) = out.last_mut()
          && let Block::Para(prev) = Arc::make_mut(prev_arc)
        {
          let next_para = std::mem::take(p);
          let prev_empty = prev.text.is_empty();
          let prev_props = prev.props.clone();
          let prev_sect = prev.section.take();
          let next_props = next_para.props.clone();
          let next_mark = next_para.mark.clone();
          prev.append(next_para);
          prev.props = if prev_empty { next_props } else { prev_props };
          prev.mark = next_mark;
          if prev.section.is_none() {
            prev.section = prev_sect;
          }
          prev.normalize();
          prev.touch();
          merge_next = mark_inserted;
          continue;
        }
        merge_next = mark_inserted;
        out.push(block_arc);
      }
      Block::Table(t) => {
        merge_next = false;
        revert_table_props(&mut t.props);
        for row in &mut t.rows {
          revert_row_props(&mut row.props);
          for cell in &mut row.cells {
            if let Some(change) = cell.props.fmt_change.take() {
              cell.props = change.old;
              cell.props.fmt_change = None;
            }
            revert_blocks(&mut cell.blocks);
          }
        }
        out.push(block_arc);
      }
    }
  }

  if merge_next && out.len() > 1 {
    let drop_trailing = out.last().is_some_and(|b| {
      matches!(
        b.as_ref(),
        Block::Para(p) if p.text.is_empty() && p.objects.is_empty() && p.section.is_none()
      )
    });
    if drop_trailing {
      out.pop();
    }
  }

  *blocks = out;
}

fn revert_paragraph(p: &mut Paragraph) {
  revert_para_props(&mut p.props);
  revert_char_props(&mut p.mark);
  if let Some(sect) = p.section.as_deref_mut() {
    revert_section_props(sect);
  }

  let mut new_text = String::with_capacity(p.text.len());
  let mut new_runs = Vec::with_capacity(p.runs.len());
  let mut new_objects = Vec::with_capacity(p.objects.len());
  let mut byte_off = 0usize;
  let mut obj_idx = 0usize;

  for mut run in std::mem::take(&mut p.runs) {
    let end = byte_off.saturating_add(run.len).min(p.text.len());
    let slice = &p.text[byte_off..end];
    let obj_count = slice.chars().filter(|c| *c == wordcraft_doc::para::OBJ).count();
    if run.props.ins.is_some() {
      obj_idx = obj_idx.saturating_add(obj_count);
    } else {
      new_text.push_str(slice);
      for _ in 0..obj_count {
        if let Some(obj) = p.objects.get(obj_idx) {
          new_objects.push(obj.clone());
        }
        obj_idx = obj_idx.saturating_add(1);
      }
      revert_char_props(&mut run.props);
      if !slice.is_empty() {
        run.len = slice.len();
        new_runs.push(run);
      }
    }
    byte_off = end;
  }

  p.text = new_text;
  p.runs = new_runs;
  p.objects = new_objects;
  p.normalize();
  p.reconcile_objects();
  p.touch();
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::sync::Arc;

  use craft_wordmodel::connector::ShapeExtra;
  use craft_wordmodel::fill::{Fill, Gradient, GradientKind};
  use craft_wordmodel::freeform::{FreePath, Freeform};
  use craft_wordmodel::graphic::{Graphic, GraphicItem, GraphicKind};
  use craft_wordmodel::line_dash::LineDash;
  use craft_wordmodel::numbering::{AbstractNum, Level, Num};
  use craft_wordmodel::para::{InlineObject, NoteKind, Paragraph, ShapeKind};
  use craft_wordmodel::props::{CharProps, NumChange, ParaProps, PropChange, Rgb};
  use craft_wordmodel::section::{Columns, HeaderSet, NumFormat, SectionProps, SectionStart};
  use craft_wordmodel::styles::{Style, StyleKind};
  use craft_wordmodel::table::{Cell, Row, Table};
  use craft_wordmodel::wordart::GradStop;
  use craft_wordmodel::{Block, Comment, Part, PartKind, Revision, RevisionKind, para_block};

  fn minimal_png() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([0x1F, 0x6F, 0xEB, 0xFF]));
    let mut buf = Vec::new();
    let dyn_img = image::DynamicImage::ImageRgba8(img);
    dyn_img
      .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
      .unwrap();
    buf
  }

  fn attach_passive_odttf(doc: &mut craft_wordmodel::Document, table_family: &str, payload: &[u8]) {
    let part_path = "word/fonts/00112233.odttf".to_owned();
    doc.passthrough.insert(part_path.clone(), Arc::new(payload.to_vec()));
    let font_table = format!(
      r#"<w:fonts xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:font w:name="{table_family}"><w:embedRegular r:id="rId1" w:fontKey="{{00112233-4455-6677-8899-AABBCCDDEEFF}}" w:subsetted="1"/></w:font></w:fonts>"#
    );
    doc
      .passthrough
      .insert("word/fontTable.xml".to_owned(), Arc::new(font_table.into_bytes()));
    let manifest = format!(
      "P\tword/fontTable.xml\tapplication/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml\nR\tword/fontTable.xml\trId1\tfont\t{part_path}\tI\nP\t{part_path}\tapplication/vnd.openxmlformats-officedocument.obfuscatedFont\n"
    );
    doc.passthrough.insert(
      "__wordcraft_embedded_parts__".to_owned(),
      Arc::new(manifest.into_bytes()),
    );
  }

  fn complex_multipage_document(unknown_family: &str) -> craft_wordmodel::Document {
    let mut doc = craft_wordmodel::Document::default();
    doc.core.title = "Complex Multi-Page Fixture".to_owned();
    doc.core.creator = "Myoxus Test".to_owned();

    doc
      .media
      .insert("word/media/image1.png".to_owned(), Arc::new(minimal_png()));

    doc.parts.insert(
      1,
      Part {
        kind: PartKind::Header,
        blocks: vec![para_block(Paragraph::with_text("Header Banner", CharProps::default()))],
        ..Default::default()
      },
    );
    doc.parts.insert(
      2,
      Part {
        kind: PartKind::Footer,
        blocks: vec![para_block(Paragraph::with_text(
          "Confidential Footer",
          CharProps::default(),
        ))],
        ..Default::default()
      },
    );
    doc.parts.insert(
      3,
      Part {
        kind: PartKind::Footnote,
        blocks: vec![para_block(Paragraph::with_text(
          "Footnote detail body.",
          CharProps::default(),
        ))],
        ..Default::default()
      },
    );
    doc.parts.insert(
      4,
      Part {
        kind: PartKind::Comment,
        blocks: vec![para_block(Paragraph::with_text(
          "Reviewer comment balloon.",
          CharProps::default(),
        ))],
        ..Default::default()
      },
    );
    doc.comments.insert(
      1,
      Comment {
        author: "Reviewer".to_owned(),
        initials: "R".to_owned(),
        date: "2026-12-30T10:00:00Z".to_owned(),
        part: 4,
        ..Default::default()
      },
    );

    let h1 = Style {
      id: "Heading1".to_owned(),
      name: "Heading 1".to_owned(),
      kind: StyleKind::Paragraph,
      para: ParaProps {
        outline_level: Some(0),
        ..Default::default()
      },
      chr: CharProps {
        size: Some(18.0),
        bold: Some(true),
        ..Default::default()
      },
      ..Default::default()
    };
    Arc::make_mut(&mut doc.styles).upsert(h1);

    let mut abs = AbstractNum {
      id: 1,
      ..Default::default()
    };
    abs.levels.push(Level {
      format: NumFormat::Decimal,
      text: "%1.".to_owned(),
      ..Default::default()
    });
    Arc::make_mut(&mut doc.numbering).abstracts.push(abs);
    Arc::make_mut(&mut doc.numbering).nums.push(Num {
      id: 1,
      abstract_id: 1,
      ..Default::default()
    });

    doc
      .revisions
      .push(Revision::new(RevisionKind::Insert, "Alice", "2026-12-30T11:00:00Z"));
    doc
      .revisions
      .push(Revision::new(RevisionKind::Delete, "Bob", "2026-12-30T11:05:00Z"));

    let h1_p = Paragraph::with_text("Section One Overview", CharProps::default()).styled("Heading1");
    let mut custom_p = Paragraph::with_text(
      "Fallback server font sample text. ",
      CharProps {
        font: Some(unknown_family.to_owned()),
        size: Some(12.0),
        ..Default::default()
      },
    );
    custom_p
      .insert_text(
        custom_p.text.len(),
        "InsertedClause ",
        &CharProps {
          ins: Some(0),
          ..Default::default()
        },
      )
      .unwrap();
    custom_p
      .insert_text(
        custom_p.text.len(),
        "DeletedClause ",
        &CharProps {
          del: Some(1),
          ..Default::default()
        },
      )
      .unwrap();
    custom_p
      .insert_object(
        custom_p.text.len(),
        InlineObject::NoteRef {
          kind: NoteKind::Footnote,
          id: 1,
          custom: String::new(),
        },
        &CharProps::default(),
      )
      .unwrap();
    custom_p
      .insert_object(0, InlineObject::CommentStart { id: 1 }, &CharProps::default())
      .unwrap();
    custom_p
      .insert_object(
        custom_p.text.len(),
        InlineObject::CommentEnd { id: 1 },
        &CharProps::default(),
      )
      .unwrap();
    custom_p
      .insert_object(
        custom_p.text.len(),
        InlineObject::Image {
          media: "word/media/image1.png".to_owned(),
          w: 72.0,
          h: 48.0,
          alt: "Sample PNG".to_owned(),
          float: Default::default(),
          crop: [0.0; 4],
          fx: Default::default(),
          ole: None,
        },
        &CharProps::default(),
      )
      .unwrap();

    let table = Table {
      grid: vec![200.0, 200.0],
      rows: vec![Row {
        cells: vec![Cell::with_text("Col A1"), Cell::with_text("Col B1")],
        ..Default::default()
      }],
      ..Default::default()
    };

    let mut sec1_end = Paragraph::with_text("End of section one.", CharProps::default());
    sec1_end.section = Some(Box::new(SectionProps {
      headers: HeaderSet {
        default: Some(1),
        ..Default::default()
      },
      footers: HeaderSet {
        default: Some(2),
        ..Default::default()
      },
      ..Default::default()
    }));

    let h2_p = Paragraph::with_text("Section Two Columns", CharProps::default()).styled("Heading1");
    let col_body = Paragraph::with_text(
      "Two-column content block repeated cleanly to verify multi-page layout and outline targets. "
        .repeat(6)
        .as_str(),
      CharProps::default(),
    );

    doc.last_section = SectionProps {
      start: SectionStart::NextPage,
      columns: Columns {
        count: 2,
        space: 18.0,
        ..Default::default()
      },
      headers: HeaderSet {
        default: Some(1),
        ..Default::default()
      },
      footers: HeaderSet {
        default: Some(2),
        ..Default::default()
      },
      ..Default::default()
    };

    doc.body = vec![
      para_block(h1_p),
      para_block(custom_p),
      Arc::new(Block::Table(table)),
      para_block(sec1_end),
      para_block(h2_p),
      para_block(col_body),
    ];

    // Passive .odttf payload in passthrough: must NEVER be parsed or loaded by layout/render/PDF!
    attach_passive_odttf(
      &mut doc,
      unknown_family,
      include_bytes!("../../../../static/fonts/ibm-plex-mono-regular.ttf"),
    );
    doc
  }

  #[test]
  fn isolated_server_font_db_never_scans_os_fonts() {
    let isolated = FontDb::new_server_only();
    assert!(
      isolated.families().is_empty(),
      "fresh server-only FontDb must contain zero OS-scanned fonts: {:?}",
      isolated.families()
    );
    ensure_baseline_server_fonts();
    // Only central server families should exist; never OS or embedded .odttf families.
    let fams = FontDb::global().families();
    assert!(fams.iter().any(|f| f.eq_ignore_ascii_case("Inter")));
    assert!(fams.iter().any(|f| f.eq_ignore_ascii_case("Source Sans 3")));
    assert!(!fams.iter().any(|f| f.eq_ignore_ascii_case("IBM Plex Mono")));
  }

  #[test]
  fn complex_multipage_docx_uses_central_server_fonts_renders_png_and_exports_selectable_pdf() {
    let unknown_family = "ExternalSubsetNeverLoaded";
    let doc = complex_multipage_document(unknown_family);

    let metrics = inspect_layout_metrics(&doc, TextDocMarkupViewMode::NoMarkup, false)
      .expect("complex multi-page doc must lay out cleanly via central server font fallback");
    assert!(
      metrics.page_count >= 2,
      "expected >=2 pages, got {}",
      metrics.page_count
    );
    assert_eq!(metrics.pages.len(), metrics.page_count);
    assert_eq!(metrics.pages[0].markup_width_pt, 0.0);
    assert!(
      metrics
        .outline
        .iter()
        .any(|o| o.title.contains("Section One Overview") && o.page_index == 0),
      "outline missing page 0 heading: {:?}",
      metrics.outline
    );
    assert!(
      metrics
        .outline
        .iter()
        .any(|o| o.title.contains("Section Two Columns") && o.page_index >= 1),
      "outline missing page >=1 heading: {:?}",
      metrics.outline
    );

    // Embedded .odttf must never be loaded into FontDb::global().
    assert!(!FontDb::global().has_family(unknown_family));
    assert!(!FontDb::global().has_family("IBM Plex Mono"));

    let png0 = render_page_png(&doc, 0, &TextDocPreviewOptions::default()).expect("render page 0");
    assert_eq!(&png0.png_bytes[..8], b"\x89PNG\r\n\x1a\n");
    assert!(png0.width_px > 500 && png0.height_px > 500);
    let img0 = image::load_from_memory(&png0.png_bytes).unwrap().to_rgba8();
    assert!(
      img0.pixels().any(|p| p.0[0] < 245 || p.0[1] < 245 || p.0[2] < 245),
      "rendered PNG must contain non-white painted content"
    );

    let comment_metrics = inspect_layout_metrics(&doc, TextDocMarkupViewMode::NoMarkup, true).unwrap();
    assert!(
      comment_metrics.pages[0].markup_width_pt > 0.0,
      "show_comments=true should reserve markup balloon strip"
    );

    for (mode, show_comments) in [
      (TextDocMarkupViewMode::AllMarkup, true),
      (TextDocMarkupViewMode::SimpleMarkup, false),
      (TextDocMarkupViewMode::NoMarkup, false),
      (TextDocMarkupViewMode::Original, false),
    ] {
      let pdf = export_pdf_bytes(
        &doc,
        &TextDocPdfOptions {
          markup_mode: mode,
          show_comments,
          title: Some("WordCraft Export".to_owned()),
          ..Default::default()
        },
      )
      .expect("export PDF");
      assert!(pdf.starts_with(b"%PDF-"));
      // Verify PDF embeds central server font(s) as selectable text, never the passive .odttf.
      assert!(
        pdf.windows(b"/FontFile2".len()).any(|w| w == b"/FontFile2")
          || pdf.windows(b"/FontFile3".len()).any(|w| w == b"/FontFile3")
      );
      let raw_pdf = String::from_utf8_lossy(&pdf);
      assert!(!raw_pdf.contains(unknown_family));
      assert!(!raw_pdf.contains("IBMPlexMono"));

      let extracted = pdf_extract::extract_text_from_mem(&pdf).expect("extract selectable PDF text");
      match mode {
        TextDocMarkupViewMode::Original => {
          assert!(
            extracted.contains("DeletedClause"),
            "Original view must preserve deleted text: {extracted}"
          );
          assert!(
            !extracted.contains("InsertedClause"),
            "Original view must revert inserted text: {extracted}"
          );
        }
        TextDocMarkupViewMode::NoMarkup | TextDocMarkupViewMode::SimpleMarkup => {
          assert!(
            extracted.contains("InsertedClause"),
            "{mode:?} must keep inserted text: {extracted}"
          );
          assert!(
            !extracted.contains("DeletedClause"),
            "{mode:?} must omit deleted text: {extracted}"
          );
        }
        TextDocMarkupViewMode::AllMarkup => {
          assert!(
            extracted.contains("InsertedClause"),
            "AllMarkup must keep inserted text: {extracted}"
          );
          assert!(
            extracted.contains("DeletedClause"),
            "AllMarkup must show deleted text: {extracted}"
          );
        }
      }
    }

    assert!(!FontDb::global().has_family(unknown_family));
    assert!(!FontDb::global().has_family("IBM Plex Mono"));
  }

  #[test]
  fn hostile_dos_and_untouched_malformed_odttf_caps_fail_closed() {
    let mut base_doc = craft_wordmodel::Document::default();
    base_doc.body = vec![para_block(Paragraph::with_text("Hello", CharProps::default()))];

    // 1. DPI / Pixel / PageIndex fail-closed caps
    assert!(matches!(
      render_page_png(
        &base_doc,
        0,
        &TextDocPreviewOptions {
          dpi: 600.0,
          ..Default::default()
        }
      ),
      Err(TextDocLayoutError::DpiOutOfRange { .. })
    ));
    assert!(matches!(
      render_page_png(
        &base_doc,
        0,
        &TextDocPreviewOptions {
          dpi: f32::NAN,
          ..Default::default()
        }
      ),
      Err(TextDocLayoutError::DpiOutOfRange { .. })
    ));
    assert!(matches!(
      render_page_png(&base_doc, 99, &TextDocPreviewOptions::default()),
      Err(TextDocLayoutError::PageOutOfBounds { .. })
    ));

    let mut big_page_doc = base_doc.clone();
    big_page_doc.last_section.page_w = MAX_PAGE_SIDE_PT;
    big_page_doc.last_section.page_h = MAX_PAGE_SIDE_PT;
    assert!(matches!(
      render_page_png(
        &big_page_doc,
        0,
        &TextDocPreviewOptions {
          dpi: MAX_PREVIEW_DPI,
          ..Default::default()
        }
      ),
      Err(TextDocLayoutError::PixelBudgetExceeded { .. })
    ));

    // 2. Hostile page dimensions fail closed
    let mut absurd_page_doc = base_doc.clone();
    absurd_page_doc.last_section.page_w = 10_000.0;
    assert!(matches!(
      inspect_layout_metrics(&absurd_page_doc, TextDocMarkupViewMode::NoMarkup, false),
      Err(TextDocLayoutError::PageSizeOutOfBounds { .. })
    ));

    let mut zero_span_doc = base_doc.clone();
    zero_span_doc.last_section.margin_top = 400.0;
    zero_span_doc.last_section.margin_bottom = 400.0;
    assert!(matches!(
      inspect_layout_metrics(&zero_span_doc, TextDocMarkupViewMode::NoMarkup, false),
      Err(TextDocLayoutError::PageSizeOutOfBounds { .. })
    ));

    // 3. Hostile curve segment count fails closed
    let mut curve_bomb = base_doc.clone();
    let mut p = Paragraph::new();
    p.insert_object(
      0,
      InlineObject::Shape {
        kind: ShapeKind::Freeform,
        w: 100.0,
        h: 100.0,
        fill: None,
        stroke: Some(Rgb::BLACK),
        stroke_width: 1.0,
        float: Default::default(),
        story: None,
        freeform: Some(Arc::new(Freeform {
          w: 100.0,
          h: 100.0,
          paths: vec![FreePath {
            pts: vec![[0.0, 0.0]; MAX_CURVE_SEGMENTS_PER_OBJECT + 1],
            closed: false,
          }],
          alpha: 1.0,
          ink: None,
          order: None,
        })),
        effects: Default::default(),
        extra: Default::default(),
      },
      &CharProps::default(),
    )
    .unwrap();
    curve_bomb.body = vec![para_block(p)];
    assert!(matches!(
      inspect_layout_metrics(&curve_bomb, TextDocMarkupViewMode::NoMarkup, false),
      Err(TextDocLayoutError::GeometryCapExceeded(_))
    ));

    // 4. Page cap & work/time budget enforcement
    let mut multi_page = craft_wordmodel::Document::default();
    multi_page.body = (0..10)
      .map(|i| {
        let mut para = Paragraph::with_text(&format!("Page {i}"), CharProps::default());
        para.props.page_break_before = Some(i > 0);
        para_block(para)
      })
      .collect();
    assert!(matches!(
      inspect_layout_metrics_with_budgets(
        &multi_page,
        TextDocMarkupViewMode::NoMarkup,
        false,
        LayoutBudgets {
          max_pages: 3,
          ..LayoutBudgets::default()
        }
      ),
      Err(TextDocLayoutError::PageCapExceeded { pages, max_pages: 3 }) if pages <= 4
    ));

    // Adversarial 20,000-page-break paragraph aborts early inside wordcraft_layout rather than paginating 20k pages.
    let mut break_bomb = craft_wordmodel::Document::default();
    let bomb_text = "\u{000C}".repeat(20_000);
    break_bomb.body = vec![para_block(Paragraph::with_text(&bomb_text, CharProps::default()))];
    let started = Instant::now();
    let bomb_err = inspect_layout_metrics_with_budgets(
      &break_bomb,
      TextDocMarkupViewMode::NoMarkup,
      false,
      LayoutBudgets {
        max_pages: 32,
        ..LayoutBudgets::default()
      },
    );
    let bomb_elapsed = started.elapsed();
    assert!(
      matches!(bomb_err, Err(TextDocLayoutError::PageCapExceeded { pages, max_pages: 32 }) if pages <= 33),
      "expected early in-layout abort at <=33 pages, got {bomb_err:?}"
    );
    assert!(
      bomb_elapsed.as_secs_f32() < 1.0,
      "20k page-break bomb took too long ({bomb_elapsed:?}); did not abort inside layout"
    );
    assert!(matches!(
      inspect_layout_metrics_with_budgets(
        &multi_page,
        TextDocMarkupViewMode::NoMarkup,
        false,
        LayoutBudgets {
          max_work_units: 2,
          ..LayoutBudgets::default()
        }
      ),
      Err(TextDocLayoutError::WorkBudgetExceeded { .. })
    ));
    assert!(matches!(
      inspect_layout_metrics_with_budgets(
        &multi_page,
        TextDocMarkupViewMode::NoMarkup,
        false,
        LayoutBudgets {
          max_time_ms: 0,
          ..LayoutBudgets::default()
        }
      ),
      Err(TextDocLayoutError::TimeBudgetExceeded { .. })
    ));

    // 5. Hostile / garbage .odttf bytes in passthrough are completely ignored (never parsed)
    // and preserved verbatim in passthrough.
    let mut untouched_doc = base_doc;
    let hostile_bytes = b"wOF2-HOSTILE-GARBAGE-NEVER-PARSED";
    attach_passive_odttf(&mut untouched_doc, "HostilePassiveFont", hostile_bytes);
    let metrics = inspect_layout_metrics(&untouched_doc, TextDocMarkupViewMode::NoMarkup, false)
      .expect("passive .odttf bytes must be ignored without parsing");
    assert_eq!(metrics.page_count, 1);
    assert_eq!(
      untouched_doc
        .passthrough
        .get("word/fonts/00112233.odttf")
        .map(|b| b.as_slice()),
      Some(hostile_bytes.as_slice())
    );

    // 6. Custom LineDash, empty FreePath flood, Fill::Gradient stops, and GraphicItem::Shape stroke caps
    let mut dash_bomb = craft_wordmodel::Document::default();
    let mut dash_p = Paragraph::new();
    dash_p
      .insert_object(
        0,
        InlineObject::Shape {
          kind: ShapeKind::Rectangle,
          w: 100.0,
          h: 50.0,
          fill: None,
          stroke: Some(Rgb::BLACK),
          stroke_width: 1.0,
          float: Default::default(),
          story: None,
          freeform: None,
          effects: Default::default(),
          extra: ShapeExtra {
            dash: LineDash::Custom(vec![(100_000, 100_000); MAX_DASH_ELEMENTS + 1]),
            ..Default::default()
          },
        },
        &CharProps::default(),
      )
      .unwrap();
    dash_bomb.body = vec![para_block(dash_p)];
    assert!(matches!(
      inspect_layout_metrics(&dash_bomb, TextDocMarkupViewMode::NoMarkup, false),
      Err(TextDocLayoutError::GeometryCapExceeded(_))
    ));

    let mut empty_paths_bomb = craft_wordmodel::Document::default();
    let mut paths_p = Paragraph::new();
    paths_p
      .insert_object(
        0,
        InlineObject::Shape {
          kind: ShapeKind::Freeform,
          w: 100.0,
          h: 100.0,
          fill: None,
          stroke: Some(Rgb::BLACK),
          stroke_width: 1.0,
          float: Default::default(),
          story: None,
          freeform: Some(Arc::new(Freeform {
            w: 100.0,
            h: 100.0,
            paths: vec![
              FreePath {
                pts: Vec::new(),
                closed: false,
              };
              MAX_FREEFORM_PATHS_PER_OBJECT + 1
            ],
            alpha: 1.0,
            ink: None,
            order: None,
          })),
          effects: Default::default(),
          extra: Default::default(),
        },
        &CharProps::default(),
      )
      .unwrap();
    empty_paths_bomb.body = vec![para_block(paths_p)];
    assert!(matches!(
      inspect_layout_metrics(&empty_paths_bomb, TextDocMarkupViewMode::NoMarkup, false),
      Err(TextDocLayoutError::GeometryCapExceeded(_))
    ));

    let mut grad_bomb = craft_wordmodel::Document::default();
    let mut grad_p = Paragraph::new();
    grad_p
      .insert_object(
        0,
        InlineObject::Shape {
          kind: ShapeKind::Rectangle,
          w: 100.0,
          h: 100.0,
          fill: Some(Fill::Gradient(Arc::new(Gradient {
            stops: vec![
              GradStop {
                pos: 0.0,
                color: Rgb::BLACK,
                transparency: 0.0,
              };
              MAX_GRADIENT_STOPS + 1
            ],
            kind: GradientKind::Linear {
              angle: 0.0,
              scaled: false,
            },
            tile: None,
            rot_with_shape: false,
            flip: Default::default(),
          }))),
          stroke: None,
          stroke_width: 0.0,
          float: Default::default(),
          story: None,
          freeform: None,
          effects: Default::default(),
          extra: Default::default(),
        },
        &CharProps::default(),
      )
      .unwrap();
    grad_bomb.body = vec![para_block(grad_p)];
    assert!(matches!(
      inspect_layout_metrics(&grad_bomb, TextDocMarkupViewMode::NoMarkup, false),
      Err(TextDocLayoutError::GeometryCapExceeded(_))
    ));

    let mut graphic_shape_bomb = craft_wordmodel::Document::default();
    let mut g_p = Paragraph::new();
    g_p
      .insert_object(
        0,
        InlineObject::Graphic {
          w: 100.0,
          h: 100.0,
          alt: String::new(),
          float: Default::default(),
          graphic: Arc::new(Graphic {
            kind: GraphicKind::Chart,
            items: vec![GraphicItem::Shape {
              rect: [0.0, 0.0, 50.0, 50.0],
              kind: ShapeKind::Rectangle,
              fill: Some(Rgb::BLACK),
              stroke: Some(Rgb::BLACK),
              stroke_width: 99_999.0,
              alpha: 1.0,
            }],
            ..Default::default()
          }),
        },
        &CharProps::default(),
      )
      .unwrap();
    graphic_shape_bomb.body = vec![para_block(g_p)];
    assert!(matches!(
      inspect_layout_metrics(&graphic_shape_bomb, TextDocMarkupViewMode::NoMarkup, false),
      Err(TextDocLayoutError::GeometryCapExceeded(_))
    ));
  }

  #[test]
  fn original_view_reverts_style_changes_num_change_and_merges_inserted_paragraphs() {
    let mut doc = craft_wordmodel::Document::default();
    doc
      .revisions
      .push(Revision::new(RevisionKind::Insert, "Alice", "2026-12-30T11:00:00Z"));

    // Style with both para_change and chr_change: Original should revert to change.old.
    let custom_style = Style {
      id: "CustomBody".to_owned(),
      name: "Custom Body".to_owned(),
      kind: StyleKind::Paragraph,
      based_on: Some("Normal".to_owned()),
      para: ParaProps {
        space_after: Some(24.0),
        ..Default::default()
      },
      chr: CharProps {
        size: Some(18.0),
        ..Default::default()
      },
      para_change: PropChange::boxed(
        0,
        ParaProps {
          space_after: Some(0.0),
          ..Default::default()
        },
      ),
      chr_change: PropChange::boxed(
        0,
        CharProps {
          size: Some(10.0),
          ..Default::default()
        },
      ),
      ..Default::default()
    };
    Arc::make_mut(&mut doc.styles).upsert(custom_style);

    let mut p0 = Paragraph::with_text("AlphaSplit ", CharProps::default()).styled("CustomBody");
    p0.mark.ins = Some(0);
    p0.props.num_change = Some(Box::new(NumChange {
      rev: 0,
      original: "1.".to_owned(),
    }));
    let mut p1 = Paragraph::with_text(
      "InsertedMiddle",
      CharProps {
        ins: Some(0),
        ..Default::default()
      },
    );
    p1.mark.ins = Some(0);
    let p2 = Paragraph::with_text("OmegaMerged", CharProps::default()).styled("CustomBody");
    doc.body = vec![para_block(p0), para_block(p1), para_block(p2)];

    let (reverted_wd, _) = prepare_and_layout(&doc, TextDocMarkupViewMode::Original, false, LayoutBudgets::default())
      .expect("Original layout must succeed");

    // Style changes reverted & cleared
    let st = reverted_wd.styles.get("CustomBody").expect("CustomBody style present");
    assert!(st.para_change.is_none());
    assert!(st.chr_change.is_none());
    assert_eq!(st.para.space_after, Some(0.0));
    assert_eq!(st.chr.size, Some(10.0));

    // Inserted paragraph breaks merged back with zero blank lines & num_change cleared
    assert_eq!(
      reverted_wd.body.len(),
      1,
      "inserted paragraph breaks should merge into 1 paragraph"
    );
    let merged = reverted_wd.body[0].as_para().expect("merged paragraph");
    assert_eq!(merged.text, "AlphaSplit OmegaMerged");
    assert!(merged.props.num_change.is_none());
    assert!(merged.mark.ins.is_none());

    // PDF text check: Original joins without InsertedMiddle; NoMarkup preserves InsertedMiddle.
    let orig_pdf = export_pdf_bytes(
      &doc,
      &TextDocPdfOptions {
        markup_mode: TextDocMarkupViewMode::Original,
        ..Default::default()
      },
    )
    .unwrap();
    let orig_text = pdf_extract::extract_text_from_mem(&orig_pdf).unwrap();
    assert!(
      orig_text.contains("AlphaSplit OmegaMerged"),
      "Original PDF text: {orig_text}"
    );
    assert!(
      !orig_text.contains("InsertedMiddle"),
      "Original PDF must omit inserted para: {orig_text}"
    );

    let nomark_pdf = export_pdf_bytes(
      &doc,
      &TextDocPdfOptions {
        markup_mode: TextDocMarkupViewMode::NoMarkup,
        ..Default::default()
      },
    )
    .unwrap();
    let nomark_text = pdf_extract::extract_text_from_mem(&nomark_pdf).unwrap();
    assert!(
      nomark_text.contains("InsertedMiddle"),
      "NoMarkup PDF must include inserted para: {nomark_text}"
    );
  }
}
