// SPDX-License-Identifier: AGPL-3.0-or-later
//! Compact, structured, theme-independent Page preview excerpts.
//!
//! Translates a bounded [`PublicDocIr`] plus any resolved image assets into a
//! small JSON-serializable tree that native web/desktop UI cards render
//! directly with the server-owned theme CSS variables and web fonts.
//!
//! Ordinary text, headings, lists, callouts, quotes, code blocks and tables
//! require zero font loading, zero glyph shaping and zero SVG/PNG rendering.
//! Only embedded raster/SVG images and Mermaid diagrams invoke media
//! normalization, producing bounded data URIs with explicit pixel dimensions so
//! card grids never incur N+1 asset requests or layout shifts.

use std::collections::HashMap;
use std::io::Cursor;

use base64::Engine as _;
use image::ImageFormat;
use myoxus_mermaid_render::{MermaidPreviewTheme, MermanSvgRenderer};
use serde::{Deserialize, Serialize};

use crate::ir::{CalloutAppearance, TableAppearance, TableDensity};
use crate::preview::{PreparedPreviewContext, PreviewAsset, PreviewAssetKind, PreviewPolicy, PreviewRenderError};
use crate::{Block, InlineText, PublicDocIr, PublicListKind, RenderDiagnostic};

pub const PREVIEW_EXCERPT_VERSION: &str = "myoxus-page-excerpt-v3";

const MAX_THUMBNAIL_WIDTH: u32 = 600;
const MAX_THUMBNAIL_HEIGHT: u32 = 360;
const MAX_CODE_PREVIEW_LINES: usize = 5;
const MAX_CODE_LINE_CHARS: usize = 160;
const JPEG_THUMBNAIL_QUALITY: u8 = 82;

