// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Bounded Edgeless presentation (`yjs::edgeless`) to PowerPoint (`.pptx`) exporter with
//! lossless WebP → PNG compatibility transcoding and optional corporate `.potx` master support.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Cursor;
use std::sync::Arc;

use deckcraft_color::{ColorTransform, Rgba, SchemeSlot};
use deckcraft_geom::{Size, Xfrm};
use deckcraft_model::style::{ColorRef, Dash, Fill, Line, LineEnd, PictureFill};
use deckcraft_model::text::{Action, Align, Anchor, Bullet, Hyperlink, Paragraph, Run, RunProps, Strike, TextBody};
use deckcraft_model::{
  Background, CustomPath, EmbeddedFont, Geom, LayoutId, LayoutType, Master, MediaId, Presentation, Shape, ShapeId,
  ShapeKind, Slide, SlideId, Table, Transition,
};
use image::ImageFormat;
use myoxus_domain::entities::Doc;
use myoxus_workspace_import::WorkspaceImportLimits;
use thiserror::Error;
use tracing::instrument;
use uuid::Uuid;
use yjs::YjsTextSegment;
use yjs::edgeless::{
  DeckRole, EdgelessBound, EdgelessConnectorElement, EdgelessDeckSnapshot, EdgelessFrameSnapshot, EdgelessImageElement,
  EdgelessNoteElement, EdgelessRichBlock, EdgelessShapeElement, EdgelessSlideElement, EdgelessSurfaceTextElement,
  EdgelessTableSpec, EdgelessTextElement, SlideTransition, SlideTransitionDirection, SlideTransitionType,
  read_edgeless_deck,
};

use crate::auth::AuthError;
use crate::doc::DocService;
use crate::docx::{ConversionWarning, FontToEmbed};
use crate::ports::BlobStoragePort;
use crate::ports::blob::{BlobKey, BlobStatus, BlobStore};
use crate::ports::blob_service::BlobService;
use crate::pptx::import::{canonical_layout_slug, master_layout_slugs};
use crate::pptx::media::safe_hyperlink_url;
use crate::pptx::raster::{MAX_RASTER_HEIGHT, MAX_RASTER_PIXELS, MAX_RASTER_WIDTH, validate_raster_dimensions};

const PPTX_EXPORT_MAX_SLIDES: usize = 200;
const PPTX_EXPORT_MAX_TABLE_ROWS: usize = 500;
const PPTX_EXPORT_MAX_TABLE_COLS: usize = 100;
const PPTX_EXPORT_MAX_TABLE_CELLS: usize = 50_000;

/// Errors returned while capturing or encoding a `.pptx` export.
#[derive(Debug, Error)]
pub enum PptxExportError {
  #[error("document contains no Edgeless frames to export")]
  EmptyDeck,

  #[error("presentation exceeds export limits")]
  TooLarge,

  #[error("invalid corporate presentation master template")]
  InvalidMaster,

  #[error("access to requested presentation template is denied")]
  Forbidden,

  #[error("failed to export presentation")]
  Conversion,

