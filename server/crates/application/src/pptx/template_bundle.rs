// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! `.potx`/`.pptx` to canonical `presentationTemplate` bundle normalizer and `master.potx` extractor.
//!
//! Converts an Admin-uploaded PowerPoint template (`.potx`/`.pptx`) into an immutable canonical
//! Myoxus presentation template bundle (`manifest.json`, `layouts.template.zip`, `master.potx`,
//! `previews/cover.webp`, and `previews/<layout-id>.webp`) using headless `vello_cpu` WebP
//! rendering with zero server recompilation.

use std::collections::BTreeMap;
use std::io::{Cursor, Write};
use std::sync::Arc;

use deckcraft_color::SchemeSlot;
use deckcraft_model::text::TextBody;
use deckcraft_model::{Layout, LayoutType, PhType, Shape, Slide, SlideId};
use sha2::{Digest, Sha256};
use tracing::instrument;
use yjs::edgeless::SlideTransition;

use crate::auth::AuthError;
use crate::pptx::import::{aspect_ratio_label, master_layout_slugs, prepare_presentation_slides, rgba_to_hex};
use crate::pptx::media::PptxAsset;
use crate::pptx::raster::{
  DEFAULT_PREVIEW_WIDTH, register_approved_fonts, render_layout_fit_webp, render_slide_fit_webp,
};
use crate::template_registry::bundle::{
  self, Manifest, PRESENTATION_COVER_PREVIEW_ENTRY, PresentationLayoutDescriptor, PresentationSlideSize,
  PresentationTemplateManifest, PresentationThemeDescriptor, TemplateBundleZipLimits, TemplateInputFormat,
};

pub(crate) const MAX_POTX_UPLOAD_BYTES: usize = 50 * 1024 * 1024;
const MAX_NORMALIZED_LAYOUTS: usize = 32;

/// Optional operator or CLI metadata overrides when normalizing a `.potx` into a presentation bundle.
#[derive(Debug, Clone, Default)]
pub struct PotxTemplateOverrides {
  pub template_id: Option<String>,
  pub version: Option<String>,
  pub title: Option<String>,
  pub description: Option<String>,
  pub category: Option<String>,
  pub tags: Vec<String>,
  pub locale: Option<String>,
  pub localized_titles: BTreeMap<String, String>,
  pub localized_descriptions: BTreeMap<String, String>,
  pub default_transition: Option<SlideTransition>,
}

/// Output of `.potx` → canonical `presentationTemplate` bundle normalization.
#[derive(Debug, Clone)]
pub struct NormalizedPresentationBundle {
  pub bundle_bytes: Vec<u8>,
  pub manifest: Manifest,
  pub layout_count: usize,
}

fn sanitize_template_slug(raw: &str) -> String {
  let stem = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
  let lower = stem.to_ascii_lowercase();
  let stripped = if lower.ends_with(".potx") || lower.ends_with(".pptx") {
    &stem[..stem.len().saturating_sub(5)]
  } else if lower.ends_with(".zip") {
    &stem[..stem.len().saturating_sub(4)]
  } else {
    stem
  };
  let mut out = String::with_capacity(stripped.len());
  let mut prev_dash = true;
  for ch in stripped.chars() {
    if ch.is_ascii_alphanumeric() {
      out.push(ch.to_ascii_lowercase());
      prev_dash = false;
    } else if !prev_dash {
      out.push('-');
      prev_dash = true;
    }
  }
  let mut truncated: String = out.chars().take(64).collect();
  while truncated.ends_with('-') {
    truncated.pop();
  }
  if truncated.is_empty() {
    "presentation-template".to_string()
  } else {
    truncated
  }
}