fn is_false(value: &bool) -> bool {
  !*value
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewExcerptDocument {
  pub title: String,
  pub blocks: Vec<PreviewExcerptBlock>,
  pub partial: bool,
  pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewExcerptSpan {
  pub text: String,
  #[serde(default, skip_serializing_if = "is_false")]
  pub bold: bool,
  #[serde(default, skip_serializing_if = "is_false")]
  pub italic: bool,
  #[serde(default, skip_serializing_if = "is_false")]
  pub strike: bool,
  #[serde(default, skip_serializing_if = "is_false")]
  pub code: bool,
  #[serde(default, skip_serializing_if = "is_false")]
  pub link: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewExcerptListItem {
  pub text: Vec<PreviewExcerptSpan>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub checked: Option<bool>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub children: Vec<PreviewExcerptBlock>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PreviewExcerptBlock {
  Paragraph {
    text: Vec<PreviewExcerptSpan>,
  },
  Heading {
    level: u8,
    text: Vec<PreviewExcerptSpan>,
  },
  Quote {
    text: Vec<PreviewExcerptSpan>,
  },
  Callout {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    text: Vec<PreviewExcerptSpan>,
    appearance: CalloutAppearance,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    children: Vec<PreviewExcerptBlock>,
  },
  Footnote {
    label: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    children: Vec<PreviewExcerptBlock>,
  },
  List {
    list_kind: PublicListKind,
    items: Vec<PreviewExcerptListItem>,
  },
  Code {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    language: Option<String>,
    lines: Vec<String>,
  },
  Table {
    rows: Vec<Vec<Vec<PreviewExcerptSpan>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    header_rows: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    appearance: Option<TableAppearance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    density: Option<TableDensity>,
  },
  Divider,
  Toc {
    title: String,
  },
  Bookmark {
    label: String,
  },
  Image {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    data_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    height: Option<u32>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    alt: String,
  },
  Mermaid {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    caption: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    data_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dark_data_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    height: Option<u32>,
    #[serde(default, skip_serializing_if = "is_false")]
    simplified: bool,
  },
  Embed {
    #[serde(rename = "embedKind")]
    embed_kind: PreviewEmbedKind,
  },
  Placeholder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PreviewEmbedKind {
  CalcTable,
  Database,
}

/// Returns `true` when building the structured excerpt requires a font-backed
/// [`PreparedPreviewContext`] (only for embedded SVG images or Mermaid diagrams).
pub fn excerpt_requires_svg_context(ir: &PublicDocIr, assets: &[PreviewAsset]) -> bool {
  if assets.iter().any(|asset| asset.kind == PreviewAssetKind::Svg) {
    return true;
  }
  blocks_contain_mermaid(&ir.document.blocks)
}

fn blocks_contain_mermaid(blocks: &[Block]) -> bool {
  blocks.iter().any(|block| match block {
    Block::Mermaid { .. } => true,
    Block::Callout { children, .. } | Block::FootnoteDefinition { children, .. } => blocks_contain_mermaid(children),
    Block::List { list, .. } => list.items.iter().any(|item| blocks_contain_mermaid(&item.children)),
    _ => false,
  })
}

/// Build a compact, sanitized, theme-independent structured preview excerpt.
///
/// `light_svg_context` / `dark_svg_context` are only consulted when
/// `excerpt_requires_svg_context` is true (an embedded SVG image or Mermaid
/// block); text-only and raster-image Pages never load fonts or touch `usvg`.
pub fn build_preview_excerpt(
  ir: &PublicDocIr,
  assets: &[PreviewAsset],
  light_svg_context: Option<&PreparedPreviewContext>,
  dark_svg_context: Option<&PreparedPreviewContext>,
  policy: &PreviewPolicy,
) -> Result<PreviewExcerptDocument, PreviewRenderError> {
  if !ir.document.public_mode.eq_ignore_ascii_case("page") {
    return Err(PreviewRenderError::UnsupportedMode);
  }
  let asset_map = assets
    .iter()
    .map(|asset| (asset.source.as_str(), asset))
    .collect::<HashMap<_, _>>();
  let mut diagnostics = ir.diagnostics.clone();

  let mut source_blocks = ir.document.blocks.as_slice();
  // The card already displays the document title. Omit an identical opening
  // heading so the excerpt starts directly with meaningful body content.
  if let Some(Block::Heading { text, .. }) = source_blocks.first() {
    let heading: String = text.iter().map(|part| part.text.as_str()).collect();
    if heading.trim() == ir.document.title.trim() {
      source_blocks = &source_blocks[1..];
    }
  }

  let mut out_blocks = if source_blocks.is_empty() {
    if ir.document.title.trim().is_empty() {
      Vec::new()
    } else {
      vec![PreviewExcerptBlock::Heading {
        level: 1,
        text: vec![PreviewExcerptSpan {
          text: ir.document.title.trim().to_string(),
          bold: false,
          italic: false,
          strike: false,
          code: false,
          link: false,
        }],
      }]
    }
  } else {
    convert_blocks(
      source_blocks,
      &asset_map,
      light_svg_context,
      dark_svg_context,
      policy,
      &mut diagnostics,
    )
  };

  // Avoid leaking trailing redundant dividers at the very end of an excerpt.
  while matches!(out_blocks.last(), Some(PreviewExcerptBlock::Divider)) {
    out_blocks.pop();
  }

  let truncated = diagnostics.iter().any(|diagnostic| {
    matches!(
      diagnostic.code.as_str(),
      "preview_viewport_truncated"
        | "preview_excerpt_truncated"
        | "preview_table_truncated"
        | "preview_depth_limit"
        | "preview_visual_limit"
        | "preview_text_truncated"
    )
  });
  let partial = !diagnostics.is_empty();

  Ok(PreviewExcerptDocument {
    title: ir.document.title.clone(),
    blocks: out_blocks,
    partial,
    truncated,
  })
}

fn convert_blocks(
  blocks: &[Block],
  assets: &HashMap<&str, &PreviewAsset>,
  light_svg_context: Option<&PreparedPreviewContext>,
  dark_svg_context: Option<&PreparedPreviewContext>,
  policy: &PreviewPolicy,
  diagnostics: &mut Vec<RenderDiagnostic>,
) -> Vec<PreviewExcerptBlock> {
  let mut out = Vec::with_capacity(blocks.len());
  for block in blocks {
    match block {
      Block::Paragraph { text, .. } => {
        let spans = convert_spans(text);
        if !spans.is_empty() {
          out.push(PreviewExcerptBlock::Paragraph { text: spans });
        }
      }
      Block::Heading { level, text, .. } => {
        let spans = convert_spans(text);
        if !spans.is_empty() {
          out.push(PreviewExcerptBlock::Heading {
            level: (*level).clamp(1, 6),
            text: spans,
          });
        }
      }
      Block::Quote { text, .. } => {
        let spans = convert_spans(text);
        if !spans.is_empty() {
          out.push(PreviewExcerptBlock::Quote { text: spans });
        }
      }
      Block::Callout {
        title,
        text,
        appearance,
        children,
        ..
      } => {
        let spans = convert_spans(text);
        let child_blocks = convert_blocks(
          children,
          assets,
          light_svg_context,
          dark_svg_context,
          policy,
          diagnostics,
        );
        let title = title.as_ref().map(|t| {
          if t.trim().is_empty() {
            "Note".to_string()
          } else {
            t.clone()
          }
        });
        if title.is_some() || !spans.is_empty() || !child_blocks.is_empty() {
          out.push(PreviewExcerptBlock::Callout {
            title,
            text: spans,
            appearance: *appearance,
            children: child_blocks,
          });
        }
      }
      Block::FootnoteDefinition {
        placement,
        number_style,
        number,
        children,
        ..
      } => {
        let label = crate::ir::local_note_name_styled(*placement, *number, *number_style, "en");
        let child_blocks = convert_blocks(
          children,
          assets,
          light_svg_context,
          dark_svg_context,
          policy,
          diagnostics,
        );
        out.push(PreviewExcerptBlock::Footnote {
          label,
          children: child_blocks,
        });
      }
      Block::List { list, .. } => {
        let items = list
          .items
          .iter()
          .map(|item| PreviewExcerptListItem {
            text: convert_spans(&item.text),
            checked: item.todo_checked,
            children: convert_blocks(
              &item.children,
              assets,
              light_svg_context,
              dark_svg_context,
              policy,
              diagnostics,
            ),
          })
          .filter(|item| !item.text.is_empty() || !item.children.is_empty())
          .collect::<Vec<_>>();
        if !items.is_empty() {
          out.push(PreviewExcerptBlock::List {
            list_kind: list.kind,
            items,
          });
        }
      }
      Block::Code { language, text, .. } => {
        let lines = text
          .lines()
          .take(MAX_CODE_PREVIEW_LINES)
          .map(|line| truncate_chars(line, MAX_CODE_LINE_CHARS))
          .collect::<Vec<_>>();
        out.push(PreviewExcerptBlock::Code {
          language: language.clone(),
          lines,
        });
      }
      Block::Table {
        rows,
        header_rows,
        appearance,
        density,
        ..
      } => {
        let converted_rows = rows
          .iter()
          .map(|row| row.iter().map(|cell| convert_spans(cell)).collect::<Vec<_>>())
          .collect::<Vec<_>>();
        if !converted_rows.is_empty() {
          out.push(PreviewExcerptBlock::Table {
            rows: converted_rows,
            header_rows: *header_rows,
            appearance: *appearance,
            density: *density,
          });
        }
      }
      Block::TablePlaceholder { block_id } => {
        diagnostics.push(RenderDiagnostic {
          code: "preview_table_placeholder".to_string(),
          message: "A table could not be represented in the bounded preview.".to_string(),
          block_id: Some(block_id.clone()),
        });
        out.push(PreviewExcerptBlock::Placeholder);
      }
      Block::OpaqueReference { flavour, .. } => {
        let embed_kind = if flavour == "myoxus:calc-table" {
          PreviewEmbedKind::CalcTable
        } else {
          PreviewEmbedKind::Database
        };
        out.push(PreviewExcerptBlock::Embed { embed_kind });
      }
      Block::Divider { .. } => out.push(PreviewExcerptBlock::Divider),
      Block::TableOfContents { title, .. } => {
        let title = if title.trim().is_empty() {
          "Table of contents".to_string()
        } else {
          title.trim().to_string()
        };
        out.push(PreviewExcerptBlock::Toc { title });
      }
      Block::BookmarkCard { title, url, .. } => {
        let label = if title.trim().is_empty() {
          url.trim().to_string()
        } else {
          title.trim().to_string()
        };
        if !label.is_empty() {
          out.push(PreviewExcerptBlock::Bookmark { label });
        }
      }
      Block::Image { block_id, asset } => match assets.get(asset.source.as_str()).copied() {
        Some(resolved) => match encode_asset_thumbnail(resolved, light_svg_context, policy, block_id) {
          Ok((data_uri, width, height)) => out.push(PreviewExcerptBlock::Image {
            data_uri: Some(data_uri),
            width: Some(width),
            height: Some(height),
            alt: asset.alt.clone(),
          }),
          Err(diagnostic) => {
            diagnostics.push(diagnostic);
            out.push(PreviewExcerptBlock::Placeholder);
          }
        },
        None => {
          diagnostics.push(RenderDiagnostic {
            code: "preview_media_missing".to_string(),
            message: "Referenced image bytes were not resolved for preview.".to_string(),
            block_id: Some(block_id.clone()),
          });
          out.push(PreviewExcerptBlock::Placeholder);
        }
      },
      Block::Mermaid {
        block_id,
        source,
        title,
        caption,
      } => {
        out.push(convert_mermaid(
          block_id,
          source,
          title,
          caption,
          light_svg_context,
          dark_svg_context,
          policy,
          diagnostics,
        ));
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
        out.push(PreviewExcerptBlock::Paragraph {
          text: vec![PreviewExcerptSpan {
            text: label,
            bold: false,
            italic: false,
            strike: false,
            code: false,
            link: false,
          }],
        });
      }
      Block::Attachment { name, source_id, .. } => {
        let label = if name.trim().is_empty() {
          source_id.trim()
        } else {
          name.trim()
        };
        if !label.is_empty() {
          out.push(PreviewExcerptBlock::Bookmark {
            label: label.to_string(),
          });
        }
      }
      Block::EmbedSyncedDoc { .. } | Block::DocumentIndex { .. } | Block::Event { .. } => {
        out.push(PreviewExcerptBlock::Placeholder);
      }
      Block::UnsupportedBlock { block_id, flavour } => {
        if !diagnostics
          .iter()
          .any(|item| item.block_id.as_deref() == Some(block_id))
        {
          diagnostics.push(RenderDiagnostic {
            code: "preview_unsupported_block".to_string(),
            message: format!("Block flavour '{flavour}' was omitted from the preview."),
            block_id: Some(block_id.clone()),
          });
        }
        out.push(PreviewExcerptBlock::Placeholder);
      }
    }
  }
  out
}

fn convert_spans(parts: &[InlineText]) -> Vec<PreviewExcerptSpan> {
  let mut out: Vec<PreviewExcerptSpan> = Vec::new();
  for part in parts {
    if part.text.is_empty() {
      continue;
    }
    let span = PreviewExcerptSpan {
      text: part.text.clone(),
      bold: part.bold,
      italic: part.italic,
      strike: part.strike,
      code: part.code,
      link: part.link.is_some(),
    };
    if let Some(last) = out.last_mut()
      && last.bold == span.bold
      && last.italic == span.italic
      && last.strike == span.strike
      && last.code == span.code
      && last.link == span.link
    {
      last.text.push_str(&span.text);
      continue;
    }
    out.push(span);
  }
  out
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
  let mut chars = value.chars();
  let prefix: String = chars.by_ref().take(max_chars).collect();
  if chars.next().is_some() {
    format!("{prefix}…")
  } else {
    prefix
  }
}

fn encode_asset_thumbnail(
  asset: &PreviewAsset,
  svg_context: Option<&PreparedPreviewContext>,
  policy: &PreviewPolicy,
  block_id: &str,
) -> Result<(String, u32, u32), RenderDiagnostic> {
  if asset.bytes.len() > policy.max_media_bytes {
    return Err(RenderDiagnostic {
      code: "preview_media_limit".to_string(),
      message: "Image exceeds the configured byte limit.".to_string(),
      block_id: Some(block_id.to_string()),
    });
  }
  match asset.kind {
    PreviewAssetKind::Raster => encode_raster_thumbnail(&asset.bytes, policy, block_id),
    PreviewAssetKind::Svg => {
      let context = svg_context.ok_or_else(|| RenderDiagnostic {
        code: "preview_svg_invalid".to_string(),
        message: "SVG rasterization context is unavailable.".to_string(),
        block_id: Some(block_id.to_string()),
      })?;
      let png = context.rasterize_svg(&asset.bytes, policy)?;
      encode_raster_thumbnail(&png, policy, block_id)
    }
  }
}

fn encode_raster_thumbnail(
  bytes: &[u8],
  policy: &PreviewPolicy,
  block_id: &str,
) -> Result<(String, u32, u32), RenderDiagnostic> {
  let reader = image::ImageReader::new(Cursor::new(bytes))
    .with_guessed_format()
    .map_err(|_| RenderDiagnostic {
      code: "preview_media_invalid".to_string(),
      message: "Image format could not be detected.".to_string(),
      block_id: Some(block_id.to_string()),
    })?;
  let detected_format = reader.format();
  let (width, height) = reader.into_dimensions().map_err(|_| RenderDiagnostic {
    code: "preview_media_invalid".to_string(),
    message: "Image dimensions could not be read.".to_string(),
    block_id: Some(block_id.to_string()),
  })?;
  let pixels = u64::from(width).saturating_mul(u64::from(height));
  if pixels == 0 || pixels > policy.max_decoded_image_pixels {
    return Err(RenderDiagnostic {
      code: "preview_media_pixel_limit".to_string(),
      message: "Image dimensions exceed the configured decoded-pixel limit.".to_string(),
      block_id: Some(block_id.to_string()),
    });
  }
  if detected_format == Some(ImageFormat::Gif)
    && crate::preview::gif_first_frame_pixels(bytes, width, height, policy.max_decoded_image_pixels).is_none()
  {
    return Err(RenderDiagnostic {
      code: "preview_media_pixel_limit".to_string(),
      message: "GIF frame dimensions exceed the configured decoded-pixel limit.".to_string(),
      block_id: Some(block_id.to_string()),
    });
  }
  if detected_format == Some(ImageFormat::WebP)
    && crate::preview::validate_webp_dimensions(bytes, policy.max_decoded_image_pixels)
      .is_none_or(|(ww, wh)| ww != width || wh != height)
  {
    return Err(RenderDiagnostic {
      code: "preview_media_pixel_limit".to_string(),
      message: "WebP frame dimensions are invalid or exceed the configured decoded-pixel limit.".to_string(),
      block_id: Some(block_id.to_string()),
    });
  }
  let mut limits = image::Limits::default();
  limits.max_alloc = Some(policy.max_decoded_image_pixels.saturating_mul(8).max(4 * 1024 * 1024));
  let mut dec_reader = image::ImageReader::new(Cursor::new(bytes))
    .with_guessed_format()
    .map_err(|_| RenderDiagnostic {
      code: "preview_media_invalid".to_string(),
      message: "Image format could not be detected.".to_string(),
      block_id: Some(block_id.to_string()),
    })?;
  dec_reader.limits(limits);
  let decoded = dec_reader.decode().map_err(|_| RenderDiagnostic {
    code: "preview_media_invalid".to_string(),
    message: "Image could not be decoded.".to_string(),
    block_id: Some(block_id.to_string()),
  })?;
  let thumb = decoded.thumbnail(MAX_THUMBNAIL_WIDTH, MAX_THUMBNAIL_HEIGHT);
  let thumb_w = thumb.width().max(1);
  let thumb_h = thumb.height().max(1);
  let (mime, encoded_bytes) = if thumb.color().has_alpha() {
    let mut out = Cursor::new(Vec::new());
    thumb
      .write_to(&mut out, ImageFormat::WebP)
      .map_err(|_| RenderDiagnostic {
        code: "preview_media_invalid".to_string(),
        message: "Image thumbnail could not be encoded.".to_string(),
        block_id: Some(block_id.to_string()),
      })?;
    ("image/webp", out.into_inner())
  } else {
    let rgb = thumb.to_rgb8();
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_THUMBNAIL_QUALITY);
    encoder.encode_image(&rgb).map_err(|_| RenderDiagnostic {
      code: "preview_media_invalid".to_string(),
      message: "Image thumbnail could not be encoded.".to_string(),
      block_id: Some(block_id.to_string()),
    })?;
    ("image/jpeg", out)
  };
  let encoded = base64::engine::general_purpose::STANDARD.encode(encoded_bytes);
  Ok((format!("data:{mime};base64,{encoded}"), thumb_w, thumb_h))
}

fn rasterize_mermaid_with_context(
  block_id: &str,
  source: &str,
  context: &PreparedPreviewContext,
  policy: &PreviewPolicy,
  dark_mode: bool,
) -> Result<(String, u32, u32), RenderDiagnostic> {
  let theme = context.theme();
  // Ensure dark-mode Mermaid diagrams remain clearly legible (Merman's default
  // node fills can blend into near-black paper backgrounds when surface/border
  // contrast is low).
  let (primary_color, primary_border_color, line_color) = if dark_mode {
    ("#1f2937", "#64748b", "#94a3b8")
  } else {
    (theme.surface.as_str(), theme.border.as_str(), theme.muted.as_str())
  };
  let svg = MermanSvgRenderer
    .render_svg_with_preview_theme(
      source,
      &format!("preview-{block_id}"),
      MermaidPreviewTheme {
        font_family: &theme.body_font_family,
        background: &theme.background,
        text_color: &theme.text,
        primary_color,
        primary_border_color,
        line_color,
      },
    )
    .map_err(|error| RenderDiagnostic {
      code: "preview_mermaid_unsupported".to_string(),
      message: error.to_string(),
      block_id: Some(block_id.to_string()),
    })?;
  let png = context.rasterize_svg(svg.as_bytes(), policy)?;
  encode_raster_thumbnail(&png, policy, block_id)
}

#[allow(clippy::too_many_arguments)]
fn convert_mermaid(
  block_id: &str,
  source: &str,
  title: &str,
  caption: &str,
  light_svg_context: Option<&PreparedPreviewContext>,
  dark_svg_context: Option<&PreparedPreviewContext>,
  policy: &PreviewPolicy,
  diagnostics: &mut Vec<RenderDiagnostic>,
) -> PreviewExcerptBlock {
  let fallback_block = |title: &str, caption: &str| {
    let title = title.trim().to_string();
    let caption = caption.trim().to_string();
    if title.is_empty() && caption.is_empty() {
      PreviewExcerptBlock::Placeholder
    } else {
      PreviewExcerptBlock::Mermaid {
        title,
        caption,
        data_uri: None,
        dark_data_uri: None,
        width: None,
        height: None,
        simplified: false,
      }
    }
  };
  if source.len() > policy.max_mermaid_source_bytes || mermaid_element_count(source) > policy.max_mermaid_elements {
    diagnostics.push(RenderDiagnostic {
      code: "preview_mermaid_limit".to_string(),
      message: "Mermaid source exceeds the configured preview complexity limit.".to_string(),
      block_id: Some(block_id.to_string()),
    });
    return fallback_block(title, caption);
  }
  let Some(light_ctx) = light_svg_context else {
    diagnostics.push(RenderDiagnostic {
      code: "preview_mermaid_unsupported".to_string(),
      message: "Mermaid rasterization context is unavailable.".to_string(),
      block_id: Some(block_id.to_string()),
    });
    return fallback_block(title, caption);
  };
  match rasterize_mermaid_with_context(block_id, source, light_ctx, policy, false) {
    Ok((data_uri, width, height)) => {
      let dark_data_uri = dark_svg_context
        .and_then(|dark_ctx| rasterize_mermaid_with_context(block_id, source, dark_ctx, policy, true).ok())
        .map(|(uri, _, _)| uri);
      diagnostics.push(RenderDiagnostic {
        code: "preview_mermaid_simplified".to_string(),
        message: "Server-rendered diagram omits native editor presentation.".to_string(),
        block_id: Some(block_id.to_string()),
      });
      PreviewExcerptBlock::Mermaid {
        title: title.trim().to_string(),
        caption: caption.trim().to_string(),
        data_uri: Some(data_uri),
        dark_data_uri,
        width: Some(width),
        height: Some(height),
        simplified: true,
      }
    }
    Err(diagnostic) => {
      diagnostics.push(diagnostic);
      fallback_block(title, caption)
    }
  }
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

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{PreviewProjectionLimits, document_excerpt_from_yjs};
  use uuid::Uuid;

  fn test_limits() -> PreviewProjectionLimits {
    PreviewProjectionLimits {
      max_input_bytes: 1_000_000,
      max_source_blocks: 100,
      max_projected_blocks: 30,
      max_text_chars: 4_000,
      max_depth: 16,
      max_table_rows: 4,
      max_table_columns: 4,
      max_visuals: 1,
    }
  }

  fn test_policy() -> PreviewPolicy {
    PreviewPolicy {
      projection: test_limits(),
      max_font_bytes: 33_554_432,
      max_media_bytes: 4_194_304,
      max_decoded_image_pixels: 16_777_216,
      max_svg_input_bytes: 2_097_152,
      max_mermaid_source_bytes: 262_144,
      max_mermaid_elements: 1_000,
      max_outlined_paths: 100_000,
      max_output_svg_bytes: 4_194_304,
      max_png_pixels: 256_000,
    }
  }

  #[test]
  fn structured_excerpt_strips_duplicate_title_and_merges_spans_without_fonts() {
    let blocks = vec![
      (
        "page",
        "myoxus:page",
        serde_json::json!({"title": "Architecture"}),
        vec!["note"],
      ),
      ("note", "myoxus:note", serde_json::json!({}), vec!["h1", "p1", "code1"]),
      (
        "h1",
        "myoxus:paragraph",
        serde_json::json!({"type": "h1", "text": "Architecture"}),
        vec![],
      ),
      (
        "p1",
        "myoxus:paragraph",
        serde_json::json!({"text": {"$virgultum:internal:text$": true, "delta": [
          {"insert": "Fast "},
          {"insert": "structured ", "attributes": {"bold": true}},
          {"insert": "preview", "attributes": {"bold": true}}
        ]}}),
        vec![],
      ),
      (
        "code1",
        "myoxus:code",
        serde_json::json!({"language": "rust", "text": "1\n2\n3\n4\n5\n6\n7"}),
        vec![],
      ),
    ]
    .into_iter()
    .map(|(id, flavour, props, children)| yjs::PortableSnapshotBlock {
      id: id.into(),
      flavour: flavour.into(),
      version: None,
      props: props.as_object().unwrap().clone(),
      children: children.into_iter().map(str::to_string).collect(),
    })
    .collect::<Vec<_>>();
    let update = yjs::snapshot_blocks_to_yjs(&blocks).unwrap();
    let ir = document_excerpt_from_yjs(
      Uuid::nil(),
      Uuid::nil(),
      "Architecture",
      "page",
      &update,
      &test_limits(),
    )
    .unwrap();
    assert!(!excerpt_requires_svg_context(&ir, &[]));
    let excerpt = build_preview_excerpt(&ir, &[], None, None, &test_policy()).unwrap();
    assert_eq!(excerpt.title, "Architecture");
    assert_eq!(excerpt.blocks.len(), 2);
    assert_eq!(
      excerpt.blocks[0],
      PreviewExcerptBlock::Paragraph {
        text: vec![
          PreviewExcerptSpan {
            text: "Fast ".into(),
            bold: false,
            italic: false,
            strike: false,
            code: false,
            link: false,
          },
          PreviewExcerptSpan {
            text: "structured preview".into(),
            bold: true,
            italic: false,
            strike: false,
            code: false,
            link: false,
          },
        ],
      }
    );
    assert_eq!(
      excerpt.blocks[1],
      PreviewExcerptBlock::Code {
        language: Some("rust".into()),
        lines: vec!["1".into(), "2".into(), "3".into(), "4".into(), "5".into()],
      }
    );
  }

  #[test]
  fn excerpt_block_json_uses_camel_case_fields() {
    let list_json = serde_json::to_value(PreviewExcerptBlock::List {
      list_kind: PublicListKind::Todo,
      items: vec![],
    })
    .unwrap();
    assert!(list_json.get("listKind").is_some());
    assert!(list_json.get("list_kind").is_none());

    let table_json = serde_json::to_value(PreviewExcerptBlock::Table {
      rows: vec![],
      header_rows: Some(1),
      appearance: None,
      density: None,
    })
    .unwrap();
    assert_eq!(table_json.get("headerRows"), Some(&serde_json::json!(1)));

    let image_json = serde_json::to_value(PreviewExcerptBlock::Image {
      data_uri: Some("data:image/jpeg;base64,AA==".into()),
      width: Some(100),
      height: Some(50),
      alt: "photo".into(),
    })
    .unwrap();
    assert_eq!(
      image_json.get("dataUri"),
      Some(&serde_json::json!("data:image/jpeg;base64,AA=="))
    );

    let mermaid_json = serde_json::to_value(PreviewExcerptBlock::Mermaid {
      title: "Flow".into(),
      caption: String::new(),
      data_uri: Some("data:image/webp;base64,AA==".into()),
      dark_data_uri: Some("data:image/webp;base64,BB==".into()),
      width: Some(300),
      height: Some(200),
      simplified: true,
    })
    .unwrap();
    assert!(mermaid_json.get("dataUri").is_some());
    assert!(mermaid_json.get("darkDataUri").is_some());
    assert!(mermaid_json.get("data_uri").is_none());
    assert!(mermaid_json.get("dark_data_uri").is_none());
  }
}