  #[error("storage error: {0}")]
  Storage(#[from] AuthError),
}

/// Committed Edgeless deck captured from the authoritative document snapshot.
#[derive(Debug, Clone)]
pub struct CapturedPptx {
  pub title: String,
  pub deck: EdgelessDeckSnapshot,
}

/// Authorized workspace blob bytes prepared for PPTX packaging.
#[derive(Debug, Clone)]
pub struct PptxExportBlob {
  pub bytes: Vec<u8>,
  pub mime: String,
}

/// Approved Myoxus typography families resolved from the workspace's active branding profile.
#[derive(Debug, Clone)]
pub struct PptxExportFonts {
  pub heading: String,
  pub body: String,
  pub mono: String,
  /// All approved server font display/CSS family names available to the workspace.
  pub available: Vec<String>,
}

impl Default for PptxExportFonts {
  fn default() -> Self {
    Self {
      heading: "Inter".to_string(),
      body: "Inter".to_string(),
      mono: "JetBrains Mono".to_string(),
      available: Vec::new(),
    }
  }
}

/// Collects all explicit font family names referenced across an Edgeless deck so
/// handlers can load and embed every approved server typeface used on the slides.
pub fn collect_referenced_font_families(deck: &EdgelessDeckSnapshot) -> BTreeSet<String> {
  fn record(out: &mut BTreeSet<String>, raw: &str) {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with("myoxus:font:") {
      return;
    }
    let normalized = trimmed.strip_prefix("virgultum:surface:").unwrap_or(trimmed).trim();
    if !normalized.is_empty() {
      out.insert(normalized.to_string());
    }
  }
  fn walk_blocks(out: &mut BTreeSet<String>, blocks: &[EdgelessRichBlock]) {
    for block in blocks {
      match block {
        EdgelessRichBlock::Paragraph { segments, .. } => {
          for seg in segments {
            if let Some(ff) = seg.font_family.as_deref() {
              record(out, ff);
            }
          }
        }
        EdgelessRichBlock::List { segments, children, .. } => {
          for seg in segments {
            if let Some(ff) = seg.font_family.as_deref() {
              record(out, ff);
            }
          }
          walk_blocks(out, children);
        }
        EdgelessRichBlock::Table(spec) => {
          for row in &spec.rows {
            for cell in row {
              for seg in &cell.segments {
                if let Some(ff) = seg.font_family.as_deref() {
                  record(out, ff);
                }
              }
            }
          }
        }
      }
    }
  }

  let mut families = BTreeSet::new();
  if let Some(theme) = deck.presentation_deck_meta.as_ref().and_then(|m| m.theme.as_ref()) {
    if let Some(h) = theme.heading_font.as_deref() {
      record(&mut families, h);
    }
    if let Some(b) = theme.body_font.as_deref() {
      record(&mut families, b);
    }
  }
  for frame in &deck.frames {
    for el in &frame.elements {
      match el {
        EdgelessSlideElement::EdgelessText(t) => {
          record(&mut families, &t.font_family);
          walk_blocks(&mut families, &t.blocks);
        }
        EdgelessSlideElement::Shape(s) => record(&mut families, &s.font_family),
        EdgelessSlideElement::SurfaceText(t) => record(&mut families, &t.font_family),
        EdgelessSlideElement::Note(n) => walk_blocks(&mut families, &n.blocks),
        EdgelessSlideElement::Code(_) => record(&mut families, "JetBrains Mono"),
        EdgelessSlideElement::Connector(_)
        | EdgelessSlideElement::Image(_)
        | EdgelessSlideElement::Group(_)
        | EdgelessSlideElement::Latex(_)
        | EdgelessSlideElement::Mermaid(_)
        | EdgelessSlideElement::Bpmn(_) => {}
      }
    }
  }
  families
}

/// Encoded `.pptx` archive bytes with best-effort conversion warnings.
#[derive(Debug, Clone)]
pub struct ExportedPptx {
  pub title: String,
  pub bytes: Vec<u8>,
  pub warnings: Vec<ConversionWarning>,
}

/// Captures the committed document head once and decodes its Edgeless presentation frames.
#[instrument(skip(docs, document), fields(%workspace, doc_id = %document.id))]
pub async fn capture_export_source(
  docs: &DocService,
  workspace: Uuid,
  document: &Doc,
) -> Result<CapturedPptx, PptxExportError> {
  let captured = docs
    .load
    .load_full_doc_with_revision_bounded(workspace, document.id, docs.snapshot_ingress_max_bytes())
    .await
    .map_err(|cause| match cause {
      AuthError::DocSyncPayloadTooLarge { .. } => PptxExportError::TooLarge,
      cause => PptxExportError::Storage(cause),
    })?;
  if captured.payload.len() > docs.snapshot_ingress_max_bytes() {
    return Err(PptxExportError::TooLarge);
  }
  let title = document.title.clone();
  let deck = tokio::task::spawn_blocking(move || read_edgeless_deck(&captured.payload))
    .await
    .map_err(|_| PptxExportError::Conversion)?
    .map_err(|_| PptxExportError::Conversion)?;
  if deck.frames.is_empty() {
    return Err(PptxExportError::EmptyDeck);
  }
  if deck.frames.len() > PPTX_EXPORT_MAX_SLIDES {
    return Err(PptxExportError::TooLarge);
  }
  Ok(CapturedPptx { title, deck })
}

/// Collects every distinct image `sourceId` referenced across all slides of a deck.
pub fn collect_referenced_blob_keys(deck: &EdgelessDeckSnapshot) -> BTreeSet<String> {
  let mut keys = BTreeSet::new();
  for frame in &deck.frames {
    for el in &frame.elements {
      if let EdgelessSlideElement::Image(img) = el
        && !img.source_id.trim().is_empty()
      {
        keys.insert(img.source_id.clone());
      }
    }
  }
  keys
}

fn is_exportable_pptx_image_mime(mime: &str) -> bool {
  let base = mime.split(';').next().unwrap_or("").trim();
  matches!(
    base.to_ascii_lowercase().as_str(),
    "image/png"
      | "image/jpeg"
      | "image/jpg"
      | "image/webp"
      | "image/gif"
      | "image/bmp"
      | "image/tiff"
      | "image/svg+xml"
  )
}

/// Loads authorized image blobs for export under the workspace's ACL and byte budget.
#[instrument(skip(keys, blobs), fields(%workspace, key_count = keys.len(), can_read_blobs))]
pub async fn resolve_export_blobs(
  workspace: Uuid,
  keys: &BTreeSet<String>,
  blobs: &BlobService,
  can_read_blobs: bool,
) -> Result<BTreeMap<String, PptxExportBlob>, PptxExportError> {
  resolve_export_blobs_with_ports(workspace, keys, blobs.store_ref(), blobs.storage_ref(), can_read_blobs).await
}

/// Port-based variant of [`resolve_export_blobs`] for background workers and
/// Git Sync codecs that hold `BlobStore` + `BlobStoragePort` directly.
#[instrument(skip(keys, blob_store, blob_storage), fields(%workspace, key_count = keys.len(), can_read_blobs))]
pub async fn resolve_export_blobs_with_ports(
  workspace: Uuid,
  keys: &BTreeSet<String>,
  blob_store: &dyn BlobStore,
  blob_storage: &dyn BlobStoragePort,
  can_read_blobs: bool,
) -> Result<BTreeMap<String, PptxExportBlob>, PptxExportError> {
  let mut resolved = BTreeMap::new();
  if !can_read_blobs || keys.is_empty() {
    return Ok(resolved);
  }
  if keys.len() > PPTX_EXPORT_MAX_MEDIA_ITEMS {
    return Err(PptxExportError::TooLarge);
  }

  let limit = WorkspaceImportLimits::default().max_document_bytes;
  let mut total: u64 = 0;

  for key in keys {
    let Ok(parsed_key) = BlobKey::parse(key) else {
      continue;
    };
    if url::Url::parse(key).is_ok() {
      continue;
    }
    let metadata = blob_store
      .get_blob_metadata(workspace, &parsed_key)
      .await
      .map_err(|error| PptxExportError::Storage(AuthError::Storage(error.to_string())))?;
    let Some(metadata) = metadata.filter(|m| m.status == BlobStatus::Completed && m.deleted_at.is_none()) else {
      continue;
    };
    if !is_exportable_pptx_image_mime(&metadata.mime) {
      continue;
    }
    if metadata.size == 0 {
      continue;
    }
    total = total.checked_add(metadata.size).ok_or(PptxExportError::TooLarge)?;
    if total > limit {
      return Err(PptxExportError::TooLarge);
    }
    let storage_key = parsed_key.storage_key(workspace);
    match blob_storage.read_blob_bounded(&storage_key, metadata.size).await {
      Ok(blob) if blob.data.len() as u64 == metadata.size => {
        resolved.insert(
          key.clone(),
          PptxExportBlob {
            bytes: blob.data.to_vec(),
            mime: metadata.mime,
          },
        );
      }
      _ => {}
    }
  }

  Ok(resolved)
}

/// Encodes a captured Edgeless presentation into a standard `.pptx` package.
///
/// - When `master_potx` is provided, preserves the corporate `.potx` slide master, layouts, theme,
///   and slide dimensions while replacing its slides with the captured Edgeless frames.
/// - Transcodes any `image/webp` workspace blobs into lossless PNG inside `ppt/media/` so exported
///   decks open reliably across every PowerPoint, Keynote, and LibreOffice Impress version.
pub fn encode_export(
  captured: &CapturedPptx,
  blobs: &BTreeMap<String, PptxExportBlob>,
  fonts: &PptxExportFonts,
  master_potx: Option<&[u8]>,
) -> Result<ExportedPptx, PptxExportError> {
  encode_export_with_limits(captured, blobs, fonts, master_potx, None)
}

#[instrument(skip(captured, blobs, fonts, master_potx, zip_limits), fields(frames = captured.deck.frames.len(), has_master = master_potx.is_some()))]
pub fn encode_export_with_limits(
  captured: &CapturedPptx,
  blobs: &BTreeMap<String, PptxExportBlob>,
  fonts: &PptxExportFonts,
  master_potx: Option<&[u8]>,
  zip_limits: Option<crate::template_registry::bundle::TemplateBundleZipLimits>,
) -> Result<ExportedPptx, PptxExportError> {
  encode_export_with_fonts_and_limits(captured, blobs, fonts, &[], master_potx, zip_limits)
}

/// Builds an in-memory DeckCraft [`Presentation`] from a captured Edgeless deck without
/// zipping into `.pptx` bytes. Shared by `.pptx` export and headless WebP slide preview rendering.
pub(crate) fn build_presentation_for_export(
  captured: &CapturedPptx,
  blobs: &BTreeMap<String, PptxExportBlob>,
  fonts: &PptxExportFonts,
  master_potx: Option<&[u8]>,
  zip_limits: Option<crate::template_registry::bundle::TemplateBundleZipLimits>,
) -> Result<(Presentation, String, Vec<ConversionWarning>), PptxExportError> {
  if captured.deck.frames.is_empty() {
    return Err(PptxExportError::EmptyDeck);
  }
  if captured.deck.frames.len() > PPTX_EXPORT_MAX_SLIDES {
    return Err(PptxExportError::TooLarge);
  }

  let (mut pres, has_corporate_master) = if let Some(potx_bytes) = master_potx {
    if deckcraft_pptx::is_encrypted(potx_bytes) || !deckcraft_pptx::sniff(potx_bytes) {
      return Err(PptxExportError::InvalidMaster);
    }
    crate::pptx::preflight_ooxml_zip_with_limits(potx_bytes, zip_limits).map_err(|_| PptxExportError::InvalidMaster)?;
    let mut base = deckcraft_pptx::import(potx_bytes).map_err(|_| PptxExportError::InvalidMaster)?;
    base.slides.clear();
    (base, true)
  } else {
    let mut base = Presentation::default();
    base.slides.clear();

    let (slide_w, slide_h) = captured
      .deck
      .presentation_deck_meta
      .as_ref()
      .and_then(|m| m.slide_size.as_ref())
      .map(|s| (s.width, s.height))
      .unwrap_or_else(|| {
        let first = &captured.deck.frames[0].bound;
        (first.w, first.h)
      });
    if slide_w.is_finite() && slide_h.is_finite() && slide_w >= 100.0 && slide_h >= 100.0 {
      base.slide_size = Size::new(slide_w.clamp(100.0, 3840.0), slide_h.clamp(100.0, 2160.0));
    }

    if let Some(master_arc) = base.masters.first_mut() {
      let master = Arc::make_mut(master_arc);
      master.theme.fonts.major.latin = fonts.heading.clone();
      master.theme.fonts.minor.latin = fonts.body.clone();
      if let Some(theme) = captured
        .deck
        .presentation_deck_meta
        .as_ref()
        .and_then(|m| m.theme.as_ref())
      {
        if let Some(hex) = &theme.primary_color
          && let Some(c) = parse_hex_color(hex)
        {
          master.theme.colors.set(SchemeSlot::Accent1, c);
        }
        if let Some(hex) = &theme.accent_color
          && let Some(c) = parse_hex_color(hex)
        {
          master.theme.colors.set(SchemeSlot::Accent2, c);
        }
        if let Some(hex) = &theme.background_color
          && let Some(c) = parse_hex_color(hex)
        {
          master.theme.colors.set(SchemeSlot::Lt1, c);
        }
        if let Some(hex) = &theme.text_color
          && let Some(c) = parse_hex_color(hex)
        {
          master.theme.colors.set(SchemeSlot::Dk1, c);
        }
        if let Some(hfont) = &theme.heading_font
          && !hfont.trim().is_empty()
        {
          master.theme.fonts.major.latin = hfont.clone();
        }
        if let Some(bfont) = &theme.body_font
          && !bfont.trim().is_empty()
        {
          master.theme.fonts.minor.latin = bfont.clone();
        }
      }
    }
    (base, false)
  };

  let title = {
    let trimmed = captured.title.trim();
    if trimmed.is_empty() {
      let page_trimmed = captured.deck.page_title.trim();
      if page_trimmed.is_empty() {
        "Untitled Presentation".to_string()
      } else {
        page_trimmed.to_string()
      }
    } else {
      trimmed.to_string()
    }
  };
  pres.props.title = title.clone();

  let mut encoder = PptxEncoder {
    pres: &mut pres,
    blobs,
    fonts,
    has_corporate_master,
    media_cache: HashMap::new(),
    warnings: BTreeMap::new(),
    media_seq: 1,
    emitted_shapes: 0,
    exported_table_cells: 0,
    emitted_media_bytes: 0,
  };

  for frame in &captured.deck.frames {
    encoder.encode_frame(frame)?;
  }

  let warnings = encoder
    .warnings
    .into_iter()
    .map(|(code, count)| ConversionWarning { code, count })
    .collect();

  pres.fix_next_id();
  Ok((pres, title, warnings))
}

#[instrument(skip(captured, blobs, fonts, embedded_fonts, master_potx, zip_limits), fields(frames = captured.deck.frames.len(), has_master = master_potx.is_some(), embedded_font_faces = embedded_fonts.len()))]
pub fn encode_export_with_fonts_and_limits(
  captured: &CapturedPptx,
  blobs: &BTreeMap<String, PptxExportBlob>,
  fonts: &PptxExportFonts,
  embedded_fonts: &[FontToEmbed],
  master_potx: Option<&[u8]>,
  zip_limits: Option<crate::template_registry::bundle::TemplateBundleZipLimits>,
) -> Result<ExportedPptx, PptxExportError> {
  let (mut pres, title, warnings) = build_presentation_for_export(captured, blobs, fonts, master_potx, zip_limits)?;
  embed_used_fonts(&mut pres, embedded_fonts);
  pres.fix_next_id();
  let bytes = deckcraft_pptx::export(&pres).map_err(|_| PptxExportError::Conversion)?;
  if bytes.len() as u64 > PPTX_EXPORT_MAX_OUTPUT_BYTES {
    return Err(PptxExportError::TooLarge);
  }
  Ok(ExportedPptx { title, bytes, warnings })
}

const PPTX_EXPORT_MAX_SHAPES: usize = 20_000;
const PPTX_EXPORT_MAX_DECK_TABLE_CELLS: usize = 100_000;
const PPTX_EXPORT_MAX_MEDIA_ITEMS: usize = 512;
const PPTX_EXPORT_MAX_MEDIA_BYTES: u64 = 100 * 1024 * 1024;
const PPTX_EXPORT_MAX_OUTPUT_BYTES: u64 = 128 * 1024 * 1024;

struct PendingExportGroup<'e> {
  group: &'e yjs::edgeless::EdgelessGroupElement,
  parent_group: Option<usize>,
  children: Vec<Shape>,
}

struct DeferredExportConnector<'e> {
  conn: &'e EdgelessConnectorElement,
  parent_group: Option<usize>,
}

struct PptxEncoder<'a> {
  pres: &'a mut Presentation,
  blobs: &'a BTreeMap<String, PptxExportBlob>,
  fonts: &'a PptxExportFonts,
  has_corporate_master: bool,
  media_cache: HashMap<String, (MediaId, Option<MediaId>)>,
  warnings: BTreeMap<&'static str, usize>,
  media_seq: usize,
  emitted_shapes: usize,
  exported_table_cells: usize,
  emitted_media_bytes: u64,
}

impl<'a> PptxEncoder<'a> {
  fn warn(&mut self, code: &'static str) {
    *self.warnings.entry(code).or_insert(0) += 1;
  }

  fn alloc_shape_id(&mut self) -> Result<ShapeId, PptxExportError> {
    if self.emitted_shapes >= PPTX_EXPORT_MAX_SHAPES {
      return Err(PptxExportError::TooLarge);
    }
    self.emitted_shapes += 1;
    self.pres.alloc_id().map(ShapeId).ok_or(PptxExportError::TooLarge)
  }

