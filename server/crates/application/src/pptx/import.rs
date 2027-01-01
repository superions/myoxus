// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Bounded PowerPoint (`.pptx`/`.potx`) to Virgultum Edgeless Yjs importer with headless `vello_cpu` WebP fallbacks.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use bytes::Bytes;
use deckcraft_color::{Rgba, SchemeSlot};
use deckcraft_geom::{Affine, Point, Rect, Xfrm, group_child_affine};
use deckcraft_model::style::{Dash, Fill, Line, LineEnd};
use deckcraft_model::text::{Action, Align, Anchor, Bullet, RunKind, Strike};
use deckcraft_model::{
  Geom, Layout, LayoutId, LayoutType, Master, PhType, Presentation, Shape, ShapeId, ShapeKind, Slide, Transition,
  resolve,
};
use myoxus_domain::entities::{Doc, DocumentMetadataPatch};
use myoxus_workspace_import::WorkspaceImportLimits;
use thiserror::Error;
use tracing::instrument;
use uuid::Uuid;
use yjs::YjsTextSegment;
use yjs::edgeless::{
  DeckRole, EdgelessBound, EdgelessConnectorEndpoint, EdgelessConnectorSpec, EdgelessDocumentBuilder,
  EdgelessFrameSpec, EdgelessGroupSpec, EdgelessImageSpec, EdgelessRichBlock, EdgelessShapeSpec,
  EdgelessSurfaceTextSpec, EdgelessTableCellSpec, EdgelessTableSpec, EdgelessTextSpec, PresentationDeckMeta,
  PresentationDeckSlideSize, PresentationDeckTheme, SlideTransition, SlideTransitionDirection, SlideTransitionType,
};

use crate::auth::AuthError;
use crate::doc::DocService;
use crate::document_metadata::DocumentMetadataService;
use crate::docx::ConversionWarning;
use crate::docx::vector_media::{MediaLimits as VectorMediaLimits, PreviewVisuals, normalize_imported_media};
use crate::ports::blob::BlobStatus;
use crate::ports::blob_service::BlobService;
use crate::pptx::export::PptxExportFonts;
use crate::pptx::media::{
  MediaReject, PptxAsset, has_active_crop, is_vector_or_metafile_media, prepare_picture_media, safe_hyperlink_url,
};
use crate::pptx::raster::{
  DEFAULT_FALLBACK_SCALE, register_approved_fonts, render_slide_fit_webp, render_standalone_shape_webp,
};

/// Horizontal gap between consecutive slide frames on the Edgeless canvas (world points).
pub const SLIDE_FRAME_GAP_X: f64 = 120.0;
/// Hard ceiling on slides imported into a single Edgeless deck.
pub const MAX_IMPORT_SLIDES: usize = 200;
const MAX_GROUP_DEPTH: usize = 16;
const MAX_RASTERIZED_SHAPES: usize = 256;
const PPTX_IMPORT_MAX_TABLE_ROWS: usize = 500;
const PPTX_IMPORT_MAX_TABLE_COLS: usize = 100;
const PPTX_IMPORT_MAX_TABLE_CELLS: usize = 50_000;
const PPTX_IMPORT_MAX_DECK_TABLE_CELLS: usize = 100_000;

/// Errors returned while validating, converting, or publishing an imported `.pptx`/`.potx` deck.
#[derive(Debug, Error)]
pub enum PptxImportError {
  #[error("invalid PowerPoint package")]
  Invalid,

  #[error("encrypted PowerPoint packages are not supported")]
  Encrypted,

  #[error("PowerPoint package exceeds import limits")]
  TooLarge,

  #[error("PowerPoint package contains no slides")]
  Empty,

  #[error("failed to convert PowerPoint presentation")]
  Conversion,

  #[error("storage error: {0}")]
  Storage(#[from] AuthError),
}

/// Prepared Edgeless snapshot and hash-addressed media ready for publication.
pub struct PreparedPptx {
  title: String,
  slide_count: usize,
  snapshot: Vec<u8>,
  assets: Vec<PptxAsset>,
  pub warnings: Vec<ConversionWarning>,
}

impl PreparedPptx {
  pub fn title(&self) -> &str {
    &self.title
  }

  pub fn set_title(&mut self, title: String) {
    self.title = title;
  }

  pub fn slide_count(&self) -> usize {
    self.slide_count
  }

  pub fn snapshot(&self) -> &[u8] {
    &self.snapshot
  }