fn layout_role_for(layout: &Layout) -> &'static str {
  match layout.kind {
    LayoutType::Title => "title",
    LayoutType::SectionHeader => "section",
    LayoutType::TitleAndContent | LayoutType::TitleOnly => "content",
    LayoutType::TwoContent | LayoutType::Comparison => "two-column",
    LayoutType::ContentWithCaption | LayoutType::PictureWithCaption => "media-text",
    LayoutType::Blank => "blank",
    LayoutType::TitleAndVerticalText | LayoutType::VerticalTitleAndText | LayoutType::Custom => {
      let lower = layout.name.to_ascii_lowercase();
      if lower.contains("table") {
        "table"
      } else if lower.contains("title") && !lower.contains("content") {
        "title"
      } else if lower.contains("section") {
        "section"
      } else if lower.contains("two") || lower.contains("column") {
        "two-column"
      } else if lower.contains("media") || lower.contains("picture") || lower.contains("image") {
        "media-text"
      } else if lower.contains("blank") {
        "blank"
      } else {
        "custom"
      }
    }
  }
}

fn layout_display_title(layout: &Layout, role: &str, index: usize) -> String {
  let cleaned: String = layout
    .name
    .chars()
    .filter(|c| !c.is_control())
    .take(80)
    .collect::<String>()
    .trim()
    .to_string();
  if !cleaned.is_empty() {
    return cleaned;
  }
  match role {
    "title" => "Title Slide".to_string(),
    "section" => "Section Header".to_string(),
    "content" => "Title & Content".to_string(),
    "two-column" => "Two Columns".to_string(),
    "media-text" => "Media & Text".to_string(),
    "table" => "Table".to_string(),
    "blank" => "Blank".to_string(),
    _ => format!("Layout {}", index + 1),
  }
}

fn placeholder_sample_text(kind: PhType) -> Option<&'static str> {
  match kind {
    PhType::Title | PhType::CtrTitle => Some("Slide Title"),
    PhType::SubTitle => Some("Subtitle"),
    PhType::Body | PhType::Obj => Some("Content"),
    PhType::Table => Some("Table"),
    PhType::SlideNum => Some("1"),
    _ => None,
  }
}

fn build_synthetic_layout_slide(layout: &Layout, slide_number: u32) -> Slide {
  let mut shapes: Vec<Shape> = Vec::new();
  let mut next_id = 100_u32;
  for layout_shape in &layout.shapes {
    let Some(ph) = layout_shape.ph.as_ref() else {
      continue;
    };
    let existing_text = layout_shape.text.as_ref().map(|t| t.text()).unwrap_or_default();
    let sample_text = if !existing_text.trim().is_empty() {
      existing_text
    } else if let Some(prompt) = placeholder_sample_text(ph.kind) {
      prompt.to_string()
    } else {
      continue;
    };

    let mut cloned = layout_shape.clone();
    cloned.id = deckcraft_model::ShapeId(next_id);
    next_id += 1;
    if cloned.text.as_ref().is_none_or(|t| t.text().trim().is_empty()) {
      cloned.text = Some(TextBody::from_text(&sample_text));
    }
    shapes.push(cloned);
  }

  Slide {
    id: SlideId(slide_number),
    layout: layout.id,
    shapes,
    // OOXML `showMasterSp` on the slide governs whether layout shapes appear; `layout.show_master_shapes`
    // separately controls whether master shapes appear beneath the layout.
    show_master_shapes: true,
    ..Default::default()
  }
}

fn mime_extension(mime: &str) -> &'static str {
  match mime {
    "image/webp" => "webp",
    "image/png" => "png",
    "image/jpeg" => "jpg",
    "image/gif" => "gif",
    "image/svg+xml" => "svg",
    _ => "bin",
  }
}