  fn charge_table_cells(&mut self, spec: &EdgelessTableSpec) -> Result<(), PptxExportError> {
    let raw_cols = spec.rows.iter().map(Vec::len).max().unwrap_or(0);
    if spec.rows.is_empty() || raw_cols == 0 {
      return Ok(());
    }
    let n_cols = raw_cols.min(PPTX_EXPORT_MAX_TABLE_COLS);
    let max_rows = PPTX_EXPORT_MAX_TABLE_ROWS.min(PPTX_EXPORT_MAX_TABLE_CELLS / n_cols.max(1));
    let n_rows = spec.rows.len().min(max_rows);
    let cells = n_rows.saturating_mul(n_cols);
    if self.exported_table_cells.saturating_add(cells) > PPTX_EXPORT_MAX_DECK_TABLE_CELLS {
      return Err(PptxExportError::TooLarge);
    }
    self.exported_table_cells = self.exported_table_cells.saturating_add(cells);
    Ok(())
  }

  fn alloc_slide_id(&mut self) -> Result<SlideId, PptxExportError> {
    self.pres.alloc_id().map(SlideId).ok_or(PptxExportError::TooLarge)
  }

  fn select_layout_id(&self, slide_layout: Option<&str>) -> LayoutId {
    let Some(master) = self.pres.first_master() else {
      return LayoutId(0);
    };
    if let Some(requested) = slide_layout.map(str::trim).filter(|s| !s.is_empty()) {
      let req_lower = requested.to_ascii_lowercase();
      if let Some((layout_id, _)) = master_layout_slugs(master)
        .into_iter()
        .find(|(_, slug)| slug.eq_ignore_ascii_case(&req_lower))
      {
        return layout_id;
      }
      if let Some(found) = master.layouts.iter().find(|l| {
        canonical_layout_slug(l).eq_ignore_ascii_case(&req_lower) || l.name.trim().eq_ignore_ascii_case(&req_lower)
      }) {
        return found.id;
      }
    }
    select_blank_or_first_layout(master)
  }

  fn encode_frame(&mut self, frame: &EdgelessFrameSnapshot) -> Result<(), PptxExportError> {
    let slide_id = self.alloc_slide_id()?;
    let layout_id = self.select_layout_id(frame.slide_layout.as_deref());

    let scale_x = if frame.bound.w > 1.0 {
      self.pres.slide_size.width / frame.bound.w
    } else {
      1.0
    };
    let scale_y = if frame.bound.h > 1.0 {
      self.pres.slide_size.height / frame.bound.h
    } else {
      1.0
    };

    let notes_text = frame.notes.as_deref().unwrap_or("");
    let has_notes_slide = !notes_text.trim().is_empty();
    let background = parse_hex_color(&frame.background).map(|rgb| Background::Fill {
      fill: Fill::solid(ColorRef::rgb(rgb)),
    });

    // Build lookup for group membership so grouped elements are emitted inside their `ShapeKind::Group`
    // once rather than duplicated at top-level.
    let mut grouped_child_ids: HashSet<&str> = HashSet::new();
    let mut elements_by_id: HashMap<&str, &EdgelessSlideElement> = HashMap::new();
    for el in &frame.elements {
      elements_by_id.insert(el.id(), el);
      if let EdgelessSlideElement::Group(group) = el {
        for cid in &group.child_ids {
          grouped_child_ids.insert(cid.as_str());
        }
      }
    }

    let mut top_shapes = Vec::new();
    let mut id_to_shape: HashMap<String, (ShapeId, EdgelessBound)> = HashMap::new();
    let mut emitted_element_ids: HashSet<&str> = HashSet::new();
    let mut pending_groups: Vec<PendingExportGroup<'_>> = Vec::new();
    let mut deferred_connectors: Vec<DeferredExportConnector<'_>> = Vec::new();

    // Pass 1: encode all non-connector elements across top-level and nested groups,
    // guaranteeing each element ID is visited at most once (preventing DAG blowup).
    for el in &frame.elements {
      if grouped_child_ids.contains(el.id()) {
        continue;
      }
      if self.has_corporate_master && matches!(el.deck_role(), Some(DeckRole::MasterBackdrop | DeckRole::MasterChrome))
      {
        continue;
      }
      self.encode_element_pass1(
        el,
        frame.bound,
        scale_x,
        scale_y,
        &elements_by_id,
        &mut id_to_shape,
        &mut emitted_element_ids,
        &mut pending_groups,
        &mut deferred_connectors,
        &mut top_shapes,
        None,
        0,
      )?;
    }

    // Pass 2: encode all deferred connectors (including grouped ones) now that every
    // non-connector target shape is registered in `id_to_shape`.
    for dc in deferred_connectors {
      let shape = self.encode_connector(dc.conn, frame.bound, scale_x, scale_y, &elements_by_id, &id_to_shape)?;
      id_to_shape.insert(dc.conn.id.clone(), (shape.id, dc.conn.bound));
      if let Some(group_idx) = dc.parent_group {
        pending_groups[group_idx].children.push(shape);
      } else {
        top_shapes.push(shape);
      }
    }

    // Pass 3: assemble groups strictly bottom-up (children before parents).
    for group_idx in (0..pending_groups.len()).rev() {
      let children = std::mem::take(&mut pending_groups[group_idx].children);
      if children.is_empty() {
        continue;
      }
      let group = pending_groups[group_idx].group;
      let parent_group = pending_groups[group_idx].parent_group;
      let mut min_x = f64::INFINITY;
      let mut min_y = f64::INFINITY;
      let mut max_x = f64::NEG_INFINITY;
      let mut max_y = f64::NEG_INFINITY;
      for ch in &children {
        if let Some(x) = ch.xfrm {
          min_x = min_x.min(x.x);
          min_y = min_y.min(x.y);
          max_x = max_x.max(x.x + x.w);
          max_y = max_y.max(x.y + x.h);
        }
      }
      let group_xfrm = if min_x.is_finite() && max_x > min_x && max_y > min_y {
        Xfrm::new(min_x, min_y, max_x - min_x, max_y - min_y)
      } else {
        local_xfrm(group.bound, frame.bound, scale_x, scale_y, 0.0)
      };
      let shape_id = self.alloc_shape_id()?;
      let name = group
        .morph_key
        .clone()
        .or_else(|| (!group.title.trim().is_empty()).then(|| group.title.clone()))
        .unwrap_or_else(|| format!("Group {}", shape_id.0));
      let group_shape = Shape {
        id: shape_id,
        name,
        xfrm: Some(group_xfrm),
        kind: ShapeKind::Group {
          children,
          child: group_xfrm,
        },
        locked: group.locked_by_self,
        ..Default::default()
      };
      if let Some(parent_idx) = parent_group {
        pending_groups[parent_idx].children.push(group_shape);
      } else {
        top_shapes.push(group_shape);
      }
    }

    let slide = Slide {
      id: slide_id,
      layout: layout_id,
      name: frame.title.clone(),
      shapes: top_shapes,
      background: if self.has_corporate_master { None } else { background },
      hidden: frame.hidden,
      show_master_shapes: self.has_corporate_master,
      transition: frame.transition.as_ref().map(unmap_transition),
      notes: if has_notes_slide {
        TextBody::from_text(notes_text)
      } else {
        TextBody::default()
      },
      has_notes_slide,
      ..Default::default()
    };

    self.pres.slides.push(Arc::new(slide));
    Ok(())
  }