  pub fn assets(&self) -> &[PptxAsset] {
    &self.assets
  }
}

/// Result of publishing a prepared `.pptx`/`.potx` presentation into a workspace.
pub struct ImportedPptx {
  pub doc: Doc,
  pub slide_count: usize,
  pub warnings: Vec<ConversionWarning>,
  /// Exact committed deltas for the transport's live WebSocket publication path.
  pub sync_updates: crate::doc::CreatedPageSyncUpdates,
}

pub(crate) fn single_deck_import_limits() -> WorkspaceImportLimits {
  let mut limits = WorkspaceImportLimits::default();
  limits.max_asset_bytes = limits.max_asset_bytes.min(100 * 1024 * 1024);
  limits.max_assets = limits.max_assets.min(512);
  limits.max_blocks = limits.max_blocks.min(50_000);
  limits
}

/// Parses and converts a `.pptx`/`.potx` package into an Edgeless Yjs snapshot and bounded assets.
///
/// Enforces `WorkspaceImportLimits` before and during conversion, registers `approved_fonts` in the
/// isolated headless DeckCraft font database, and uses `vello_cpu` WebP rasterization for OOXML
/// constructs without native Edgeless equivalents (charts, SmartArt, complex custom paths,
/// gradients, 3D effects, and non-solid slide backdrops).
#[instrument(skip(bytes, approved_fonts), fields(filename, byte_len = bytes.len()))]
pub fn prepare_pptx(bytes: &[u8], filename: &str, approved_fonts: &[Vec<u8>]) -> Result<PreparedPptx, PptxImportError> {
  prepare_pptx_with_fonts(bytes, filename, &PptxExportFonts::default(), approved_fonts)
}

/// Parses an OOXML (`.pptx`/`.potx`/`.ppsx`) or legacy binary PowerPoint 95/97–2003
/// (`.ppt`/`.pot`/`.pps`) presentation with strict server preflight and resource limits.
pub(crate) fn parse_presentation_bytes(bytes: &[u8]) -> Result<Presentation, PptxImportError> {
  let limits = single_deck_import_limits();
  if bytes.is_empty() {
    return Err(PptxImportError::Invalid);
  }
  if bytes.len() as u64 > limits.max_upload_bytes.min(limits.max_document_bytes) {
    return Err(PptxImportError::TooLarge);
  }
  if deckcraft_pptx::is_encrypted(bytes) {
    return Err(PptxImportError::Encrypted);
  }
  let pres = if deckcraft_pptx::sniff_legacy_ppt(bytes) {
    let (pres, _lost) =
      deckcraft_pptx::import_legacy_ppt_report_with_limits(bytes, &deckcraft_pptx::PptLimits::server()).map_err(
        |err| match err {
          deckcraft_pptx::PptxError::Encrypted => PptxImportError::Encrypted,
          deckcraft_pptx::PptxError::TooLarge(_) => PptxImportError::TooLarge,
          _ => PptxImportError::Invalid,
        },
      )?;
    pres
  } else if deckcraft_pptx::sniff(bytes) {
    crate::pptx::preflight_ooxml_zip(bytes).map_err(|err| match err {
      myoxus_workspace_import::ArchiveError::Limit(_) => PptxImportError::TooLarge,
      _ => PptxImportError::Invalid,
    })?;
    let (pres, _codec_warnings, _unsupported) = deckcraft_pptx::import_report(bytes).map_err(|err| match err {
      deckcraft_pptx::PptxError::Encrypted => PptxImportError::Encrypted,
      deckcraft_pptx::PptxError::TooLarge(_) => PptxImportError::TooLarge,
      _ => PptxImportError::Invalid,
    })?;
    pres
  } else {
    return Err(PptxImportError::Invalid);
  };

  if pres.slides.is_empty() {
    return Err(PptxImportError::Empty);
  }
  if pres.slides.len() > MAX_IMPORT_SLIDES {
    return Err(PptxImportError::TooLarge);
  }
  Ok(pres)
}

/// Parses and converts a PowerPoint presentation (`.pptx`, `.potx`, `.ppsx`, `.ppt`, `.pot`, `.pps`)
/// into an Edgeless Yjs snapshot using the workspace's approved server font profile.
#[instrument(skip(bytes, font_profile, approved_fonts), fields(filename, byte_len = bytes.len()))]
pub fn prepare_pptx_with_fonts(
  bytes: &[u8],
  filename: &str,
  font_profile: &PptxExportFonts,
  approved_fonts: &[Vec<u8>],
) -> Result<PreparedPptx, PptxImportError> {
  prepare_pptx_with_fonts_and_visuals(bytes, filename, font_profile, approved_fonts, None)
}

/// Parses and converts a PowerPoint presentation (`.pptx`, `.potx`, `.ppsx`, `.ppt`, `.pot`, `.pps`)
/// into an Edgeless Yjs snapshot using the workspace's approved server font profile and optional
/// SVG figure-outlining context so embedded SVG/WMF/EMF/PICT artwork stays vector-first SVG.
#[instrument(skip(bytes, font_profile, approved_fonts, visuals), fields(filename, byte_len = bytes.len()))]
pub fn prepare_pptx_with_fonts_and_visuals(
  bytes: &[u8],
  filename: &str,
  font_profile: &PptxExportFonts,
  approved_fonts: &[Vec<u8>],
  visuals: Option<&PreviewVisuals>,
) -> Result<PreparedPptx, PptxImportError> {
  let limits = single_deck_import_limits();
  let pres = parse_presentation_bytes(bytes)?;

  if !approved_fonts.is_empty() {
    register_approved_fonts(approved_fonts);
  }

  let title = derive_presentation_title(&pres, filename);
  prepare_presentation_slides_with_fonts_and_visuals(
    &pres,
    &title,
    None,
    None,
    None,
    &limits,
    false,
    font_profile,
    visuals,
  )
}

/// Converts an already-parsed DeckCraft `Presentation` into a `PreparedPptx` Edgeless snapshot.
///
/// Reused by `.potx` template bundle normalization to materialize canonical layout frames
/// with explicit deduplicated layout slugs and template metadata binding.
pub(crate) fn prepare_presentation_slides(
  pres: &Presentation,
  title: &str,
  slide_layout_overrides: Option<&[String]>,
  template_binding: Option<(String, String)>,
  default_transition_override: Option<SlideTransition>,
  limits: &WorkspaceImportLimits,
  deterministic_ids: bool,
) -> Result<PreparedPptx, PptxImportError> {
  prepare_presentation_slides_with_fonts(
    pres,
    title,
    slide_layout_overrides,
    template_binding,
    default_transition_override,
    limits,
    deterministic_ids,
    &PptxExportFonts::default(),
  )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_presentation_slides_with_fonts(
  pres: &Presentation,
  title: &str,
  slide_layout_overrides: Option<&[String]>,
  template_binding: Option<(String, String)>,
  default_transition_override: Option<SlideTransition>,
  limits: &WorkspaceImportLimits,
  deterministic_ids: bool,
  fonts: &PptxExportFonts,
) -> Result<PreparedPptx, PptxImportError> {
  prepare_presentation_slides_with_fonts_and_visuals(
    pres,
    title,
    slide_layout_overrides,
    template_binding,
    default_transition_override,
    limits,
    deterministic_ids,
    fonts,
    None,
  )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_presentation_slides_with_fonts_and_visuals(
  pres: &Presentation,
  title: &str,
  slide_layout_overrides: Option<&[String]>,
  template_binding: Option<(String, String)>,
  default_transition_override: Option<SlideTransition>,
  limits: &WorkspaceImportLimits,
  deterministic_ids: bool,
  fonts: &PptxExportFonts,
  visuals: Option<&PreviewVisuals>,
) -> Result<PreparedPptx, PptxImportError> {
  if pres.slides.is_empty() {
    return Err(PptxImportError::Empty);
  }
  if pres.slides.len() > MAX_IMPORT_SLIDES {
    return Err(PptxImportError::TooLarge);
  }

  let mut importer = PptxImporter::new(pres, title, limits, deterministic_ids, fonts, visuals);
  importer.convert_presentation(slide_layout_overrides, template_binding, default_transition_override)?;

  if importer.created_nodes > limits.max_blocks {
    return Err(PptxImportError::TooLarge);
  }

  let snapshot = importer.builder.encode_update_v1();
  if snapshot.len() as u64 > limits.max_document_bytes {
    return Err(PptxImportError::TooLarge);
  }

  Ok(PreparedPptx {
    title: title.to_string(),
    slide_count: pres.slides.len(),
    snapshot,
    assets: importer.assets.into_values().collect(),
    warnings: importer
      .warnings
      .into_iter()
      .map(|(code, count)| ConversionWarning { code, count })
      .collect(),
  })
}

/// Materializes hash-addressed media assets, creates the workspace document, optionally
/// places it into an Organizer folder atomically, and marks its presentation
/// `primary_mode = "presentation"` when `metadata` is configured.
#[instrument(skip(prepared, blobs, docs, metadata), fields(%workspace, %actor, slide_count = prepared.slide_count, has_folder = folder_id.is_some()))]
pub async fn publish_pptx(
  prepared: PreparedPptx,
  workspace: Uuid,
  actor: Uuid,
  blobs: &BlobService,
  docs: &DocService,
  metadata: Option<&DocumentMetadataService>,
  folder_id: Option<String>,
) -> Result<ImportedPptx, PptxImportError> {
  if prepared.snapshot.len() > docs.snapshot_ingress_max_bytes() {
    return Err(PptxImportError::TooLarge);
  }

  // Validate target folder existence strictly before uploading extracted slide
  // media blobs so a deleted/invalid folder or corrupt organizer never leaves
  // orphaned blobs. The transaction in `PageLifecycleCommand::Create` still
  // re-verifies atomically under the Organizer lock.
  if let Some(target_folder_id) = folder_id.as_deref() {
    let snapshot = crate::organizer::OrganizerService::new(docs.clone())
      .snapshot(workspace)
      .await
      .map_err(|err| match err {
        crate::organizer::OrganizerError::Storage => {
          PptxImportError::Storage(AuthError::Storage("failed to load workspace organizer".into()))
        }
        _ => PptxImportError::Storage(AuthError::InvalidInput("MIX_WORKBOOK_DESTINATION_UNAVAILABLE".into())),
      })?;
    let valid_folder = crate::organizer::resolve_organizer_folder_id(&snapshot, target_folder_id)
      .is_some_and(|folder| !folder.path.is_empty());
    if !valid_folder {
      return Err(PptxImportError::Storage(AuthError::InvalidInput(
        "MIX_WORKBOOK_DESTINATION_UNAVAILABLE".into(),
      )));
    }
  }

  materialize_pptx_assets(prepared.assets, workspace, blobs).await?;

  let (doc, sync_updates) = docs
    .create_page_from_snapshot_in_folder_with_sync_updates(
      workspace,
      actor,
      Some(prepared.title),
      prepared.snapshot,
      folder_id,
    )
    .await?;

  if let Some(metadata_service) = metadata {
    let patch = DocumentMetadataPatch {
      primary_mode: Some(Some("presentation".to_string())),
      ..Default::default()
    };
    if let Err(err) = metadata_service.set_metadata(doc.id, actor, patch).await {
      tracing::warn!(
        doc_id = %doc.id,
        workspace_id = %workspace,
        error = %err,
        "failed to persist primary_mode=presentation for imported presentation"
      );
    }
  }

  Ok(ImportedPptx {
    doc,
    slide_count: prepared.slide_count,
    warnings: prepared.warnings,
    sync_updates,
  })
}

async fn materialize_pptx_assets(
  assets: Vec<PptxAsset>,
  workspace: Uuid,
  blobs: &BlobService,
) -> Result<(), PptxImportError> {
  for asset in assets {
    if let Some(existing) = blobs.get_blob_metadata(workspace, &asset.key).await? {
      if existing.status != BlobStatus::Completed
        || existing.size != asset.bytes.len() as u64
        || existing.mime != asset.mime
        || existing.checksum.as_deref() != Some(asset.checksum.as_str())
      {
        return Err(PptxImportError::Storage(AuthError::InvalidInput(
          "imported presentation asset conflicts with existing blob".into(),
        )));
      }
      continue;
    }
    blobs
      .upload_single_part_blob(
        workspace,
        &asset.key,
        asset.bytes,
        asset.mime,
        Some(asset.mime.into()),
        Some(&asset.checksum),
      )
      .await?;
  }
  Ok(())
}

pub(crate) fn derive_presentation_title(pres: &Presentation, filename: &str) -> String {
  let clean = |raw: &str| -> String {
    raw
      .chars()
      .filter(|c| !c.is_control())
      .take(255)
      .collect::<String>()
      .trim()
      .to_string()
  };

  let prop_title = clean(&pres.props.title);
  if !prop_title.is_empty() {
    return prop_title;
  }

  let file_base = filename
    .rsplit(['/', '\\'])
    .next()
    .unwrap_or(filename)
    .trim_end_matches([' ', '.']);
  let lower = file_base.to_ascii_lowercase();
  let stripped = if lower.ends_with(".pptx") || lower.ends_with(".potx") || lower.ends_with(".ppsx") {
    file_base.get(..file_base.len().saturating_sub(5)).unwrap_or(file_base)
  } else if lower.ends_with(".ppt") || lower.ends_with(".pot") || lower.ends_with(".pps") {
    file_base.get(..file_base.len().saturating_sub(4)).unwrap_or(file_base)
  } else {
    file_base
  };
  let file_title = clean(stripped);
  if !file_title.is_empty() {
    return file_title;
  }

  if let Some(first_slide_title) = pres.slides.first().map(|s| clean(&s.title())).filter(|s| !s.is_empty()) {
    return first_slide_title;
  }

  "Untitled Presentation".to_string()
}

pub(crate) fn rgba_to_hex(color: Rgba) -> String {
  format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b)
}

pub(crate) fn rgba_to_hex_with_alpha(color: Rgba) -> String {
  if color.a == 255 {
    rgba_to_hex(color)
  } else {
    format!("#{:02x}{:02x}{:02x}{:02x}", color.r, color.g, color.b, color.a)
  }
}

/// Normalizes slide dimensions into Virgultum's strict `PresentationDeckMeta.aspectRatio`
/// vocabulary (`"16:9" | "4:3" | "custom"`). Non-standard ratios such as `16:10` map to
/// `"custom"` while keeping exact `slideSize` dimensions so Virgultum's
/// `normalizePresentationDeckMeta` never discards deck metadata.
pub fn aspect_ratio_label(width: f64, height: f64) -> String {
  if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
    return "16:9".to_string();
  }
  let ratio = width / height;
  if (ratio - (16.0 / 9.0)).abs() < 0.03 {
    "16:9".to_string()
  } else if (ratio - (4.0 / 3.0)).abs() < 0.03 {
    "4:3".to_string()
  } else {
    "custom".to_string()
  }
}

/// Normalizes an optional raw `aspectRatio` string plus optional `slideSize` into
/// strictly `"16:9" | "4:3" | "custom"`.
pub fn normalize_deck_aspect_ratio(raw: Option<&str>, slide_size: Option<(f64, f64)>) -> String {
  if let Some(value) = raw.map(str::trim).filter(|s| !s.is_empty()) {
    match value {
      "16:9" => return "16:9".to_string(),
      "4:3" => return "4:3".to_string(),
      "custom" => return "custom".to_string(),
      _ => {}
    }
  }
  if let Some((w, h)) = slide_size {
    return aspect_ratio_label(w, h);
  }
  if raw.is_some_and(|v| !v.trim().is_empty()) {
    "custom".to_string()
  } else {
    "16:9".to_string()
  }
}

pub(crate) fn canonical_layout_slug(layout: &Layout) -> String {
  match layout.kind {
    LayoutType::Title => "title".to_string(),
    LayoutType::SectionHeader => "section".to_string(),
    LayoutType::TitleAndContent | LayoutType::TitleOnly => "content".to_string(),
    LayoutType::TwoContent | LayoutType::Comparison => "two-column".to_string(),
    LayoutType::ContentWithCaption | LayoutType::PictureWithCaption => "media-text".to_string(),
    LayoutType::Blank => "blank".to_string(),
    LayoutType::TitleAndVerticalText | LayoutType::VerticalTitleAndText | LayoutType::Custom => {
      let slug: String = layout
        .name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
      let collapsed = slug
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
      let mut truncated: String = collapsed.chars().take(48).collect();
      while truncated.ends_with('-') {
        truncated.pop();
      }
      if truncated.is_empty() {
        "custom".to_string()
      } else {
        truncated
      }
    }
  }
}

/// Computes deterministic, deduplicated layout slugs for every layout in a slide master.
///
/// Reserves `"cover"` so a custom layout named `"Cover"` becomes `"cover-2"` and never collides
/// with `previews/cover.webp` inside a canonical presentation template bundle.
pub(crate) fn master_layout_slugs(master: &Master) -> Vec<(LayoutId, String)> {
  let mut used_ids = HashSet::from(["cover".to_string()]);
  let mut result = Vec::with_capacity(master.layouts.len());
  for layout in &master.layouts {
    let base_slug = canonical_layout_slug(layout);
    let mut slug = base_slug.clone();
    let mut suffix = 2_usize;
    while !used_ids.insert(slug.clone()) {
      slug = format!("{base_slug}-{suffix}");
      suffix += 1;
    }
    result.push((layout.id, slug));
  }
  result
}

fn map_transition(transition: &Transition) -> Option<SlideTransition> {
  let direction = match transition.option.as_str() {
    "l" | "smoothlyLeft" | "blackLeft" => Some(SlideTransitionDirection::Left),
    "r" | "smoothlyRight" | "blackRight" => Some(SlideTransitionDirection::Right),
    "u" => Some(SlideTransitionDirection::Up),
    "d" => Some(SlideTransitionDirection::Down),
    _ => None,
  };
  let duration_ms = transition.duration_ms.clamp(100, 5000);
  match transition.kind.as_str() {
    "" | "none" | "cut" => None,
    "fade" | "dissolve" | "flash" => Some(SlideTransition {
      transition_type: SlideTransitionType::Fade,
      duration_ms,
      direction: None,
    }),
    "push" | "cover" | "uncover" => Some(SlideTransition {
      transition_type: SlideTransitionType::Push,
      duration_ms,
      direction: Some(direction.unwrap_or(SlideTransitionDirection::Left)),
    }),
    "wipe" | "split" | "reveal" => Some(SlideTransition {
      transition_type: SlideTransitionType::Wipe,
      duration_ms,
      direction: Some(direction.unwrap_or(SlideTransitionDirection::Right)),
    }),
    "zoom" | "flythrough" => Some(SlideTransition {
      transition_type: SlideTransitionType::Zoom,
      duration_ms,
      direction: None,
    }),
    // `deckcraft-pptx` decodes PresentationML `<p:zoom dir="in|out"/>` as kind `"shape"` with
    // option `"in"`/`"out"` (distinct from `"circle"`, `"diamond"`, `"plus"`).
    "shape" if matches!(transition.option.as_str(), "" | "in" | "out") => Some(SlideTransition {
      transition_type: SlideTransitionType::Zoom,
      duration_ms,
      direction: None,
    }),
    "pan" => Some(SlideTransition {
      transition_type: SlideTransitionType::Pan,
      duration_ms,
      direction,
    }),
    "morph" => Some(SlideTransition {
      transition_type: SlideTransitionType::Morph,
      duration_ms,
      direction: None,
    }),
    _ => Some(SlideTransition {
      transition_type: SlideTransitionType::Fade,
      duration_ms,
      direction: None,
    }),
  }
}

fn map_morph_key(shape: &Shape) -> Option<String> {
  let cleaned: String = shape.name.chars().filter(|c| !c.is_control()).take(128).collect();
  let trimmed = cleaned.trim();
  if trimmed.is_empty() {
    None
  } else {
    Some(trimmed.to_string())
  }
}

fn map_font_family(font_name: &str, fonts: &PptxExportFonts) -> String {
  let trimmed = font_name.trim();
  if !trimmed.is_empty() {
    if let Some(exact) = fonts.available.iter().find(|f| f.eq_ignore_ascii_case(trimmed)) {
      return exact.clone();
    }
    for candidate in [&fonts.body, &fonts.heading, &fonts.mono] {
      if candidate.eq_ignore_ascii_case(trimmed) {
        return candidate.clone();
      }
    }
  }

  let lower = trimmed.to_ascii_lowercase();
  if lower.contains("mono")
    || lower.contains("consolas")
    || lower.contains("courier")
    || lower.contains("menlo")
    || lower.contains("jetbrains")
    || lower.contains("fira code")
    || lower.contains("source code")
    || lower.contains("cascadia")
    || lower.contains("inconsolata")
  {
    fonts.mono.clone()
  } else if lower.contains("serif")
    || lower.contains("georgia")
    || lower.contains("times")
    || lower.contains("garamond")
    || lower.contains("palatino")
    || lower.contains("cambria")
    || lower.contains("lora")
    || lower.contains("merriweather")
    || lower.contains("baskerville")
  {
    fonts
      .available
      .iter()
      .find(|f| {
        matches!(f.as_str(), "Lora" | "Merriweather" | "Source Serif 4" | "PT Serif")
          || f.to_ascii_lowercase().contains("serif")
      })
      .cloned()
      .unwrap_or_else(|| "Lora".to_string())
  } else if lower.contains("kalam") || lower.contains("hand") || lower.contains("comic") || lower.contains("caveat") {
    fonts
      .available
      .iter()
      .find(|f| f.eq_ignore_ascii_case("Kalam"))
      .cloned()
      .unwrap_or_else(|| fonts.body.clone())
  } else {
    fonts.body.clone()
  }
}

fn map_bullet_char_style(ch: &str) -> &'static str {
  match ch.trim() {
    "○" | "◦" | "o" | "O" => "circle",
    "▪" | "■" | "◾" | "◼" => "square",
    "▫" | "□" | "◽" | "◻" => "hollow-square",
    "❖" | "◆" | "◇" | "◈" | "✦" => "diamond",
    "▸" | "►" | "▶" | "➤" | "➢" | "➣" | "→" | "»" | ">" => "arrow",
    "✓" | "✔" | "☑" => "check",
    "–" | "—" | "-" | "−" => "dash",
    _ => "disc",
  }
}

