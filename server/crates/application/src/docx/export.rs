// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Word (DOCX) and OpenDocument Text (ODT) encoding of one complete private native projection;
//! never a renderer response page.

use std::{
  collections::{BTreeMap, BTreeSet},
  sync::Arc,
};

use myoxus_public_render::{Block, InlineText, PublicDocIr, PublicListKind};
use skrifa::raw::TableProvider;
use wordcraft_doc::{
  Cell, CharProps, Document, InlineObject, Paragraph, Row, Table,
  numbering::ListKind,
  para_block,
  props::{Border, Borders, Highlight, NumRef, Rgb, TextColor, Underline},
};
use yjs::native_text::{NativeTextField, NativeTextSpan};

use super::{ConversionWarning, ImportError};
use crate::pdf_export::font_validator::checked_face;
use crate::ports::{
  BlobStoragePort,
  blob::{BlobKey, BlobStatus, BlobStore},
  blob_service::BlobService,
};

#[path = "formatting.rs"]
mod formatting;
pub(super) use formatting::enrich_presentation;

/// Font family names resolved from the effective server theme, not client presets.
pub struct ExportFonts {
  /// Full static faces captured from the same approved catalog as the family names.
  pub assets: Vec<wordcraft_docx::FontToEmbed>,
  pub body: String,
  pub heading: String,
  pub mono: String,
  pub visuals: Option<(
    Arc<myoxus_public_render::PreparedPreviewContext>,
    myoxus_public_render::PreviewPolicy,
  )>,
  pub typography: BTreeMap<String, ExportTypography>,
  pub table_fill: Option<String>,
  pub table_ink: Option<String>,
  pub table_rule: Option<String>,
  pub colors: BTreeMap<String, String>,
}

/// Server-validated typography in CSS pixels; Word converts to points once.
pub struct ExportTypography {
  pub family: String,
  pub style: myoxus_pdf_export::ir::ThemeTypographyStyle,
}

const CALLOUT_PADDING_PT: f32 = 6.0;

// Project CSS pixels once onto Word's conventional point grid: whole points
// for small text, two-point steps from 12 pt up. Theme families/weights survive
// without incidental 9.75/10.5 pt text or uncommon 22.5/23 pt headings.
fn word_font_size(size_px: f64) -> f32 {
  let points = size_px * 0.75;
  let step = if points < 12.0 { 1.0 } else { 2.0 };
  ((points / step).round() * step) as f32
}

/// Target serialization container for server-side Office document export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfficeExportFormat {
  Docx,
  Odt,
}

/// Encoded Office export bytes alongside display title and observed conversion diagnostics.
pub struct ExportedOfficeFile {
  pub bytes: Vec<u8>,
  pub title: String,
  pub warnings: Vec<ConversionWarning>,
}

pub type ExportedDocx = ExportedOfficeFile;

pub struct ExportSource {
  ir: PublicDocIr,
  images: BTreeMap<String, Vec<u8>>,
  warnings: BTreeMap<&'static str, usize>,
  references: super::ExportReferencePresentation,
}

/// Only workspace-local completed assets are read. External URLs and unavailable
/// individual figures become diagnostics; they never trigger network fetches.
pub async fn resolve_export_assets(
  captured: super::CapturedDocx,
  blobs: &BlobService,
  can_read_blobs: bool,
  references: super::ExportReferencePresentation,
) -> Result<ExportSource, ImportError> {
  resolve_export_assets_with_ports(
    captured,
    blobs.store_ref(),
    blobs.storage_ref(),
    can_read_blobs,
    references,
  )
  .await
}

/// Port-based variant of [`resolve_export_assets`] for background workers and
/// Git Sync codecs that hold `BlobStore` + `BlobStoragePort` directly.
pub async fn resolve_export_assets_with_ports(
  captured: super::CapturedDocx,
  blob_store: &dyn BlobStore,
  blob_storage: &dyn BlobStoragePort,
  can_read_blobs: bool,
  references: super::ExportReferencePresentation,
) -> Result<ExportSource, ImportError> {
  let ir = captured.ir;
  let mut images = BTreeMap::new();
  let warnings = BTreeMap::new();
  let mut total = 0u64;
  let limit = myoxus_workspace_import::WorkspaceImportLimits::default().max_document_bytes;
  if !can_read_blobs {
    return Ok(ExportSource {
      ir,
      images,
      warnings,
      references,
    });
  }
  for candidate in myoxus_public_render::resolve_asset_candidates(&ir) {
    let key = candidate.blob_key;
    if images.contains_key(&key) {
      continue;
    }
    let Ok(parsed_key) = BlobKey::parse(&key) else {
      continue;
    };
    if url::Url::parse(&key).is_ok() {
      continue;
    }
    let metadata = blob_store
      .get_blob_metadata(ir.document.workspace_id, &parsed_key)
      .await
      .map_err(|error| ImportError::Storage(crate::auth::AuthError::Storage(error.to_string())))?;
    let Some(metadata) = metadata.filter(|m| m.status == BlobStatus::Completed && m.deleted_at.is_none()) else {
      continue;
    };
    if !matches!(
      metadata.mime.as_str(),
      "image/png" | "image/jpeg" | "image/webp" | "image/gif" | "image/svg+xml"
    ) {
      continue;
    }
    if metadata.size == 0 {
      continue;
    }
    total = total.checked_add(metadata.size).ok_or(ImportError::TooLarge)?;
    if total > limit {
      return Err(ImportError::TooLarge);
    }
    let storage_key = parsed_key.storage_key(ir.document.workspace_id);
    match blob_storage.read_blob_bounded(&storage_key, metadata.size).await {
      Ok(blob) if blob.data.len() as u64 == metadata.size => {
        images.insert(key, blob.data.to_vec());
      }
      _ => {}
    }
  }
  Ok(ExportSource {
    ir,
    images,
    warnings,
    references,
  })
}