  #[allow(clippy::too_many_arguments)]
  fn encode_element_pass1<'e>(
    &mut self,
    el: &'e EdgelessSlideElement,
    frame_bound: EdgelessBound,
    scale_x: f64,
    scale_y: f64,
    elements_by_id: &HashMap<&'e str, &'e EdgelessSlideElement>,
    id_to_shape: &mut HashMap<String, (ShapeId, EdgelessBound)>,
    emitted_element_ids: &mut HashSet<&'e str>,
    pending_groups: &mut Vec<PendingExportGroup<'e>>,
    deferred_connectors: &mut Vec<DeferredExportConnector<'e>>,
    top_shapes: &mut Vec<Shape>,
    parent_group: Option<usize>,
    depth: usize,
  ) -> Result<(), PptxExportError> {
    if depth > 16 || !emitted_element_ids.insert(el.id()) {
      return Ok(());
    }

    let push_shapes = |shapes: Vec<Shape>, pending: &mut Vec<PendingExportGroup<'e>>, top: &mut Vec<Shape>| {
      if let Some(group_idx) = parent_group {
        pending[group_idx].children.extend(shapes);
      } else {
        top.extend(shapes);
      }
    };

    match el {
      EdgelessSlideElement::EdgelessText(text_el) => {
        let out = self.encode_edgeless_text(text_el, frame_bound, scale_x, scale_y)?;
        if let Some(first) = out.first() {
          id_to_shape.insert(text_el.id.clone(), (first.id, text_el.bound));
        }
        push_shapes(out, pending_groups, top_shapes);
      }
      EdgelessSlideElement::Shape(shape_el) => {
        let shape = self.encode_shape(shape_el, frame_bound, scale_x, scale_y)?;
        id_to_shape.insert(shape_el.id.clone(), (shape.id, shape_el.bound));
        push_shapes(vec![shape], pending_groups, top_shapes);
      }
      EdgelessSlideElement::SurfaceText(txt) => {
        let shape = self.encode_surface_text(txt, frame_bound, scale_x, scale_y)?;
        id_to_shape.insert(txt.id.clone(), (shape.id, txt.bound));
        push_shapes(vec![shape], pending_groups, top_shapes);
      }
      EdgelessSlideElement::Connector(conn) => {
        deferred_connectors.push(DeferredExportConnector { conn, parent_group });
      }
      EdgelessSlideElement::Image(img) => {
        if let Some(shape) = self.encode_image(img, frame_bound, scale_x, scale_y)? {
          id_to_shape.insert(img.id.clone(), (shape.id, img.bound));
          push_shapes(vec![shape], pending_groups, top_shapes);
        }
      }
      EdgelessSlideElement::Note(note) => {
        let out = self.encode_note(note, frame_bound, scale_x, scale_y)?;
        if let Some(first) = out.first() {
          id_to_shape.insert(note.id.clone(), (first.id, note.bound));
        }
        push_shapes(out, pending_groups, top_shapes);
      }
      EdgelessSlideElement::Group(group) => {
        let group_idx = pending_groups.len();
        pending_groups.push(PendingExportGroup {
          group,
          parent_group,
          children: Vec::new(),
        });
        for cid in &group.child_ids {
          if let Some(child_el) = elements_by_id.get(cid.as_str()) {
            self.encode_element_pass1(
              child_el,
              frame_bound,
              scale_x,
              scale_y,
              elements_by_id,
              id_to_shape,
              emitted_element_ids,
              pending_groups,
              deferred_connectors,
              top_shapes,
              Some(group_idx),
              depth + 1,
            )?;
          }
        }
      }
      EdgelessSlideElement::Code(code) => {
        let shape_id = self.alloc_shape_id()?;
        let xfrm = local_xfrm(code.bound, frame_bound, scale_x, scale_y, code.rotate);
        let mut paragraphs = Vec::new();
        for line in code.code.split('\n') {
          paragraphs.push(Paragraph {
            runs: vec![Run::with(
              line,
              RunProps {
                font: Some(self.fonts.mono.clone()),
                size: Some(11.0),
                fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0x1E, 0x29, 0x3B)))),
                ..Default::default()
              },
            )],
            ..Default::default()
          });
        }
        let shape = Shape {
          id: shape_id,
          name: code.morph_key.clone().unwrap_or_else(|| format!("Code {}", shape_id.0)),
          xfrm: Some(xfrm),
          geom: Geom::Preset {
            name: "roundRect".into(),
            adj: vec![4000.0],
          },
          fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xF1, 0xF5, 0xF9)))),
          line: Some(Line::solid(ColorRef::rgb(Rgba::rgb(0xCB, 0xD5, 0xE1)), 1.0)),
          text: Some(TextBody {
            paragraphs,
            ..Default::default()
          }),
          locked: code.locked_by_self,
          ..Default::default()
        };
        id_to_shape.insert(code.id.clone(), (shape.id, code.bound));
        push_shapes(vec![shape], pending_groups, top_shapes);
      }
      EdgelessSlideElement::Latex(latex) => {
        self.warn("latex_exported_as_text");
        let shape_id = self.alloc_shape_id()?;
        let xfrm = local_xfrm(latex.bound, frame_bound, scale_x, scale_y, latex.rotate);
        let shape = Shape {
          id: shape_id,
          name: latex
            .morph_key
            .clone()
            .unwrap_or_else(|| format!("Formula {}", shape_id.0)),
          xfrm: Some(xfrm),
          text_box: true,
          fill: Some(Fill::None),
          text: Some(TextBody {
            paragraphs: vec![Paragraph {
              runs: vec![Run::with(
                &latex.latex,
                RunProps {
                  font: Some(self.fonts.mono.clone()),
                  size: Some(14.0 * latex.scale.clamp(0.5, 3.0)),
                  italic: Some(true),
                  fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0x1F, 0x29, 0x37)))),
                  ..Default::default()
                },
              )],
              ..Default::default()
            }],
            ..Default::default()
          }),
          locked: latex.locked_by_self,
          ..Default::default()
        };
        id_to_shape.insert(latex.id.clone(), (shape.id, latex.bound));
        push_shapes(vec![shape], pending_groups, top_shapes);
      }
      EdgelessSlideElement::Mermaid(mmd) => {
        self.warn("diagram_exported_as_placeholder");
        let shape_id = self.alloc_shape_id()?;
        let xfrm = local_xfrm(mmd.bound, frame_bound, scale_x, scale_y, 0.0);
        let heading = if mmd.title.trim().is_empty() {
          "Mermaid Diagram"
        } else {
          mmd.title.trim()
        };
        let label = if mmd.source.trim().is_empty() {
          heading.to_string()
        } else {
          format!("{heading}\n{}", mmd.source.trim())
        };
        let shape = Shape {
          id: shape_id,
          name: mmd
            .morph_key
            .clone()
            .unwrap_or_else(|| format!("Mermaid {}", shape_id.0)),
          xfrm: Some(xfrm),
          geom: Geom::Preset {
            name: "roundRect".into(),
            adj: vec![4000.0],
          },
          fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xF8, 0xFA, 0xFC)))),
          line: Some(Line::solid(ColorRef::rgb(Rgba::rgb(0x94, 0xA3, 0xB8)), 1.0)),
          text: Some(TextBody::from_text(&label)),
          locked: mmd.locked_by_self,
          ..Default::default()
        };
        id_to_shape.insert(mmd.id.clone(), (shape.id, mmd.bound));
        push_shapes(vec![shape], pending_groups, top_shapes);
      }
      EdgelessSlideElement::Bpmn(bpmn) => {
        self.warn("diagram_exported_as_placeholder");
        let shape_id = self.alloc_shape_id()?;
        let xfrm = local_xfrm(bpmn.bound, frame_bound, scale_x, scale_y, 0.0);
        let title = if bpmn.title.trim().is_empty() {
          "BPMN Diagram"
        } else {
          bpmn.title.trim()
        };
        let shape = Shape {
          id: shape_id,
          name: bpmn.morph_key.clone().unwrap_or_else(|| format!("BPMN {}", shape_id.0)),
          xfrm: Some(xfrm),
          geom: Geom::Preset {
            name: "roundRect".into(),
            adj: vec![4000.0],
          },
          fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0xF8, 0xFA, 0xFC)))),
          line: Some(Line::solid(ColorRef::rgb(Rgba::rgb(0x94, 0xA3, 0xB8)), 1.0)),
          text: Some(TextBody::from_text(title)),
          locked: bpmn.locked_by_self,
          ..Default::default()
        };
        id_to_shape.insert(bpmn.id.clone(), (shape.id, bpmn.bound));
        push_shapes(vec![shape], pending_groups, top_shapes);
      }
    }
    Ok(())
  }

  fn encode_edgeless_text(
    &mut self,
    el: &EdgelessTextElement,
    frame_bound: EdgelessBound,
    scale_x: f64,
    scale_y: f64,
  ) -> Result<Vec<Shape>, PptxExportError> {
    let mut shapes = Vec::new();
    let xfrm = local_xfrm(el.bound, frame_bound, scale_x, scale_y, el.rotate);
    let default_font = self.resolve_export_font(&el.font_family).to_string();
    let default_color = parse_hex_color(&el.color).unwrap_or(Rgba::rgb(0x1F, 0x29, 0x37));
    let default_align = parse_align(&el.text_align);

    let mut paragraphs = Vec::new();
    let mut tables: Vec<&EdgelessTableSpec> = Vec::new();

    for block in &el.blocks {
      collect_rich_paragraphs(
        block,
        0,
        self.fonts,
        &default_font,
        default_color,
        default_align,
        &mut paragraphs,
        Some(&mut tables),
      );
    }

    let has_text = !paragraphs.is_empty();
    let has_tables = !tables.is_empty();
    let mut cursor_y = xfrm.y;

    if has_text {
      let id = self.alloc_shape_id()?;
      let name = el.morph_key.clone().unwrap_or_else(|| format!("TextBox {}", id.0));
      let text_h = if has_tables {
        let est = (paragraphs.len() as f64 * 24.0).max(32.0);
        est.min((xfrm.h * 0.55).max(32.0))
      } else {
        xfrm.h
      };
      let mut text_xfrm = xfrm;
      text_xfrm.y = cursor_y;
      text_xfrm.h = text_h;
      cursor_y += text_h + 10.0;
      shapes.push(Shape {
        id,
        name,
        xfrm: Some(text_xfrm),
        kind: ShapeKind::Shape,
        text_box: true,
        fill: Some(Fill::None),
        line: Some(Line::none()),
        text: Some(TextBody {
          paragraphs,
          ..Default::default()
        }),
        locked: el.locked_by_self,
        ..Default::default()
      });
    }

    let remaining_h = (xfrm.y + xfrm.h - cursor_y).max(34.0);
    let table_count = tables.len().max(1) as f64;
    for tbl_spec in &tables {
      self.charge_table_cells(tbl_spec)?;
      let budget_h = if has_text || tables.len() > 1 {
        (remaining_h / table_count).max(34.0)
      } else {
        xfrm.h.max(34.0)
      };
      if let Some((table, rendered_h)) =
        build_deckcraft_table(tbl_spec, xfrm.w, budget_h, self.fonts, &default_font, default_color)
      {
        let id = self.alloc_shape_id()?;
        let name = el.morph_key.clone().unwrap_or_else(|| format!("Table {}", id.0));
        let mut table_xfrm = xfrm;
        table_xfrm.y = cursor_y;
        table_xfrm.h = rendered_h;
        cursor_y += rendered_h + 10.0;
        shapes.push(Shape {
          id,
          name,
          xfrm: Some(table_xfrm),
          kind: ShapeKind::Table(table),
          locked: el.locked_by_self,
          ..Default::default()
        });
      }
    }

    Ok(shapes)
  }

  fn encode_shape(
    &mut self,
    el: &EdgelessShapeElement,
    frame_bound: EdgelessBound,
    scale_x: f64,
    scale_y: f64,
  ) -> Result<Shape, PptxExportError> {
    let id = self.alloc_shape_id()?;
    let xfrm = local_xfrm(el.bound, frame_bound, scale_x, scale_y, el.rotate);
    let opacity = el.opacity.clamp(0.0, 1.0);

    let fill = if !el.filled || el.fill_color.eq_ignore_ascii_case("transparent") {
      Some(Fill::None)
    } else if let Some(rgb) = parse_hex_color(&el.fill_color) {
      let mut cref = ColorRef::rgb(Rgba::rgb(rgb.r, rgb.g, rgb.b));
      let combined_alpha = (opacity * (f64::from(rgb.a) / 255.0)).clamp(0.0, 1.0);
      if combined_alpha < 0.999 {
        cref = cref.with(ColorTransform::Alpha((combined_alpha * 100_000.0).round() as i32));
      }
      Some(Fill::solid(cref))
    } else {
      Some(Fill::None)
    };

    let line =
      if el.stroke_style == "none" || el.stroke_width <= 0.0 || el.stroke_color.eq_ignore_ascii_case("transparent") {
        Some(Line::none())
      } else if let Some(rgb) = parse_hex_color(&el.stroke_color) {
        let mut cref = ColorRef::rgb(Rgba::rgb(rgb.r, rgb.g, rgb.b));
        let combined_alpha = (opacity * (f64::from(rgb.a) / 255.0)).clamp(0.0, 1.0);
        if combined_alpha < 0.999 {
          cref = cref.with(ColorTransform::Alpha((combined_alpha * 100_000.0).round() as i32));
        }
        Some(Line {
          fill: Some(Fill::solid(cref)),
          width: Some(el.stroke_width.clamp(0.5, 24.0)),
          dash: if el.stroke_style == "dash" {
            Some(Dash::Preset { name: "dash".into() })
          } else {
            None
          },
          ..Default::default()
        })
      } else {
        Some(Line::none())
      };

    let geom = if el.contour.len() >= 3 {
      build_custom_polygon_geom(&el.contour)
    } else {
      match el.shape_type.as_str() {
        "ellipse" => Geom::preset("ellipse"),
        "triangle" => Geom::preset("triangle"),
        "diamond" => Geom::preset("diamond"),
        _ => {
          if el.radius > 1e-4 {
            let adj = (el.radius.clamp(0.0, 0.5) * 100_000.0).round();
            Geom::Preset {
              name: "roundRect".into(),
              adj: vec![adj],
            }
          } else {
            Geom::preset("rect")
          }
        }
      }
    };

    let text = el.text.as_deref().filter(|t| !t.is_empty()).map(|raw| {
      let font = self.resolve_export_font(&el.font_family);
      let color = parse_hex_color(&el.color).unwrap_or(Rgba::rgb(0x1F, 0x29, 0x37));
      let bold = el.font_weight == "700" || el.font_weight.eq_ignore_ascii_case("bold");
      let italic = el.font_style.eq_ignore_ascii_case("italic");
      let align = parse_align(&el.text_align);
      let paragraphs = raw
        .split('\n')
        .map(|line_str| {
          let mut p = Paragraph {
            runs: vec![Run::with(
              line_str,
              RunProps {
                font: Some(font.to_string()),
                size: Some(el.font_size.clamp(6.0, 200.0)),
                bold: Some(bold),
                italic: Some(italic),
                fill: Some(Fill::solid(ColorRef::rgb(color))),
                ..Default::default()
              },
            )],
            ..Default::default()
          };
          p.props.align = Some(align);
          p
        })
        .collect();
      let mut body = TextBody {
        paragraphs,
        ..Default::default()
      };
      body.body.anchor = Some(match el.text_vertical_align.as_str() {
        "top" => Anchor::Top,
        "bottom" => Anchor::Bottom,
        _ => Anchor::Middle,
      });
      body
    });

    let name = el.morph_key.clone().unwrap_or_else(|| format!("Shape {}", id.0));

    Ok(Shape {
      id,
      name,
      xfrm: Some(xfrm),
      kind: ShapeKind::Shape,
      geom,
      fill,
      line,
      text,
      locked: el.locked_by_self,
      ..Default::default()
    })
  }

  fn encode_surface_text(
    &mut self,
    el: &EdgelessSurfaceTextElement,
    frame_bound: EdgelessBound,
    scale_x: f64,
    scale_y: f64,
  ) -> Result<Shape, PptxExportError> {
    let id = self.alloc_shape_id()?;
    let xfrm = local_xfrm(el.bound, frame_bound, scale_x, scale_y, el.rotate);
    let font = self.resolve_export_font(&el.font_family);
    let color = parse_hex_color(&el.color).unwrap_or(Rgba::rgb(0x1F, 0x29, 0x37));
    let bold = el.font_weight == "700" || el.font_weight.eq_ignore_ascii_case("bold");
    let italic = el.font_style.eq_ignore_ascii_case("italic");
    let align = parse_align(&el.text_align);

    let paragraphs = el
      .text
      .split('\n')
      .map(|line_str| {
        let mut p = Paragraph {
          runs: vec![Run::with(
            line_str,
            RunProps {
              font: Some(font.to_string()),
              size: Some(el.font_size.clamp(6.0, 200.0)),
              bold: Some(bold),
              italic: Some(italic),
              fill: Some(Fill::solid(ColorRef::rgb(color))),
              ..Default::default()
            },
          )],
          ..Default::default()
        };
        p.props.align = Some(align);
        p
      })
      .collect();

    let name = el.morph_key.clone().unwrap_or_else(|| format!("Text {}", id.0));

    Ok(Shape {
      id,
      name,
      xfrm: Some(xfrm),
      kind: ShapeKind::Shape,
      text_box: true,
      fill: Some(Fill::None),
      line: Some(Line::none()),
      text: Some(TextBody {
        paragraphs,
        ..Default::default()
      }),
      locked: el.locked_by_self,
      ..Default::default()
    })
  }

  fn encode_connector(
    &mut self,
    el: &EdgelessConnectorElement,
    frame_bound: EdgelessBound,
    scale_x: f64,
    scale_y: f64,
    elements_by_id: &HashMap<&str, &EdgelessSlideElement>,
    id_to_shape: &HashMap<String, (ShapeId, EdgelessBound)>,
  ) -> Result<Shape, PptxExportError> {
    let id = self.alloc_shape_id()?;
    let mut xfrm = local_xfrm(el.bound, frame_bound, scale_x, scale_y, 0.0);
    // Virgultum `Connection.position` is normalized `[0..1, 0..1]` when attached (`id.is_some()`),
    // and world coordinates only when unattached (`id.is_none()`). Resolve bounds via `id_to_shape`
    // first and fall back to `elements_by_id` so connectors attached to a `Group` (assembled in
    // Pass 3) still compute exact endpoints and flip directions.
    let resolve_world_pt = |ep: &yjs::edgeless::EdgelessConnectorEndpoint| -> Option<[f64; 2]> {
      if let Some(sid) = ep.id.as_deref() {
        let target_bound = id_to_shape
          .get(sid)
          .map(|(_, bound)| *bound)
          .or_else(|| elements_by_id.get(sid).map(|el| el.bound()))?;
        let [rx, ry] = ep.position.unwrap_or([0.5, 0.5]);
        Some([
          target_bound.x + rx.clamp(0.0, 1.0) * target_bound.w,
          target_bound.y + ry.clamp(0.0, 1.0) * target_bound.h,
        ])
      } else {
        ep.position
      }
    };
    if let (Some([x0, y0]), Some([x1, y1])) = (resolve_world_pt(&el.source), resolve_world_pt(&el.target)) {
      let lx0 = (x0 - frame_bound.x) * scale_x;
      let ly0 = (y0 - frame_bound.y) * scale_y;
      let lx1 = (x1 - frame_bound.x) * scale_x;
      let ly1 = (y1 - frame_bound.y) * scale_y;
      xfrm.x = lx0.min(lx1);
      xfrm.y = ly0.min(ly1);
      xfrm.w = (lx1 - lx0).abs().max(1.0);
      xfrm.h = (ly1 - ly0).abs().max(1.0);
      xfrm.flip_h = lx0 > lx1;
      xfrm.flip_v = ly0 > ly1;
    }

    let stroke = parse_hex_color(&el.stroke).unwrap_or(Rgba::rgb(0x1F, 0x29, 0x37));
    let geom = match el.mode {
      1 => Geom::preset("bentConnector3"),
      2 => Geom::preset("curvedConnector3"),
      _ => Geom::preset("straightConnector1"),
    };
    let line = Line {
      fill: Some(Fill::solid(ColorRef::rgb(stroke))),
      width: Some(el.stroke_width.clamp(0.5, 24.0)),
      dash: if el.stroke_style == "dash" {
        Some(Dash::Preset { name: "dash".into() })
      } else {
        None
      },
      head: unmap_line_end(&el.front_endpoint_style),
      tail: unmap_line_end(&el.rear_endpoint_style),
      ..Default::default()
    };

    let start = el
      .source
      .id
      .as_deref()
      .and_then(|sid| id_to_shape.get(sid).map(|(shape_id, _)| *shape_id))
      .map(|sid| (sid, 0));
    let end = el
      .target
      .id
      .as_deref()
      .and_then(|sid| id_to_shape.get(sid).map(|(shape_id, _)| *shape_id))
      .map(|sid| (sid, 0));

    let name = el.morph_key.clone().unwrap_or_else(|| format!("Connector {}", id.0));

    Ok(Shape {
      id,
      name,
      xfrm: Some(xfrm),
      kind: ShapeKind::Connector { start, end },
      geom,
      line: Some(line),
      locked: el.locked_by_self,
      ..Default::default()
    })
  }

  fn encode_image(
    &mut self,
    el: &EdgelessImageElement,
    frame_bound: EdgelessBound,
    scale_x: f64,
    scale_y: f64,
  ) -> Result<Option<Shape>, PptxExportError> {
    let (media_id, svg_id) = if let Some(&cached) = self.media_cache.get(&el.source_id) {
      cached
    } else {
      let Some(blob) = self.blobs.get(&el.source_id) else {
        self.warn("media_reference_omitted");
        return Ok(None);
      };
      let Some(transcoded) = transcode_blob_for_pptx(blob) else {
        self.warn("media_reference_omitted");
        return Ok(None);
      };
      let add_len = transcoded
        .primary_bytes
        .len()
        .saturating_add(transcoded.svg_bytes.as_ref().map_or(0, Vec::len));
      let next_media_bytes = self
        .emitted_media_bytes
        .checked_add(add_len as u64)
        .ok_or(PptxExportError::TooLarge)?;
      if next_media_bytes > PPTX_EXPORT_MAX_MEDIA_BYTES {
        return Err(PptxExportError::TooLarge);
      }
      self.emitted_media_bytes = next_media_bytes;
      let file_name = format!("image{}.{}", self.media_seq, transcoded.primary_ext);
      self.media_seq += 1;
      let mid = self
        .pres
        .add_media(&file_name, transcoded.primary_mime, transcoded.primary_bytes)
        .ok_or(PptxExportError::TooLarge)?;
      let sid = if let Some(svg_bytes) = transcoded.svg_bytes {
        let svg_name = format!("image{}.svg", self.media_seq);
        self.media_seq += 1;
        Some(
          self
            .pres
            .add_media(&svg_name, "image/svg+xml", svg_bytes)
            .ok_or(PptxExportError::TooLarge)?,
        )
      } else {
        None
      };
      self.media_cache.insert(el.source_id.clone(), (mid, sid));
      (mid, sid)
    };

    let id = self.alloc_shape_id()?;
    let xfrm = local_xfrm(el.bound, frame_bound, scale_x, scale_y, el.rotate);
    let name = el.morph_key.clone().unwrap_or_else(|| format!("Picture {}", id.0));

    Ok(Some(Shape {
      id,
      name,
      xfrm: Some(xfrm),
      kind: ShapeKind::Picture {
        fill: PictureFill {
          media: media_id,
          svg: svg_id,
          ..Default::default()
        },
      },
      descr: el.caption.clone(),
      locked: el.locked_by_self,
      ..Default::default()
    }))
  }

  fn encode_note(
    &mut self,
    el: &EdgelessNoteElement,
    frame_bound: EdgelessBound,
    scale_x: f64,
    scale_y: f64,
  ) -> Result<Vec<Shape>, PptxExportError> {
    let xfrm = local_xfrm(el.bound, frame_bound, scale_x, scale_y, 0.0);
    let mut paragraphs = Vec::new();
    let default_color = Rgba::rgb(0x1F, 0x29, 0x37);
    let body_font = self.fonts.body.as_str();
    let mut flattened_table = false;
    let mut note_tables: Vec<&EdgelessTableSpec> = Vec::new();
    for block in &el.blocks {
      collect_rich_paragraphs(
        block,
        0,
        self.fonts,
        body_font,
        default_color,
        Align::Left,
        &mut paragraphs,
        Some(&mut note_tables),
      );
    }
    for spec in note_tables {
      self.charge_table_cells(spec)?;
      flattened_table = true;
      for row in spec.rows.iter().take(PPTX_EXPORT_MAX_TABLE_ROWS) {
        let line_text = row
          .iter()
          .take(PPTX_EXPORT_MAX_TABLE_COLS)
          .map(|cell| {
            cell
              .segments
              .iter()
              .map(|s| s.text.as_str())
              .collect::<String>()
              .trim()
              .to_string()
          })
          .collect::<Vec<_>>()
          .join(" | ");
        if !line_text.is_empty() {
          let mut para = Paragraph {
            runs: vec![Run::with(
              line_text,
              RunProps {
                font: Some(body_font.to_string()),
                size: Some(14.0),
                fill: Some(Fill::solid(ColorRef::rgb(default_color))),
                ..Default::default()
              },
            )],
            ..Default::default()
          };
          para.props.align = Some(Align::Left);
          paragraphs.push(para);
        }
      }
    }
    if flattened_table {
      self.warn("note_table_flattened");
    }
    let id = self.alloc_shape_id()?;
    let fill = parse_hex_color(&el.background)
      .map(|c| Fill::solid(ColorRef::rgb(c)))
      .unwrap_or_else(|| Fill::solid(ColorRef::rgb(Rgba::WHITE)));
    let name = el.morph_key.clone().unwrap_or_else(|| format!("Note {}", id.0));

    Ok(vec![Shape {
      id,
      name,
      xfrm: Some(xfrm),
      kind: ShapeKind::Shape,
      geom: Geom::Preset {
        name: "roundRect".into(),
        adj: vec![4_000.0],
      },
      fill: Some(fill),
      line: Some(Line::solid(ColorRef::rgb(Rgba::rgb(0xCB, 0xD5, 0xE1)), 1.0)),
      text: Some(TextBody {
        paragraphs,
        ..Default::default()
      }),
      locked: el.locked_by_self,
      ..Default::default()
    }])
  }

  fn resolve_export_font<'f>(&'f self, family: &'f str) -> &'f str {
    resolve_export_font_name(self.fonts, family)
  }
}