fn map_autonum_scheme_style(scheme: &str) -> &'static str {
  match scheme.trim() {
    "arabicParenR" | "arabicParenBoth" => "decimal-paren",
    "alphaUcPeriod" | "alphaUcParenR" => "upper-alpha",
    "alphaLcPeriod" => "lower-alpha",
    "alphaLcParenR" | "alphaLcParenBoth" => "lower-alpha-paren",
    "romanUcPeriod" | "romanUcParenR" => "upper-roman",
    "romanLcPeriod" | "romanLcParenR" => "lower-roman",
    _ => "decimal",
  }
}

fn map_align(align: Option<Align>) -> &'static str {
  match align {
    Some(Align::Center) => "center",
    Some(Align::Right) => "right",
    Some(Align::Justify | Align::JustLow | Align::Distributed | Align::ThaiDistributed) => "justify",
    _ => "left",
  }
}

fn map_vertical_align(anchor: Option<Anchor>) -> &'static str {
  match anchor {
    Some(Anchor::Top) => "top",
    Some(Anchor::Bottom) => "bottom",
    _ => "center",
  }
}

fn map_line_end(end: Option<&LineEnd>) -> &'static str {
  match end.map(|e| e.kind.as_str()) {
    Some("triangle" | "stealth") => "Triangle",
    Some("arrow") => "Arrow",
    Some("diamond") => "Diamond",
    Some("oval") => "Circle",
    _ => "None",
  }
}

fn map_stroke_style(line: &Line) -> &'static str {
  match &line.fill {
    Some(Fill::None) | None => return "none",
    _ => {}
  }
  match &line.dash {
    Some(Dash::Preset { name }) if name != "solid" && !name.is_empty() => "dash",
    Some(Dash::Custom { pattern }) if !pattern.is_empty() => "dash",
    _ => "solid",
  }
}

/// Normalized (`0..=1`) polygon contour for common DrawingML presets beyond rect/ellipse/triangle/diamond.
fn preset_polygon_contour(preset_name: &str) -> Option<Vec<[f64; 2]>> {
  match preset_name {
    "rtTriangle" => Some(vec![[0.0, 0.0], [1.0, 1.0], [0.0, 1.0]]),
    "parallelogram" => Some(vec![[0.2, 0.0], [1.0, 0.0], [0.8, 1.0], [0.0, 1.0]]),
    "trapezoid" => Some(vec![[0.2, 0.0], [0.8, 0.0], [1.0, 1.0], [0.0, 1.0]]),
    "pentagon" => Some(vec![[0.5, 0.0], [1.0, 0.38], [0.81, 1.0], [0.19, 1.0], [0.0, 0.38]]),
    "hexagon" => Some(vec![
      [0.25, 0.0],
      [0.75, 0.0],
      [1.0, 0.5],
      [0.75, 1.0],
      [0.25, 1.0],
      [0.0, 0.5],
    ]),
    "octagon" => Some(vec![
      [0.3, 0.0],
      [0.7, 0.0],
      [1.0, 0.3],
      [1.0, 0.7],
      [0.7, 1.0],
      [0.3, 1.0],
      [0.0, 0.7],
      [0.0, 0.3],
    ]),
    "rightArrow" => Some(vec![
      [0.0, 0.25],
      [0.65, 0.25],
      [0.65, 0.0],
      [1.0, 0.5],
      [0.65, 1.0],
      [0.65, 0.75],
      [0.0, 0.75],
    ]),
    "leftArrow" => Some(vec![
      [0.0, 0.5],
      [0.35, 0.0],
      [0.35, 0.25],
      [1.0, 0.25],
      [1.0, 0.75],
      [0.35, 0.75],
      [0.35, 1.0],
    ]),
    "upArrow" => Some(vec![
      [0.5, 0.0],
      [1.0, 0.35],
      [0.75, 0.35],
      [0.75, 1.0],
      [0.25, 1.0],
      [0.25, 0.35],
      [0.0, 0.35],
    ]),
    "downArrow" => Some(vec![
      [0.25, 0.0],
      [0.75, 0.0],
      [0.75, 0.65],
      [1.0, 0.65],
      [0.5, 1.0],
      [0.0, 0.65],
      [0.25, 0.65],
    ]),
    "chevron" => Some(vec![
      [0.0, 0.0],
      [0.75, 0.0],
      [1.0, 0.5],
      [0.75, 1.0],
      [0.0, 1.0],
      [0.25, 0.5],
    ]),
    "homePlate" => Some(vec![[0.0, 0.0], [0.75, 0.0], [1.0, 0.5], [0.75, 1.0], [0.0, 1.0]]),
    "plus" => Some(vec![
      [0.33, 0.0],
      [0.67, 0.0],
      [0.67, 0.33],
      [1.0, 0.33],
      [1.0, 0.67],
      [0.67, 0.67],
      [0.67, 1.0],
      [0.33, 1.0],
      [0.33, 0.67],
      [0.0, 0.67],
      [0.0, 0.33],
      [0.33, 0.33],
    ]),
    "star5" => Some(vec![
      [0.5, 0.0],
      [0.618, 0.363],
      [1.0, 0.363],
      [0.691, 0.588],
      [0.809, 0.951],
      [0.5, 0.727],
      [0.191, 0.951],
      [0.309, 0.588],
      [0.0, 0.363],
      [0.382, 0.363],
    ]),
    _ => None,
  }
}

fn is_supported_native_shape_geom(geom: &Geom) -> bool {
  match geom {
    Geom::Preset { name, .. } => {
      matches!(
        name.as_str(),
        "" | "rect" | "roundRect" | "ellipse" | "triangle" | "diamond"
      ) || preset_polygon_contour(name).is_some()
        || deckcraft_geom::preset::is_line_like(name)
    }
    Geom::Custom { .. } => false,
  }
}

fn needs_complex_shape_fallback(
  shape: &Shape,
  fill: &Option<Fill>,
  effects: &Option<deckcraft_model::Effects>,
) -> bool {
  if matches!(fill, Some(Fill::Gradient(_) | Fill::Pattern(_) | Fill::Picture(_))) {
    return true;
  }
  if let Some(eff) = effects
    && (eff.bevel.is_some()
      || eff.raw3d.is_some()
      || eff.reflection.is_some()
      || eff.glow.is_some()
      || eff.fill_overlay.is_some())
  {
    return true;
  }
  !is_supported_native_shape_geom(&shape.geom)
}

fn shape_has_visible_fill(fill: &Option<Fill>) -> bool {
  match fill {
    None | Some(Fill::None) => false,
    Some(Fill::Solid { color }) => color.alpha() > 0.01,
    _ => true,
  }
}

fn shape_has_visible_stroke(line: &Line) -> bool {
  match &line.fill {
    None | Some(Fill::None) => false,
    Some(Fill::Solid { color }) => color.alpha() > 0.01 && line.width.unwrap_or(1.0) > 0.0,
    _ => line.width.unwrap_or(1.0) > 0.0,
  }
}

fn affine_is_finite(affine: Affine) -> bool {
  affine.as_coeffs().into_iter().all(f64::is_finite)
}

fn xfrm_is_finite(xfrm: &Xfrm) -> bool {
  xfrm.x.is_finite() && xfrm.y.is_finite() && xfrm.w.is_finite() && xfrm.h.is_finite() && xfrm.rot.is_finite()
}

/// Decomposes an accumulated slide-space `Affine` back into an `Xfrm` for a shape whose local
/// bounding box is `local_xfrm`, returning `None` if any resulting coordinate overflows `f64`.
fn decompose_affine_to_xfrm(local_xfrm: Xfrm, combined: Affine, net_flips: (bool, bool)) -> Option<Xfrm> {
  if !affine_is_finite(combined) {
    return None;
  }
  let inner = Rect::new(0.0, 0.0, local_xfrm.w, local_xfrm.h);
  let mut out = if let Some(exact) = Xfrm::from_affine(inner, combined) {
    exact
  } else {
    let [a, b, c, d, _, _] = combined.as_coeffs();
    let sx = a.hypot(b);
    let rot_rad = b.atan2(a);
    let sy = -rot_rad.sin() * c + rot_rad.cos() * d;
    let center = combined * inner.center();
    let w = local_xfrm.w * sx.abs();
    let h = local_xfrm.h * sy.abs();
    Xfrm {
      x: center.x - w * 0.5,
      y: center.y - h * 0.5,
      w,
      h,
      rot: rot_rad.to_degrees(),
      flip_h: false,
      flip_v: sy < 0.0,
    }
  };
  if !xfrm_is_finite(&out) {
    return None;
  }
  // `Xfrm::from_affine` canonicalizes negative-determinant reflections as
  // `flip_v = true`. When the combined parity is a pure horizontal flip,
  // express it via `flip_h = true` with `+180°` (identical affine matrix) so
  // upright horizontally-flipped shapes retain `rot = 0°` in Edgeless.
  if out.flip_v && net_flips.0 && !net_flips.1 {
    out.flip_v = false;
    out.flip_h = true;
    out.rot += 180.0;
  }
  out.rot = out.rot.rem_euclid(360.0);
  Some(out)
}

struct PendingImportGroup {
  shape_id: ShapeId,
  bound: EdgelessBound,
  title: String,
  child_ids: Vec<String>,
  parent_group: Option<usize>,
  locked_by_self: bool,
  deck_role: Option<DeckRole>,
  morph_key: Option<String>,
}

struct DeferredImportConnector<'s> {
  shape: &'s Shape,
  p0: Point,
  p1: Point,
  start: Option<(ShapeId, u32)>,
  end: Option<(ShapeId, u32)>,
  deck_role: Option<DeckRole>,
  locked_by_self: bool,
  morph_key: Option<String>,
  parent_group: Option<usize>,
}

struct PartConversionState<'s> {
  shape_id_map: HashMap<ShapeId, (String, EdgelessBound)>,
  pending_groups: Vec<PendingImportGroup>,
  deferred_connectors: Vec<DeferredImportConnector<'s>>,
}

impl<'s> PartConversionState<'s> {
  fn new() -> Self {
    Self {
      shape_id_map: HashMap::new(),
      pending_groups: Vec::new(),
      deferred_connectors: Vec::new(),
    }
  }
}

struct PptxImporter<'a> {
  pres: &'a Presentation,
  fonts: &'a PptxExportFonts,
  visuals: Option<&'a PreviewVisuals>,
  builder: EdgelessDocumentBuilder,
  assets: BTreeMap<String, PptxAsset>,
  media_cache: HashMap<(u32, [i32; 4]), (String, u32, u32)>,
  backdrop_cache: HashMap<String, Option<String>>,
  warnings: BTreeMap<&'static str, usize>,
  max_assets: usize,
  max_asset_bytes: u64,
  asset_bytes: u64,
  max_blocks: usize,
  created_nodes: usize,
  rasterized_shapes: usize,
  table_cells: usize,
}