fn build_layouts_snapshot_zip(
  document_id: &str,
  title: &str,
  yjs_update: &[u8],
  assets: &[PptxAsset],
) -> Result<Vec<u8>, AuthError> {
  let mut snapshot = yjs::document_to_snapshot(yjs_update, document_id, title)
    .map_err(|err| AuthError::InvalidInput(format!("failed to capture presentation layouts snapshot: {err}")))?;
  if let Some(meta) = snapshot.get_mut("meta").and_then(serde_json::Value::as_object_mut) {
    meta.insert("mode".to_string(), serde_json::Value::String("edgeless".to_string()));
  }
  let snapshot_json = serde_json::to_vec(&snapshot)
    .map_err(|err| AuthError::InvalidInput(format!("failed to serialize presentation layouts snapshot: {err}")))?;

  let mut out = Vec::new();
  {
    let mut writer = zip::ZipWriter::new(Cursor::new(&mut out));
    let options = zip::write::FileOptions::<()>::default()
      .compression_method(zip::CompressionMethod::Deflated)
      .last_modified_time(zip::DateTime::default());

    writer
      .start_file("layouts.snapshot.json", options)
      .map_err(|err| AuthError::InvalidInput(format!("failed to write layouts.snapshot.json: {err}")))?;
    writer
      .write_all(&snapshot_json)
      .map_err(|err| AuthError::InvalidInput(format!("failed to write layouts.snapshot.json: {err}")))?;

    for asset in assets {
      let ext = mime_extension(asset.mime);
      let entry_path = format!("assets/{}.{ext}", asset.key);
      writer
        .start_file(entry_path.as_str(), options)
        .map_err(|err| AuthError::InvalidInput(format!("failed to write {entry_path}: {err}")))?;
      writer
        .write_all(&asset.bytes)
        .map_err(|err| AuthError::InvalidInput(format!("failed to write {entry_path}: {err}")))?;
    }

    writer
      .finish()
      .map_err(|err| AuthError::InvalidInput(format!("failed to finalize layouts.template.zip: {err}")))?;
  }

  Ok(out)
}

/// Normalizes a raw `.potx` or `.pptx` PowerPoint template into a canonical Myoxus
/// `presentationTemplate` bundle ZIP (`manifest.json`, `layouts.template.zip`, `master.potx`,
/// `previews/cover.webp`, and `previews/<layout-id>.webp`) with headless `vello_cpu` WebP rendering.
#[instrument(skip(potx_bytes, approved_fonts, overrides), fields(filename, byte_len = potx_bytes.len()))]
pub fn normalize_potx_to_presentation_bundle(
  potx_bytes: &[u8],
  filename: &str,
  approved_fonts: &[Vec<u8>],
  overrides: &PotxTemplateOverrides,
) -> Result<NormalizedPresentationBundle, AuthError> {
  normalize_potx_to_presentation_bundle_with_limits(
    potx_bytes,
    filename,
    approved_fonts,
    overrides,
    MAX_POTX_UPLOAD_BYTES,
    TemplateBundleZipLimits::default(),
  )
}