fn resolve_export_font_name<'a>(fonts: &'a PptxExportFonts, family: &'a str) -> &'a str {
  let trimmed = family.trim();
  match trimmed {
    "" | "myoxus:font:sans" => &fonts.body,
    "myoxus:font:mono" => &fonts.mono,
    "myoxus:font:serif" => &fonts.heading,
    other => other.strip_prefix("virgultum:surface:").unwrap_or(other),
  }
}

/// Embeds approved server TTF/OTF faces referenced by exported slides or master theme fonts.
fn embed_used_fonts(pres: &mut Presentation, embedded_fonts: &[FontToEmbed]) {
  if embedded_fonts.is_empty() {
    return;
  }

  let mut used_lower: HashSet<String> = HashSet::new();
  for master in &pres.masters {
    let maj = master.theme.fonts.major.latin.trim();
    if !maj.is_empty() {
      used_lower.insert(maj.to_ascii_lowercase());
    }
    let min = master.theme.fonts.minor.latin.trim();
    if !min.is_empty() {
      used_lower.insert(min.to_ascii_lowercase());
    }
  }
  fn collect_shape_fonts(shape: &Shape, out: &mut HashSet<String>) {
    if let Some(body) = &shape.text {
      for p in &body.paragraphs {
        for r in &p.runs {
          if let Some(f) = r.props.font.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            out.insert(f.to_ascii_lowercase());
          }
        }
      }
    }
    match &shape.kind {
      ShapeKind::Group { children, .. } => {
        for child in children {
          collect_shape_fonts(child, out);
        }
      }
      ShapeKind::Table(tbl) => {
        for row in &tbl.rows {
          for cell in &row.cells {
            for p in &cell.text.paragraphs {
              for r in &p.runs {
                if let Some(f) = r.props.font.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                  out.insert(f.to_ascii_lowercase());
                }
              }
            }
          }
        }
      }
      _ => {}
    }
  }
  for slide in &pres.slides {
    for shape in &slide.shapes {
      collect_shape_fonts(shape, &mut used_lower);
    }
  }

  let mut grouped: BTreeMap<String, EmbeddedFont> = BTreeMap::new();
  let mut seq = 1usize;
  for face in embedded_fonts {
    if !used_lower.contains(&face.name.trim().to_ascii_lowercase()) {
      continue;
    }
    if face.data.is_empty() {
      continue;
    }
    let filename = format!("font{seq}.fntdata");
    seq += 1;
    let Some(media_id) = pres.add_media(&filename, "application/x-fontdata", (*face.data).clone()) else {
      continue;
    };
    let entry = grouped.entry(face.name.clone()).or_insert_with(|| EmbeddedFont {
      typeface: face.name.clone(),
      ..Default::default()
    });
    match (face.bold, face.italic) {
      (false, false) => entry.regular = Some(media_id),
      (true, false) => entry.bold = Some(media_id),
      (false, true) => entry.italic = Some(media_id),
      (true, true) => entry.bold_italic = Some(media_id),
    }
  }

  for ef in grouped.into_values() {
    if !pres
      .embedded_fonts
      .iter()
      .any(|existing| existing.typeface.eq_ignore_ascii_case(&ef.typeface))
    {
      pres.embedded_fonts.push(ef);
    }
  }
}