impl<'a> PptxImporter<'a> {
  fn new(
    pres: &'a Presentation,
    title: &str,
    limits: &WorkspaceImportLimits,
    deterministic_ids: bool,
    fonts: &'a PptxExportFonts,
    visuals: Option<&'a PreviewVisuals>,
  ) -> Self {
    let builder = if deterministic_ids {
      EdgelessDocumentBuilder::new_deterministic(title)
    } else {
      EdgelessDocumentBuilder::new(title)
    };
    Self {
      pres,
      fonts,
      visuals,
      builder,
      assets: BTreeMap::new(),
      media_cache: HashMap::new(),
      backdrop_cache: HashMap::new(),
      warnings: BTreeMap::new(),
      max_assets: limits.max_assets,
      max_asset_bytes: limits.max_asset_bytes,
      asset_bytes: 0,
      max_blocks: limits.max_blocks,
      created_nodes: 2, // page + surface
      rasterized_shapes: 0,
      table_cells: 0,
    }
  }

  fn warn(&mut self, code: &'static str) {
    *self.warnings.entry(code).or_insert(0) += 1;
  }

  fn bump_nodes(&mut self, count: usize) -> Result<(), PptxImportError> {
    self.created_nodes = self.created_nodes.saturating_add(count);
    if self.created_nodes > self.max_blocks {
      return Err(PptxImportError::TooLarge);
    }
    Ok(())
  }

  fn register_asset(&mut self, asset: PptxAsset) -> Result<String, PptxImportError> {
    if self.assets.contains_key(&asset.key) {
      return Ok(asset.key);
    }
    let next_bytes = self
      .asset_bytes
      .checked_add(asset.bytes.len() as u64)
      .ok_or(PptxImportError::TooLarge)?;
    if self.assets.len() >= self.max_assets || next_bytes > self.max_asset_bytes {
      return Err(PptxImportError::TooLarge);
    }
    self.asset_bytes = next_bytes;
    let key = asset.key.clone();
    self.assets.insert(key.clone(), asset);
    Ok(key)
  }

  fn convert_presentation(
    &mut self,
    slide_layout_overrides: Option<&[String]>,
    template_binding: Option<(String, String)>,
    default_transition_override: Option<SlideTransition>,
  ) -> Result<(), PptxImportError> {
    let slide_w = if self.pres.slide_size.width.is_finite() && self.pres.slide_size.width > 10.0 {
      self.pres.slide_size.width
    } else {
      960.0
    };
    let slide_h = if self.pres.slide_size.height.is_finite() && self.pres.slide_size.height > 10.0 {
      self.pres.slide_size.height
    } else {
      540.0
    };

    let theme = self.pres.first_master().map(|master| {
      let scheme = master.scheme();
      PresentationDeckTheme {
        primary_color: Some(rgba_to_hex(scheme.get(SchemeSlot::Accent1))),
        accent_color: Some(rgba_to_hex(scheme.get(SchemeSlot::Accent2))),
        background_color: Some(rgba_to_hex(scheme.get(SchemeSlot::Lt1))),
        text_color: Some(rgba_to_hex(scheme.get(SchemeSlot::Dk1))),
        heading_font: (!master.theme.fonts.major.latin.is_empty()).then(|| master.theme.fonts.major.latin.clone()),
        body_font: (!master.theme.fonts.minor.latin.is_empty()).then(|| master.theme.fonts.minor.latin.clone()),
      }
    });

    let default_transition = default_transition_override.or_else(|| {
      self
        .pres
        .slides
        .iter()
        .find_map(|s| s.transition.as_ref().and_then(map_transition))
    });
    let (template_id, template_version) = match template_binding {
      Some((id, version)) => (Some(id), Some(version)),
      None => (None, None),
    };

    self.builder.set_presentation_deck_meta(&PresentationDeckMeta {
      template_id,
      template_version,
      aspect_ratio: Some(aspect_ratio_label(slide_w, slide_h)),
      slide_size: Some(PresentationDeckSlideSize {
        width: slide_w,
        height: slide_h,
      }),
      theme,
      default_transition,
    });

    let mut next_visible_slide_num = self.pres.slide_number(0).max(1);
    for (slide_idx, slide) in self.pres.slides.iter().enumerate() {
      let layout_override = slide_layout_overrides
        .and_then(|slice| slice.get(slide_idx))
        .map(String::as_str);
      let visible_slide_number = if slide.hidden {
        None
      } else {
        let num = next_visible_slide_num;
        next_visible_slide_num = next_visible_slide_num.saturating_add(1);
        Some(num)
      };
      self.convert_slide(
        slide_idx,
        slide,
        slide_w,
        slide_h,
        visible_slide_number,
        layout_override,
      )?;
    }

    Ok(())
  }

  fn convert_slide(
    &mut self,
    slide_idx: usize,
    slide: &Slide,
    slide_w: f64,
    slide_h: f64,
    visible_slide_number: Option<u32>,
    layout_override: Option<&str>,
  ) -> Result<(), PptxImportError> {
    let frame_x = slide_idx as f64 * (slide_w + SLIDE_FRAME_GAP_X);
    let frame_y = 0.0;
    let frame_bound = EdgelessBound::new(frame_x, frame_y, slide_w, slide_h);

    let rctx = resolve::Ctx::for_slide(self.pres, slide);
    let (bg_fill, bg_ph) = rctx
      .as_ref()
      .map(|ctx| resolve::background(ctx, Some(slide)))
      .unwrap_or((Fill::solid(deckcraft_model::ColorRef::rgb(Rgba::WHITE)), None));

    let (frame_background, needs_raster_backdrop) = match (&bg_fill, rctx.as_ref()) {
      (Fill::Solid { color }, Some(ctx)) => (rgba_to_hex(ctx.color(color, bg_ph)), false),
      (Fill::Gradient(grad), Some(ctx)) => {
        let fallback = grad
          .stops
          .first()
          .map(|s| rgba_to_hex(ctx.color(&s.color, bg_ph)))
          .unwrap_or_else(|| "#ffffff".to_string());
        (fallback, true)
      }
      (Fill::Picture(_) | Fill::Pattern(_), _) => ("#ffffff".to_string(), true),
      _ => ("#ffffff".to_string(), false),
    };

    let slide_title = {
      let raw = slide.title();
      let trimmed = raw.trim();
      if trimmed.is_empty() {
        format!("Slide {}", slide_idx + 1)
      } else {
        trimmed.chars().filter(|c| !c.is_control()).take(160).collect()
      }
    };

    let notes_text = slide.notes_text();
    let notes = (!notes_text.trim().is_empty()).then(|| notes_text.trim().to_string());
    let slide_layout = layout_override.map(str::to_string).or_else(|| {
      rctx.as_ref().and_then(|ctx| {
        let layout = ctx.layout?;
        master_layout_slugs(ctx.master)
          .into_iter()
          .find(|(id, _)| *id == layout.id)
          .map(|(_, slug)| slug)
          .or_else(|| Some(canonical_layout_slug(layout)))
      })
    });
    let transition = slide.transition.as_ref().and_then(map_transition);

    if !slide.animations.is_empty() {
      self.warn("element_animations_omitted");
    }

    let frame_id = self.builder.add_frame(EdgelessFrameSpec {
      title: slide_title,
      bound: frame_bound,
      background: frame_background,
      notes,
      hidden: slide.hidden,
      slide_layout,
      transition,
      ..Default::default()
    });
    self.bump_nodes(1)?;

    // Non-solid slide backgrounds (gradients, patterns, pictures) become a locked MasterBackdrop WebP.
    if needs_raster_backdrop && let Some(backdrop_key) = self.rasterize_slide_backdrop(slide, slide_w)? {
      self.builder.add_image(
        Some(&frame_id),
        EdgelessImageSpec {
          bound: frame_bound,
          source_id: backdrop_key,
          caption: String::new(),
          width: slide_w,
          height: slide_h,
          locked_by_self: true,
          deck_role: Some(DeckRole::MasterBackdrop),
          ..Default::default()
        },
      );
      self.bump_nodes(1)?;
    }

    let slide_number_value = visible_slide_number;
    let mut emitted_slide_number = false;

    // Emit resolved non-placeholder master and layout chrome beneath slide shapes, using an
    // isolated `PartConversionState` per part so `ShapeId`s never collide across parts.
    if let Some(ctx) = rctx.as_ref() {
      let (show_layout, show_master) = resolve::show_master_shapes(slide, ctx.layout);
      if show_master {
        let master_ctx = resolve::Ctx::for_master(self.pres, ctx.master);
        let mut master_state = PartConversionState::new();
        for master_shape in &ctx.master.shapes {
          if master_shape.hidden || master_shape.is_placeholder() {
            continue;
          }
          self.convert_shape_pass1(
            &frame_id,
            slide,
            &master_ctx,
            master_shape,
            None,
            (false, false),
            frame_x,
            frame_y,
            slide_number_value,
            Some(DeckRole::MasterChrome),
            true,
            0,
            None,
            &mut master_state,
          )?;
        }
        self.finalize_part_conversion(&frame_id, &master_ctx, frame_x, frame_y, master_state)?;
      }
      if show_layout && let Some(layout) = ctx.layout {
        let layout_ctx = resolve::Ctx::for_layout(self.pres, ctx.master, layout);
        let mut layout_state = PartConversionState::new();
        for layout_shape in &layout.shapes {
          if layout_shape.hidden || layout_shape.is_placeholder() {
            continue;
          }
          self.convert_shape_pass1(
            &frame_id,
            slide,
            &layout_ctx,
            layout_shape,
            None,
            (false, false),
            frame_x,
            frame_y,
            slide_number_value,
            Some(DeckRole::MasterChrome),
            true,
            0,
            None,
            &mut layout_state,
          )?;
        }
        self.finalize_part_conversion(&frame_id, &layout_ctx, frame_x, frame_y, layout_state)?;
      }

      // Slide-level multi-pass conversion: Pass 1 materializes all non-connector shapes across
      // top-level and nested groups; Pass 2 resolves all connectors (including grouped ones)
      // against the complete slide `shape_id_map`; Pass 3 materializes groups bottom-up.
      let mut slide_state = PartConversionState::new();
      for shape in &slide.shapes {
        if shape.hidden {
          continue;
        }
        let is_slide_num = shape.ph_type() == Some(PhType::SlideNum) || shape_contains_slidenum_field(shape);
        if is_slide_num {
          emitted_slide_number = true;
        }
        let forced_role = is_slide_num.then_some(DeckRole::SlideNumber);
        self.convert_shape_pass1(
          &frame_id,
          slide,
          ctx,
          shape,
          None,
          (false, false),
          frame_x,
          frame_y,
          slide_number_value,
          forced_role,
          shape.locked,
          0,
          None,
          &mut slide_state,
        )?;
      }
      self.finalize_part_conversion(&frame_id, ctx, frame_x, frame_y, slide_state)?;

      // If the presentation turns on footer slide numbers and the slide did not override the placeholder,
      // materialize a locked `DeckRole::SlideNumber` surface text from the layout/master placeholder.
      let is_title_layout = ctx.layout.is_some_and(|l| l.kind == LayoutType::Title);
      if !emitted_slide_number
        && self.pres.header_footer.slide_number
        && !(self.pres.header_footer.hide_on_title && is_title_layout)
        && let Some(ph_shape) = ctx
          .layout
          .and_then(|l| l.shapes.iter().find(|s| s.ph_type() == Some(PhType::SlideNum)))
          .or_else(|| ctx.master.shapes.iter().find(|s| s.ph_type() == Some(PhType::SlideNum)))
      {
        let xfrm = resolve::xfrm(ctx, ph_shape);
        let bound = EdgelessBound::new(frame_x + xfrm.x, frame_y + xfrm.y, xfrm.w.max(32.0), xfrm.h.max(20.0));
        let text_color = rgba_to_hex(ctx.scheme.get(SchemeSlot::Dk2));
        self.builder.add_surface_text(
          Some(&frame_id),
          EdgelessSurfaceTextSpec {
            bound,
            text: slide_number_value.map(|n| n.to_string()).unwrap_or_default(),
            color: text_color,
            font_family: self.fonts.body.clone(),
            font_size: 12.0,
            text_align: "right".to_string(),
            locked_by_self: true,
            deck_role: Some(DeckRole::SlideNumber),
            ..Default::default()
          },
        );
        self.bump_nodes(1)?;
      }
    }

    Ok(())
  }