type EncodedOoxmlDocument = (Document, ExportFonts, String, BTreeMap<&'static str, usize>);

fn encode_ooxml_document(
  source: ExportSource,
  fonts: ExportFonts,
  target: OfficeExportFormat,
) -> Result<EncodedOoxmlDocument, ImportError> {
  let mut encoder = Encoder {
    source: source.ir,
    references: source.references,
    block_bookmarks: BTreeMap::new(),
    images: source.images,
    warnings: source.warnings,
    document: Document::new(),
    fonts,
    target,
    usable: 0,
    figures: BTreeMap::new(),
    notes: BTreeMap::new(),
    in_note: false,
    note_anchors: BTreeMap::new(),
    note_numbers: [0; 2],
    indent: 0.0,
    list_level: 0,
    frame_inset: 0.0,
  };
  encoder.document.body.clear();
  encoder.document.settings.major_font = encoder.fonts.heading.clone();
  encoder.document.settings.minor_font = encoder.fonts.body.clone();
  encoder.document.core.title = encoder.source.document.title.clone();
  Arc::make_mut(&mut encoder.document.styles).default_chr.font = Some(encoder.fonts.body.clone());
  let has_roman_endnotes = encoder.source.document.blocks.iter().any(|block| {
    matches!(
      block,
      Block::FootnoteDefinition {
        placement: Some(yjs::footnote::FootnotePlacement::Endnote),
        number_style: yjs::footnote::EndnoteNumberStyle::LowerRoman,
        ..
      }
    )
  });
  let endnote_num_fmt = if has_roman_endnotes {
    wordcraft_doc::section::NumFormat::LowerRoman
  } else {
    wordcraft_doc::section::NumFormat::Decimal
  };
  // Native local notes number each placement independently in first-anchor
  // order, honoring either decimal or lowercase Roman endnote numbering.
  encoder.document.settings.endnote_format = endnote_num_fmt;
  if encoder.document.styles.get("Caption").is_none() {
    Arc::make_mut(&mut encoder.document.styles)
      .styles
      .push(wordcraft_doc::Style {
        id: "Caption".into(),
        name: "Caption".into(),
        kind: wordcraft_doc::StyleKind::Paragraph,
        based_on: Some("Normal".into()),
        ..Default::default()
      });
  }
  // Writer otherwise applies its Roman endnote default despite the document's
  // setting. The section must state the same effective native format.
  encoder.document.last_section.endnote_pr.num_fmt = Some(endnote_num_fmt);
  for (id, font) in [
    ("MyoxusCode", &encoder.fonts.mono),
    ("MyoxusCallout", &encoder.fonts.body),
    ("MyoxusEyebrow", &encoder.fonts.body),
  ] {
    Arc::make_mut(&mut encoder.document.styles)
      .styles
      .push(wordcraft_doc::Style {
        id: id.into(),
        name: id.into(),
        kind: wordcraft_doc::StyleKind::Paragraph,
        based_on: Some("Normal".into()),
        chr: CharProps {
          font: Some(font.clone()),
          ..Default::default()
        },
        ..Default::default()
      });
  }
  for level in 1..=6 {
    if let Some(style) = Arc::make_mut(&mut encoder.document.styles).get_mut(&format!("Heading{level}")) {
      style.chr.font = Some(encoder.fonts.heading.clone());
    }
  }
  for (id, typography) in &encoder.fonts.typography {
    let style = &typography.style;
    let size = word_font_size(style.size_px);
    let chr = CharProps {
      font: Some(typography.family.clone()),
      size: Some(size),
      bold: Some(style.font_weight >= 600),
      italic: Some(style.font_style != "normal"),
      caps: Some(style.text_transform == "uppercase"),
      underline: (style.decoration == "underline").then_some(Underline::Single),
      strike: (style.decoration == "line-through").then_some(true),
      spacing: Some(style.letter_spacing_em as f32 * size),
      ..Default::default()
    };
    if id == "Normal" {
      Arc::make_mut(&mut encoder.document.styles).default_chr = chr.clone();
    }
    if let Some(target) = Arc::make_mut(&mut encoder.document.styles).get_mut(id) {
      target.chr = chr;
      target.para.line_spacing = Some(wordcraft_doc::props::LineSpacing::Multiple(style.line_height as f32));
      target.para.space_after = Some(size * 0.5);
      target.para.keep_next = Some(id.starts_with("Heading"));
      target.para.widow_control = Some(true);
    }
  }
  let code_style = Arc::make_mut(&mut encoder.document.styles)
    .get_mut("MyoxusCode")
    .unwrap();
  code_style.chr.font = Some(encoder.fonts.mono.clone());
  code_style.chr.color = encoder
    .fonts
    .table_ink
    .as_deref()
    .and_then(Rgb::parse)
    .map(TextColor::Rgb);
  code_style.chr.no_proof = Some(true);
  let code_size = code_style.chr.size.unwrap_or(10.0);
  code_style.para.space_before = Some(code_size * 0.5);
  code_style.para.space_after = Some(code_size * 0.5);
  // Word's single spacing already includes the font's ascent/descent. Applying
  // the CSS code line-height again makes both manual and numbered lines too loose.
  code_style.para.line_spacing = Some(wordcraft_doc::props::LineSpacing::Multiple(1.0));
  code_style.para.keep_next = Some(false);
  code_style.para.keep_lines = Some(false);
  code_style.para.shading = encoder.fonts.table_fill.as_deref().and_then(Rgb::parse);
  code_style.chr.color = encoder
    .fonts
    .table_fill
    .as_deref()
    .and_then(|fill| TextColor::parse(myoxus_domain::color::adaptive_foreground(fill)));
  code_style.para.borders = Some(Borders::box_(Border {
    color: encoder.fonts.table_rule.as_deref().and_then(Rgb::parse),
    space: code_size * 0.5,
    ..Border::single(0.5)
  }));
  encoder.format_document_styles();
  // Cells inherit body typography without prose spacing or keep-with-next
  // rules that would inflate every row or bind a whole table together.
  Arc::make_mut(&mut encoder.document.styles)
    .styles
    .push(wordcraft_doc::Style {
      id: "MyoxusTable".into(),
      name: "Myoxus Table".into(),
      kind: wordcraft_doc::StyleKind::Paragraph,
      based_on: Some("Normal".into()),
      para: wordcraft_doc::ParaProps {
        space_before: Some(0.0),
        space_after: Some(0.0),
        keep_next: Some(false),
        ..Default::default()
      },
      ..Default::default()
    });
  Arc::make_mut(&mut encoder.document.styles)
    .styles
    .push(wordcraft_doc::Style {
      id: super::CALLOUT_FRAME_STYLE.into(),
      name: "Myoxus Callout Frame".into(),
      kind: wordcraft_doc::StyleKind::Table,
      ..Default::default()
    });
  // Explicit unsupported blocks are counted by the encoder below. Other
  // projection diagnostics describe readable fallbacks or missing source units;
  // never send the renderer's text/identities in conversion headers.
  fn omitted_ids(blocks: &[Block], ids: &mut BTreeSet<String>) {
    for block in blocks {
      match block {
        Block::UnsupportedBlock { block_id, .. }
        | Block::TablePlaceholder { block_id }
        | Block::Bpmn { block_id, .. }
        | Block::EmbedSyncedDoc { block_id, .. }
        | Block::DocumentIndex { block_id, .. }
        | Block::Event { block_id, .. } => {
          ids.insert(block_id.clone());
        }
        Block::Callout { children, .. } | Block::FootnoteDefinition { children, .. } => omitted_ids(children, ids),
        Block::List { list, .. } => {
          for item in &list.items {
            omitted_ids(&item.children, ids);
          }
        }
        _ => {}
      }
    }
  }
  let mut omitted = BTreeSet::new();
  omitted_ids(&encoder.source.document.blocks, &mut omitted);
  let diagnostics = encoder.source.diagnostics.clone();
  for diagnostic in diagnostics {
    if diagnostic.block_id.as_ref().is_some_and(|id| {
      encoder.references.blocks.contains_key(id)
        || encoder.references.unavailable_blocks.contains(id)
        || encoder.references.fallbacks.contains_key(id)
    }) {
      continue;
    }
    if diagnostic.block_id.as_ref().is_some_and(|id| omitted.contains(id)) {
      continue;
    }
    encoder.warn(if diagnostic.code == "partial_yjs_extraction" {
      "source_construct_omitted"
    } else {
      "source_construct_normalized"
    });
  }
  let blocks = encoder.source.document.blocks.clone();
  let bookmark_ids = encoder
    .source
    .native_text
    .iter()
    .filter(|(_, block)| {
      matches!(
        block.kind.as_str(),
        "myoxus:paragraph"
          | "myoxus:list"
          | "myoxus:callout"
          | "myoxus:table"
          | "myoxus:code"
          | "myoxus:latex"
          | "myoxus:bookmark"
      )
    })
    .map(|(id, _)| id)
    .chain(encoder.references.blocks.keys())
    .chain(encoder.references.unavailable_blocks.iter())
    .chain(
      encoder
        .references
        .fallbacks
        .iter()
        .filter(|(_, fallback)| !fallback.label.is_empty())
        .map(|(id, _)| id),
    )
    .collect::<BTreeSet<_>>();
  for (index, id) in bookmark_ids.into_iter().enumerate() {
    encoder
      .block_bookmarks
      .insert(id.clone(), format!("MyoxusBlock{index}"));
  }
  encoder.register_notes(&blocks);
  encoder.blocks(&blocks, 0)?;
  if encoder.usable == 0 {
    return Err(ImportError::Empty);
  }
  // Word requires a final paragraph after a table; a Normal-sized synthetic
  // mark can spill onto an otherwise empty page. Keep this structural mark tiny.
  if target == OfficeExportFormat::Docx
    && matches!(
      encoder.document.body.last().map(|b| &**b),
      Some(wordcraft_doc::Block::Table(_))
    )
  {
    let mut end = Paragraph::new();
    end.props.space_before = Some(0.0);
    end.props.space_after = Some(0.0);
    end.props.line_spacing = Some(wordcraft_doc::props::LineSpacing::Exactly(1.0));
    end.mark.size = Some(1.0);
    encoder.document.body.push(para_block(end));
  }
  Ok((
    encoder.document,
    encoder.fonts,
    encoder.source.document.title,
    encoder.warnings,
  ))
}

pub fn encode_export(source: ExportSource, fonts: ExportFonts) -> Result<ExportedDocx, ImportError> {
  let (mut document, fonts, title, warnings) = encode_ooxml_document(source, fonts, OfficeExportFormat::Docx)?;
  embed_theme_fonts(&mut document, &fonts.assets)?;
  let bytes = wordcraft_docx::write(&document).map_err(|_| ImportError::Conversion)?;
  if bytes.len() as u64 > myoxus_workspace_import::WorkspaceImportLimits::default().max_document_bytes {
    return Err(ImportError::TooLarge);
  }
  Ok(ExportedOfficeFile {
    bytes,
    title,
    warnings: warnings
      .into_iter()
      .map(|(code, count)| ConversionWarning { code, count })
      .collect(),
  })
}

/// Encode one private Page projection as an ODF 1.3 OpenDocument Text (`.odt`)
/// package via the shared `wordcraft_doc` -> `craft_wordmodel` -> `craft_odf`
/// pipeline, preserving SVG and Mermaid figures directly as `Pictures/*.svg`.
pub fn encode_odt_export(source: ExportSource, fonts: ExportFonts) -> Result<ExportedOfficeFile, ImportError> {
  let (document, fonts, title, mut warnings) = encode_ooxml_document(source, fonts, OfficeExportFormat::Odt)?;
  let used_fonts = collect_used_fonts(&document);
  let omitted_fonts = fonts
    .assets
    .iter()
    .filter(|font| used_fonts.contains(&font.name))
    .count();
  if omitted_fonts > 0 {
    *warnings.entry("font_embedding_omitted").or_default() += omitted_fonts;
  }
  let shared = wordcraft_docx::to_shared_model(&document).map_err(|_| ImportError::Conversion)?;
  let bytes = craft_odf::text::export(&shared).map_err(|_| ImportError::Conversion)?;
  if bytes.len() as u64 > myoxus_workspace_import::WorkspaceImportLimits::default().max_document_bytes {
    return Err(ImportError::TooLarge);
  }
  Ok(ExportedOfficeFile {
    bytes,
    title,
    warnings: warnings
      .into_iter()
      .map(|(code, count)| ConversionWarning { code, count })
      .collect(),
  })
}

fn collect_used_fonts(document: &Document) -> BTreeSet<String> {
  let mut used = BTreeSet::new();
  for story in document.shown_stories() {
    for path in document.para_paths(story) {
      if let Some(paragraph) = document.para(story, &path) {
        let style = paragraph.props.style.as_deref();
        used.insert(document.styles.resolve_char(style, &paragraph.mark).font);
        for run in &paragraph.runs {
          used.insert(document.styles.resolve_char(style, &run.props).font);
        }
      }
    }
  }
  used
}

fn embed_theme_fonts(document: &mut Document, assets: &[wordcraft_docx::FontToEmbed]) -> Result<(), ImportError> {
  let used = collect_used_fonts(document);
  let fonts: Vec<_> = assets
    .iter()
    .filter(|font| used.contains(&font.name))
    .cloned()
    .collect();
  for font in &fonts {
    let face = checked_face(&font.data).map_err(|_| ImportError::Conversion)?;
    // Preview/print-only, restricted and bitmap-only fonts cannot be shipped as
    // editable outline fonts. Full faces respect the no-subsetting flag.
    let flags = face.os2().map_err(|_| ImportError::Conversion)?.fs_type();
    if face.table_data(skrifa::Tag::new(b"fvar")).is_some() || flags & 0x0206 != 0 {
      return Err(ImportError::Conversion);
    }
  }
  wordcraft_docx::embed_fonts(document, &fonts).map_err(|_| ImportError::Conversion)
}

/// Measure intrinsic SVG dimensions directly via `usvg` (with external/local
/// image href resolution disabled) so ODT vector export never rasterizes to PNG
/// just to obtain figure bounds.
fn svg_intrinsic_dimensions_px(svg: &[u8]) -> Option<(f32, f32)> {
  let options = usvg::Options {
    image_href_resolver: usvg::ImageHrefResolver {
      resolve_string: Box::new(|_, _| None),
      ..usvg::ImageHrefResolver::default()
    },
    ..usvg::Options::default()
  };
  let tree = usvg::Tree::from_data(svg, &options).ok()?;
  let size = tree.size();
  let width = size.width();
  let height = size.height();
  if width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0 {
    Some((width, height))
  } else {
    None
  }
}

struct Encoder {
  source: PublicDocIr,
  references: super::ExportReferencePresentation,
  block_bookmarks: BTreeMap<String, String>,
  images: BTreeMap<String, Vec<u8>>,
  warnings: BTreeMap<&'static str, usize>,
  document: Document,
  fonts: ExportFonts,
  target: OfficeExportFormat,
  usable: usize,
  figures: BTreeMap<String, (String, f32, f32)>,
  notes: BTreeMap<String, (u32, wordcraft_doc::para::NoteKind, u32)>,
  note_anchors: BTreeMap<String, (String, u32)>,
  note_numbers: [u32; 2],
  in_note: bool,
  indent: f32,
  list_level: usize,
  frame_inset: f32,
}

impl Encoder {
  fn register_notes(&mut self, blocks: &[Block]) {
    for block in blocks {
      match block {
        Block::FootnoteDefinition {
          block_id,
          placement: Some(placement),
          number: Some(number),
          ..
        } => {
          if self.notes.contains_key(block_id) {
            continue;
          }
          let (part, kind) = match placement {
            yjs::footnote::FootnotePlacement::Footnote => (
              wordcraft_doc::PartKind::Footnote,
              wordcraft_doc::para::NoteKind::Footnote,
            ),
            yjs::footnote::FootnotePlacement::Endnote => {
              (wordcraft_doc::PartKind::Endnote, wordcraft_doc::para::NoteKind::Endnote)
            }
          };
          let id = self.document.add_part(part, Vec::new());
          self.notes.insert(block_id.clone(), (id, kind, *number));
        }
        Block::Callout { children, .. } => self.register_notes(children),
        Block::List { list, .. } => {
          for item in &list.items {
            self.register_notes(&item.children);
          }
        }
        _ => {}
      }
    }
  }

  fn warn(&mut self, code: &'static str) {
    *self.warnings.entry(code).or_default() += 1;
  }

  fn append(para: &mut Paragraph, text: &str, props: CharProps) -> Result<(), ImportError> {
    para
      .insert_text(para.text.len(), text, &props)
      .map_err(|_| ImportError::Conversion)?;
    Ok(())
  }

  fn native_field(&self, id: &str) -> Option<NativeTextField> {
    self
      .source
      .native_text
      .get(id)?
      .fields
      .iter()
      .find(|f| f.field == "text" && f.row_id.is_none())
      .cloned()
  }

  fn span_props(&self, span: &NativeTextSpan, link: Option<String>) -> CharProps {
    // Native fluorescent markers with an exact Word highlighter match use
    // `w:highlight`; orange (absent from Word's 16-color enum) and ordinary
    // authored backgrounds preserve their exact colour as character shading.
    let highlight = match span.background.as_deref().map(str::trim) {
      Some("var(--myoxus-sem-text-marker-yellow)") => Some(Highlight::Yellow),
      Some("var(--myoxus-sem-text-marker-green)") => Some(Highlight::BrightGreen),
      Some("var(--myoxus-sem-text-marker-pink)") => Some(Highlight::Pink),
      Some("var(--myoxus-sem-text-marker-blue)") => Some(Highlight::Turquoise),
      _ => None,
    };
    let shading = span
      .background
      .as_deref()
      .filter(|_| highlight.is_none())
      .and_then(|color| {
        if color.trim() == "var(--myoxus-sem-text-marker-orange)" {
          self.color(color).or(Some(Rgb(255, 157, 0)))
        } else {
          self.color(color)
        }
      });
    CharProps {
      bold: span.bold.then_some(true),
      italic: span.italic.then_some(true),
      strike: span.strike.then_some(true),
      underline: (span.underline || link.is_some()).then_some(Underline::Single),
      vert_align: if span.superscript {
        Some(wordcraft_doc::props::VertAlign::Superscript)
      } else if span.subscript {
        Some(wordcraft_doc::props::VertAlign::Subscript)
      } else {
        None
      },
      size: span
        .font_size
        .filter(|&px| (6..=200).contains(&px))
        .map(|px| (f64::from(px) * 0.75).round().clamp(6.0, 150.0) as f32),
      font: span.code.then(|| self.fonts.mono.clone()),
      color: span
        .color
        .as_deref()
        .and_then(|color| self.color(color))
        .map(TextColor::Rgb)
        .or_else(|| {
          link
            .as_ref()
            .and_then(|_| self.color("link-default"))
            .map(TextColor::Rgb)
        }),
      highlight,
      shading,
      link,
      ..Default::default()
    }
  }

  fn paragraph(&mut self, id: &str, fallback: &[InlineText]) -> Result<Paragraph, ImportError> {
    let mut para = Paragraph::new();
    if let Some(field) = self.native_field(id) {
      self.field(&mut para, &field)?;
    } else {
      for run in fallback {
        if run.reference.is_some() {
          // Reading IR alone cannot prove an explicit native workspace scope.
          // Without its exact private field, never reuse a same-key admission.
          self.warn("document_reference_omitted");
          let (text, link) = ("[Unavailable document]", None);
          Self::append(
            &mut para,
            text,
            CharProps {
              bold: Some(run.bold),
              italic: Some(run.italic),
              strike: Some(run.strike),
              link,
              ..Default::default()
            },
          )?;
          continue;
        }
        if let Some((source, _, _)) = &run.latex {
          self.equation(&mut para, source, false)?;
          continue;
        }
        let link = self.link(run.link.as_deref());
        let text = run.text.clone();
        Self::append(
          &mut para,
          &text,
          CharProps {
            bold: Some(run.bold),
            italic: Some(run.italic),
            strike: Some(run.strike),
            vert_align: if run.superscript {
              Some(wordcraft_doc::props::VertAlign::Superscript)
            } else if run.subscript {
              Some(wordcraft_doc::props::VertAlign::Subscript)
            } else {
              None
            },
            size: run
              .font_size
              .filter(|&px| (6..=200).contains(&px))
              .map(|px| (f64::from(px) * 0.75).round().clamp(6.0, 150.0) as f32),
            font: run.code.then(|| self.fonts.mono.clone()),
            link,
            ..Default::default()
          },
        )?;
      }
    }
    self.paragraph_presentation(&mut para, id);
    self.bookmarked(para, id)
  }

  fn bookmarked(&self, mut para: Paragraph, id: &str) -> Result<Paragraph, ImportError> {
    if let Some(name) = self.block_bookmarks.get(id) {
      para
        .insert_object(
          0,
          InlineObject::BookmarkStart { name: name.clone() },
          &CharProps::default(),
        )
        .map_err(|_| ImportError::Conversion)?;
      para
        .insert_object(
          para.text.len(),
          InlineObject::BookmarkEnd { name: name.clone() },
          &CharProps::default(),
        )
        .map_err(|_| ImportError::Conversion)?;
    }
    Ok(para)
  }

  fn field(&mut self, para: &mut Paragraph, field: &NativeTextField) -> Result<(), ImportError> {
    let mut spans = field.spans.iter().peekable();
    while let Some(span) = spans.next() {
      if let Some(identity) = &span.annotation_id {
        // An identity can occur in separated ranges. Only adjacent attributed
        // runs form one body, matching the native editor's range semantics.
        let mut body = vec![span.clone()];
        while spans
          .peek()
          .is_some_and(|next| next.annotation_id.as_ref() == Some(identity) && next.start == body.last().unwrap().end)
        {
          body.push(spans.next().unwrap().clone());
        }
        for run in &mut body {
          run.annotation_id = None;
          // Annotation bodies are literal rich text, not nested inline atoms.
          run.latex = None;
          run.reference = None;
          run.reference_workspace = None;
          run.mention = None;
          run.footnote = None;
        }
        self.annotation(
          para,
          NativeTextField {
            field: "text".into(),
            row_id: None,
            column_id: None,
            range_unit: field.range_unit,
            length: body.last().unwrap().end - body[0].start,
            spans: body,
          },
        )?;
        continue;
      }
      if let Some(source) = &span.latex {
        for _ in 0..span.text.as_ref().map_or(1, |text| text.chars().count()) {
          self.equation(para, source, false)?;
        }
        continue;
      }
      if !self.in_note
        && let Some(note) = &span.footnote
        && let Some(definition) = &note.definition_id
        && let Some((id, kind, _)) = self.notes.get(definition).copied()
      {
        // Word's ordinary repeated-note representation is NOTEREF to the first
        // anchor, not another footnoteReference that Office may duplicate.
        // Yjs may coalesce adjacent equal atomic placeholders into one span.
        for _ in 0..span.text.as_ref().map_or(1, |text| text.chars().count()) {
          if let Some((name, number)) = self.note_anchors.get(definition) {
            let result = if kind == wordcraft_doc::para::NoteKind::Endnote
              && self.document.settings.endnote_format == wordcraft_doc::section::NumFormat::LowerRoman
            {
              yjs::footnote::format_lower_roman(*number)
            } else {
              number.to_string()
            };
            para
              .insert_object(
                para.text.len(),
                InlineObject::Field {
                  instr: format!("NOTEREF {name} \\h"),
                  result,
                  locked: false,
                  dirty: false,
                  code: false,
                  form: String::new(),
                },
                &CharProps {
                  vert_align: Some(wordcraft_doc::props::VertAlign::Superscript),
                  ..Default::default()
                },
              )
              .map_err(|_| ImportError::Conversion)?;
          } else {
            let name = format!("MyoxusNote{id}");
            let number = self.next_note_number(kind);
            for object in [
              InlineObject::BookmarkStart { name: name.clone() },
              InlineObject::NoteRef {
                kind,
                id,
                custom: String::new(),
              },
              InlineObject::BookmarkEnd { name: name.clone() },
            ] {
              para
                .insert_object(para.text.len(), object, &CharProps::default())
                .map_err(|_| ImportError::Conversion)?;
            }
            self.note_anchors.insert(definition.clone(), (name, number));
          }
        }
        continue;
      }
      // A reference's destination comes only from its admitted target. A stale
      // coexisting link attribute must not survive a denied-reference fallback.
      let link = if span.reference.is_none() {
        self.link(span.link.as_deref())
      } else {
        None
      };
      if span.color.as_deref().is_some_and(|value| self.color(value).is_none())
        || span
          .background
          .as_deref()
          .is_some_and(|value| self.color(value).is_none())
      {
        self.warn("text_style_normalized");
      }
      let text = if span.mention.is_some() {
        let label = span
          .text
          .as_ref()
          .filter(|text| {
            !text
              .trim_matches(|c: char| {
                c.is_whitespace() || matches!(c, '\u{200b}' | '\u{200c}' | '\u{feff}' | '\u{fffc}')
              })
              .is_empty()
          })
          .cloned()
          .or_else(|| {
            span
              .mention
              .as_ref()
              .and_then(|mention| self.references.mentions.get(&mention.member))
              .map(|name| vec![format!("@{name}"); span.text.as_ref().map_or(1, |text| text.chars().count())].join(" "))
          });
        if let Some(label) = label {
          self.warn("mention_normalized");
          label
        } else {
          self.warn("mention_label_omitted");
          "[Mention]".into()
        }
      } else if let Some(reference) = &span.reference {
        if let Some(target) = self
          .references
          .documents
          .get(&super::inline_reference_key(
            reference,
            span.reference_workspace.as_ref(),
          ))
          .cloned()
        {
          let label = reference
            .title
            .as_ref()
            .filter(|title| !title.trim().is_empty())
            .cloned()
            .unwrap_or(target.label);
          let count = span
            .text
            .as_deref()
            .filter(|text| {
              text
                .chars()
                .all(|c| c.is_whitespace() || matches!(c, '\u{200b}' | '\u{200c}' | '\u{fffc}'))
            })
            .map_or(1, |text| text.chars().count());
          for _ in 0..count {
            self.warn("document_reference_normalized");
            Self::append(para, &label, self.span_props(span, Some(target.url.clone())))?;
          }
          continue;
        }
        self.warn("document_reference_omitted");
        "[Unavailable document]".into()
      } else if let Some(note) = &span.footnote {
        self.warn("footnote_reference_normalized");
        format!("[{}]", note.label)
      } else {
        if span.text.is_none() {
          self.warn("inline_object_omitted");
        }
        span.text.clone().unwrap_or_default()
      };
      let mut props = self.span_props(span, link);
      if props.link.is_some() {
        props.underline.get_or_insert(Underline::Single);
      }
      if span.code {
        props.shading = props
          .shading
          .or_else(|| self.fonts.table_fill.as_deref().and_then(Rgb::parse));
      }
      if let Some(tone) = &span.label_tone {
        self.label_tone(&mut props, tone);
      }
      Self::append(para, &text, props)?;
    }
    Ok(())
  }

  fn next_note_number(&mut self, kind: wordcraft_doc::para::NoteKind) -> u32 {
    let index = usize::from(kind == wordcraft_doc::para::NoteKind::Endnote);
    self.note_numbers[index] += 1;
    self.note_numbers[index]
  }

  fn annotation(&mut self, anchor: &mut Paragraph, field: NativeTextField) -> Result<(), ImportError> {
    self.warn("annotation_note_normalized");
    if self.in_note {
      // Word has no nested footnotes. Keep the whole rich body at its position
      // within the containing note rather than inventing a dangling reference.
      Self::append(anchor, " [Annotation: ", CharProps::default())?;
      self.field(anchor, &field)?;
      Self::append(anchor, "]", CharProps::default())?;
    } else {
      self.in_note = true;
      let mut body = Paragraph::new();
      let result = self.field(&mut body, &field);
      self.in_note = false;
      result?;
      let id = self
        .document
        .add_part(wordcraft_doc::PartKind::Footnote, vec![para_block(body)]);
      self.next_note_number(wordcraft_doc::para::NoteKind::Footnote);
      anchor
        .insert_object(
          anchor.text.len(),
          InlineObject::NoteRef {
            id,
            kind: wordcraft_doc::para::NoteKind::Footnote,
            custom: String::new(),
          },
          &CharProps::default(),
        )
        .map_err(|_| ImportError::Conversion)?;
    }
    Ok(())
  }

  fn push(&mut self, paragraph: Paragraph) {
    let mut paragraph = paragraph;
    if self
      .document
      .body
      .last()
      .is_some_and(|block| matches!(&**block, wordcraft_doc::Block::Table(_)))
    {
      paragraph.props.space_before = Some(paragraph.props.space_before.unwrap_or_default().max(CALLOUT_PADDING_PT));
    }
    if (self.indent > 0.0 || self.list_level > 0) && paragraph.props.numbering.is_none() {
      paragraph.props.indent_left = Some(self.indent + self.list_level as f32 * super::CONTENT_INDENT);
    }
    if !paragraph.text.trim().is_empty() {
      self.usable += 1;
    }
    self.document.body.push(para_block(paragraph));
  }

  fn equation(&mut self, paragraph: &mut Paragraph, source: &str, display: bool) -> Result<(), ImportError> {
    if source.trim().is_empty() {
      self.warn("formula_omitted");
    } else if let Some(math) = super::math::from_latex(source) {
      paragraph
        .insert_object(
          paragraph.text.len(),
          InlineObject::Equation {
            linear: wordcraft_doc::math::to_linear(&math.nodes),
            display,
            math,
          },
          &CharProps::default(),
        )
        .map_err(|_| ImportError::Conversion)?;
    } else {
      Self::append(paragraph, &format!("[Formula: {source}]"), CharProps::default())?;
      self.warn("formula_structure_normalized");
    }
    Ok(())
  }

  fn blocks(&mut self, blocks: &[Block], depth: usize) -> Result<(), ImportError> {
    if depth > 64 {
      return Err(ImportError::TooLarge);
    }
    for block in blocks {
      let id = block.block_id();
      if let Some(fallback) = self.references.fallbacks.remove(id) {
        self.warn(fallback.code);
        if !fallback.label.is_empty() {
          let mut paragraph = Paragraph::with_text(
            &fallback.label,
            CharProps {
              link: fallback.url,
              ..Default::default()
            },
          );
          if let Some(explanation) = fallback.explanation {
            Self::append(&mut paragraph, &format!(" — {explanation}"), CharProps::default())?;
          }
          let paragraph = self.bookmarked(paragraph, id)?;
          self.push(paragraph);
        }
        continue;
      }
      if let Some(target) = self.references.blocks.get(id).cloned() {
        self.warn("document_reference_normalized");
        let paragraph = self.bookmarked(
          Paragraph::with_text(
            &target.label,
            CharProps {
              link: Some(target.url),
              ..Default::default()
            },
          ),
          id,
        )?;
        self.push(paragraph);
        continue;
      }
      if self.references.unavailable_blocks.contains(id) {
        self.warn("document_reference_omitted");
        let paragraph = self.bookmarked(
          Paragraph::with_text("[Unavailable reference]", CharProps::default()),
          id,
        )?;
        self.push(paragraph);
        continue;
      }
      match block {
        Block::Paragraph { block_id, text, .. }
        | Block::Quote { block_id, text }
        | Block::Heading { block_id, text, .. } => {
          let mut paragraph = self.paragraph(block_id, text)?;
          match block {
            Block::Heading { level, .. } => paragraph.props.style = Some(format!("Heading{}", level.clamp(&1, &6))),
            Block::Quote { .. } => paragraph.props.style = Some("Quote".into()),
            _ => {}
          }
          self.push(paragraph);
        }
        Block::Divider { .. } => {
          let mut paragraph = Paragraph::new();
          paragraph.props.borders = Some(Borders {
            bottom: Some(Border::single(0.75)),
            ..Default::default()
          });
          self.push(paragraph);
          self.usable += 1;
        }
        Block::List { list, .. } => {
          let numbered = list.kind == PublicListKind::Numbered;
          let number = Arc::make_mut(&mut self.document.numbering).add_list(if numbered {
            ListKind::Numbered
          } else {
            ListKind::Bullet
          });
          if numbered {
            let definition = Arc::make_mut(&mut self.document.numbering)
              .abstracts
              .last_mut()
              .ok_or(ImportError::Conversion)?;
            for (index, level) in definition.levels.iter_mut().enumerate() {
              level.format = wordcraft_doc::section::NumFormat::Decimal;
              level.text = format!("%{}.", index + 1);
            }
          }
          let mut current = number;
          let mut expected = 1u64;
          for item in &list.items {
            let mut paragraph = self.paragraph(&item.block_id, &item.text)?;
            if list.kind == PublicListKind::Todo {
              let checked = item.todo_checked == Some(true);
              let mut kind = wordcraft_doc::ControlKind::check_box();
              if let wordcraft_doc::ControlKind::CheckBox { checked: value, .. } = &mut kind {
                *value = checked;
              }
              paragraph
                .insert_object(
                  0,
                  InlineObject::ControlStart {
                    control: Box::new(wordcraft_doc::ContentControl::new(kind)),
                  },
                  &CharProps::default(),
                )
                .map_err(|_| ImportError::Conversion)?;
              paragraph
                .insert_text(
                  wordcraft_doc::para::OBJ.len_utf8(),
                  if checked { "☒" } else { "☐" },
                  &CharProps::default(),
                )
                .map_err(|_| ImportError::Conversion)?;
              paragraph
                .insert_object(
                  wordcraft_doc::para::OBJ.len_utf8() + "☐".len(),
                  InlineObject::ControlEnd,
                  &CharProps::default(),
                )
                .map_err(|_| ImportError::Conversion)?;
              paragraph
                .insert_text(
                  wordcraft_doc::para::OBJ.len_utf8() * 2 + "☐".len(),
                  " ",
                  &CharProps::default(),
                )
                .map_err(|_| ImportError::Conversion)?;
              paragraph.props.indent_left = Some(self.indent + self.list_level as f32 * super::CONTENT_INDENT);
            } else {
              let order = self
                .source
                .native_text
                .get(&item.block_id)
                .and_then(|n| n.properties.get("order"))
                .and_then(|o| o.as_f64())
                .filter(|n| n.is_finite() && *n >= 0.0)
                .map(|n| n as u64)
                .unwrap_or(expected);
              if numbered && order != expected {
                current = Arc::make_mut(&mut self.document.numbering)
                  .restart(number)
                  .ok_or(ImportError::Conversion)?;
                let value = u32::try_from(order).unwrap_or_else(|_| {
                  self.warn("numbering_value_normalized");
                  u32::MAX
                });
                Arc::make_mut(&mut self.document.numbering)
                  .nums
                  .last_mut()
                  .ok_or(ImportError::Conversion)?
                  .start_overrides = vec![(self.list_level.min(8) as u8, value)];
              }
              expected = order.saturating_add(1);
              paragraph.props.indent_left = Some(self.indent + (self.list_level + 1) as f32 * 36.0);
              paragraph.props.indent_first = Some(-18.0);
              paragraph.props.numbering = Some(NumRef {
                num: current,
                level: self.list_level.min(8) as u8,
              });
            }
            self.push(paragraph);
            self.list_level += 1;
            self.blocks(&item.children, depth + 1)?;
            self.list_level -= 1;
          }
        }
        Block::Table {
          block_id,
          rows,
          header_rows,
          appearance,
          density,
          cell_spans,
        } => {
          let identity = self.source.native_tables.get(block_id).cloned();
          let fields = self
            .source
            .native_text
            .get(block_id)
            .map(|n| n.fields.clone())
            .unwrap_or_default();
          let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
          if columns == 0 {
            self.warn("empty_table_omitted");
            continue;
          }
          if columns > 63 {
            // Word's table grid has at most 63 columns. Preserve readable cell
            // bodies instead of writing an invalid table or dropping columns.
            self.warn("table_structure_normalized");
            for row in rows {
              for cell in row {
                let paragraph = self.paragraph("", cell)?;
                self.push(paragraph);
              }
            }
            continue;
          }
          let properties = self
            .source
            .native_text
            .get(block_id)
            .map(|block| block.properties.clone())
            .unwrap_or_default();
          let available = self.text_width();
          let widths = (0..columns)
            .map(|column| {
              identity
                .as_ref()
                .and_then(|identity| identity.column_ids.get(column))
                .and_then(|id| properties.get("columns")?.get(id)?.get("width")?.as_f64())
                .filter(|width| width.is_finite() && *width > 0.0)
                .map(|width| width.clamp(1.0, 100_000.0))
                .unwrap_or(160.0) as f32
            })
            .collect::<Vec<_>>();
          let total = widths.iter().sum::<f32>();
          let grid = if total.is_finite() && total > 0.0 {
            widths.into_iter().map(|width| width / total * available).collect()
          } else {
            vec![available / columns.max(1) as f32; columns]
          };
          let mut table = Table {
            grid,
            ..Default::default()
          };
          table.props.width = Some(available);
          table.props.fixed = true;
          table.props.look = wordcraft_doc::props::TableLook {
            header_row: header_rows.unwrap_or(0) > 0,
            total_row: false,
            banded_rows: false,
            first_column: false,
            last_column: false,
            banded_columns: false,
          };
          let font_size = self
            .fonts
            .typography
            .get("Normal")
            .map_or(11.0, |typography| word_font_size(typography.style.size_px));
          let inset = font_size
            * if *density == Some(myoxus_public_render::ir::TableDensity::Compact) {
              0.25
            } else {
              0.5
            };
          table.props.cell_margins = Some([inset, inset, inset, inset]);
          let line = Border {
            color: self
              .fonts
              .table_rule
              .as_deref()
              .and_then(wordcraft_doc::props::Rgb::parse),
            ..Border::single(0.5)
          };
          let none = Border::default();
          table.props.borders = Some(match appearance {
            Some(myoxus_public_render::ir::TableAppearance::Plain) => Borders {
              top: Some(none),
              bottom: Some(none),
              left: Some(none),
              right: Some(none),
              between: Some(none),
              inside_v: Some(none),
            },
            Some(myoxus_public_render::ir::TableAppearance::Ruled) => Borders {
              top: Some(line),
              bottom: Some(line),
              left: Some(none),
              right: Some(none),
              between: Some(line),
              inside_v: Some(none),
            },
            _ => Borders {
              top: Some(line),
              bottom: Some(line),
              left: Some(line),
              right: Some(line),
              between: Some(line),
              inside_v: Some(line),
            },
          });
          if self.indent > 0.0 || self.list_level > 0 {
            table.props.indent = Some(self.indent + self.list_level as f32 * super::CONTENT_INDENT);
          }
          let normalized_spans =
            yjs::table_spans::normalize_table_spans(rows.len(), columns, cell_spans.iter().copied());
          let anchor_spans: std::collections::HashMap<(usize, usize), (usize, usize)> = normalized_spans
            .iter()
            .map(|s| ((s.row, s.column), (s.colspan, s.rowspan)))
            .collect();
          let mut covered_by: std::collections::HashMap<(usize, usize), (usize, usize, usize)> =
            std::collections::HashMap::new();
          for s in &normalized_spans {
            for dr in 0..s.rowspan {
              for dc in 0..s.colspan {
                if dr != 0 || dc != 0 {
                  covered_by.insert((s.row + dr, s.column + dc), (s.row, s.column, s.colspan));
                }
              }
            }
          }
          let mut anchor_fills: std::collections::HashMap<(usize, usize), Option<wordcraft_doc::props::Rgb>> =
            std::collections::HashMap::new();
          let field_by_cell: std::collections::HashMap<(&str, &str), _> = fields
            .iter()
            .filter_map(|f| Some(((f.row_id.as_deref()?, f.column_id.as_deref()?), f)))
            .collect();
          for (row_index, row) in rows.iter().enumerate() {
            let mut output = Row::default();
            output.props.header = row_index < header_rows.unwrap_or(0);
            // Keep ordinary rows atomic; Word owns overflow for a row larger
            // than a page. Splitting every row makes continuation pages begin
            // with detached value text and no identifying first-column value.
            output.props.cant_split = true;
            for (column_index, cell) in row.iter().enumerate() {
              if let Some(&(ar, ac, acs)) = covered_by.get(&(row_index, column_index)) {
                if ar == row_index || column_index > ac {
                  // Covered horizontally by an earlier cell's `gridSpan` on this row.
                  continue;
                }
                let mut cont = Cell::empty();
                cont.props.span = acs as u32;
                cont.props.vmerge = wordcraft_doc::props::VMerge::Continue;
                cont.props.shading = anchor_fills.get(&(ar, ac)).copied().flatten();
                let width: f32 = (ac..ac + acs).filter_map(|i| table.grid.get(i).copied()).sum();
                cont.props.width = (width > 0.0).then_some(width);
                cont.blocks = vec![para_block(Paragraph::new().styled("MyoxusTable"))];
                output.cells.push(cont);
                continue;
              }
              let (cs, rs) = anchor_spans.get(&(row_index, column_index)).copied().unwrap_or((1, 1));
              let native = identity.as_ref().and_then(|identity| {
                let r = identity.row_ids.get(row_index)?.as_str();
                let c = identity.column_ids.get(column_index)?.as_str();
                field_by_cell.get(&(r, c)).copied()
              });
              let mut paragraph = Paragraph::new();
              if let Some(field) = native {
                self.field(&mut paragraph, field)?;
              } else {
                paragraph = self.paragraph("", cell)?;
              }
              let mut authored_fill = None;
              let coordinate = identity
                .as_ref()
                .and_then(|identity| Some((identity.row_ids.get(row_index)?, identity.column_ids.get(column_index)?)));
              if let Some((row_id, column_id)) = coordinate {
                paragraph.props.align = properties
                  .get("columns")
                  .and_then(|v| v.get(column_id))
                  .and_then(|v| v.get("textAlign"))
                  .and_then(serde_json::Value::as_str)
                  .and_then(formatting::alignment);
                let fill = properties
                  .get("cells")
                  .and_then(|v| v.get(format!("{row_id}:{column_id}")))
                  .and_then(|v| v.get("backgroundColor"))
                  .or_else(|| properties.get("columns")?.get(column_id)?.get("backgroundColor"))
                  .or_else(|| properties.get("rows")?.get(row_id)?.get("backgroundColor"))
                  .and_then(serde_json::Value::as_str);
                // Native precedence is cell > column > row; headers supply
                // only a default, never erase an authored fill.
                if let Some(fill) = fill {
                  authored_fill = self.color(fill);
                }
              }
              if !paragraph.text.trim().is_empty() {
                self.usable += 1;
              }
              if row_index == 0 && column_index == 0 {
                paragraph = self.bookmarked(paragraph, block_id)?;
              }
              let mut cell = Cell::empty();
              cell.props.shading = authored_fill;
              if cs > 1 {
                cell.props.span = cs as u32;
              }
              if rs > 1 {
                cell.props.vmerge = wordcraft_doc::props::VMerge::Restart;
              }
              let width: f32 = (column_index..column_index + cs)
                .filter_map(|i| table.grid.get(i).copied())
                .sum();
              cell.props.width = (width > 0.0).then_some(width);
              paragraph.props.style = Some("MyoxusTable".into());
              if output.props.header {
                cell.props.shading = cell.props.shading.or_else(|| {
                  self
                    .fonts
                    .table_fill
                    .as_deref()
                    .and_then(wordcraft_doc::props::Rgb::parse)
                });
                for run in &mut paragraph.runs {
                  run.props.bold = Some(true);
                }
              }
              if let Some(fill) = cell.props.shading {
                let foreground = myoxus_domain::color::adaptive_foreground(&format!("#{}", fill.hex()));
                for run in &mut paragraph.runs {
                  run.props.color.get_or_insert(TextColor::parse(foreground).unwrap());
                }
              }
              if rs > 1 {
                anchor_fills.insert((row_index, column_index), cell.props.shading);
              }
              cell.blocks = vec![para_block(paragraph)];
              output.cells.push(cell);
            }
            table.rows.push(output);
          }
          self.document.body.push(Arc::new(wordcraft_doc::Block::Table(table)));
        }
        Block::Image { block_id, asset, .. } => {
          if let Some((name, width, height)) = self.figures.get(&asset.source).cloned() {
            let (width, height) = self.image_dimensions(block_id, width, height);
            self.figure(name, width, height, &asset.alt)?;
            continue;
          }
          if let Some(source) = self.images.get(asset.source.trim().trim_start_matches('/')) {
            if self.target == OfficeExportFormat::Odt && image::guess_format(source).is_err() {
              let outlined = self
                .fonts
                .visuals
                .as_ref()
                .and_then(|(context, policy)| context.outline_svg(source, policy).ok());
              let Some(svg) = outlined else {
                self.image_fallback("unsupported_image_omitted", &asset.alt);
                continue;
              };
              let Some((svg_width, svg_height)) = svg_intrinsic_dimensions_px(&svg) else {
                self.image_fallback("unsupported_image_omitted", &asset.alt);
                continue;
              };
              let width = (svg_width * 0.75).min(468.0);
              let height = width * svg_height / svg_width;
              let name = self.document.add_media(svg, "svg");
              self.figures.insert(asset.source.clone(), (name.clone(), width, height));
              let (width, height) = self.image_dimensions(block_id, width, height);
              self.figure(name, width, height, &asset.alt)?;
              continue;
            }
            let Some((bytes, format, pixel_width, pixel_height)) = self.document_image(source) else {
              self.image_fallback("unsupported_image_omitted", &asset.alt);
              continue;
            };
            let name = format!(
              "image-{}.{}",
              self.document.media.len(),
              if format == image::ImageFormat::Png {
                "png"
              } else {
                "jpg"
              }
            );
            let width = (pixel_width as f32 * 0.75).min(468.0);
            let height = width * pixel_height as f32 / pixel_width.max(1) as f32;
            self.document.media.insert(name.clone(), Arc::new(bytes));
            let name = if image::guess_format(source).is_err() {
              if let Some((context, policy)) = self.fonts.visuals.as_ref()
                && let Ok(svg) = context.outline_svg(source, policy)
              {
                let vector = self.document.add_media(svg, "svg");
                self.document.pair_svg(name, vector)
              } else {
                // Keep the already-validated PNG fallback rather than aborting the whole DOCX export.
                self.warn("vector_image_fallback_normalized");
                name
              }
            } else {
              name
            };
            self.figures.insert(asset.source.clone(), (name.clone(), width, height));
            let (width, height) = self.image_dimensions(block_id, width, height);
            self.figure(name, width, height, &asset.alt)?;
          } else {
            self.image_fallback("unavailable_image_omitted", &asset.alt);
          }
        }
        Block::Code {
          block_id,
          text,
          native_latex: true,
          ..
        } => {
          let mut paragraph = Paragraph::new();
          let complete = self
            .source
            .native_text
            .get(block_id)
            .and_then(|block| block.fields.iter().find(|field| field.field == "source"))
            .map(|field| {
              field
                .spans
                .iter()
                .filter_map(|span| span.text.as_deref())
                .collect::<String>()
            });
          self.equation(&mut paragraph, complete.as_deref().unwrap_or(text), true)?;
          let paragraph = self.bookmarked(paragraph, block_id)?;
          self.push(paragraph);
        }
        Block::Code {
          block_id,
          text,
          language,
          ..
        } => {
          if language
            .as_deref()
            .is_some_and(|language| !matches!(language, "" | "plaintext" | "text"))
          {
            self.warn("code_language_normalized");
          }
          let mut paragraph = Paragraph::new().styled("MyoxusCode");
          let props = CharProps {
            font: Some(self.fonts.mono.clone()),
            ..Default::default()
          };
          let dark_background = self
            .fonts
            .table_fill
            .as_deref()
            .is_some_and(|fill| myoxus_domain::color::adaptive_foreground(fill) == "#ffffff");
          if let Some(spans) =
            myoxus_public_render::highlight::highlight_code(language.as_deref(), text, dark_background)
          {
            for span in spans {
              let mut color = Rgb(span.color[0], span.color[1], span.color[2]);
              // Syntax palettes assume their own background. Retain their hues
              // only where they remain readable on the actual theme code fill.
              if let Some(fill) = self.fonts.table_fill.as_deref()
                && myoxus_domain::color::contrast_ratio(&format!("#{}", color.hex()), fill)
                  .is_some_and(|ratio| ratio < 4.5)
              {
                color = Rgb::parse(myoxus_domain::color::adaptive_foreground(fill)).unwrap();
              }
              let part = Paragraph::with_text(
                span.text,
                CharProps {
                  color: Some(TextColor::Rgb(color)),
                  ..props.clone()
                },
              );
              // Build once instead of repeatedly normalizing the growing block.
              paragraph.text.push_str(&part.text);
              paragraph.runs.extend(part.runs);
            }
          } else {
            Self::append(&mut paragraph, text, props)?;
          }
          self.push_code(paragraph, block_id)?;
        }
        Block::Mermaid {
          block_id,
          source,
          title,
          caption,
        } => {
          use myoxus_pdf_export::mermaid::{MermaidExportRenderer, MermanSvgRenderer};
          let label = [title.as_str(), caption.as_str()]
            .into_iter()
            .filter(|label| !label.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
          if self.target == OfficeExportFormat::Odt {
            let vector = self.fonts.visuals.as_ref().and_then(|(context, policy)| {
              if source.len() > policy.max_mermaid_source_bytes {
                return None;
              }
              let svg = MermanSvgRenderer.render_svg(source, block_id).ok()?;
              let outlined = context.outline_svg(svg.as_bytes(), policy).ok()?;
              let (svg_width, svg_height) = svg_intrinsic_dimensions_px(&outlined)?;
              Some((outlined, svg_width, svg_height))
            });
            if let Some((svg, svg_width, svg_height)) = vector {
              let width = (svg_width * 0.75).min(468.0);
              let height = width * svg_height / svg_width;
              let name = self.document.add_media(svg, "svg");
              self.figure(name, width, height, &label)?;
              self.warn("diagram_normalized");
              continue;
            }
          } else {
            let figure = self.fonts.visuals.as_ref().and_then(|(context, policy)| {
              if source.len() > policy.max_mermaid_source_bytes {
                return None;
              }
              let svg = MermanSvgRenderer.render_svg(source, block_id).ok()?;
              Some((
                context.rasterize_svg(svg.as_bytes(), policy).ok()?,
                context.outline_svg(svg.as_bytes(), policy).ok()?,
              ))
            });
            if let Some((png, svg)) = figure {
              let image = image::load_from_memory(&png).map_err(|_| ImportError::Conversion)?;
              let width = (image.width() as f32 * 0.75).min(468.0);
              let height = width * image.height() as f32 / image.width().max(1) as f32;
              let name = format!("diagram-{}.png", self.document.media.len());
              self.document.media.insert(name.clone(), Arc::new(png));
              let vector = self.document.add_media(svg, "svg");
              let name = self.document.pair_svg(name, vector);
              self.figure(name, width, height, &label)?;
              self.warn("diagram_normalized");
              continue;
            }
          }
          self.warn("diagram_image_omitted");
          self.push(Paragraph::with_text(
            &format!("[Diagram source: {label}]\n{source}"),
            CharProps {
              font: Some(self.fonts.mono.clone()),
              ..Default::default()
            },
          ));
        }
        Block::Callout {
          block_id,
          text,
          children,
          native_callout,
          ..
        } => {
          if native_callout
            .kind
            .as_deref()
            .is_some_and(|kind| !matches!(kind, "" | "note"))
            || native_callout.foldable == Some(true)
          {
            self.warn("callout_variant_normalized");
          }
          let frame_start = self.document.body.len();
          let frame_width = self.text_width();
          let frame_inset = self.frame_inset;
          self.frame_inset += 2.0 * CALLOUT_PADDING_PT;
          let mut paragraph = self.paragraph(block_id, text)?.styled("MyoxusCallout");
          let has_body = !paragraph.final_text().is_empty();
          let mut header_end = None;
          let (fill, rule, appearance) = self.callout_colors(block_id);
          let authored_title = native_callout.title.as_ref().filter(|t| !t.trim().is_empty()).cloned();
          let display_title = authored_title.clone().or_else(|| {
            let kind = native_callout.kind.as_deref()?.trim();
            if kind.is_empty() {
              return None;
            }
            let mut chars = kind.chars();
            let first = chars.next()?;
            Some(format!("{}{}", first.to_uppercase(), chars.as_str()))
          });
          if let Some(title) = display_title.as_ref() {
            if authored_title.is_some() {
              self.warn("callout_title_normalized");
            }
            let label = if !has_body { title.clone() } else { format!("{title}\n") };
            header_end = has_body.then_some(label.len());
            paragraph
              .insert_text(
                0,
                &label,
                &CharProps {
                  bold: Some(true),
                  ..Default::default()
                },
              )
              .map_err(|_| ImportError::Conversion)?;
          }
          let icon_len = self.callout_icon(&mut paragraph, block_id, fill, display_title.is_some())?;
          header_end = header_end.map(|end| end + icon_len);

          let frame_indent = self.indent + self.list_level as f32 * super::CONTENT_INDENT;
          if let Some(end) = header_end {
            // A real header paragraph can stay with the first body line without
            // forcing a long callout onto a new page as an unsplittable table row.
            let body = paragraph.split_off(end).map_err(|_| ImportError::Conversion)?;
            paragraph.delete(end - 1, end).map_err(|_| ImportError::Conversion)?;
            paragraph.props.keep_next = Some(true);
            paragraph.props.keep_lines = Some(true);
            paragraph.props.space_after = Some(self.document.styles.default_chr.size.unwrap_or(11.0) * 0.35);
            self.push(paragraph);
            self.push(body);
          } else {
            if display_title.is_some() && !children.is_empty() {
              paragraph.props.keep_next = Some(true);
              paragraph.props.keep_lines = Some(true);
            }
            self.push(paragraph);
          }
          let (indent, list_level) = (self.indent, self.list_level);
          self.indent += (self.list_level + 1) as f32 * super::CONTENT_INDENT;
          self.list_level = 0;
          self.blocks(children, depth + 1)?;
          (self.indent, self.list_level) = (indent, list_level);
          self.frame_inset = frame_inset;
          self.finish_callout_frame(frame_start, frame_indent, frame_width, fill, rule, appearance);
        }
        Block::FootnoteDefinition {
          block_id,
          label,
          children,
          ..
        } => {
          if !self.in_note
            && let Some((id, _, _)) = self.notes.get(block_id).copied()
          {
            // Use the same block encoder and asset/numbering owners in the note
            // story, retaining rich bodies without duplicating main-body text.
            let outer = std::mem::take(&mut self.document.body);
            let (indent, list_level, frame_inset) = (self.indent, self.list_level, self.frame_inset);
            (self.indent, self.list_level, self.frame_inset) = (0.0, 0, 0.0);
            self.in_note = true;
            self.blocks(children, depth + 1)?;
            let body = std::mem::replace(&mut self.document.body, outer);
            self.in_note = false;
            (self.indent, self.list_level, self.frame_inset) = (indent, list_level, frame_inset);
            self.document.parts.get_mut(&id).ok_or(ImportError::Conversion)?.blocks = body;
          } else {
            self.warn("footnote_body_normalized");
            self.push(Paragraph::with_text(&format!("[Note {label}]"), CharProps::default()));
            self.blocks(children, depth + 1)?;
          }
        }
        Block::BookmarkCard {
          block_id, title, url, ..
        } => {
          // A reading-IR attachment can look like a bookmark whose destination
          // is only a storage key. Without an admitted native fallback, neither
          // that key nor its cached filename is authorized portable content.
          if safe_link(Some(url)).is_none() {
            self.warn("media_reference_omitted");
            self.push(Paragraph::with_text("[Reference unavailable]", CharProps::default()));
            continue;
          }
          self.warn("bookmark_normalized");
          let link = self.link(Some(url));
          let paragraph = self.bookmarked(
            Paragraph::with_text(
              title,
              CharProps {
                underline: Some(Underline::Single),
                color: self.color("link-default").map(TextColor::Rgb),
                link,
                ..Default::default()
              },
            ),
            block_id,
          )?;
          self.push(paragraph);
        }
        Block::Bpmn { title, .. } => {
          // Preserve BPMN placeholder privacy in DOCX/ODT exports; never export raw XML.
          let label = format!(
            "BPMN: {}",
            if title.trim().is_empty() {
              "BPMN Diagram"
            } else {
              title.trim()
            }
          );
          self.warn("unsupported_block_omitted");
          self.push(Paragraph::with_text(&label, CharProps::default()));
        }
        Block::Attachment { .. } => {
          // Only admitted ReadableFallbacks (handled above) may emit attachment metadata.
          self.warn("media_reference_omitted");
          self.push(Paragraph::with_text("[Reference unavailable]", CharProps::default()));
        }
        Block::EmbedSyncedDoc { .. }
        | Block::DocumentIndex { .. }
        | Block::Event { .. }
        | Block::TablePlaceholder { .. }
        | Block::OpaqueReference { .. }
        | Block::UnsupportedBlock { .. }
        | Block::TableOfContents { .. } => self.warn("unsupported_block_omitted"),
      }
    }
    Ok(())
  }

  fn figure(&mut self, name: String, width: f32, height: f32, alt: &str) -> Result<(), ImportError> {
    let section = &self.document.last_section;
    let available_height = (section.page_h - section.margin_top - section.margin_bottom) * 0.9;
    let scale = (self.text_width() / width).min(available_height / height).min(1.0);
    let (width, height) = (width * scale, height * scale);
    let mut paragraph = Paragraph::new();
    paragraph.props.keep_next = Some(!alt.is_empty());
    paragraph
      .insert_object(
        0,
        InlineObject::Image {
          media: name,
          w: width,
          h: height,
          alt: alt.to_string(),
          float: Default::default(),
          crop: [0.0; 4],
          fx: Default::default(),
          ole: None,
        },
        &CharProps::default(),
      )
      .map_err(|_| ImportError::Conversion)?;
    self.push(paragraph);
    if !alt.is_empty() {
      self.push(Paragraph::with_text(alt, CharProps::default()).styled("Caption"));
    }
    Ok(())
  }

  fn document_image(&self, source: &[u8]) -> Option<(Vec<u8>, image::ImageFormat, u32, u32)> {
    if let Ok(format) = image::guess_format(source) {
      let (width, height) = image::ImageReader::with_format(std::io::Cursor::new(source), format)
        .into_dimensions()
        .ok()?;
      if u64::from(width) * u64::from(height) > 32_000_000 {
        return None;
      }
      if format == image::ImageFormat::WebP
        && myoxus_public_render::preview::validate_webp_dimensions(source, 32_000_000)
          .is_none_or(|(ww, wh)| ww != width || wh != height)
      {
        return None;
      }
      let mut reader = image::ImageReader::with_format(std::io::Cursor::new(source), format);
      let mut limits = image::Limits::default();
      limits.max_alloc = Some(128 * 1024 * 1024);
      reader.limits(limits);
      let image = reader.decode().ok()?;
      if u64::from(image.width()) * u64::from(image.height()) > 32_000_000 {
        return None;
      }
      if matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg) {
        return Some((source.to_vec(), format, width, height));
      }
      let mut png = std::io::Cursor::new(Vec::new());
      image.write_to(&mut png, image::ImageFormat::Png).ok()?;
      return Some((png.into_inner(), image::ImageFormat::Png, width, height));
    }
    let (context, policy) = self.fonts.visuals.as_ref()?;
    context.rasterize_svg(source, policy).ok().and_then(|png| {
      let (width, height) = image::ImageReader::with_format(std::io::Cursor::new(&png), image::ImageFormat::Png)
        .into_dimensions()
        .ok()?;
      Some((png, image::ImageFormat::Png, width, height))
    })
  }

  fn text_width(&self) -> f32 {
    let section = &self.document.last_section;
    (section.page_w
      - section.margin_left
      - section.margin_right
      - self.indent
      - self.list_level as f32 * super::CONTENT_INDENT
      - self.frame_inset)
      .max(36.0)
  }

  fn link(&mut self, value: Option<&str>) -> Option<String> {
    if let Some(value) = value.and_then(|value| value.strip_prefix("?blockIds=")) {
      let target = urlencoding::decode(value)
        .ok()
        .and_then(|id| self.block_bookmarks.get(id.as_ref()));
      if let Some(name) = target {
        return Some(format!("#{name}"));
      }
      self.warn("bookmark_target_normalized");
      return None;
    }
    let link = safe_link(value);
    if value.is_some() && link.is_none() {
      self.warn("link_destination_normalized");
    }
    link
  }

  fn image_fallback(&mut self, code: &'static str, alt: &str) {
    self.warn(code);
    if !alt.is_empty() {
      self.push(Paragraph::with_text(
        &format!("[Image unavailable: {alt}]"),
        CharProps::default(),
      ));
    }
  }
}

fn safe_link(value: Option<&str>) -> Option<String> {
  value
    .filter(|value| url::Url::parse(value).is_ok_and(|u| matches!(u.scheme(), "http" | "https" | "mailto")))
    .map(str::to_string)
}

#[cfg(test)]
pub(super) fn assert_valid_docx_package(bytes: &[u8]) {
  use std::collections::BTreeSet;
  use std::io::Read;

  fn parse_xml_entries<F: FnMut(&quick_xml::events::BytesStart<'_>)>(xml: &[u8], label: &str, mut on_start: F) {
    let mut reader = quick_xml::Reader::from_reader(xml);
    let mut buf = Vec::new();
    loop {
      match reader.read_event_into(&mut buf) {
        Ok(quick_xml::events::Event::Start(e)) | Ok(quick_xml::events::Event::Empty(e)) => on_start(&e),
        Ok(quick_xml::events::Event::Eof) => break,
        Ok(_) => {}
        Err(err) => panic!("malformed XML in {label}: {err}"),
      }
      buf.clear();
    }
  }

  fn resolve_rel_target(rels_path: &str, target: &str) -> String {
    let base_dir = rels_path
      .strip_suffix(".rels")
      .and_then(|p| p.rsplit_once("/_rels/").map(|(dir, _)| dir))
      .unwrap_or("");
    let raw = if let Some(abs) = target.strip_prefix('/') {
      abs.to_string()
    } else if base_dir.is_empty() {
      target.to_string()
    } else {
      format!("{base_dir}/{target}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for segment in raw.split('/') {
      match segment {
        "" | "." => {}
        ".." => {
          parts.pop().expect("relationship target escaped package root");
        }
        other => parts.push(other),
      }
    }
    parts.join("/")
  }

  let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("valid OOXML ZIP archive");
  let mut entries = BTreeSet::new();
  for idx in 0..archive.len() {
    let entry = archive.by_index(idx).expect("readable ZIP entry");
    let name = entry.name().expect("valid UTF-8 ZIP entry name").into_owned();
    assert!(
      !name.starts_with('/') && !name.split('/').any(|s| s == ".."),
      "unsafe ZIP path: {name}"
    );
    entries.insert(name);
  }
  for required in [
    "[Content_Types].xml",
    "_rels/.rels",
    "word/document.xml",
    "word/_rels/document.xml.rels",
  ] {
    assert!(entries.contains(required), "missing required OOXML part: {required}");
  }

  let mut read_part = |name: &str| -> Vec<u8> {
    let mut file = archive
      .by_name(name)
      .unwrap_or_else(|e| panic!("cannot open {name}: {e}"));
    let mut out = Vec::new();
    file.read_to_end(&mut out).expect("readable part bytes");
    out
  };

  let content_types = read_part("[Content_Types].xml");
  parse_xml_entries(&content_types, "[Content_Types].xml", |e| {
    if e.local_name().as_ref() == b"Override" {
      for attr in e.attributes().flatten() {
        if attr.key.local_name().as_ref() == b"PartName" {
          let part = String::from_utf8_lossy(&attr.value);
          let normalized = part.trim_start_matches('/');
          assert!(
            entries.contains(normalized),
            "Content_Types Override points to missing part: {normalized}"
          );
        }
      }
    }
  });

  let document_xml = read_part("word/document.xml");
  parse_xml_entries(&document_xml, "word/document.xml", |_| {});

  let rels_paths: Vec<String> = entries.iter().filter(|name| name.ends_with(".rels")).cloned().collect();
  for rels_path in rels_paths {
    let rels_xml = read_part(&rels_path);
    parse_xml_entries(&rels_xml, &rels_path, |e| {
      if e.local_name().as_ref() != b"Relationship" {
        return;
      }
      let mut target = None;
      let mut external = false;
      for attr in e.attributes().flatten() {
        match attr.key.local_name().as_ref() {
          b"Target" => target = Some(String::from_utf8_lossy(&attr.value).into_owned()),
          b"TargetMode" => external = attr.value.as_ref().eq_ignore_ascii_case(b"External"),
          _ => {}
        }
      }
      if !external && let Some(target) = target {
        let resolved = resolve_rel_target(&rels_path, &target);
        assert!(
          entries.contains(&resolved),
          "dangling relationship in {rels_path}: target `{target}` -> `{resolved}` missing from ZIP"
        );
      }
    });
  }

  wordcraft_docx::read(bytes).expect("exported DOCX must roundtrip cleanly through wordcraft_docx::read");
}

#[cfg(test)]
pub(super) fn encode_test_snapshot_with_visuals(
  snapshot: &[u8],
  assets: &[super::Asset],
  visuals: super::PreviewVisuals,
) -> ExportedDocx {
  let mut ir = crate::doc::content_projection::project_snapshot_for_export(
    uuid::Uuid::new_v4(),
    uuid::Uuid::new_v4(),
    "Fallback",
    snapshot,
  )
  .unwrap();
  let native = yjs::native_snapshot::document_to_export_snapshot(snapshot, "test", "Fallback").unwrap();
  enrich_presentation(&mut ir, Some(&native));
  encode_export(
    ExportSource {
      ir,
      images: assets
        .iter()
        .map(|asset| (asset.key.clone(), asset.bytes.to_vec()))
        .collect(),
      warnings: BTreeMap::new(),
      references: Default::default(),
    },
    ExportFonts {
      assets: Vec::new(),
      body: "Inter".into(),
      heading: "Inter".into(),
      mono: "Inter".into(),
      visuals: Some(visuals),
      typography: BTreeMap::new(),
      table_fill: None,
      table_ink: None,
      table_rule: None,
      colors: BTreeMap::new(),
    },
  )
  .unwrap()
}

#[cfg(test)]
pub(super) fn encode_test_snapshot(snapshot: &[u8], assets: &[super::Asset]) -> ExportedDocx {
  encode_test_snapshot_with_references(snapshot, assets, Default::default())
}

#[cfg(test)]
pub(super) fn encode_test_snapshot_with_references(
  snapshot: &[u8],
  assets: &[super::Asset],
  references: super::ExportReferencePresentation,
) -> ExportedDocx {
  let mut ir = crate::doc::content_projection::project_snapshot_for_export(
    uuid::Uuid::new_v4(),
    uuid::Uuid::new_v4(),
    "Fallback",
    snapshot,
  )
  .unwrap();
  let native = yjs::native_snapshot::document_to_export_snapshot(snapshot, "test", "Fallback").unwrap();
  enrich_presentation(&mut ir, Some(&native));
  encode_export(
    ExportSource {
      ir,
      images: assets
        .iter()
        .map(|asset| (asset.key.clone(), asset.bytes.to_vec()))
        .collect(),
      warnings: BTreeMap::new(),
      references,
    },
    ExportFonts {
      assets: Vec::new(),
      body: "Test Body".into(),
      heading: "Test Heading".into(),
      mono: "Test Mono".into(),
      visuals: None,
      typography: BTreeMap::new(),
      table_fill: None,
      table_ink: None,
      table_rule: None,
      colors: BTreeMap::new(),
    },
  )
  .unwrap()
}

#[cfg(test)]
mod figure_tests {
  use super::*;
  use myoxus_public_render::{
    PreparedPreviewContext, PreviewFont, PreviewPolicy, PreviewProjectionLimits, PreviewTheme,
  };

  #[test]
  fn theme_typography_and_compact_ruled_tables_keep_content_and_word_layout_contracts() {
    let mut builder = yjs::YjsDocumentBuilder::new("Styled content");
    let code =
      "// Readable syntax comment\nfn main() {\n\tlet greeting = \"Grüße <&>\";\n\n    println!(\"{greeting}\");\n}\n";
    builder.push_heading(1, &[yjs::YjsTextSegment::plain("Server heading")]);
    builder.push_table_with_header_rows(
      &[
        vec![
          vec![yjs::YjsTextSegment::plain("Column A")],
          vec![yjs::YjsTextSegment::plain("Column B")],
        ],
        vec![
          vec![yjs::YjsTextSegment::plain("Complete value A")],
          vec![yjs::YjsTextSegment::plain("Complete value B")],
        ],
      ],
      1,
    );
    builder.push_code("rust", code);
    builder.push_code("unknown-language", code);
    for name in ["yellow", "green", "pink", "orange", "blue"] {
      let mut marker = yjs::YjsTextSegment::plain(format!("Marker {name}"));
      marker.background = Some(format!("var(--myoxus-sem-text-marker-{name})"));
      builder.push_paragraph(&[marker]);
    }
    let mut background = yjs::YjsTextSegment::plain("Ordinary background");
    background.background = Some("#123456".into());
    builder.push_paragraph(&[background]);
    let mut ir = crate::doc::content_projection::project_snapshot_for_export(
      uuid::Uuid::nil(),
      uuid::Uuid::new_v4(),
      "Styled content",
      &builder.encode(),
    )
    .unwrap();
    let Block::Table {
      appearance, density, ..
    } = &mut ir.document.blocks[1]
    else {
      panic!("Native table");
    };
    *appearance = Some(myoxus_public_render::ir::TableAppearance::Ruled);
    *density = Some(myoxus_public_render::ir::TableDensity::Compact);
    let style = |size, weight| ExportTypography {
      family: "Inter".into(),
      style: myoxus_pdf_export::ir::ThemeTypographyStyle {
        font_weight: weight,
        font_style: "normal".into(),
        size_px: size,
        line_height: 1.4,
        letter_spacing_em: 0.0,
        text_transform: "none".into(),
        decoration: "none".into(),
      },
    };
    let output = encode_export(
      ExportSource {
        ir,
        images: BTreeMap::new(),
        warnings: BTreeMap::new(),
        references: Default::default(),
      },
      ExportFonts {
        assets: vec![
          wordcraft_docx::FontToEmbed {
            name: "Inter".into(),
            bold: false,
            italic: false,
            data: Arc::new(include_bytes!("../../../../static/fonts/inter-word-400.ttf").to_vec()),
          },
          wordcraft_docx::FontToEmbed {
            name: "JetBrains Mono".into(),
            bold: false,
            italic: false,
            data: Arc::new(include_bytes!("../../../../static/fonts/jetbrains-mono-word-400.ttf").to_vec()),
          },
        ],
        body: "Inter".into(),
        heading: "Inter".into(),
        mono: "JetBrains Mono".into(),
        visuals: None,
        typography: BTreeMap::from([
          ("Normal".into(), style(14.0, 400)),
          ("Heading1".into(), style(30.0, 700)),
          (
            "MyoxusCode".into(),
            ExportTypography {
              family: "JetBrains Mono".into(),
              ..style(13.0, 400)
            },
          ),
        ]),
        table_fill: Some("#112233".into()),
        table_ink: Some("#ffffff".into()),
        table_rule: Some("#556677".into()),
        colors: BTreeMap::new(),
      },
    )
    .unwrap();
    assert_valid_docx_package(&output.bytes);
    let word = wordcraft_docx::read(&output.bytes).unwrap();
    let embedded = wordcraft_docx::embedded_fonts(&word);
    assert_eq!(embedded.len(), 2, "Theme faces must survive the actual DOCX package");
    assert!(
      embedded
        .iter()
        .any(|f| f.name == "Inter" && f.data == include_bytes!("../../../../static/fonts/inter-word-400.ttf"))
    );
    assert!(embedded.iter().any(|f| f.name == "JetBrains Mono"
      && f.data == include_bytes!("../../../../static/fonts/jetbrains-mono-word-400.ttf")));
    assert!(word.settings.embed_fonts);
    assert_eq!(word.styles.default_chr.size, Some(11.0));
    let heading = word.styles.get("Heading1").unwrap();
    assert_eq!(heading.chr.font.as_deref(), Some("Inter"));
    assert_eq!(heading.chr.size, Some(22.0));
    assert_eq!(heading.chr.bold, Some(true));
    let wordcraft_doc::Block::Para(paragraph) = &*word.body[0] else {
      panic!("Heading paragraph");
    };
    assert_eq!(paragraph.final_text(), "Server heading");
    assert!(
      paragraph.runs.iter().all(|run| run.props.bold != Some(false)),
      "Unmarked source text must not cancel theme heading weight"
    );
    let wordcraft_doc::Block::Table(table) = &*word.body[1] else {
      panic!("Table");
    };
    assert!(table.rows[0].props.header && !table.rows[1].props.header);
    assert!(
      table.rows.iter().all(|row| row.props.cant_split),
      "Normal rows must not start continuation pages with detached value text"
    );
    assert_eq!(table.props.cell_margins, Some([2.75; 4]));
    assert!(table.props.borders.unwrap().between.unwrap().is_visible());
    assert!(!table.props.borders.unwrap().inside_v.unwrap().is_visible());
    assert_eq!(
      table.rows[0].cells[0].props.shading,
      wordcraft_doc::props::Rgb::parse("#112233")
    );
    let code_style = word.styles.get("MyoxusCode").unwrap();
    assert_eq!(code_style.chr.font.as_deref(), Some("JetBrains Mono"));
    assert_eq!(code_style.chr.size, Some(10.0));
    assert_eq!(
      code_style.para.line_spacing,
      Some(wordcraft_doc::props::LineSpacing::Multiple(1.0))
    );
    assert_eq!(code_style.para.shading, Rgb::parse("#112233"));
    assert!(code_style.para.space_before.unwrap() > 0.0 && code_style.para.space_after.unwrap() > 0.0);
    assert!(code_style.para.borders.unwrap().top.unwrap().is_visible());
    let marker_paragraphs = word
      .body
      .iter()
      .filter_map(|b| match &**b {
        wordcraft_doc::Block::Para(p) if p.final_text().starts_with("Marker ") => Some(p),
        _ => None,
      })
      .collect::<Vec<_>>();
    assert_eq!(marker_paragraphs.len(), 5);
    for (p, (expected_hl, expected_shd)) in marker_paragraphs.iter().zip([
      (Some(Highlight::Yellow), None),
      (Some(Highlight::BrightGreen), None),
      (Some(Highlight::Pink), None),
      (None, Rgb::parse("#ff9d00")),
      (Some(Highlight::Turquoise), None),
    ]) {
      assert!(
        p.run_ranges()
          .filter(|(range, _)| p.text[range.clone()].chars().any(|c| c != '\u{fffc}'))
          .all(|(_, props)| props.highlight == expected_hl && props.shading == expected_shd)
      );
    }
    let background = word
      .body
      .iter()
      .find_map(|b| match &**b {
        wordcraft_doc::Block::Para(p) if p.final_text() == "Ordinary background" => Some(p),
        _ => None,
      })
      .unwrap();
    assert!(
      background
        .run_ranges()
        .filter(|(range, _)| background.text[range.clone()].chars().any(|c| c != '\u{fffc}'))
        .all(|(_, props)| props.highlight.is_none() && props.shading == Rgb::parse("#123456"))
    );
    let code_paragraphs = word
      .body
      .iter()
      .filter_map(|b| match &**b {
        wordcraft_doc::Block::Para(p) if p.props.style.as_deref() == Some("MyoxusCode") => Some(p),
        _ => None,
      })
      .collect::<Vec<_>>();
    for (paragraph, highlighted) in code_paragraphs.into_iter().zip([true, false]) {
      assert_eq!(paragraph.final_text(), code);
      assert_eq!(paragraph.props.style.as_deref(), Some("MyoxusCode"));
      assert!(paragraph.runs.iter().all(|run| {
        word
          .styles
          .resolve_char(paragraph.props.style.as_deref(), &run.props)
          .font
          == "JetBrains Mono"
      }));
      let colors: std::collections::HashSet<_> = paragraph.runs.iter().filter_map(|run| run.props.color).collect();
      assert!(colors.iter().all(|color| {
        match color {
          TextColor::Rgb(color) => myoxus_domain::color::contrast_ratio(&format!("#{}", color.hex()), "#112233")
            .is_some_and(|ratio| ratio >= 4.5),
          _ => false,
        }
      }));
      assert_eq!(
        colors.len() > 1,
        highlighted,
        "Unknown languages retain uncoloured, complete source"
      );
    }
    let imported = super::super::prepare_docx(&output.bytes, "styled.docx").unwrap();
    let imported_ir = crate::doc::content_projection::project_snapshot_for_export(
      uuid::Uuid::nil(),
      uuid::Uuid::new_v4(),
      "Styled content",
      &imported.snapshot,
    )
    .unwrap();
    let markers = imported_ir
      .native_text
      .values()
      .flat_map(|b| &b.fields)
      .flat_map(|f| &f.spans)
      .filter(|s| s.text.as_deref().is_some_and(|t| t.starts_with("Marker ")))
      .collect::<Vec<_>>();
    assert_eq!(markers.len(), 5);
    assert!(markers.iter().all(|s| {
      s.background
        .as_deref()
        .is_some_and(|b| b.starts_with("var(--myoxus-sem-text-marker-"))
    }));
    let text = yjs::extract_text_from_yjs(&imported.snapshot).unwrap().markdown;
    for expected in [
      "Server heading",
      "Column A",
      "Column B",
      "Complete value A",
      "Complete value B",
    ] {
      assert!(text.contains(expected), "{expected}");
    }
  }

  #[test]
  fn diagram_and_svg_figures_carry_visible_media_captions_and_readable_failure_source() {
    let font = include_bytes!("../../../../static/fonts/inter-vf.ttf");
    let policy = PreviewPolicy {
      projection: PreviewProjectionLimits {
        max_input_bytes: 1_000_000,
        max_source_blocks: 100,
        max_projected_blocks: 30,
        max_text_chars: 4_000,
        max_depth: 16,
        max_table_rows: 4,
        max_table_columns: 4,
        max_visuals: 4,
      },
      max_font_bytes: font.len() + 1,
      max_media_bytes: 2_000_000,
      max_decoded_image_pixels: 4_000_000,
      max_svg_input_bytes: 2_000_000,
      max_mermaid_source_bytes: 20_000,
      max_mermaid_elements: 500,
      max_outlined_paths: 20_000,
      max_output_svg_bytes: 4_000_000,
      max_png_pixels: 4_000_000,
    };
    let context = PreparedPreviewContext::prepare(
      "test",
      PreviewTheme {
        background: "#ffffff".into(),
        surface: "#eeeeee".into(),
        text: "#222222".into(),
        muted: "#555555".into(),
        border: "#777777".into(),
        accent: "#336699".into(),
        body_font_family: "Inter".into(),
        heading_font_family: "Inter".into(),
        mono_font_family: "Inter".into(),
      },
      vec![PreviewFont { bytes: font.to_vec() }],
      &policy,
    )
    .unwrap();
    let mut builder = yjs::YjsDocumentBuilder::new("Figures");
    builder.push_mermaid(
      "flowchart LR\n A[Start] --> B[Finish]",
      "Useful diagram",
      "Diagram caption",
    );
    builder.push_image("native-svg", "Vector caption");
    builder.push_mermaid("flowchart TD\n A[", "Broken diagram", "Keep this fallback caption");
    let snapshot = builder.encode();
    let ir = crate::doc::content_projection::project_snapshot_for_export(
      uuid::Uuid::nil(),
      uuid::Uuid::new_v4(),
      "Figures",
      &snapshot,
    )
    .unwrap();
    let svg=br##"<svg xmlns="http://www.w3.org/2000/svg" width="180" height="90"><rect width="180" height="90" fill="#336699"/><circle cx="90" cy="45" r="30" fill="#ffffff"/></svg>"##.to_vec();
    let output = encode_export(
      ExportSource {
        ir,
        images: BTreeMap::from([("native-svg".into(), svg)]),
        warnings: BTreeMap::new(),
        references: Default::default(),
      },
      ExportFonts {
        assets: Vec::new(),
        body: "Inter".into(),
        heading: "Inter".into(),
        mono: "Inter".into(),
        visuals: Some((Arc::new(context), policy)),
        typography: BTreeMap::new(),
        table_fill: None,
        table_ink: None,
        table_rule: None,
        colors: BTreeMap::new(),
      },
    )
    .unwrap();
    assert_valid_docx_package(&output.bytes);
    let word = wordcraft_docx::read(&output.bytes).unwrap();
    let images = word
      .body
      .iter()
      .filter_map(|block| match &**block {
        wordcraft_doc::Block::Para(paragraph) => Some(paragraph),
        _ => None,
      })
      .flat_map(|paragraph| &paragraph.objects)
      .filter_map(|object| match object {
        InlineObject::Image { media, w, h, alt, .. } => Some((media, w, h, alt)),
        _ => None,
      })
      .collect::<Vec<_>>();
    assert_eq!(images.len(), 2);
    assert_eq!(
      word.svg_images.len(),
      2,
      "both the diagram and authored SVG keep vectors"
    );
    for (media, w, h, alt) in images {
      let vector = &word.media[&word.svg_images[media]];
      let vector = std::str::from_utf8(vector).unwrap();
      assert!(vector.contains("<path"), "canonical vector geometry");
      assert!(
        !vector.contains("<text") && !vector.contains("<script"),
        "outlined, inert Office SVG"
      );
      let pixels = image::load_from_memory(&word.media[media]).unwrap().to_rgba8();
      assert!(pixels.pixels().any(|pixel| pixel.0[3] > 0));
      assert!((w / h - pixels.width() as f32 / pixels.height() as f32).abs() < 0.02);
      assert!(!alt.is_empty());
    }
    let body = word
      .body
      .iter()
      .filter_map(|block| match &**block {
        wordcraft_doc::Block::Para(paragraph) => Some(paragraph.final_text()),
        _ => None,
      })
      .collect::<String>();
    assert!(body.contains("Useful diagram\nDiagram caption"));
    assert!(body.contains("Vector caption"));
    assert!(body.contains("[Diagram source: Broken diagram\nKeep this fallback caption]\nflowchart TD\n A["));
    assert_eq!(
      output
        .warnings
        .iter()
        .find(|warning| warning.code == "diagram_normalized")
        .unwrap()
        .count,
      1
    );
    assert_eq!(
      output
        .warnings
        .iter()
        .find(|warning| warning.code == "diagram_image_omitted")
        .unwrap()
        .count,
      1
    );
    let imported = super::super::prepare_docx(&output.bytes, "figures.docx").unwrap();
    let reimported = yjs::extract_text_from_yjs(&imported.snapshot).unwrap();
    assert_eq!(
      reimported.markdown.matches("Vector caption").count(),
      1,
      "Image alternative text and ordinary matching Word caption are one native caption"
    );
    assert_eq!(reimported.markdown.matches("Diagram caption").count(), 1);
  }

  #[test]
  fn odt_export_preserves_strict_manifest_svg_vectors_mathml_footnotes_and_acl_redaction() {
    let font = include_bytes!("../../../../static/fonts/inter-vf.ttf");
    let policy = PreviewPolicy {
      projection: PreviewProjectionLimits {
        max_input_bytes: 1_000_000,
        max_source_blocks: 100,
        max_projected_blocks: 30,
        max_text_chars: 4_000,
        max_depth: 16,
        max_table_rows: 4,
        max_table_columns: 4,
        max_visuals: 4,
      },
      max_font_bytes: font.len() + 1,
      max_media_bytes: 2_000_000,
      max_decoded_image_pixels: 4_000_000,
      max_svg_input_bytes: 2_000_000,
      max_mermaid_source_bytes: 20_000,
      max_mermaid_elements: 500,
      max_outlined_paths: 20_000,
      max_output_svg_bytes: 4_000_000,
      max_png_pixels: 4_000_000,
    };
    let context = PreparedPreviewContext::prepare(
      "test-odt",
      PreviewTheme {
        background: "#ffffff".into(),
        surface: "#eeeeee".into(),
        text: "#222222".into(),
        muted: "#555555".into(),
        border: "#777777".into(),
        accent: "#336699".into(),
        body_font_family: "Inter".into(),
        heading_font_family: "Inter".into(),
        mono_font_family: "Inter".into(),
      },
      vec![PreviewFont { bytes: font.to_vec() }],
      &policy,
    )
    .unwrap();
    let mut builder = yjs::YjsDocumentBuilder::new("ODT Export Spec");
    builder.push_heading(1, &[yjs::YjsTextSegment::plain("Vector Architecture")]);
    builder.push_list_item(&[yjs::YjsTextSegment::plain("Bullet entry")], false, 0, None);
    builder.push_table_with_header_rows(
      &[
        vec![
          vec![yjs::YjsTextSegment::plain("Format")],
          vec![yjs::YjsTextSegment::plain("Status")],
        ],
        vec![
          vec![yjs::YjsTextSegment::plain("ODT 1.3")],
          vec![yjs::YjsTextSegment::plain("Vector-first")],
        ],
      ],
      1,
    );
    builder.push_latex_under("E = mc^2", None);
    builder.push_mermaid("flowchart LR\n A[Doc] --> B[ODT]", "Flow", "Mermaid flow");
    builder.push_image("native-svg", "Direct SVG figure");
    let fn_def_id = builder.reserve_footnote_definition("1");
    let mut fn_marker = yjs::YjsTextSegment::plain(" ");
    fn_marker.footnote = Some(serde_json::json!({ "label": "1", "definitionId": fn_def_id }));
    let mut highlighted = yjs::YjsTextSegment::plain("Highlighted marker");
    highlighted.background = Some("var(--myoxus-sem-text-marker-yellow)".into());
    builder.push_paragraph(&[yjs::YjsTextSegment::plain("Anchored sentence "), highlighted, fn_marker]);
    builder
      .begin_footnote_body(&fn_def_id, yjs::footnote::FootnotePlacement::Footnote)
      .unwrap();
    builder.push_paragraph(&[yjs::YjsTextSegment::plain("ODT footnote body")]);
    builder.end_footnote_body();
    // Storage-key-only bookmark card simulates an unauthorized/unadmitted target.
    builder.push_bookmark("secret-internal-key", "Secret internal filename");
    let snapshot = builder.encode();
    let ir = crate::doc::content_projection::project_snapshot_for_export(
      uuid::Uuid::nil(),
      uuid::Uuid::new_v4(),
      "ODT Export Spec",
      &snapshot,
    )
    .unwrap();
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100" fill="#336699"/><circle cx="100" cy="50" r="30" fill="#ffffff"/></svg>"##.to_vec();
    let output = encode_odt_export(
      ExportSource {
        ir,
        images: BTreeMap::from([("native-svg".into(), svg)]),
        warnings: BTreeMap::new(),
        references: Default::default(),
      },
      ExportFonts {
        assets: vec![wordcraft_docx::FontToEmbed {
          name: "Inter".into(),
          bold: false,
          italic: false,
          data: Arc::new(include_bytes!("../../../../static/fonts/inter-word-400.ttf").to_vec()),
        }],
        body: "Inter".into(),
        heading: "Inter".into(),
        mono: "Inter".into(),
        visuals: Some((Arc::new(context), policy)),
        typography: BTreeMap::new(),
        table_fill: None,
        table_ink: None,
        table_rule: None,
        colors: BTreeMap::new(),
      },
    )
    .unwrap();

    // 1. ODF 1.3 strict manifest & ZIP integrity.
    let mut pkg = craft_odf::Package::open(&output.bytes, &craft_odf::Limits::default()).expect("valid ODT package");
    let manifest = pkg.manifest_strict().expect("strict ODF 1.3 manifest must pass");
    let svg_entries: Vec<_> = manifest
      .entries
      .iter()
      .filter(|entry| entry.path.starts_with("Pictures/") && entry.path.ends_with(".svg"))
      .collect();
    assert_eq!(
      svg_entries.len(),
      2,
      "both Mermaid and authored SVG figures must be embedded as Pictures/*.svg"
    );
    assert!(
      svg_entries.iter().all(|entry| entry.media_type == "image/svg+xml"),
      "manifest must declare image/svg+xml for SVG figures"
    );
    let png_entries: Vec<_> = manifest
      .entries
      .iter()
      .filter(|entry| entry.path.starts_with("Pictures/") && entry.path.ends_with(".png"))
      .collect();
    assert!(
      png_entries.is_empty(),
      "ODT export must never rasterize vector SVG/Mermaid figures into PNGs"
    );
    assert!(
      manifest
        .entries
        .iter()
        .any(|entry| entry.media_type == "application/vnd.oasis.opendocument.formula"),
      "LaTeX equation must be written as an embedded ODF MathML formula object"
    );
    assert!(
      output
        .warnings
        .iter()
        .any(|warning| warning.code == "font_embedding_omitted" && warning.count >= 1),
      "ODT export must report omitted OOXML font embedding explicitly"
    );

    // 2. Structural survival through craft_odf::text::import.
    let imported_doc = craft_odf::text::import(&output.bytes).expect("craft_odf import roundtrip");
    let mut saw_heading = false;
    let mut saw_table = false;
    let mut saw_list = false;
    let mut saw_equation = false;
    let mut saw_footnote_ref = false;
    let mut saw_redacted_ref = false;
    let mut leaked_secret = false;
    for block in &imported_doc.body {
      match &**block {
        craft_wordmodel::Block::Para(p) => {
          let text = p.final_text();
          if text.contains("Vector Architecture") && p.props.style.as_deref() == Some("Heading1") {
            saw_heading = true;
          }
          if text.contains("Bullet entry") && p.props.numbering.is_some() {
            saw_list = true;
          }
          if text.contains("[Reference unavailable]") {
            saw_redacted_ref = true;
          }
          if text.contains("Secret internal filename") || text.contains("secret-internal-key") {
            leaked_secret = true;
          }
          for obj in &p.objects {
            match obj {
              craft_wordmodel::para::InlineObject::Equation { .. } => saw_equation = true,
              craft_wordmodel::para::InlineObject::NoteRef { .. } => saw_footnote_ref = true,
              _ => {}
            }
          }
        }
        craft_wordmodel::Block::Table(table) => {
          let table_text: String = table
            .rows
            .iter()
            .flat_map(|row| &row.cells)
            .flat_map(|cell| &cell.blocks)
            .filter_map(|b| b.as_para().map(|p| p.final_text()))
            .collect();
          if table_text.contains("ODT 1.3") && table_text.contains("Vector-first") {
            saw_table = true;
          }
        }
      }
    }
    assert!(saw_heading, "Heading1 must survive ODT roundtrip");
    assert!(saw_table, "Table cells must survive ODT roundtrip");
    assert!(saw_list, "Bulleted list must survive ODT roundtrip");
    assert!(saw_equation, "MathML equation must survive ODT roundtrip");
    assert!(saw_footnote_ref, "Footnote reference must survive ODT roundtrip");
    assert!(
      imported_doc.parts.values().any(|part| {
        part.blocks.iter().any(|b| {
          b.as_para()
            .is_some_and(|p| p.final_text().contains("ODT footnote body"))
        })
      }),
      "Footnote body must survive ODT roundtrip"
    );
    assert!(saw_redacted_ref, "Unauthorized bookmark target must be redacted");
    assert!(!leaked_secret, "Unauthorized target label/key must never leak into ODT");

    // 3. Re-import through Myoxus Office pipeline keeps SVG vectors as image/svg+xml
    //    and preserves native `myoxus:latex` equations (never degrading to `[Formula: ...]`).
    let reimported = super::super::prepare_office_with_visuals(&output.bytes, "exported.odt", None, None)
      .expect("re-import exported ODT through Myoxus");
    let svg_assets: Vec<_> = reimported
      .assets
      .iter()
      .filter(|asset| asset.mime == "image/svg+xml")
      .collect();
    assert_eq!(svg_assets.len(), 2, "re-imported ODT must retain both vector SVGs");
    for asset in &svg_assets {
      let svg_text = std::str::from_utf8(&asset.bytes).expect("utf-8 svg");
      assert!(
        svg_text.contains(r#"viewBox="0 0 "#),
        "re-imported vector SVG must carry viewBox for proportional scaling: {svg_text}"
      );
    }
    assert!(
      !reimported
        .warnings
        .iter()
        .any(|w| w.code == "formula_structure_normalized"),
      "re-imported ODT equations must parse linear math into native LaTeX: {:?}",
      reimported.warnings
    );
    let reimported_snap = yjs::native_snapshot::document_to_snapshot(&reimported.snapshot, "re-odt", "ODT").unwrap();
    let reimported_json = serde_json::to_string(&reimported_snap).unwrap();
    assert!(
      reimported_json.contains("myoxus:latex"),
      "re-imported ODT must preserve native myoxus:latex block: {reimported_json}"
    );
    assert!(
      !reimported_json.contains("[Formula:"),
      "re-imported ODT must not degrade formulas to plain-text placeholders: {reimported_json}"
    );
    assert!(
      reimported_json.contains("var(--myoxus-sem-text-marker-yellow)"),
      "re-imported ODT must preserve yellow text marker highlight: {reimported_json}"
    );
    assert!(
      reimported_json.contains(r#""insert":"ODT footnote body""#),
      "re-imported ODT footnote body must not gain a leading separator space: {reimported_json}"
    );
  }

  #[test]
  fn docx_svg_export_degrades_to_png_with_warning_when_outline_svg_exceeds_output_cap() {
    // B6-5: When an SVG rasterizes cleanly but `outline_svg` exceeds `max_output_svg_bytes`,
    // DOCX export must retain the validated PNG fallback and warn rather than aborting with HTTP 500.
    let font = include_bytes!("../../../../static/fonts/inter-vf.ttf");
    let tight_policy = PreviewPolicy {
      projection: PreviewProjectionLimits {
        max_input_bytes: 1_000_000,
        max_source_blocks: 100,
        max_projected_blocks: 30,
        max_text_chars: 4_000,
        max_depth: 16,
        max_table_rows: 4,
        max_table_columns: 4,
        max_visuals: 4,
      },
      max_font_bytes: font.len() + 1,
      max_media_bytes: 2_000_000,
      max_decoded_image_pixels: 4_000_000,
      max_svg_input_bytes: 2_000_000,
      max_mermaid_source_bytes: 20_000,
      max_mermaid_elements: 500,
      max_outlined_paths: 20_000,
      max_output_svg_bytes: 32,
      max_png_pixels: 4_000_000,
    };
    let context = PreparedPreviewContext::prepare(
      "test-svg-fallback",
      PreviewTheme {
        background: "#ffffff".into(),
        surface: "#eeeeee".into(),
        text: "#222222".into(),
        muted: "#555555".into(),
        border: "#777777".into(),
        accent: "#336699".into(),
        body_font_family: "Inter".into(),
        heading_font_family: "Inter".into(),
        mono_font_family: "Inter".into(),
      },
      vec![PreviewFont { bytes: font.to_vec() }],
      &tight_policy,
    )
    .expect("preview context");
    let mut builder = yjs::YjsDocumentBuilder::new("SVG Fallback Export");
    builder.push_paragraph(&[yjs::YjsTextSegment::plain("Document body survives")]);
    builder.push_image("svg-cap-asset", "Architecture vector");
    let snapshot = builder.encode();
    let ir = crate::doc::content_projection::project_snapshot_for_export(
      uuid::Uuid::new_v4(),
      uuid::Uuid::new_v4(),
      "SVG Fallback Export",
      &snapshot,
    )
    .expect("project snapshot");
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80"><rect width="120" height="80" fill="#2563eb"/><circle cx="60" cy="40" r="24" fill="#ffffff"/></svg>"##;
    let exported = encode_export(
      ExportSource {
        ir,
        images: BTreeMap::from([("svg-cap-asset".to_string(), svg.to_vec())]),
        warnings: BTreeMap::new(),
        references: Default::default(),
      },
      ExportFonts {
        assets: Vec::new(),
        body: "Test Body".into(),
        heading: "Test Heading".into(),
        mono: "Test Mono".into(),
        visuals: Some((Arc::new(context), tight_policy)),
        typography: BTreeMap::new(),
        table_fill: None,
        table_ink: None,
        table_rule: None,
        colors: BTreeMap::new(),
      },
    )
    .expect("DOCX export must fall back cleanly to PNG instead of aborting");
    assert!(
      exported
        .warnings
        .iter()
        .any(|w| w.code == "vector_image_fallback_normalized"),
      "expected vector_image_fallback_normalized warning: {:?}",
      exported.warnings
    );
    assert!(!exported.bytes.is_empty());
  }

  #[test]
  fn odt_callout_with_nested_table_and_nested_callout_roundtrips_without_data_loss() {
    // B6-2: Export a Myoxus page containing a callout with a nested data table and nested callout
    // to ODT, then re-import and verify the callout hierarchy and nested table survive intact.
    let mut builder = yjs::YjsDocumentBuilder::new("Callout ODT Roundtrip");
    let outer = builder.push_callout_under("info", "Outer callout heading", false, true, None);
    let inner_table_rows = vec![
      vec![
        vec![yjs::YjsTextSegment::plain("Metric")],
        vec![yjs::YjsTextSegment::plain("Value")],
      ],
      vec![
        vec![yjs::YjsTextSegment::plain("Latency")],
        vec![yjs::YjsTextSegment::plain("12ms")],
      ],
    ];
    builder.push_table_under(&inner_table_rows, &[], Some(&outer), Some(1));
    let nested = builder.push_callout_under("tip", "Nested callout note", false, true, Some(&outer));
    builder.push_paragraph_under(&[yjs::YjsTextSegment::plain("Deep child prose")], Some(&nested));
    let snapshot = builder.encode();

    let ir = crate::doc::content_projection::project_snapshot_for_export(
      uuid::Uuid::nil(),
      uuid::Uuid::nil(),
      "Callout ODT Roundtrip",
      &snapshot,
    )
    .expect("project snapshot");
    let exported = encode_odt_export(
      ExportSource {
        ir,
        images: BTreeMap::new(),
        warnings: BTreeMap::new(),
        references: Default::default(),
      },
      ExportFonts {
        assets: Vec::new(),
        body: "Test Body".into(),
        heading: "Test Heading".into(),
        mono: "Test Mono".into(),
        visuals: None,
        typography: BTreeMap::new(),
        table_fill: None,
        table_ink: None,
        table_rule: None,
        colors: BTreeMap::new(),
      },
    )
    .expect("encode ODT with nested callout & table");
    let reimported =
      super::super::prepare_office_with_visuals(&exported.bytes, "callout.odt", None, None).expect("reimport ODT");
    assert!(
      !reimported.warnings.iter().any(|w| w.code == "nested_table_omitted"),
      "nested table inside ODT callout must not be omitted: {:?}",
      reimported.warnings
    );
    let projected = crate::doc::content_projection::project_snapshot_for_export(
      uuid::Uuid::nil(),
      uuid::Uuid::nil(),
      "Callout ODT Roundtrip",
      &reimported.snapshot,
    )
    .expect("project reimported snapshot");
    let json = serde_json::to_string(&projected).unwrap();
    assert!(json.contains("\"kind\":\"callout\""), "{json}");
    assert!(json.contains("Outer callout heading"), "{json}");
    assert!(json.contains("Nested callout note"), "{json}");
    assert!(json.contains("Deep child prose"), "{json}");
    assert!(json.contains("Latency") && json.contains("12ms"), "{json}");
  }

  #[test]
  fn cycle7_nested_adjacent_callouts_stay_inside_parent_across_docx_and_odt() {
    let mut builder = yjs::YjsDocumentBuilder::new("Adjacent Nested Callouts");
    let outer = builder.push_callout_under("note", "Outer container", false, true, None);
    let child1 = builder.push_callout_under("tip", "First nested callout", false, true, Some(&outer));
    builder.push_paragraph_under(&[yjs::YjsTextSegment::plain("Child one body")], Some(&child1));
    let child2 = builder.push_callout_under("warning", "Second nested callout", false, true, Some(&outer));
    builder.push_paragraph_under(&[yjs::YjsTextSegment::plain("Child two body")], Some(&child2));
    builder.push_paragraph_under(&[yjs::YjsTextSegment::plain("Trailing outer child")], Some(&outer));
    let snapshot = builder.encode();

    let mut ir = crate::doc::content_projection::project_snapshot_for_export(
      uuid::Uuid::nil(),
      uuid::Uuid::nil(),
      "Adjacent Nested Callouts",
      &snapshot,
    )
    .expect("project snapshot");
    let native = yjs::native_snapshot::document_to_export_snapshot(&snapshot, "doc", "Adjacent Nested Callouts").ok();
    enrich_presentation(&mut ir, native.as_ref());

    for (fmt, ext) in [(OfficeExportFormat::Docx, "docx"), (OfficeExportFormat::Odt, "odt")] {
      let exported = match fmt {
        OfficeExportFormat::Docx => {
          encode_export(
            ExportSource {
              ir: ir.clone(),
              images: BTreeMap::new(),
              warnings: BTreeMap::new(),
              references: Default::default(),
            },
            ExportFonts {
              assets: Vec::new(),
              body: "Inter".into(),
              heading: "Inter".into(),
              mono: "Inter".into(),
              visuals: None,
              typography: BTreeMap::new(),
              table_fill: None,
              table_ink: None,
              table_rule: None,
              colors: BTreeMap::new(),
            },
          )
          .expect("export docx")
          .bytes
        }
        OfficeExportFormat::Odt => {
          encode_odt_export(
            ExportSource {
              ir: ir.clone(),
              images: BTreeMap::new(),
              warnings: BTreeMap::new(),
              references: Default::default(),
            },
            ExportFonts {
              assets: Vec::new(),
              body: "Inter".into(),
              heading: "Inter".into(),
              mono: "Inter".into(),
              visuals: None,
              typography: BTreeMap::new(),
              table_fill: None,
              table_ink: None,
              table_rule: None,
              colors: BTreeMap::new(),
            },
          )
          .expect("export odt")
          .bytes
        }
      };
      let reimported = super::super::prepare_office_with_visuals(&exported, &format!("adj.{ext}"), None, None)
        .expect("reimport adjacent nested callouts");
      let projected = crate::doc::content_projection::project_snapshot_for_export(
        uuid::Uuid::nil(),
        uuid::Uuid::nil(),
        "Adjacent Nested Callouts",
        &reimported.snapshot,
      )
      .expect("project reimported");
      let non_empty_top: Vec<_> = projected
        .document
        .blocks
        .iter()
        .filter(|block| !matches!(block, myoxus_public_render::Block::Paragraph { text, .. } if text.is_empty()))
        .collect();
      assert_eq!(
        non_empty_top.len(),
        1,
        "{ext}: second nested callout or trailing child must stay inside outer callout: {:?}",
        non_empty_top
      );
      let outer_json = serde_json::to_string(non_empty_top[0]).unwrap();
      assert!(outer_json.contains("First nested callout"), "{ext}: {outer_json}");
      assert!(outer_json.contains("Second nested callout"), "{ext}: {outer_json}");
      assert!(outer_json.contains("Trailing outer child"), "{ext}: {outer_json}");
    }
  }

  #[test]
  fn cycle8_odt_preserves_nested_table_indent_inside_callout() {
    let mut builder = yjs::YjsDocumentBuilder::new("Nested Table Indent");
    let callout = builder.push_callout_under("note", "Outer callout", false, true, None);
    let rows = vec![
      vec![
        vec![yjs::YjsTextSegment::plain("Col A")],
        vec![yjs::YjsTextSegment::plain("Col B")],
      ],
      vec![
        vec![yjs::YjsTextSegment::plain("Val 1")],
        vec![yjs::YjsTextSegment::plain("Val 2")],
      ],
    ];
    builder.push_table_under(&rows, &[], Some(&callout), Some(1));
    builder.push_paragraph_under(&[yjs::YjsTextSegment::plain("After nested table")], Some(&callout));
    let snapshot = builder.encode();

    let ir = crate::doc::content_projection::project_snapshot_for_export(
      uuid::Uuid::nil(),
      uuid::Uuid::nil(),
      "Nested Table Indent",
      &snapshot,
    )
    .expect("project snapshot");
    let exported = encode_odt_export(
      ExportSource {
        ir,
        images: BTreeMap::new(),
        warnings: BTreeMap::new(),
        references: Default::default(),
      },
      ExportFonts {
        assets: Vec::new(),
        body: "Inter".into(),
        heading: "Inter".into(),
        mono: "Inter".into(),
        visuals: None,
        typography: BTreeMap::new(),
        table_fill: None,
        table_ink: None,
        table_rule: None,
        colors: BTreeMap::new(),
      },
    )
    .expect("export odt");

    // Verify `fo:margin-left` is written onto the indented table style inside `content.xml`.
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&exported.bytes)).expect("open odt zip");
    let mut content_xml = String::new();
    std::io::Read::read_to_string(
      &mut archive.by_name("content.xml").expect("content.xml"),
      &mut content_xml,
    )
    .expect("read content.xml");
    assert!(
      content_xml.contains("fo:margin-left="),
      "indented ODT table must emit fo:margin-left: {content_xml}"
    );

    // Re-importing the ODT must keep the nested table AND trailing paragraph inside the outer callout.
    let reimported = super::super::prepare_office_with_visuals(&exported.bytes, "indent.odt", None, None)
      .expect("reimport indented odt");
    let projected = crate::doc::content_projection::project_snapshot_for_export(
      uuid::Uuid::nil(),
      uuid::Uuid::nil(),
      "Nested Table Indent",
      &reimported.snapshot,
    )
    .expect("project reimported");
    let non_empty_top: Vec<_> = projected
      .document
      .blocks
      .iter()
      .filter(|block| !matches!(block, myoxus_public_render::Block::Paragraph { text, .. } if text.is_empty()))
      .collect();
    assert_eq!(
      non_empty_top.len(),
      1,
      "indented nested table must stay inside outer callout on ODT roundtrip: {:?}",
      non_empty_top
    );
    let outer_json = serde_json::to_string(non_empty_top[0]).unwrap();
    assert!(outer_json.contains("Val 1"), "{outer_json}");
    assert!(outer_json.contains("After nested table"), "{outer_json}");
  }
}