/// Transcodes `image/webp` (and GIF/BMP/TIFF) into lossless PNG for universal PowerPoint compatibility;
/// preserves PNG and JPEG bytes verbatim.
struct TranscodedPptxMedia {
  primary_bytes: Vec<u8>,
  primary_mime: &'static str,
  primary_ext: &'static str,
  svg_bytes: Option<Vec<u8>>,
}

/// Sanitizes an SVG blob and pairs it with a bounded PNG fallback so PPTX export emits
/// standard OOXML `<a:blip>` (PNG fallback) + `<asvg:svgBlip>` (crisp vector SVG).
fn transcode_svg_for_pptx(raw: &[u8]) -> Option<TranscodedPptxMedia> {
  if raw.is_empty() || raw.len() > 4 * 1024 * 1024 {
    return None;
  }
  let options = usvg::Options {
    image_href_resolver: usvg::ImageHrefResolver {
      resolve_string: Box::new(|_, _| None),
      ..usvg::ImageHrefResolver::default()
    },
    ..usvg::Options::default()
  };
  let tree =
    myoxus_public_render::preview::parse_bounded_svg_tree(raw, &options, 50_000, 50_000, 8 * 1024 * 1024).ok()?;
  let size = tree.size();
  let (src_w, src_h) = (size.width().max(1.0), size.height().max(1.0));
  let max_side = 1600.0_f32;
  let scale = (max_side / src_w.max(src_h)).clamp(0.1, 2.0);
  let width = ((src_w * scale).round() as u32).clamp(1, 2048);
  let height = ((src_h * scale).round() as u32).clamp(1, 2048);
  validate_raster_dimensions(width, height).ok()?;

  let sx = width as f32 / src_w;
  let sy = height as f32 / src_h;
  myoxus_public_render::preview::verify_bounded_usvg_tree_for_render(
    &tree,
    sx.max(sy),
    width,
    height,
    50_000,
    1_000_000,
  )
  .ok()?;
  let sanitized_svg =
    myoxus_public_render::preview::serialize_usvg_tree_with_viewbox(&tree, &usvg::WriteOptions::default());

  let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
  resvg::render(&tree, tiny_skia::Transform::from_scale(sx, sy), &mut pixmap.as_mut());
  let png_bytes = pixmap.encode_png().ok()?;

  Some(TranscodedPptxMedia {
    primary_bytes: png_bytes,
    primary_mime: "image/png",
    primary_ext: "png",
    svg_bytes: Some(sanitized_svg.into_bytes()),
  })
}

fn transcode_blob_for_pptx(blob: &PptxExportBlob) -> Option<TranscodedPptxMedia> {
  if blob.bytes.is_empty() {
    return None;
  }
  let mime = blob.mime.to_ascii_lowercase();
  if mime == "image/svg+xml" || crate::docx::vector_media::is_plain_utf8_svg(&blob.bytes) {
    return transcode_svg_for_pptx(&blob.bytes);
  }
  let is_webp_magic = blob.bytes.len() >= 12 && &blob.bytes[0..4] == b"RIFF" && &blob.bytes[8..12] == b"WEBP";

  if mime == "image/png" && !is_webp_magic {
    return Some(TranscodedPptxMedia {
      primary_bytes: blob.bytes.clone(),
      primary_mime: "image/png",
      primary_ext: "png",
      svg_bytes: None,
    });
  }
  if matches!(mime.as_str(), "image/jpeg" | "image/jpg") && !is_webp_magic {
    return Some(TranscodedPptxMedia {
      primary_bytes: blob.bytes.clone(),
      primary_mime: "image/jpeg",
      primary_ext: "jpg",
      svg_bytes: None,
    });
  }

  let source_format = if is_webp_magic || mime == "image/webp" {
    ImageFormat::WebP
  } else if mime == "image/gif" {
    ImageFormat::Gif
  } else if mime == "image/bmp" || mime == "image/x-ms-bmp" {
    ImageFormat::Bmp
  } else if mime == "image/tiff" {
    ImageFormat::Tiff
  } else {
    return None;
  };

  let mut reader = image::ImageReader::with_format(Cursor::new(&blob.bytes), source_format);
  let mut limits = image::Limits::default();
  limits.max_image_width = Some(MAX_RASTER_WIDTH);
  limits.max_image_height = Some(MAX_RASTER_HEIGHT);
  limits.max_alloc = Some(MAX_RASTER_PIXELS.saturating_mul(8));
  reader.limits(limits);

  let decoded = reader.decode().ok()?;
  validate_raster_dimensions(decoded.width(), decoded.height()).ok()?;

  let mut out = Vec::new();
  decoded
    .to_rgba8()
    .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
    .ok()?;
  Some(TranscodedPptxMedia {
    primary_bytes: out,
    primary_mime: "image/png",
    primary_ext: "png",
    svg_bytes: None,
  })
}