  fn rasterize_slide_backdrop(&mut self, slide: &Slide, slide_w: f64) -> Result<Option<String>, PptxImportError> {
    let cache_key = format!("{:?}|{:?}|{:?}", slide.layout, slide.color_map, slide.background);
    if let Some(cached) = self.backdrop_cache.get(&cache_key) {
      return Ok(cached.clone());
    }
    if self.rasterized_shapes >= MAX_RASTERIZED_SHAPES {
      self.backdrop_cache.insert(cache_key, None);
      return Ok(None);
    }
    self.rasterized_shapes += 1;

    let mut bg_slide = Slide {
      id: slide.id,
      layout: slide.layout,
      background: slide.background.clone(),
      color_map: slide.color_map.clone(),
      show_master_shapes: false,
      ..Default::default()
    };
    bg_slide.shapes.clear();

    let mut bg_pres = self.pres.clone();
    bg_pres.slides = vec![Arc::new(bg_slide)];

    // Clamp raster target width to 1920px so valid >3840pt PowerPoint/POTX decks retain
    // their backdrops while bounding per-slide render CPU and lossless WebP encoding cost.
    let target_width = slide_w.round().clamp(1.0, 1920.0) as u32;
    let rendered = match render_slide_fit_webp(&bg_pres, 0, target_width) {
      Ok(webp) => {
        let asset = PptxAsset::from_bytes(Bytes::from(webp.bytes), webp.content_type, "webp");
        let key = self.register_asset(asset)?;
        Some(key)
      }
      Err(_) => None,
    };
    self.backdrop_cache.insert(cache_key, rendered.clone());
    Ok(rendered)
  }