/// Same as [`normalize_potx_to_presentation_bundle`], honoring operator-configured upload and ZIP limits.
#[instrument(skip(potx_bytes, approved_fonts, overrides), fields(filename, byte_len = potx_bytes.len(), max_upload_bytes))]
pub fn normalize_potx_to_presentation_bundle_with_limits(
  potx_bytes: &[u8],
  filename: &str,
  approved_fonts: &[Vec<u8>],
  overrides: &PotxTemplateOverrides,
  max_upload_bytes: usize,
  zip_limits: TemplateBundleZipLimits,
) -> Result<NormalizedPresentationBundle, AuthError> {
  if potx_bytes.is_empty() {
    return Err(AuthError::InvalidInput(
      "INVALID_POTX: uploaded PowerPoint template is empty".into(),
    ));
  }
  if potx_bytes.len() > max_upload_bytes {
    let limit_mib = (max_upload_bytes / (1024 * 1024)).max(1);
    return Err(AuthError::InvalidInput(format!(
      "POTX_TOO_LARGE: PowerPoint template exceeds {limit_mib} MiB limit"
    )));
  }
  if deckcraft_pptx::is_encrypted(potx_bytes) {
    return Err(AuthError::InvalidInput(
      "ENCRYPTED_POTX: password-protected PowerPoint templates are not supported".into(),
    ));
  }
  if !deckcraft_pptx::sniff(potx_bytes) {
    return Err(AuthError::InvalidInput(
      "INVALID_POTX: uploaded file is not a valid PowerPoint (.potx/.pptx) package".into(),
    ));
  }
  crate::pptx::preflight_ooxml_zip_with_limits(potx_bytes, Some(zip_limits))
    .map_err(|err| AuthError::InvalidInput(format!("INVALID_POTX: PowerPoint archive rejected ({err})")))?;

  let (pres, _warnings, _unsupported) = deckcraft_pptx::import_report(potx_bytes)
    .map_err(|_| AuthError::InvalidInput("INVALID_POTX: failed to parse PowerPoint template package".into()))?;

  let master = pres
    .masters
    .first()
    .ok_or_else(|| AuthError::InvalidInput("INVALID_POTX: PowerPoint template contains no slide master".into()))?;
  if master.layouts.is_empty() {
    return Err(AuthError::InvalidInput(
      "INVALID_POTX: PowerPoint template slide master defines no slide layouts".into(),
    ));
  }

  if !approved_fonts.is_empty() {
    register_approved_fonts(approved_fonts);
  }

  let template_id = overrides
    .template_id
    .as_deref()
    .map(sanitize_template_slug)
    .unwrap_or_else(|| sanitize_template_slug(filename));
  let version = overrides
    .version
    .as_deref()
    .map(str::trim)
    .filter(|v| !v.is_empty())
    .unwrap_or("1.0.0")
    .to_string();
  let title = overrides
    .title
    .as_deref()
    .map(str::trim)
    .filter(|v| !v.is_empty())
    .map(str::to_string)
    .or_else(|| {
      let cleaned = pres.props.title.trim();
      (!cleaned.is_empty()).then(|| cleaned.to_string())
    })
    .unwrap_or_else(|| {
      let stem = filename
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(filename)
        .trim_end_matches(".potx")
        .trim_end_matches(".pptx")
        .trim_end_matches(".POTX")
        .trim_end_matches(".PPTX")
        .trim();
      if stem.is_empty() {
        "Presentation Template".to_string()
      } else {
        stem.to_string()
      }
    });

  let slide_w = if pres.slide_size.width.is_finite() && pres.slide_size.width > 0.0 {
    pres.slide_size.width.clamp(100.0, 10_000.0)
  } else {
    960.0
  };
  let slide_h = if pres.slide_size.height.is_finite() && pres.slide_size.height > 0.0 {
    pres.slide_size.height.clamp(100.0, 10_000.0)
  } else {
    540.0
  };

  let scheme = master.scheme();
  let primary_font = if !master.theme.fonts.minor.latin.trim().is_empty() {
    master.theme.fonts.minor.latin.trim().to_string()
  } else if !master.theme.fonts.major.latin.trim().is_empty() {
    master.theme.fonts.major.latin.trim().to_string()
  } else {
    "Inter".to_string()
  };
  let heading_font =
    (!master.theme.fonts.major.latin.trim().is_empty()).then(|| master.theme.fonts.major.latin.trim().to_string());

  let theme = PresentationThemeDescriptor {
    primary_font,
    heading_font,
    background: rgba_to_hex(scheme.get(SchemeSlot::Lt1)),
    foreground: rgba_to_hex(scheme.get(SchemeSlot::Dk1)),
    accent: rgba_to_hex(scheme.get(SchemeSlot::Accent1)),
    palette: vec![
      rgba_to_hex(scheme.get(SchemeSlot::Accent1)),
      rgba_to_hex(scheme.get(SchemeSlot::Accent2)),
      rgba_to_hex(scheme.get(SchemeSlot::Accent3)),
      rgba_to_hex(scheme.get(SchemeSlot::Accent4)),
      rgba_to_hex(scheme.get(SchemeSlot::Accent5)),
      rgba_to_hex(scheme.get(SchemeSlot::Accent6)),
    ],
  };

  let mut layout_descriptors = Vec::new();
  let mut layout_previews = BTreeMap::new();
  let mut layout_slugs = Vec::new();
  let mut synthetic_slides = Vec::new();
  let canonical_slugs = master_layout_slugs(master);

  for (layout_idx, layout) in master.layouts.iter().take(MAX_NORMALIZED_LAYOUTS).enumerate() {
    let slug = canonical_slugs
      .get(layout_idx)
      .map(|(_, slug)| slug.clone())
      .unwrap_or_else(|| format!("layout-{}", layout_idx + 1));

    let role = layout_role_for(layout).to_string();
    let layout_title = layout_display_title(layout, &role, layout_idx);
    let preview_path = format!("previews/{slug}.webp");

    let rendered = render_layout_fit_webp(&pres, 0, Some(layout_idx), DEFAULT_PREVIEW_WIDTH)
      .map_err(|err| AuthError::InvalidInput(format!("failed to render layout '{slug}' preview: {err}")))?;

    layout_previews.insert(slug.clone(), rendered.bytes);
    layout_slugs.push(slug.clone());
    layout_descriptors.push(PresentationLayoutDescriptor {
      id: slug,
      role,
      title: layout_title,
      preview_path,
    });
    synthetic_slides.push(Arc::new(build_synthetic_layout_slide(layout, (layout_idx + 1) as u32)));
  }

  // Cover preview prefers the first real slide when present, otherwise the first layout preview.
  let cover_preview_bytes = if !pres.slides.is_empty() {
    render_slide_fit_webp(&pres, 0, DEFAULT_PREVIEW_WIDTH)
      .map(|r| r.bytes)
      .or_else(|_| {
        layout_slugs
          .first()
          .and_then(|slug| layout_previews.get(slug).cloned())
          .ok_or_else(|| AuthError::InvalidInput("missing cover preview".into()))
      })?
  } else {
    layout_slugs
      .first()
      .and_then(|slug| layout_previews.get(slug).cloned())
      .ok_or_else(|| AuthError::InvalidInput("missing cover preview".into()))?
  };

  let mut layouts_pres = pres.clone();
  layouts_pres.slides = synthetic_slides;
  let limits = super::import::single_deck_import_limits();
  let prepared = prepare_presentation_slides(
    &layouts_pres,
    &title,
    Some(&layout_slugs),
    Some((template_id.clone(), version.clone())),
    overrides.default_transition.clone(),
    &limits,
    true,
  )
  .map_err(|err| AuthError::InvalidInput(format!("failed to materialize layout frames: {err}")))?;

  let layouts_zip = build_layouts_snapshot_zip(&template_id, &title, prepared.snapshot(), prepared.assets())?;
  let content_checksum = hex::encode(Sha256::digest(&layouts_zip));
  let master_potx_sha256 = hex::encode(Sha256::digest(potx_bytes));

  let manifest = Manifest {
    template_id,
    version,
    title,
    description: overrides.description.clone().or_else(|| {
      let subject = pres.props.subject.trim();
      (!subject.is_empty()).then(|| subject.to_string())
    }),
    category: overrides.category.clone().or_else(|| Some("presentations".to_string())),
    tags: if overrides.tags.is_empty() {
      vec!["presentation".to_string()]
    } else {
      overrides.tags.clone()
    },
    locale: overrides.locale.clone().or_else(|| Some("en".to_string())),
    kind: Some("presentation".to_string()),
    schema_version: None,
    min_server_version: None,
    checksum: Some(content_checksum),
    preview_path: None,
    localized_contents: BTreeMap::new(),
    title_policy: None,
    purpose: None,
    localized_titles: overrides.localized_titles.clone(),
    localized_descriptions: overrides.localized_descriptions.clone(),
    locales: BTreeMap::new(),
    presentation: Some(PresentationTemplateManifest {
      aspect_ratio: aspect_ratio_label(slide_w, slide_h),
      slide_size: PresentationSlideSize {
        width: slide_w,
        height: slide_h,
      },
      theme,
      layouts: layout_descriptors,
      cover_preview: Some(PRESENTATION_COVER_PREVIEW_ENTRY.to_string()),
      default_transition: overrides.default_transition.clone(),
      master_potx_sha256: Some(master_potx_sha256),
    }),
    diagram: None,
  };

  let bundle_bytes = bundle::create_presentation_export_bundle(
    &manifest,
    &layouts_zip,
    &cover_preview_bytes,
    &layout_previews,
    Some(potx_bytes),
  )?;

  // Roundtrip verification guarantees every normalized bundle passes the strict parser,
  // manifest validation, and content gate under the active ZIP limits.
  let reparsed = bundle::parse_bundle_with_limits(&bundle_bytes, zip_limits)?;
  if reparsed.format != TemplateInputFormat::PresentationTemplateBundle {
    return Err(AuthError::InvalidInput(
      "normalized presentation bundle failed format verification".into(),
    ));
  }
  let validation_findings = bundle::validate_manifest(&reparsed.manifest);
  if let Some(err_finding) = validation_findings
    .iter()
    .find(|finding| finding.severity == bundle::ValidationSeverity::Error)
  {
    return Err(AuthError::InvalidInput(format!(
      "normalized presentation manifest failed validation ({}): {}",
      err_finding.code, err_finding.message
    )));
  }

  let layout_count = layout_slugs.len();
  Ok(NormalizedPresentationBundle {
    bundle_bytes,
    manifest,
    layout_count,
  })
}