fn select_blank_or_first_layout(master: &Master) -> LayoutId {
  master
    .layouts
    .iter()
    .find(|l| l.kind == LayoutType::Blank)
    .or_else(|| master.layouts.first())
    .map(|l| l.id)
    .unwrap_or(LayoutId(0))
}

fn local_xfrm(bound: EdgelessBound, frame_bound: EdgelessBound, scale_x: f64, scale_y: f64, rot: f64) -> Xfrm {
  Xfrm {
    x: (bound.x - frame_bound.x) * scale_x,
    y: (bound.y - frame_bound.y) * scale_y,
    w: (bound.w * scale_x).max(1.0),
    h: (bound.h * scale_y).max(1.0),
    rot,
    flip_h: false,
    flip_v: false,
  }
}

fn parse_hex_color(raw: &str) -> Option<Rgba> {
  let trimmed = raw.trim();
  if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("transparent") || trimmed.starts_with("var(") {
    return None;
  }
  Rgba::from_hex(trimmed)
}

fn parse_align(raw: &str) -> Align {
  match raw.to_ascii_lowercase().as_str() {
    "center" => Align::Center,
    "right" => Align::Right,
    "justify" => Align::Justify,
    _ => Align::Left,
  }
}

fn unmap_line_end(raw: &str) -> Option<LineEnd> {
  let kind = match raw {
    "Triangle" => "triangle",
    "Arrow" => "arrow",
    "Diamond" => "diamond",
    "Circle" => "oval",
    _ => return None,
  };
  Some(LineEnd {
    kind: kind.to_string(),
    w: "med".to_string(),
    len: "med".to_string(),
  })
}

fn unmap_transition(transition: &SlideTransition) -> Transition {
  let kind = match transition.transition_type {
    SlideTransitionType::None => "none",
    SlideTransitionType::Fade => "fade",
    SlideTransitionType::Push => "push",
    SlideTransitionType::Wipe => "wipe",
    SlideTransitionType::Zoom => "zoom",
    SlideTransitionType::Pan => "pan",
    SlideTransitionType::Morph => "morph",
  };
  let option = match transition.direction {
    Some(SlideTransitionDirection::Left) => "l",
    Some(SlideTransitionDirection::Right) => "r",
    Some(SlideTransitionDirection::Up) => "u",
    Some(SlideTransitionDirection::Down) => "d",
    None => "",
  };
  Transition {
    kind: kind.to_string(),
    option: option.to_string(),
    duration_ms: transition.duration_ms.clamp(0, 5000),
    ..Default::default()
  }
}

fn build_custom_polygon_geom(contour: &[[f64; 2]]) -> Geom {
  let scale = 1000.0;
  let mut d = String::new();
  for (idx, [nx, ny]) in contour.iter().enumerate() {
    let x = (nx.clamp(0.0, 1.0) * scale).round();
    let y = (ny.clamp(0.0, 1.0) * scale).round();
    if idx == 0 {
      d.push_str(&format!("M {x} {y}"));
    } else {
      d.push_str(&format!(" L {x} {y}"));
    }
  }
  d.push_str(" Z");
  Geom::Custom {
    paths: vec![CustomPath {
      w: scale,
      h: scale,
      d,
      ..Default::default()
    }],
  }
}

#[allow(clippy::too_many_arguments)]
fn collect_rich_paragraphs<'e>(
  block: &'e EdgelessRichBlock,
  level: u8,
  fonts: &PptxExportFonts,
  default_font: &str,
  default_color: Rgba,
  default_align: Align,
  out: &mut Vec<Paragraph>,
  mut tables: Option<&mut Vec<&'e EdgelessTableSpec>>,
) {
  match block {
    EdgelessRichBlock::Paragraph {
      kind,
      segments,
      text_align,
    } => {
      let (size, force_bold) = match kind.as_str() {
        "h1" => (32.0, true),
        "h2" => (24.0, true),
        "h3" => (20.0, true),
        "h4" => (18.0, true),
        _ => (16.0, false),
      };
      let mut para = Paragraph {
        level: level.min(8),
        runs: segments_to_runs(segments, fonts, default_font, default_color, size, force_bold),
        ..Default::default()
      };
      para.props.align = Some(text_align.as_deref().map(parse_align).unwrap_or(default_align));
      out.push(para);
    }
    EdgelessRichBlock::List {
      kind,
      segments,
      order,
      bullet_style,
      children,
      ..
    } => {
      let mut para = Paragraph {
        level: level.min(8),
        runs: segments_to_runs(segments, fonts, default_font, default_color, 16.0, false),
        ..Default::default()
      };
      para.props.align = Some(default_align);
      para.props.bullet = Some(if kind == "numbered" {
        let scheme = match bullet_style.as_deref() {
          Some("decimal-paren") => "arabicParenR",
          Some("upper-alpha") => "alphaUcPeriod",
          Some("lower-alpha") => "alphaLcPeriod",
          Some("lower-alpha-paren") => "alphaLcParenR",
          Some("upper-roman") => "romanUcPeriod",
          Some("lower-roman") => "romanLcPeriod",
          _ => "arabicPeriod",
        };
        Bullet::AutoNum {
          scheme: scheme.into(),
          start_at: order.unwrap_or(1).max(1),
        }
      } else {
        let ch = match bullet_style.as_deref() {
          Some("circle") => "○",
          Some("square") => "▪",
          Some("hollow-square") => "▫",
          Some("diamond") => "❖",
          Some("arrow") => "▸",
          Some("check") => "✓",
          Some("dash") => "–",
          _ => "•",
        };
        Bullet::Char { char: ch.into() }
      });
      out.push(para);
      for child in children {
        collect_rich_paragraphs(
          child,
          level.saturating_add(1).min(8),
          fonts,
          default_font,
          default_color,
          default_align,
          out,
          tables.as_deref_mut(),
        );
      }
    }
    EdgelessRichBlock::Table(spec) => {
      if let Some(target_tables) = tables {
        target_tables.push(spec);
      }
    }
  }
}

fn segments_to_runs(
  segments: &[YjsTextSegment],
  fonts: &PptxExportFonts,
  default_font: &str,
  default_color: Rgba,
  size: f64,
  force_bold: bool,
) -> Vec<Run> {
  segments
    .iter()
    .filter(|seg| !seg.text.is_empty())
    .map(|seg| {
      let color = seg.color.as_deref().and_then(parse_hex_color).unwrap_or(default_color);
      let highlight = seg.background.as_deref().and_then(parse_hex_color).map(ColorRef::rgb);
      let link = seg.link.as_deref().and_then(safe_hyperlink_url).map(|url| Hyperlink {
        action: Action::Url { url },
        tooltip: String::new(),
        highlight_click: false,
        sound: None,
        stop_sound: false,
        zoom_return: None,
      });
      let run_font = seg
        .font_family
        .as_deref()
        .map(|raw| resolve_export_font_name(fonts, raw))
        .unwrap_or(default_font);
      let run_size = seg.font_size.map(|s| f64::from(s).clamp(6.0, 200.0)).unwrap_or(size);
      Run::with(
        seg.text.clone(),
        RunProps {
          font: Some(run_font.to_string()),
          size: Some(run_size),
          bold: Some(seg.bold || force_bold),
          italic: Some(seg.italic),
          underline: seg.underline.then(|| "sng".to_string()),
          strike: seg.strike.then_some(Strike::Single),
          fill: Some(Fill::solid(ColorRef::rgb(color))),
          highlight,
          link,
          ..Default::default()
        },
      )
    })
    .collect()
}

fn build_deckcraft_table(
  spec: &EdgelessTableSpec,
  target_width: f64,
  target_height: f64,
  fonts: &PptxExportFonts,
  default_font: &str,
  default_color: Rgba,
) -> Option<(Table, f64)> {
  let raw_cols = spec.rows.iter().map(Vec::len).max().unwrap_or(0);
  if spec.rows.is_empty() || raw_cols == 0 {
    return None;
  }
  let n_cols = raw_cols.min(PPTX_EXPORT_MAX_TABLE_COLS);
  let max_rows = PPTX_EXPORT_MAX_TABLE_ROWS.min(PPTX_EXPORT_MAX_TABLE_CELLS / n_cols.max(1));
  let n_rows = spec.rows.len().min(max_rows);
  if n_rows == 0 || n_cols == 0 {
    return None;
  }

  let row_h = (target_height / n_rows as f64).clamp(18.0, 34.0);
  let rendered_h = row_h * n_rows as f64;
  let mut table = Table::new(n_rows, n_cols, target_width.max(120.0), row_h);
  table.first_row = spec.header_rows.unwrap_or(0) > 0;
  table.first_col = spec.header_column.unwrap_or(false);
  table.band_row = spec.striped.unwrap_or(false);

  // Apply explicit column widths when present, scaled to target width.
  if spec.column_widths.len() >= n_cols
    && spec
      .column_widths
      .iter()
      .take(n_cols)
      .all(|w| w.is_some_and(|v| v > 0.0))
  {
    let sum: f64 = spec.column_widths.iter().take(n_cols).flatten().sum();
    if sum > 1.0 {
      let scale = target_width.max(120.0) / sum;
      for (idx, w) in spec.column_widths.iter().take(n_cols).flatten().enumerate() {
        table.cols[idx] = (*w * scale).max(24.0);
      }
    }
  }

  let mut covered: Vec<Vec<bool>> = vec![vec![false; n_cols]; n_rows];
  let first_row_header = table.first_row;

  for (r, row_cells) in spec.rows.iter().take(n_rows).enumerate() {
    for (c, cell_spec) in row_cells.iter().enumerate().take(n_cols) {
      let Some(out_cell) = table.cell_mut(r, c) else {
        continue;
      };
      if covered[r][c] {
        continue;
      }

      let gs = cell_spec.colspan.unwrap_or(1).max(1) as usize;
      let rs = cell_spec.rowspan.unwrap_or(1).max(1) as usize;
      let mut clamped_gs = gs.min(n_cols - c);
      for dc in 1..clamped_gs {
        if covered[r][c + dc] {
          clamped_gs = dc;
          break;
        }
      }
      let mut clamped_rs = rs.min(n_rows - r);
      'clamp_rows: for dr in 1..clamped_rs {
        for dc in 0..clamped_gs {
          if covered[r + dr][c + dc] {
            clamped_rs = dr;
            break 'clamp_rows;
          }
        }
      }
      out_cell.grid_span = clamped_gs as u32;
      out_cell.row_span = clamped_rs as u32;

      if let Some(bg) = cell_spec
        .background_color
        .as_deref()
        .or_else(|| spec.row_backgrounds.get(r).and_then(|v| v.as_deref()))
        .and_then(parse_hex_color)
      {
        out_cell.fill = Some(Fill::solid(ColorRef::rgb(bg)));
      }

      let align = spec
        .column_alignments
        .get(c)
        .and_then(|v| v.as_deref())
        .map(parse_align)
        .unwrap_or(Align::Left);
      let mut para = Paragraph {
        runs: segments_to_runs(
          &cell_spec.segments,
          fonts,
          default_font,
          default_color,
          14.0,
          r == 0 && first_row_header,
        ),
        ..Default::default()
      };
      para.props.align = Some(align);
      out_cell.text = TextBody {
        paragraphs: vec![para],
        ..Default::default()
      };

      for dr in 0..clamped_rs {
        for dc in 0..clamped_gs {
          if dr == 0 && dc == 0 {
            continue;
          }
          covered[r + dr][c + dc] = true;
          if let Some(cov_cell) = table.cell_mut(r + dr, c + dc) {
            cov_cell.h_merge = dc > 0;
            cov_cell.v_merge = dr > 0;
            cov_cell.grid_span = 1;
            cov_cell.row_span = 1;
          }
        }
      }
    }
  }

  Some((table, rendered_h))
}