  #[allow(clippy::too_many_arguments)]
  fn convert_shape_pass1<'s>(
    &mut self,
    frame_id: &str,
    slide: &Slide,
    ctx: &resolve::Ctx<'_>,
    shape: &'s Shape,
    parent_affine: Option<Affine>,
    parent_flips: (bool, bool),
    frame_x: f64,
    frame_y: f64,
    slide_number: Option<u32>,
    deck_role: Option<DeckRole>,
    locked_by_self: bool,
    depth: usize,
    parent_group: Option<usize>,
    state: &mut PartConversionState<'s>,
  ) -> Result<(), PptxImportError> {
    if depth > MAX_GROUP_DEPTH {
      return Ok(());
    }

    let local_xfrm = resolve::xfrm(ctx, shape);
    if !xfrm_is_finite(&local_xfrm) {
      return Ok(());
    }
    let shape_affine = match parent_affine {
      Some(pm) => pm * local_xfrm.affine(),
      None => local_xfrm.affine(),
    };
    if !affine_is_finite(shape_affine) {
      return Ok(());
    }
    let net_flips = (parent_flips.0 ^ local_xfrm.flip_h, parent_flips.1 ^ local_xfrm.flip_v);
    let morph_key = map_morph_key(shape);

    // Defer connectors and line shapes directly from the exact accumulated affine so
    // non-uniform group scale + rotation shear preserves exact world endpoints.
    match &shape.kind {
      ShapeKind::Connector { start, end } => {
        let p0 = shape_affine * Point::ZERO;
        let p1 = shape_affine * Point::new(local_xfrm.w, local_xfrm.h);
        if (frame_x + p0.x).is_finite()
          && (frame_y + p0.y).is_finite()
          && (frame_x + p1.x).is_finite()
          && (frame_y + p1.y).is_finite()
        {
          state.deferred_connectors.push(DeferredImportConnector {
            shape,
            p0,
            p1,
            start: *start,
            end: *end,
            deck_role,
            locked_by_self,
            morph_key,
            parent_group,
          });
        }
        return Ok(());
      }
      ShapeKind::Shape if shape.is_line() => {
        let p0 = shape_affine * Point::ZERO;
        let p1 = shape_affine * Point::new(local_xfrm.w, local_xfrm.h);
        if (frame_x + p0.x).is_finite()
          && (frame_y + p0.y).is_finite()
          && (frame_x + p1.x).is_finite()
          && (frame_y + p1.y).is_finite()
        {
          state.deferred_connectors.push(DeferredImportConnector {
            shape,
            p0,
            p1,
            start: None,
            end: None,
            deck_role,
            locked_by_self,
            morph_key,
            parent_group,
          });
        }
        return Ok(());
      }
      _ => {}
    }

    let xfrm = if parent_affine.is_some() {
      let Some(mapped) = decompose_affine_to_xfrm(local_xfrm, shape_affine, net_flips) else {
        return Ok(());
      };
      mapped
    } else {
      local_xfrm
    };
    let world_bound = EdgelessBound::new(frame_x + xfrm.x, frame_y + xfrm.y, xfrm.w.max(1.0), xfrm.h.max(1.0));
    if !(world_bound.x.is_finite()
      && world_bound.y.is_finite()
      && world_bound.w.is_finite()
      && world_bound.h.is_finite())
    {
      return Ok(());
    }
    let target_frame = if parent_group.is_some() { None } else { Some(frame_id) };

    let mut extra_group_child_id: Option<String> = None;
    let created: Option<(String, EdgelessBound)> = match &shape.kind {
      ShapeKind::Chart(_) => {
        self.warn("chart_rendered_as_image");
        self.rasterize_shape_as_image(
          target_frame,
          slide,
          ctx.owner,
          shape,
          xfrm,
          frame_x,
          frame_y,
          deck_role,
          locked_by_self,
          morph_key,
        )?
      }
      ShapeKind::Group { .. } if shape.diagram.is_some() => {
        self.warn("smartart_rendered_as_image");
        self.rasterize_shape_as_image(
          target_frame,
          slide,
          ctx.owner,
          shape,
          xfrm,
          frame_x,
          frame_y,
          deck_role,
          locked_by_self,
          morph_key,
        )?
      }
      ShapeKind::Opaque { preview, label, .. } => {
        let lower = label.to_ascii_lowercase();
        let warning = if lower.contains("smartart") || lower.contains("diagram") {
          "smartart_rendered_as_image"
        } else {
          "complex_shape_rendered_as_image"
        };
        self.warn(warning);
        if let Some(res) = self.rasterize_shape_as_image(
          target_frame,
          slide,
          ctx.owner,
          shape,
          xfrm,
          frame_x,
          frame_y,
          deck_role,
          locked_by_self,
          morph_key.clone(),
        )? {
          Some(res)
        } else if let Some(media_id) = preview {
          self
            .import_media_as_image(
              target_frame,
              *media_id,
              [0.0; 4],
              world_bound,
              xfrm.rot,
              shape.descr.clone(),
              deck_role,
              locked_by_self,
              morph_key,
            )?
            .map(|id| (id, world_bound))
        } else {
          None
        }
      }
      ShapeKind::Ink { .. } | ShapeKind::Model3d { .. } => {
        self.warn("complex_shape_rendered_as_image");
        self.rasterize_shape_as_image(
          target_frame,
          slide,
          ctx.owner,
          shape,
          xfrm,
          frame_x,
          frame_y,
          deck_role,
          locked_by_self,
          morph_key,
        )?
      }
      ShapeKind::Media(clip) => {
        self.warn("media_reference_omitted");
        if let Some(poster_id) = clip.poster {
          self
            .import_media_as_image(
              target_frame,
              poster_id,
              clip.crop,
              world_bound,
              xfrm.rot,
              shape.descr.clone(),
              deck_role,
              locked_by_self,
              morph_key,
            )?
            .map(|id| (id, world_bound))
        } else {
          None
        }
      }
      ShapeKind::Table(table) => self
        .convert_table(
          target_frame,
          ctx,
          table,
          world_bound,
          xfrm.rot,
          deck_role,
          locked_by_self,
          morph_key,
        )?
        .map(|id| (id, world_bound)),
      ShapeKind::Picture { fill } => {
        let has_vector_source = self.pres.media(fill.media).is_some_and(|media| {
          (!media.data.is_empty() && is_vector_or_metafile_media(&media.name, &media.content_type, &media.data))
            || fill
              .svg
              .and_then(|svg_id| self.pres.media(svg_id))
              .is_some_and(|svg| !svg.data.is_empty())
        });
        let has_complex_picture_effects = fill.artistic.is_some()
          || fill.adjust.grayscale
          || fill.adjust.duotone.is_some()
          || has_active_crop(fill.crop)
          || xfrm.flip_h
          || xfrm.flip_v
          || !matches!(&shape.geom, Geom::Preset { name, .. } if name.is_empty() || name == "rect")
          || needs_complex_shape_fallback(shape, &None, &shape.effects);

        // Vector-first SVG invariant: preserve plain uncropped SVG/WMF/EMF/PICT and
        // `asvg:svgBlip` artwork as sanitized `image/svg+xml` instead of pixel rasterization.
        let vector_imported = if has_vector_source && !has_complex_picture_effects {
          self.try_import_vector_media_as_image(
            target_frame,
            fill.media,
            fill.svg,
            world_bound,
            xfrm.rot,
            shape.descr.clone(),
            deck_role,
            locked_by_self,
            morph_key.clone(),
          )?
        } else {
          None
        };

        if let Some(image_id) = vector_imported {
          Some((image_id, world_bound))
        } else {
          let use_raster_fallback = self.pres.media(fill.media).is_some_and(|media| {
            !media.data.is_empty()
              && (is_vector_or_metafile_media(&media.name, &media.content_type, &media.data)
                || fill.artistic.is_some()
                || fill.adjust.grayscale
                || fill.adjust.duotone.is_some())
          });
          if use_raster_fallback {
            self.rasterize_shape_as_image(
              target_frame,
              slide,
              ctx.owner,
              shape,
              xfrm,
              frame_x,
              frame_y,
              deck_role,
              locked_by_self,
              morph_key,
            )?
          } else {
            self
              .import_media_as_image(
                target_frame,
                fill.media,
                fill.crop,
                world_bound,
                xfrm.rot,
                shape.descr.clone(),
                deck_role,
                locked_by_self,
                morph_key,
              )?
              .map(|id| (id, world_bound))
          }
        }
      }
      ShapeKind::Connector { .. } => {
        // Handled above before `decompose_affine_to_xfrm`.
        return Ok(());
      }
      ShapeKind::Group { children, child } => {
        let child_affine = match parent_affine {
          Some(pm) => pm * group_child_affine(&local_xfrm, child.rect()),
          None => group_child_affine(&local_xfrm, child.rect()),
        };
        if !affine_is_finite(child_affine) {
          return Ok(());
        }
        let group_idx = state.pending_groups.len();
        state.pending_groups.push(PendingImportGroup {
          shape_id: shape.id,
          bound: world_bound,
          title: shape.name.clone(),
          child_ids: Vec::with_capacity(children.len()),
          parent_group,
          locked_by_self,
          deck_role,
          morph_key,
        });
        for child_shape in children {
          if child_shape.hidden {
            continue;
          }
          self.convert_shape_pass1(
            frame_id,
            slide,
            ctx,
            child_shape,
            Some(child_affine),
            net_flips,
            frame_x,
            frame_y,
            slide_number,
            deck_role,
            locked_by_self || child_shape.locked,
            depth + 1,
            Some(group_idx),
            state,
          )?;
        }
        return Ok(());
      }
      ShapeKind::Shape => {
        match self.convert_autoshape_or_text(
          target_frame,
          slide,
          ctx,
          shape,
          xfrm,
          world_bound,
          frame_x,
          frame_y,
          slide_number,
          deck_role,
          locked_by_self,
          morph_key,
        )? {
          Some((primary_id, actual_bound, companion_id)) => {
            extra_group_child_id = companion_id;
            Some((primary_id, actual_bound))
          }
          None => None,
        }
      }
    };

    if let Some((el_id, actual_bound)) = created {
      state.shape_id_map.insert(shape.id, (el_id.clone(), actual_bound));
      if let Some(group_idx) = parent_group {
        state.pending_groups[group_idx].child_ids.push(el_id);
        if let Some(companion_id) = extra_group_child_id {
          state.pending_groups[group_idx].child_ids.push(companion_id);
        }
      }
    }
    Ok(())
  }

  fn finalize_part_conversion(
    &mut self,
    frame_id: &str,
    ctx: &resolve::Ctx<'_>,
    frame_x: f64,
    frame_y: f64,
    mut state: PartConversionState<'_>,
  ) -> Result<(), PptxImportError> {
    // Pass 2: convert all deferred connectors (including those inside groups) against the
    // complete part `shape_id_map`.
    for dc in state.deferred_connectors {
      let target_frame = if dc.parent_group.is_some() {
        None
      } else {
        Some(frame_id)
      };
      let (conn_id, conn_bound) = self.convert_connector(
        target_frame,
        ctx,
        dc.shape,
        dc.p0,
        dc.p1,
        frame_x,
        frame_y,
        dc.start,
        dc.end,
        dc.deck_role,
        dc.locked_by_self,
        dc.morph_key,
        &state.shape_id_map,
      )?;
      state.shape_id_map.insert(dc.shape.id, (conn_id.clone(), conn_bound));
      if let Some(group_idx) = dc.parent_group {
        state.pending_groups[group_idx].child_ids.push(conn_id);
      }
    }

    // Pass 3: materialize pending groups strictly bottom-up (children before parents) so nested
    // groups attach only top-level group IDs to the owning slide frame.
    for group_idx in (0..state.pending_groups.len()).rev() {
      let child_ids = std::mem::take(&mut state.pending_groups[group_idx].child_ids);
      if child_ids.is_empty() {
        continue;
      }
      let parent_group = state.pending_groups[group_idx].parent_group;
      let target_frame = if parent_group.is_some() { None } else { Some(frame_id) };
      let title = std::mem::take(&mut state.pending_groups[group_idx].title);
      let locked_by_self = state.pending_groups[group_idx].locked_by_self;
      let deck_role = state.pending_groups[group_idx].deck_role;
      let morph_key = state.pending_groups[group_idx].morph_key.take();
      let shape_id = state.pending_groups[group_idx].shape_id;
      let bound = state.pending_groups[group_idx].bound;
      let group_id = self.builder.add_group(
        target_frame,
        EdgelessGroupSpec {
          title,
          child_ids,
          locked_by_self,
          deck_role,
          morph_key,
          ..Default::default()
        },
      );
      self.bump_nodes(1)?;
      state.shape_id_map.insert(shape_id, (group_id.clone(), bound));
      if let Some(parent_idx) = parent_group {
        state.pending_groups[parent_idx].child_ids.push(group_id);
      }
    }

    Ok(())
  }

  #[allow(clippy::too_many_arguments)]
  fn rasterize_shape_as_image(
    &mut self,
    frame_id: Option<&str>,
    slide: &Slide,
    owner: resolve::Owner,
    shape: &Shape,
    resolved_xfrm: Xfrm,
    frame_x: f64,
    frame_y: f64,
    deck_role: Option<DeckRole>,
    locked_by_self: bool,
    morph_key: Option<String>,
  ) -> Result<Option<(String, EdgelessBound)>, PptxImportError> {
    if self.rasterized_shapes >= MAX_RASTERIZED_SHAPES {
      self.warn("complex_shape_raster_limit_reached");
      return Ok(None);
    }
    // Charge the attempt before rasterizing so failing or panicking shapes
    // cannot bypass `MAX_RASTERIZED_SHAPES`.
    self.rasterized_shapes += 1;
    let Ok(rendered) =
      render_standalone_shape_webp(self.pres, slide, shape, resolved_xfrm, owner, DEFAULT_FALLBACK_SCALE)
    else {
      return Ok(None);
    };
    let size = rendered.webp.bytes.len() as i64;
    let asset = PptxAsset::from_bytes(Bytes::from(rendered.webp.bytes), rendered.webp.content_type, "webp");
    let source_id = self.register_asset(asset)?;
    let raster_bound = EdgelessBound::new(
      frame_x + rendered.bounds_x,
      frame_y + rendered.bounds_y,
      rendered.bounds_w.max(1.0),
      rendered.bounds_h.max(1.0),
    );
    let id = self.builder.add_image(
      frame_id,
      EdgelessImageSpec {
        bound: raster_bound,
        source_id,
        caption: shape.descr.clone(),
        width: raster_bound.w,
        height: raster_bound.h,
        size,
        rotate: 0.0, // Already baked into the vello_cpu rasterized image.
        locked_by_self,
        deck_role,
        morph_key,
        ..Default::default()
      },
    );
    self.bump_nodes(1)?;
    Ok(Some((id, raster_bound)))
  }

  /// Vector-first normalization for uncropped SVG/WMF/EMF/PICT and `asvg:svgBlip` pictures.
  /// Returns `Ok(Some(id))` when preserved as sanitized `image/svg+xml` (or unwrapped bitmap),
  /// or `Ok(None)` so the caller can fall back to `vello_cpu` WebP rasterization.
  #[allow(clippy::too_many_arguments)]
  fn try_import_vector_media_as_image(
    &mut self,
    frame_id: Option<&str>,
    media_id: deckcraft_model::MediaId,
    svg_media_id: Option<deckcraft_model::MediaId>,
    world_bound: EdgelessBound,
    rotate: f64,
    caption: String,
    deck_role: Option<DeckRole>,
    locked_by_self: bool,
    morph_key: Option<String>,
  ) -> Result<Option<String>, PptxImportError> {
    let Some(primary) = self.pres.media(media_id) else {
      return Ok(None);
    };
    let paired_svg = svg_media_id
      .and_then(|id| self.pres.media(id))
      .map(|m| m.data.as_slice())
      .filter(|b| !b.is_empty());
    if primary.data.is_empty() && paired_svg.is_none() {
      return Ok(None);
    }

    // Distinct cache key (`i32::MIN` sentinel in crop[0]) for vector-first normalized assets.
    let cache_key = (
      svg_media_id.map_or(media_id.0, |id| id.0),
      [i32::MIN, if paired_svg.is_some() { 1 } else { 0 }, 0, 0],
    );
    let (source_id, size) = if let Some((cached_key, _, _)) = self.media_cache.get(&cache_key) {
      let cached_size = self.assets.get(cached_key).map_or(-1, |a| a.bytes.len() as i64);
      (cached_key.clone(), cached_size)
    } else {
      let limits = VectorMediaLimits::from_max_asset_bytes(self.max_asset_bytes);
      let Ok(normalized) = normalize_imported_media(&primary.data, paired_svg, self.visuals, &limits) else {
        return Ok(None);
      };
      for warning in normalized.warnings {
        self.warn(warning);
      }
      let size = normalized.bytes.len() as i64;
      let asset = PptxAsset::from_bytes(normalized.bytes, normalized.mime, normalized.ext);
      let key = self.register_asset(asset)?;
      self.media_cache.insert(cache_key, (key.clone(), 0, 0));
      (key, size)
    };

    let id = self.builder.add_image(
      frame_id,
      EdgelessImageSpec {
        bound: world_bound,
        source_id,
        caption,
        width: world_bound.w,
        height: world_bound.h,
        size,
        rotate,
        locked_by_self,
        deck_role,
        morph_key,
        ..Default::default()
      },
    );
    self.bump_nodes(1)?;
    Ok(Some(id))
  }

  #[allow(clippy::too_many_arguments)]
  fn import_media_as_image(
    &mut self,
    frame_id: Option<&str>,
    media_id: deckcraft_model::MediaId,
    crop: [f64; 4],
    world_bound: EdgelessBound,
    rotate: f64,
    caption: String,
    deck_role: Option<DeckRole>,
    locked_by_self: bool,
    morph_key: Option<String>,
  ) -> Result<Option<String>, PptxImportError> {
    let Some(media) = self.pres.media(media_id) else {
      self.warn("media_reference_omitted");
      return Ok(None);
    };
    if media.data.is_empty() {
      self.warn("media_reference_omitted");
      return Ok(None);
    }

    let crop_key = [
      (crop[0] * 10_000.0).round() as i32,
      (crop[1] * 10_000.0).round() as i32,
      (crop[2] * 10_000.0).round() as i32,
      (crop[3] * 10_000.0).round() as i32,
    ];

    let (source_id, size) = if let Some((cached_key, _, _)) = self.media_cache.get(&(media_id.0, crop_key)) {
      let cached_size = self.assets.get(cached_key).map_or(-1, |a| a.bytes.len() as i64);
      (cached_key.clone(), cached_size)
    } else {
      match prepare_picture_media(
        &media.data,
        &media.name,
        &media.content_type,
        crop,
        self.max_asset_bytes,
      ) {
        Ok(prepared) => {
          let size = prepared.bytes.len() as i64;
          let asset = PptxAsset::from_bytes(prepared.bytes, prepared.mime, prepared.ext);
          let key = self.register_asset(asset)?;
          self
            .media_cache
            .insert((media_id.0, crop_key), (key.clone(), prepared.width, prepared.height));
          (key, size)
        }
        Err(MediaReject::TooLarge) => return Err(PptxImportError::TooLarge),
        Err(MediaReject::Unreadable | MediaReject::Unsupported) => {
          self.warn("media_reference_omitted");
          return Ok(None);
        }
      }
    };

    let id = self.builder.add_image(
      frame_id,
      EdgelessImageSpec {
        bound: world_bound,
        source_id,
        caption,
        width: world_bound.w,
        height: world_bound.h,
        size,
        rotate,
        locked_by_self,
        deck_role,
        morph_key,
        ..Default::default()
      },
    );
    self.bump_nodes(1)?;
    Ok(Some(id))
  }

  #[allow(clippy::too_many_arguments)]
  fn convert_connector(
    &mut self,
    frame_id: Option<&str>,
    ctx: &resolve::Ctx<'_>,
    shape: &Shape,
    p0: Point,
    p1: Point,
    frame_x: f64,
    frame_y: f64,
    start: Option<(ShapeId, u32)>,
    end: Option<(ShapeId, u32)>,
    deck_role: Option<DeckRole>,
    locked_by_self: bool,
    morph_key: Option<String>,
    shape_id_map: &HashMap<ShapeId, (String, EdgelessBound)>,
  ) -> Result<(String, EdgelessBound), PptxImportError> {
    let (line, line_ph) = resolve::line(ctx, shape);
    let stroke_color = match &line.fill {
      Some(Fill::Solid { color }) => rgba_to_hex_with_alpha(ctx.color(color, line_ph)),
      _ => rgba_to_hex(ctx.scheme.get(SchemeSlot::Dk1)),
    };
    let stroke_width = line.width.unwrap_or(1.5).clamp(0.5, 24.0);
    let stroke_style = match map_stroke_style(&line) {
      "none" => "solid",
      other => other,
    };

    let mode = match shape.geom.preset_name().unwrap_or("line") {
      name if name.starts_with("bentConnector") => 1,
      name if name.starts_with("curvedConnector") => 2,
      _ => 0,
    };

    // Endpoints `(p0, p1)` are already transformed through the full accumulated OOXML affine
    // (including nested group rotations, flips, and non-uniform scale shear). Derive the
    // persisted connector AABB directly from the transformed world endpoints.
    let (x0, y0) = (frame_x + p0.x, frame_y + p0.y);
    let (x1, y1) = (frame_x + p1.x, frame_y + p1.y);
    let connector_bound = EdgelessBound::new(
      x0.min(x1),
      y0.min(y1),
      (x1 - x0).abs().max(1.0),
      (y1 - y0).abs().max(1.0),
    );

    // Virgultum `Connection.position` is normalized `[0..1, 0..1]` relative to the attached target's
    // bound when `id` is `Some`, and absolute world coordinates only when `id` is `None`.
    let resolve_endpoint = |conn: Option<(ShapeId, u32)>, wx: f64, wy: f64| -> EdgelessConnectorEndpoint {
      if let Some((el_id, target_bound)) = conn.and_then(|(sid, _)| shape_id_map.get(&sid)) {
        let rx = ((wx - target_bound.x) / target_bound.w.max(1.0)).clamp(0.0, 1.0);
        let ry = ((wy - target_bound.y) / target_bound.h.max(1.0)).clamp(0.0, 1.0);
        EdgelessConnectorEndpoint {
          id: Some(el_id.clone()),
          position: Some([rx, ry]),
        }
      } else {
        EdgelessConnectorEndpoint {
          id: None,
          position: Some([wx, wy]),
        }
      }
    };
    let source = resolve_endpoint(start, x0, y0);
    let target = resolve_endpoint(end, x1, y1);

    let id = self.builder.add_connector(
      frame_id,
      EdgelessConnectorSpec {
        bound: connector_bound,
        mode,
        stroke: stroke_color,
        stroke_width,
        stroke_style: stroke_style.to_string(),
        rough: false,
        front_endpoint_style: map_line_end(line.head.as_ref()).to_string(),
        rear_endpoint_style: map_line_end(line.tail.as_ref()).to_string(),
        source,
        target,
        locked_by_self,
        deck_role,
        morph_key,
        ..Default::default()
      },
    );
    self.bump_nodes(1)?;
    Ok((id, connector_bound))
  }

  #[allow(clippy::too_many_arguments)]
  fn convert_table(
    &mut self,
    frame_id: Option<&str>,
    ctx: &resolve::Ctx<'_>,
    table: &deckcraft_model::Table,
    world_bound: EdgelessBound,
    rotate: f64,
    deck_role: Option<DeckRole>,
    locked_by_self: bool,
    morph_key: Option<String>,
  ) -> Result<Option<String>, PptxImportError> {
    if table.rows.is_empty() || table.cols.is_empty() {
      return Ok(None);
    }

    let num_cols = table.cols.len().min(PPTX_IMPORT_MAX_TABLE_COLS);
    let max_rows = PPTX_IMPORT_MAX_TABLE_ROWS.min(PPTX_IMPORT_MAX_TABLE_CELLS / num_cols.max(1));
    let num_rows = table.rows.len().min(max_rows);
    if num_rows == 0 || num_cols == 0 {
      return Ok(None);
    }
    if num_cols < table.cols.len() || num_rows < table.rows.len() {
      self.warn("table_truncated");
    }

    let table_cell_count = num_rows.saturating_mul(num_cols);
    self.table_cells = self.table_cells.saturating_add(table_cell_count);
    if self.table_cells > PPTX_IMPORT_MAX_DECK_TABLE_CELLS {
      return Err(PptxImportError::TooLarge);
    }

    let mut rows = Vec::with_capacity(num_rows);
    let mut column_alignments: Vec<Option<String>> = vec![None; num_cols];
    let standin = Shape::table_cell(deckcraft_model::TextBody::default());

    for row in table.rows.iter().take(num_rows) {
      let mut out_cells = Vec::with_capacity(num_cols);
      for (col_idx, col_align) in column_alignments.iter_mut().enumerate().take(num_cols) {
        if let Some(cell) = row.cells.get(col_idx) {
          if cell.is_covered() {
            out_cells.push(EdgelessTableCellSpec::default());
            continue;
          }

          let mut segments = Vec::new();
          for (p_idx, para) in cell.text.paragraphs.iter().enumerate() {
            if p_idx > 0 {
              segments.push(YjsTextSegment::plain("\n"));
            }
            if col_align.is_none()
              && let Some(align) = para.props.align
            {
              *col_align = Some(map_align(Some(align)).to_string());
            }
            segments.extend(extract_paragraph_segments(
              ctx,
              &standin,
              para,
              None,
              self.fonts,
              &self.fonts.body,
            ));
          }

          let background_color = match &cell.fill {
            Some(Fill::Solid { color }) => {
              let rgba = ctx.color(color, None);
              (rgba.a > 0).then(|| rgba_to_hex(rgba))
            }
            _ => None,
          };

          out_cells.push(EdgelessTableCellSpec {
            segments,
            background_color,
            colspan: (cell.grid_span > 1).then_some(cell.grid_span),
            rowspan: (cell.row_span > 1).then_some(cell.row_span),
          });
        } else {
          out_cells.push(EdgelessTableCellSpec::default());
        }
      }
      rows.push(out_cells);
    }

    let table_spec = EdgelessTableSpec {
      rows,
      row_backgrounds: vec![None; num_rows],
      column_widths: table
        .cols
        .iter()
        .take(num_cols)
        .map(|w| (w.is_finite() && *w > 0.0).then_some(*w))
        .collect(),
      column_alignments,
      header_rows: table.first_row.then_some(1),
      header_column: table.first_col.then_some(true),
      striped: table.band_row.then_some(true),
      appearance: None,
      density: None,
    };

    let id = self.builder.add_edgeless_text(
      frame_id,
      EdgelessTextSpec {
        bound: world_bound,
        blocks: vec![EdgelessRichBlock::Table(table_spec)],
        color: rgba_to_hex(ctx.scheme.get(SchemeSlot::Dk1)),
        font_family: self.fonts.body.clone(),
        rotate,
        locked_by_self,
        deck_role,
        morph_key,
        ..Default::default()
      },
    );
    self.bump_nodes(2 + table_cell_count / 250)?; // edgeless-text + table + proportional cell cost
    Ok(Some(id))
  }

  #[allow(clippy::too_many_arguments)]
  fn convert_autoshape_or_text(
    &mut self,
    frame_id: Option<&str>,
    slide: &Slide,
    ctx: &resolve::Ctx<'_>,
    shape: &Shape,
    xfrm: Xfrm,
    world_bound: EdgelessBound,
    frame_x: f64,
    frame_y: f64,
    slide_number: Option<u32>,
    deck_role: Option<DeckRole>,
    locked_by_self: bool,
    morph_key: Option<String>,
  ) -> Result<Option<(String, EdgelessBound, Option<String>)>, PptxImportError> {
    let (fill, fill_ph) = resolve::fill(ctx, shape);
    let (line, line_ph) = resolve::line(ctx, shape);
    let (effects, _) = resolve::effects(ctx, shape);

    // Complex visual features (gradients, patterns, picture-filled shapes, custom Bezier paths, 3D effects)
    // render through vello_cpu into transparent WebP with an explicit ConversionWarning.
    if needs_complex_shape_fallback(shape, &fill, &effects) {
      self.warn("complex_shape_rendered_as_image");
      return Ok(
        self
          .rasterize_shape_as_image(
            frame_id,
            slide,
            ctx.owner,
            shape,
            xfrm,
            frame_x,
            frame_y,
            deck_role,
            locked_by_self,
            morph_key,
          )?
          .map(|(id, bound)| (id, bound, None)),
      );
    }

    let has_fill = shape_has_visible_fill(&fill);
    let has_stroke = shape_has_visible_stroke(&line);

    // Pure text frames (text boxes and borderless/unfilled placeholders) map directly to `myoxus:edgeless-text`.
    if !has_fill && !has_stroke {
      let Some(text_body) = shape.text.as_ref() else {
        return Ok(None);
      };
      if text_body.is_empty() && deck_role != Some(DeckRole::SlideNumber) {
        return Ok(None);
      }

      let (blocks, default_color, default_font, default_align) =
        convert_text_body_to_rich_blocks(ctx, shape, text_body, slide_number, self.fonts);
      if blocks.is_empty() {
        return Ok(None);
      }
      let block_count = count_rich_blocks(&blocks);
      let id = self.builder.add_edgeless_text(
        frame_id,
        EdgelessTextSpec {
          bound: world_bound,
          blocks,
          color: default_color,
          font_family: default_font,
          text_align: default_align.to_string(),
          has_max_width: true,
          rotate: xfrm.rot,
          locked_by_self,
          deck_role,
          morph_key,
          ..Default::default()
        },
      );
      self.bump_nodes(1 + block_count)?;
      return Ok(Some((id, world_bound, None)));
    }

    // Styled AutoShape maps to native `shape` element with RGBA hex fill/stroke alpha, radius, rotate, and contour.
    let (shape_type, radius, contour) = match &shape.geom {
      Geom::Preset { name, adj } => match name.as_str() {
        "roundRect" => {
          let raw = adj.first().copied().unwrap_or(16_667.0);
          let normalized = if raw > 1.0 { raw / 100_000.0 } else { raw };
          let r = normalized.clamp(0.0, 0.5);
          ("rect".to_string(), r, Vec::new())
        }
        "ellipse" => ("ellipse".to_string(), 0.0, Vec::new()),
        "triangle" => ("triangle".to_string(), 0.0, Vec::new()),
        "diamond" => ("diamond".to_string(), 0.0, Vec::new()),
        other => {
          if let Some(poly) = preset_polygon_contour(other) {
            ("rect".to_string(), 0.0, poly)
          } else {
            ("rect".to_string(), 0.0, Vec::new())
          }
        }
      },
      Geom::Custom { .. } => ("rect".to_string(), 0.0, Vec::new()),
    };

    // Encode fill and stroke alpha directly in `#RRGGBBAA` so translucent fills never dim
    // opaque shape strokes or crisp text rendered on top of the shape.
    let fill_color = match &fill {
      Some(Fill::Solid { color }) => rgba_to_hex_with_alpha(ctx.color(color, fill_ph)),
      _ => "transparent".to_string(),
    };

    let stroke_color = match &line.fill {
      Some(Fill::Solid { color }) => rgba_to_hex_with_alpha(ctx.color(color, line_ph)),
      _ => "transparent".to_string(),
    };
    let stroke_width = if has_stroke {
      line.width.unwrap_or(1.5).clamp(0.5, 24.0)
    } else {
      0.0
    };
    let stroke_style = if has_stroke { map_stroke_style(&line) } else { "none" };
    let body_props = resolve::body(ctx, shape);

    // Rich-text AutoShapes (bullets, numbering, links, mixed font sizes/weights/colors/fonts/alignments)
    // cannot be faithfully represented by `ShapeElementModel`'s single uniform text string. Emit the
    // styled container shape with `text: None` and place a cleanly inset `myoxus:edgeless-text` overlay on top.
    let use_rich_overlay = shape
      .text
      .as_ref()
      .is_some_and(|body| !body.is_empty() && shape_text_requires_rich_overlay(ctx, shape, body, self.fonts));

    let (embedded_text, text_color, font_family, font_size, font_weight, font_style, text_align) = if use_rich_overlay {
      (
        None,
        rgba_to_hex(ctx.scheme.get(SchemeSlot::Dk1)),
        self.fonts.body.clone(),
        16.0,
        "400".to_string(),
        "normal".to_string(),
        "left".to_string(),
      )
    } else {
      extract_shape_embedded_text(ctx, shape, slide_number, self.fonts)
    };

    let shape_id = self.builder.add_shape(
      frame_id,
      EdgelessShapeSpec {
        bound: world_bound,
        shape_type,
        shape_style: "General".to_string(),
        filled: has_fill,
        fill_color,
        stroke_color,
        stroke_width,
        stroke_style: stroke_style.to_string(),
        radius,
        rotate: xfrm.rot,
        roughness: 1.4,
        opacity: 1.0,
        contour,
        text: embedded_text,
        color: text_color,
        font_family,
        font_size,
        font_weight,
        font_style,
        text_align,
        text_vertical_align: map_vertical_align(body_props.anchor).to_string(),
        locked_by_self,
        deck_role,
        morph_key: morph_key.clone(),
        ..Default::default()
      },
    );
    self.bump_nodes(1)?;

    let mut overlay_id = None;
    if use_rich_overlay && let Some(text_body) = shape.text.as_ref() {
      let (blocks, default_color, default_font, default_align) =
        convert_text_body_to_rich_blocks(ctx, shape, text_body, slide_number, self.fonts);
      if !blocks.is_empty() {
        let inset_l = body_props.inset_l.unwrap_or(10.0).clamp(4.0, world_bound.w * 0.25);
        let inset_r = body_props.inset_r.unwrap_or(10.0).clamp(4.0, world_bound.w * 0.25);
        let inset_t = body_props.inset_t.unwrap_or(8.0).clamp(4.0, world_bound.h * 0.25);
        let inset_b = body_props.inset_b.unwrap_or(8.0).clamp(4.0, world_bound.h * 0.25);
        let overlay_w = (world_bound.w - inset_l - inset_r).max(16.0);
        let inner_h = (world_bound.h - inset_t - inset_b).max(16.0);
        let est_h = estimate_rich_text_height(ctx, shape, text_body, overlay_w);
        let vertical_offset = match body_props.anchor {
          Some(Anchor::Middle) if est_h < inner_h => ((inner_h - est_h) * 0.5).max(0.0),
          Some(Anchor::Bottom) if est_h < inner_h => (inner_h - est_h).max(0.0),
          _ => 0.0,
        };
        let overlay_h = (inner_h - vertical_offset).max(16.0);
        let overlay_bound = EdgelessBound::new(
          world_bound.x + inset_l,
          world_bound.y + inset_t + vertical_offset,
          overlay_w,
          overlay_h,
        );
        let block_count = count_rich_blocks(&blocks);
        let text_id = self.builder.add_edgeless_text(
          frame_id,
          EdgelessTextSpec {
            bound: overlay_bound,
            blocks,
            color: default_color,
            font_family: default_font,
            text_align: default_align.to_string(),
            has_max_width: true,
            rotate: xfrm.rot,
            locked_by_self,
            deck_role,
            morph_key: morph_key.map(|k| format!("{k}::text")),
            ..Default::default()
          },
        );
        self.bump_nodes(1 + block_count)?;
        overlay_id = Some(text_id);
      }
    }

    Ok(Some((shape_id, world_bound, overlay_id)))
  }
}