/// Extracts and validates the optional `master.potx` payload from a stored presentation template bundle
/// without inflating `layouts.template.zip` or WebP previews.
pub fn extract_master_potx_from_bundle(
  bundle_bytes: &[u8],
  limits: TemplateBundleZipLimits,
) -> Result<Option<Vec<u8>>, AuthError> {
  bundle::extract_presentation_master_potx_entry(bundle_bytes, limits)
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use deckcraft_color::SchemeSlot;
  use deckcraft_geom::Xfrm;
  use deckcraft_model::text::TextBody;
  use deckcraft_model::{Presentation, Shape, ShapeId, ShapeStyle};

  use super::*;
  use crate::pptx::{CapturedPptx, PptxExportFonts, encode_export};
  use crate::template_registry::bundle::{ValidationSeverity, is_valid_webp, parse_bundle, validate_manifest};
  use yjs::YjsTextSegment;
  use yjs::edgeless::{
    EdgelessBound, EdgelessDocumentBuilder, EdgelessFrameSpec, EdgelessRichBlock, EdgelessTextSpec, read_edgeless_deck,
  };

  fn sample_potx_bytes() -> Vec<u8> {
    let mut pres = Presentation::default();
    pres.props.title = "Corporate Clean".into();
    let slide = Arc::make_mut(&mut pres.slides[0]);
    slide.shapes.push(Shape {
      id: ShapeId(50),
      xfrm: Some(Xfrm::new(48.0, 48.0, 400.0, 120.0)),
      style: Some(ShapeStyle::accent(SchemeSlot::Accent1)),
      text: Some(TextBody::from_text("Welcome")),
      ..Default::default()
    });
    deckcraft_pptx::export_as(&pres, "potx").expect("encode sample potx")
  }

  #[test]
  fn normalize_potx_produces_valid_presentation_bundle_with_webp_previews_and_master_roundtrip() {
    let potx = sample_potx_bytes();
    let normalized = normalize_potx_to_presentation_bundle(
      &potx,
      "Corporate Clean.potx",
      &[],
      &PotxTemplateOverrides {
        template_id: Some("corporate-clean".into()),
        version: Some("1.0.0".into()),
        ..Default::default()
      },
    )
    .expect("normalize potx");

    assert!(normalized.layout_count >= 1);
    assert_eq!(normalized.manifest.kind.as_deref(), Some("presentation"));
    assert_eq!(normalized.manifest.template_id, "corporate-clean");

    let parsed = parse_bundle(&normalized.bundle_bytes).expect("reparse normalized bundle");
    assert_eq!(parsed.format, TemplateInputFormat::PresentationTemplateBundle);

    let fatal: Vec<_> = validate_manifest(&parsed.manifest)
      .into_iter()
      .filter(|f| f.severity == ValidationSeverity::Error)
      .collect();
    assert!(fatal.is_empty(), "unexpected manifest errors: {fatal:?}");

    // Verify cover.webp and every <layout-id>.webp carry valid RIFF/WEBP magic bytes.
    let cover = parsed.preview_bytes.as_deref().expect("cover.webp present");
    assert!(is_valid_webp(cover), "cover preview must be valid WebP");

    let pres_meta = parsed.manifest.presentation.as_ref().expect("presentation metadata");
    assert_eq!(parsed.layout_previews.len(), pres_meta.layouts.len());
    for layout in &pres_meta.layouts {
      let bytes = parsed.layout_previews.get(&layout.id).expect("layout preview present");
      assert!(
        is_valid_webp(bytes),
        "layout preview '{}' must have valid WebP magic",
        layout.id
      );
    }

    // Verify layouts.template.zip passes canonical template content validation.
    let prepared_doc = crate::template_registry::content::prepare_document(
      &parsed.content_bytes,
      crate::template_registry::TemplateRegistryZipLimits::default(),
    )
    .expect("layouts.template.zip must pass canonical template content validation");
    let decoded_deck = read_edgeless_deck(&prepared_doc.update).expect("read layouts deck");
    assert_eq!(decoded_deck.frames.len(), pres_meta.layouts.len());
    assert_eq!(
      decoded_deck.frames[0].slide_layout.as_deref(),
      Some(pres_meta.layouts[0].id.as_str())
    );

    // Verify master.potx extraction and PPTX export integration.
    let extracted_master =
      extract_master_potx_from_bundle(&normalized.bundle_bytes, TemplateBundleZipLimits::default())
        .expect("extract master.potx")
        .expect("master.potx present");
    assert_eq!(extracted_master, potx);

    let mut deck_builder = EdgelessDocumentBuilder::new("Deck With Corporate Master");
    let frame_id = deck_builder.add_frame(EdgelessFrameSpec {
      title: "Slide 1".into(),
      bound: EdgelessBound::new(0.0, 0.0, 960.0, 540.0),
      slide_layout: Some(pres_meta.layouts[0].id.clone()),
      ..Default::default()
    });
    deck_builder.add_edgeless_text(
      Some(&frame_id),
      EdgelessTextSpec {
        bound: EdgelessBound::new(60.0, 80.0, 420.0, 60.0),
        blocks: vec![EdgelessRichBlock::Paragraph {
          segments: vec![YjsTextSegment::plain("Quarterly Update")],
          kind: "text".into(),
          text_align: None,
        }],
        ..Default::default()
      },
    );
    let captured_deck = read_edgeless_deck(&deck_builder.encode_update_v1()).expect("read user deck");
    let exported = encode_export(
      &CapturedPptx {
        title: "Deck With Corporate Master".into(),
        deck: captured_deck,
      },
      &BTreeMap::new(),
      &PptxExportFonts::default(),
      Some(&extracted_master),
    )
    .expect("export with extracted master.potx");
    assert!(deckcraft_pptx::sniff(&exported.bytes));
  }

  #[test]
  fn normalize_potx_is_byte_deterministic_for_idempotent_reimports() {
    let potx = sample_potx_bytes();
    let first = normalize_potx_to_presentation_bundle(&potx, "Corporate.potx", &[], &PotxTemplateOverrides::default())
      .expect("first normalize");
    let second = normalize_potx_to_presentation_bundle(&potx, "Corporate.potx", &[], &PotxTemplateOverrides::default())
      .expect("second normalize");
    assert_eq!(first.manifest.checksum, second.manifest.checksum);
    assert_eq!(first.bundle_bytes, second.bundle_bytes);
  }

  #[test]
  fn normalize_potx_rejects_empty_and_non_pptx_payloads() {
    assert!(normalize_potx_to_presentation_bundle(&[], "empty.potx", &[], &PotxTemplateOverrides::default()).is_err());
    assert!(
      normalize_potx_to_presentation_bundle(b"not a zip", "bad.potx", &[], &PotxTemplateOverrides::default()).is_err()
    );
  }
}