#[cfg(test)]
mod tests {
  use std::collections::BTreeMap;
  use std::io::Cursor;

  use deckcraft_model::ShapeKind;
  use image::{ImageFormat, RgbaImage};
  use yjs::YjsTextSegment;
  use yjs::edgeless::{
    EdgelessBound, EdgelessDocumentBuilder, EdgelessFrameSpec, EdgelessImageSpec, EdgelessRichBlock, EdgelessShapeSpec,
    EdgelessTableCellSpec, EdgelessTableSpec, EdgelessTextSpec, SlideTransition, SlideTransitionDirection,
    SlideTransitionType, read_edgeless_deck,
  };

  use super::*;
  use crate::pptx::prepare_pptx;

  fn make_webp_bytes(w: u32, h: u32) -> Vec<u8> {
    let mut img = RgbaImage::new(w, h);
    for (x, y, px) in img.enumerate_pixels_mut() {
      *px = image::Rgba([(x * 5) as u8, (y * 5) as u8, 200, if x < w / 2 { 128 } else { 255 }]);
    }
    let mut out = Vec::new();
    img
      .write_to(&mut Cursor::new(&mut out), ImageFormat::WebP)
      .expect("encode sample webp");
    out
  }

  #[test]
  fn encode_export_roundtrips_native_elements_and_transcodes_webp_to_png() {
    let mut builder = EdgelessDocumentBuilder::new("Export Roundtrip Deck");
    let f1 = builder.add_frame(EdgelessFrameSpec {
      title: "Cover Slide".into(),
      bound: EdgelessBound::new(0.0, 0.0, 960.0, 540.0),
      background: "#f8fafc".into(),
      notes: Some("Speaker note for cover".into()),
      hidden: false,
      slide_layout: Some("title".into()),
      transition: Some(SlideTransition {
        transition_type: SlideTransitionType::Push,
        duration_ms: 500,
        direction: Some(SlideTransitionDirection::Left),
      }),
      ..Default::default()
    });

    builder.add_edgeless_text(
      Some(&f1),
      EdgelessTextSpec {
        bound: EdgelessBound::new(40.0, 40.0, 440.0, 120.0),
        blocks: vec![
          EdgelessRichBlock::Paragraph {
            kind: "h1".into(),
            segments: vec![YjsTextSegment::plain("Annual Roadmap")],
            text_align: Some("left".into()),
          },
          EdgelessRichBlock::Table(EdgelessTableSpec {
            rows: vec![
              vec![
                EdgelessTableCellSpec {
                  segments: vec![YjsTextSegment::plain("Quarter")],
                  colspan: Some(2),
                  background_color: Some("#1e3a8a".into()),
                  ..Default::default()
                },
                EdgelessTableCellSpec::default(),
              ],
              vec![
                EdgelessTableCellSpec {
                  segments: vec![YjsTextSegment::plain("Q1")],
                  ..Default::default()
                },
                EdgelessTableCellSpec {
                  segments: vec![YjsTextSegment::plain("Launch")],
                  ..Default::default()
                },
              ],
            ],
            header_rows: Some(1),
            ..Default::default()
          }),
        ],
        morph_key: Some("!!title".into()),
        ..Default::default()
      },
    );

    builder.add_shape(
      Some(&f1),
      EdgelessShapeSpec {
        bound: EdgelessBound::new(520.0, 80.0, 200.0, 100.0),
        shape_type: "rect".into(),
        radius: 0.2,
        opacity: 0.5,
        fill_color: "#2563eb".into(),
        stroke_color: "#1e40af".into(),
        text: Some("Badge".into()),
        morph_key: Some("!!badge".into()),
        ..Default::default()
      },
    );

    let webp_key = "pptx-import/sample-chart.webp".to_string();
    builder.add_image(
      Some(&f1),
      EdgelessImageSpec {
        bound: EdgelessBound::new(520.0, 220.0, 320.0, 200.0),
        source_id: webp_key.clone(),
        caption: "Chart fallback".into(),
        width: 320.0,
        height: 200.0,
        ..Default::default()
      },
    );

    let _f2 = builder.add_frame(EdgelessFrameSpec {
      title: "Hidden Appendix".into(),
      bound: EdgelessBound::new(1080.0, 0.0, 960.0, 540.0),
      hidden: true,
      notes: Some("Internal appendix".into()),
      transition: Some(SlideTransition {
        transition_type: SlideTransitionType::Morph,
        duration_ms: 800,
        direction: None,
      }),
      ..Default::default()
    });

    let snapshot = builder.encode_update_v1();
    let deck = read_edgeless_deck(&snapshot).expect("read deck");
    let captured = CapturedPptx {
      title: "Export Roundtrip Deck".into(),
      deck,
    };

    let mut blobs = BTreeMap::new();
    blobs.insert(
      webp_key,
      PptxExportBlob {
        bytes: make_webp_bytes(32, 24),
        mime: "image/webp".into(),
      },
    );

    let exported =
      encode_export(&captured, &blobs, &PptxExportFonts::default(), None).expect("encode_export must succeed");
    assert!(exported.warnings.is_empty());

    // Verify exported .pptx parses cleanly with DeckCraft and transcoded WebP → PNG in ppt/media/
    let reparsed = deckcraft_pptx::import(&exported.bytes).expect("exported pptx must be valid OOXML");
    assert_eq!(reparsed.slides.len(), 2);
    assert!(!reparsed.slides[0].hidden);
    assert!(reparsed.slides[1].hidden);
    assert_eq!(reparsed.slides[0].notes_text().trim(), "Speaker note for cover");
    assert_eq!(reparsed.slides[1].notes_text().trim(), "Internal appendix");
    assert_eq!(
      reparsed.slides[0].transition.as_ref().map(|t| t.kind.as_str()),
      Some("push")
    );
    assert_eq!(
      reparsed.slides[1].transition.as_ref().map(|t| t.kind.as_str()),
      Some("morph")
    );

    // Every embedded image in ppt/media/ must be PNG (never raw WebP).
    assert_eq!(reparsed.media.len(), 1);
    assert_eq!(reparsed.media[0].content_type, "image/png");
    assert!(reparsed.media[0].name.ends_with(".png"));

    assert!(is_exportable_pptx_image_mime("image/svg+xml"));
    assert!(is_exportable_pptx_image_mime("image/svg+xml; charset=utf-8"));
    assert!(is_exportable_pptx_image_mime("image/webp"));
    assert!(!is_exportable_pptx_image_mime("application/pdf"));
    assert_eq!(&reparsed.media[0].data[0..4], b"\x89PNG");

    // Table and semi-transparent shape survived into OOXML
    assert!(
      reparsed.slides[0]
        .shapes
        .iter()
        .any(|s| matches!(&s.kind, ShapeKind::Table(tbl) if tbl.rows.len() == 2 && tbl.first_row))
    );
    assert!(reparsed.slides[0].shapes.iter().any(|s| s.name == "!!badge"));

    // And the exported .pptx re-imports cleanly via prepare_pptx!
    let reimported = prepare_pptx(&exported.bytes, "roundtrip.pptx", &[]).expect("re-import must succeed");
    assert_eq!(reimported.slide_count(), 2);
  }

  #[test]
  fn encode_export_with_master_potx_inherits_corporate_master() {
    let mut master_pres = Presentation::default();
    master_pres.props.title = "Corporate Master".into();
    let potx_bytes = deckcraft_pptx::export_as(&master_pres, "potx").expect("export potx master");

    let mut builder = EdgelessDocumentBuilder::new("Branded Deck");
    let f1 = builder.add_frame(EdgelessFrameSpec {
      title: "Branded Cover".into(),
      slide_layout: Some("title".into()),
      ..Default::default()
    });
    builder.add_edgeless_text(
      Some(&f1),
      EdgelessTextSpec {
        bound: EdgelessBound::new(80.0, 120.0, 800.0, 80.0),
        blocks: vec![EdgelessRichBlock::Paragraph {
          kind: "h1".into(),
          segments: vec![YjsTextSegment::plain("Branded Heading")],
          text_align: None,
        }],
        ..Default::default()
      },
    );

    let deck = read_edgeless_deck(&builder.encode_update_v1()).expect("read deck");
    let captured = CapturedPptx {
      title: "Branded Deck".into(),
      deck,
    };

    let exported = encode_export(
      &captured,
      &BTreeMap::new(),
      &PptxExportFonts::default(),
      Some(&potx_bytes),
    )
    .expect("export with master.potx must succeed");
    let reparsed = deckcraft_pptx::import(&exported.bytes).expect("valid pptx");
    assert_eq!(reparsed.slides.len(), 1);
    assert!(reparsed.slides[0].show_master_shapes);
  }
}