fn shape_text_requires_rich_overlay(
  ctx: &resolve::Ctx<'_>,
  shape: &Shape,
  body: &deckcraft_model::TextBody,
  fonts: &PptxExportFonts,
) -> bool {
  let mut first_style: Option<(String, u16, bool, bool, String)> = None;
  let mut first_align: Option<&'static str> = None;

  for para in &body.paragraphs {
    let resolved_para = resolve::para(ctx, shape, para);
    if matches!(
      resolved_para.bullet,
      Some(Bullet::Char { .. } | Bullet::AutoNum { .. } | Bullet::Picture { .. })
    ) {
      return true;
    }

    let para_has_text = para.runs.iter().any(|r| !r.text.is_empty());
    if para_has_text {
      let align = map_align(resolved_para.align);
      if let Some(prev_align) = first_align {
        if prev_align != align {
          return true;
        }
      } else {
        first_align = Some(align);
      }
    }

    for run in &para.runs {
      if run.text.is_empty() && !matches!(run.kind, RunKind::Field { .. }) {
        continue;
      }
      let resolved = resolve::run(ctx, shape, para, &run.props);
      if resolved
        .underline
        .as_deref()
        .is_some_and(|u| !u.is_empty() && u != "none")
      {
        return true;
      }
      if matches!(resolved.strike, Some(Strike::Single | Strike::Double)) {
        return true;
      }
      if resolved.highlight.as_ref().is_some_and(|hl| ctx.color(hl, None).a > 0) {
        return true;
      }
      if let Some(link) = &resolved.link
        && let Action::Url { url } = &link.action
        && safe_hyperlink_url(url).is_some()
      {
        return true;
      }

      let color = rgba_to_hex(resolve::text_color(ctx, &resolved));
      let size = resolved.size.unwrap_or(16.0).round().clamp(6.0, 200.0) as u16;
      let bold = resolved.bold.unwrap_or(false);
      let italic = resolved.italic.unwrap_or(false);
      let font = map_font_family(&resolve::font_family(ctx, &resolved), fonts);
      let sig = (color, size, bold, italic, font);
      if let Some(prev) = &first_style {
        if *prev != sig {
          return true;
        }
      } else {
        first_style = Some(sig);
      }
    }
  }
  false
}

fn estimate_rich_text_height(
  ctx: &resolve::Ctx<'_>,
  shape: &Shape,
  body: &deckcraft_model::TextBody,
  max_width: f64,
) -> f64 {
  let width = max_width.max(40.0);
  let mut total = 0.0;
  for para in &body.paragraphs {
    let mut max_size = 14.0_f64;
    let mut char_count = 0_usize;
    for run in &para.runs {
      let resolved = resolve::run(ctx, shape, para, &run.props);
      max_size = max_size.max(resolved.size.unwrap_or(14.0).clamp(6.0, 200.0));
      char_count = char_count.saturating_add(run.text.chars().count());
    }
    let chars_per_line = (width / (max_size * 0.56)).max(8.0);
    let lines = ((char_count.max(1) as f64) / chars_per_line).ceil().max(1.0);
    total += lines * max_size * 1.32 + 4.0;
  }
  total
}

fn shape_contains_slidenum_field(shape: &Shape) -> bool {
  shape.text.as_ref().is_some_and(|body| {
    body.paragraphs.iter().any(|p| {
      p.runs
        .iter()
        .any(|r| matches!(&r.kind, RunKind::Field { field } if field.eq_ignore_ascii_case("slidenum")))
    })
  })
}

fn extract_paragraph_segments(
  ctx: &resolve::Ctx<'_>,
  shape: &Shape,
  para: &deckcraft_model::Paragraph,
  slide_number: Option<Option<u32>>,
  fonts: &PptxExportFonts,
  default_font: &str,
) -> Vec<YjsTextSegment> {
  let mut segments = Vec::new();
  for run in &para.runs {
    let text = match &run.kind {
      RunKind::Break => "\n".to_string(),
      RunKind::Field { field } if field.eq_ignore_ascii_case("slidenum") => match slide_number {
        Some(Some(n)) => n.to_string(),
        Some(None) => String::new(),
        None => run.text.clone(),
      },
      _ => run.text.clone(),
    };
    if text.is_empty() {
      continue;
    }
    let resolved = resolve::run(ctx, shape, para, &run.props);
    let mut seg = YjsTextSegment::plain(text);
    seg.bold = resolved.bold.unwrap_or(false);
    seg.italic = resolved.italic.unwrap_or(false);
    seg.underline = resolved
      .underline
      .as_deref()
      .is_some_and(|u| !u.is_empty() && u != "none");
    seg.strike = matches!(resolved.strike, Some(Strike::Single | Strike::Double));
    if let Some(size) = resolved.size
      && size.is_finite()
      && size > 0.0
    {
      seg.font_size = Some(size.round().clamp(6.0, 200.0) as u16);
    }
    let mapped_font = map_font_family(&resolve::font_family(ctx, &resolved), fonts);
    if !mapped_font.eq_ignore_ascii_case(default_font) {
      seg.font_family = Some(mapped_font);
    }

    let color = resolve::text_color(ctx, &resolved);
    if color.a > 0 {
      seg.color = Some(rgba_to_hex(color));
    }
    if let Some(hl) = &resolved.highlight {
      let hl_rgba = ctx.color(hl, None);
      if hl_rgba.a > 0 {
        seg.background = Some(rgba_to_hex(hl_rgba));
      }
    }
    if let Some(link) = &resolved.link
      && let Action::Url { url } = &link.action
    {
      seg.link = safe_hyperlink_url(url);
    }
    segments.push(seg);
  }
  segments
}

fn convert_text_body_to_rich_blocks(
  ctx: &resolve::Ctx<'_>,
  shape: &Shape,
  body: &deckcraft_model::TextBody,
  slide_number: Option<u32>,
  fonts: &PptxExportFonts,
) -> (Vec<EdgelessRichBlock>, String, String, &'static str) {
  let mut blocks: Vec<EdgelessRichBlock> = Vec::new();
  let mut default_color = rgba_to_hex(ctx.scheme.get(SchemeSlot::Dk1));
  let mut default_font = fonts.body.clone();
  let mut default_align = "left";
  let mut captured_defaults = false;

  let is_title = shape.ph_type().is_some_and(PhType::is_title);
  let is_subtitle = shape.ph_type() == Some(PhType::SubTitle);
  let mut auto_num_counters: [u32; 9] = [0; 9];

  for para in &body.paragraphs {
    let resolved_para = resolve::para(ctx, shape, para);
    let align_str = map_align(resolved_para.align);

    let first_run_props = para
      .runs
      .first()
      .map(|r| resolve::run(ctx, shape, para, &r.props))
      .unwrap_or_else(|| resolve::level_style(ctx, shape, para.level).run);

    if !captured_defaults {
      let c = resolve::text_color(ctx, &first_run_props);
      if c.a > 0 {
        default_color = rgba_to_hex(c);
      }
      default_font = map_font_family(&resolve::font_family(ctx, &first_run_props), fonts);
      default_align = align_str;
      captured_defaults = true;
    }

    let mut segments = extract_paragraph_segments(ctx, shape, para, Some(slide_number), fonts, &default_font);
    if segments.is_empty() && shape.ph_type() == Some(PhType::SlideNum) {
      let text = slide_number.map(|n| n.to_string()).unwrap_or_default();
      segments.push(YjsTextSegment::plain(text));
    }
    if segments.is_empty() && body.paragraphs.len() > 1 {
      continue;
    }

    let lvl_idx = (para.level as usize).min(8);
    match &resolved_para.bullet {
      Some(Bullet::Char { char }) => {
        auto_num_counters[lvl_idx] = 0;
        let item = EdgelessRichBlock::List {
          kind: "bulleted".to_string(),
          segments,
          checked: false,
          order: None,
          bullet_style: Some(map_bullet_char_style(char).to_string()),
          children: Vec::new(),
        };
        push_list_item(&mut blocks, item, para.level);
      }
      Some(Bullet::Picture { .. }) => {
        auto_num_counters[lvl_idx] = 0;
        let item = EdgelessRichBlock::List {
          kind: "bulleted".to_string(),
          segments,
          checked: false,
          order: None,
          bullet_style: Some("disc".to_string()),
          children: Vec::new(),
        };
        push_list_item(&mut blocks, item, para.level);
      }
      Some(Bullet::AutoNum { scheme, start_at }) => {
        let next_num = if auto_num_counters[lvl_idx] == 0 {
          (*start_at).max(1)
        } else {
          auto_num_counters[lvl_idx].saturating_add(1)
        };
        auto_num_counters[lvl_idx] = next_num;
        let item = EdgelessRichBlock::List {
          kind: "numbered".to_string(),
          segments,
          checked: false,
          order: Some(next_num),
          bullet_style: Some(map_autonum_scheme_style(scheme).to_string()),
          children: Vec::new(),
        };
        push_list_item(&mut blocks, item, para.level);
      }
      None | Some(Bullet::None) => {
        auto_num_counters[lvl_idx] = 0;
        let kind = if is_title {
          "h1"
        } else if is_subtitle {
          "h2"
        } else {
          "text"
        };
        blocks.push(EdgelessRichBlock::Paragraph {
          kind: kind.to_string(),
          segments,
          text_align: Some(align_str.to_string()),
        });
      }
    }
  }

  (blocks, default_color, default_font, default_align)
}

fn push_list_item(blocks: &mut Vec<EdgelessRichBlock>, item: EdgelessRichBlock, level: u8) {
  if level == 0 {
    blocks.push(item);
    return;
  }
  fn attach_nested(list: &mut [EdgelessRichBlock], item: EdgelessRichBlock, depth_remaining: u8) -> bool {
    if let Some(EdgelessRichBlock::List { children, .. }) = list.last_mut() {
      if depth_remaining <= 1 {
        children.push(item);
        return true;
      }
      if attach_nested(children, item.clone(), depth_remaining - 1) {
        return true;
      }
      children.push(item);
      return true;
    }
    false
  }
  if !attach_nested(blocks, item.clone(), level) {
    blocks.push(item);
  }
}

fn count_rich_blocks(blocks: &[EdgelessRichBlock]) -> usize {
  blocks
    .iter()
    .map(|b| match b {
      EdgelessRichBlock::List { children, .. } => 1 + count_rich_blocks(children),
      EdgelessRichBlock::Paragraph { .. } | EdgelessRichBlock::Table(_) => 1,
    })
    .sum()
}

fn extract_shape_embedded_text(
  ctx: &resolve::Ctx<'_>,
  shape: &Shape,
  slide_number: Option<u32>,
  fonts: &PptxExportFonts,
) -> (Option<String>, String, String, f64, String, String, String) {
  let default_color = rgba_to_hex(ctx.scheme.get(SchemeSlot::Dk1));
  let Some(body) = shape.text.as_ref() else {
    return (
      None,
      default_color,
      fonts.body.clone(),
      16.0,
      "400".to_string(),
      "normal".to_string(),
      "center".to_string(),
    );
  };

  let mut lines = Vec::new();
  let mut color = default_color;
  let mut font_family = fonts.body.clone();
  let mut font_size = 16.0;
  let mut font_weight = "400".to_string();
  let mut font_style = "normal".to_string();
  let mut text_align = "center".to_string();
  let mut sampled = false;

  for para in &body.paragraphs {
    let resolved_para = resolve::para(ctx, shape, para);
    let mut line = String::new();
    for run in &para.runs {
      if !sampled {
        let r = resolve::run(ctx, shape, para, &run.props);
        let c = resolve::text_color(ctx, &r);
        if c.a > 0 {
          color = rgba_to_hex(c);
        }
        font_family = map_font_family(&resolve::font_family(ctx, &r), fonts);
        font_size = r.size.unwrap_or(16.0).clamp(6.0, 200.0);
        font_weight = if r.bold.unwrap_or(false) { "700" } else { "400" }.to_string();
        font_style = if r.italic.unwrap_or(false) { "italic" } else { "normal" }.to_string();
        text_align = map_align(resolved_para.align).to_string();
        sampled = true;
      }
      match &run.kind {
        RunKind::Break => line.push('\n'),
        RunKind::Field { field } if field.eq_ignore_ascii_case("slidenum") => {
          if let Some(n) = slide_number {
            line.push_str(&n.to_string());
          }
        }
        _ => line.push_str(&run.text),
      }
    }
    lines.push(line);
  }

  let joined = lines.join("\n");
  let embedded = (!joined.trim().is_empty()).then_some(joined);
  (
    embedded,
    color,
    font_family,
    font_size,
    font_weight,
    font_style,
    text_align,
  )
}
