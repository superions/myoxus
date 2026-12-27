// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Bounded PowerPoint (`.pptx`/`.potx`) rasterization, import, and export helpers.

pub use deckcraft_pptx as codec;

pub mod export;
pub mod import;
pub mod media;
pub mod preview;
pub mod raster;
pub mod retheme;
pub mod service;
pub mod template_bundle;
pub mod template_materializer;
pub mod theme_projection;

pub use export::{
  CapturedPptx, ExportedPptx, PptxExportBlob, PptxExportError, PptxExportFonts, capture_export_source,
  collect_referenced_blob_keys, collect_referenced_font_families, encode_export, encode_export_with_fonts_and_limits,
  encode_export_with_limits, resolve_export_blobs, resolve_export_blobs_with_ports,
};

pub use import::{
  ImportedPptx, MAX_IMPORT_SLIDES, PptxImportError, PreparedPptx, SLIDE_FRAME_GAP_X, aspect_ratio_label,
  normalize_deck_aspect_ratio, prepare_pptx, prepare_pptx_with_fonts, prepare_pptx_with_fonts_and_visuals,
  publish_pptx,
};
pub use media::{MediaReject, PptxAsset, PreparedMedia, prepare_picture_media, safe_hyperlink_url};
pub use preview::{PptxPreview, PptxPreviewSlide, prepare_pptx_preview, presentation_format_label};
pub use raster::{
  DEFAULT_FALLBACK_SCALE, DEFAULT_PREVIEW_WIDTH, MAX_MCP_PREVIEW_SLIDES, MAX_MCP_PREVIEW_TOTAL_BYTES,
  MAX_MCP_PREVIEW_WIDTH, MAX_RASTER_HEIGHT, MAX_RASTER_PIXELS, MAX_RASTER_WIDTH, MIN_MCP_PREVIEW_WIDTH,
  PreviewRenderedSlide, RasterError, RasterizedShapeWebp, RasterizedWebp, SlideDiagnosticKind, SlideDiagnosticSeverity,
  SlideDiagnosticsReport, SlideLayoutDiagnostic, analyze_slide_layout, encode_deckcraft_image_to_webp,
  register_approved_fonts, render_edgeless_slides_preview_webp, render_layout_fit_webp, render_shape_webp,
  render_slide_fit_webp, render_slide_webp, render_standalone_shape_webp, try_acquire_mcp_preview_permit,
  validate_raster_dimensions,
};
pub use retheme::{
  PresentationSchemeColors, RethemedPresentationBundle, THEME_ADAPTIVE_TAG, ThemeModeColors, ThemePaletteInput,
  manifest_is_theme_adaptive, manifest_json_is_theme_adaptive, project_theme_descriptor, resolve_adaptive_scheme,
  retheme_presentation_bundle,
};
pub use service::{
  CreatePresentationRequest, CreatedPresentation, DEFAULT_DECK_GET_LIMIT, DEFAULT_STARTER_TEMPLATE_SLUG,
  ExportedPresentationResult, ImportedPresentationResult, MAX_DECK_GET_LIMIT, MAX_INLINE_PPTX_BASE64_BYTES,
  MAX_PPTX_IMPORT_BLOB_BYTES, MAX_SLIDE_GET_SELECTION, PPTX_MIME_TYPE, PatchedPresentation, PresentationDeckSummary,
  PresentationElementDetail, PresentationPatchOp, PresentationPreviewResult, PresentationRuntimePort,
  PresentationService, PresentationServiceError, PresentationSlideDetail, PresentationSlideOutline,
  PresentationSlidesDetail, SlideSelectionRequest,
};
pub use template_bundle::{
  NormalizedPresentationBundle, PotxTemplateOverrides, extract_master_potx_from_bundle,
  normalize_potx_to_presentation_bundle, normalize_potx_to_presentation_bundle_with_limits,
};
pub use template_materializer::{
  CustomDeckSpec, LayoutPlaceholderSlot, LayoutSafeZone, LayoutSlotKind, LoadedPresentationTemplate,
  LoadedTemplateLayout, MAX_MATERIALIZED_SLIDES, MaterializedTemplateAsset, MaterializedTemplateDeck,
  PresentationLayoutSlotInfo, PresentationTemplateDescriptor, SlideMediaSlot, SlideSlotContent, SlideTableSlot,
  SlotTypography, load_presentation_template, markdown_to_edgeless_rich_blocks, materialize_custom_deck,
  materialize_deck_from_template, plan_apply_template,
};
pub use theme_projection::{
  RETHEMED_CACHE_CAPACITY, RethemedBundleCache, RethemedBundleCacheKey, get_cached_rethemed_bundle,
  insert_cached_rethemed_bundle, palette_from_theme_tokens, resolve_or_retheme_bundle_blocking,
  revision_is_theme_adaptive, shared_rethemed_bundle_cache, short_theme_digest,
};

/// Preflight ZIP archive safety check applied before passing `.pptx`/`.potx` bytes to `deckcraft-pptx`.
///
/// Guards against ZIP bombs, forged central-directory sizes, excessive entry counts, and path-length abuse
/// with a bounded single-deck OpenXML budget (256 MiB expanded, 50 MiB/entry, ratio ≤ 100, ≤ 4096 entries).
pub(crate) fn preflight_ooxml_zip(bytes: &[u8]) -> Result<(), myoxus_workspace_import::ArchiveError> {
  preflight_ooxml_zip_with_limits(bytes, None)
}

pub(crate) fn preflight_ooxml_zip_with_limits(
  bytes: &[u8],
  zip_limits: Option<crate::template_registry::bundle::TemplateBundleZipLimits>,
) -> Result<(), myoxus_workspace_import::ArchiveError> {
  let limits = match zip_limits {
    Some(z) => {
      let mut mapped = myoxus_workspace_import::ArchiveLimits::from(z);
      mapped.max_entries = mapped.max_entries.max(4096);
      mapped
    }
    None => myoxus_workspace_import::ArchiveLimits {
      max_entries: 4096,
      max_entry_bytes: 50 * 1024 * 1024,
      max_expanded_bytes: 256 * 1024 * 1024,
      max_compression_ratio: 100,
      max_path_bytes: 512,
    },
  };
  craft_odf::zip_guard::check(bytes, limits.max_entries as u64)
    .map_err(|error| myoxus_workspace_import::ArchiveError::Limit(error.to_string()))?;
  myoxus_workspace_import::open_inspected_zip(bytes, limits).map(|_| ())
}

#[cfg(test)]
mod tests {
  use std::io::Cursor;
  use std::sync::Arc;

  use deckcraft_color::{ColorTransform, Rgba, SchemeSlot};
  use deckcraft_geom::Xfrm;
  use deckcraft_model::anim::Animation;
  use deckcraft_model::chart::{Chart, ChartType};
  use deckcraft_model::style::{ColorRef, Fill, Gradient, GradientShape, GradientStop, Line, LineEnd, PictureFill};
  use deckcraft_model::text::{Action, Align, Bullet, Hyperlink, Paragraph, Run, RunKind, RunProps, Strike, TextBody};
  use deckcraft_model::{
    Geom, PhType, Placeholder, Presentation, Shape, ShapeId, ShapeKind, Slide, SlideId, Table, Transition,
  };
  use image::{ImageFormat, RgbaImage};
  use yjs::edgeless::{
    EdgelessRichBlock, EdgelessSlideElement, SlideTransition, SlideTransitionDirection, SlideTransitionType,
    read_edgeless_deck,
  };

  use super::*;

  fn make_rgba_png(w: u32, h: u32) -> Vec<u8> {
    let mut img = RgbaImage::new(w, h);
    for (x, y, px) in img.enumerate_pixels_mut() {
      let alpha = if x < w / 2 { 180 } else { 255 };
      *px = image::Rgba([(x % 255) as u8, (y % 255) as u8, 120, alpha]);
    }
    let mut out = Vec::new();
    img
      .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
      .expect("encode sample png");
    out
  }

  fn build_rich_test_pptx() -> Vec<u8> {
    let mut pres = Presentation::default();
    pres.props.title = "Quarterly Review Deck".into();

    let png_bytes = make_rgba_png(80, 60);
    let media_id = pres
      .add_media("diagram.png", "image/png", png_bytes)
      .expect("add sample media");

    let layout_id = pres.slides[0].layout;

    // Slide 1: Title, rich bullets, native table, rotated semi-transparent shape, connector + group, cropped alpha image.
    {
      let slide1 = Arc::make_mut(&mut pres.slides[0]);
      slide1.shapes.clear();
      slide1.notes = TextBody::from_text("Welcome everyone to Q4 review.");
      slide1.transition = Some(Transition {
        kind: "push".into(),
        option: "l".into(),
        duration_ms: 600,
        ..Default::default()
      });

      // Title placeholder
      slide1.shapes.push(Shape {
        id: ShapeId(10),
        name: "!!hero-title".into(),
        xfrm: Some(Xfrm::new(40.0, 24.0, 880.0, 64.0)),
        ph: Some(Placeholder {
          kind: PhType::Title,
          idx: 0,
          ..Default::default()
        }),
        text: Some(TextBody::from_text("Executive Summary")),
        ..Default::default()
      });

      // Rich bullet + numbered list text box
      let mut bullet_p1 = Paragraph {
        level: 0,
        runs: vec![
          Run::with(
            "Revenue ",
            RunProps {
              bold: Some(true),
              ..Default::default()
            },
          ),
          Run::with(
            "up 18%",
            RunProps {
              italic: Some(true),
              underline: Some("sng".into()),
              strike: Some(Strike::Single),
              link: Some(Hyperlink {
                action: Action::Url {
                  url: "https://myoxus.example/report".into(),
                },
                tooltip: String::new(),
                highlight_click: false,
                sound: None,
                stop_sound: false,
                zoom_return: None,
              }),
              ..Default::default()
            },
          ),
        ],
        ..Default::default()
      };
      bullet_p1.props.bullet = Some(Bullet::Char { char: "•".into() });
      bullet_p1.props.align = Some(Align::Left);

      let mut bullet_p2 = Paragraph {
        level: 1,
        runs: vec![Run::new("EMEA expansion")],
        ..Default::default()
      };
      bullet_p2.props.bullet = Some(Bullet::AutoNum {
        scheme: "arabicPeriod".into(),
        start_at: 1,
      });

      slide1.shapes.push(Shape {
        id: ShapeId(11),
        name: "Highlights".into(),
        xfrm: Some(Xfrm::new(40.0, 100.0, 400.0, 140.0)),
        text_box: true,
        fill: Some(Fill::None),
        text: Some(TextBody {
          paragraphs: vec![bullet_p1, bullet_p2],
          ..Default::default()
        }),
        ..Default::default()
      });

      // Native table with merged header cell and fill
      let mut tbl = Table::new(2, 2, 360.0, 36.0);
      tbl.first_row = true;
      tbl.band_row = true;
      if let Some(c00) = tbl.cell_mut(0, 0) {
        c00.text = TextBody::from_text("Metric");
        c00.fill = Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0x1E, 0x3A, 0x8A))));
        c00.grid_span = 2;
      }
      if let Some(c01) = tbl.cell_mut(0, 1) {
        c01.h_merge = true;
      }
      if let Some(c10) = tbl.cell_mut(1, 0) {
        c10.text = TextBody::from_text("ARR");
      }
      if let Some(c11) = tbl.cell_mut(1, 1) {
        c11.text = TextBody::from_text("4.2M");
      }
      slide1.shapes.push(Shape {
        id: ShapeId(12),
        name: "Metrics Table".into(),
        xfrm: Some(Xfrm::new(40.0, 260.0, 360.0, 120.0)),
        kind: ShapeKind::Table(tbl),
        ..Default::default()
      });

      // Rotated semi-transparent rounded shape
      let mut rot_xfrm = Xfrm::new(480.0, 100.0, 180.0, 90.0);
      rot_xfrm.rot = 15.0;
      slide1.shapes.push(Shape {
        id: ShapeId(13),
        name: "!!callout".into(),
        xfrm: Some(rot_xfrm),
        geom: Geom::Preset {
          name: "roundRect".into(),
          adj: vec![20_000.0],
        },
        fill: Some(Fill::solid(
          ColorRef::rgb(Rgba::rgb(0x25, 0x63, 0xEB)).with(ColorTransform::Alpha(50_000)),
        )),
        line: Some(Line::solid(ColorRef::rgb(Rgba::rgb(0x1E, 0x40, 0xAF)), 2.0)),
        text: Some(TextBody::from_text("Semi-transparent")),
        ..Default::default()
      });

      // Connector with arrowhead
      slide1.shapes.push(Shape {
        id: ShapeId(14),
        name: "Link Arrow".into(),
        xfrm: Some(Xfrm::new(660.0, 145.0, 100.0, 2.0)),
        kind: ShapeKind::Connector {
          start: Some((ShapeId(13), 0)),
          end: None,
        },
        geom: Geom::preset("straightConnector1"),
        line: Some(Line {
          fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0x0F, 0x17, 0x2A)))),
          width: Some(2.0),
          tail: Some(LineEnd {
            kind: "triangle".into(),
            w: "med".into(),
            len: "med".into(),
          }),
          ..Default::default()
        }),
        ..Default::default()
      });

      // Group containing a hexagon polygon shape + label
      let group_child_shape = Shape {
        id: ShapeId(16),
        name: "Hexagon".into(),
        xfrm: Some(Xfrm::new(0.0, 0.0, 100.0, 60.0)),
        geom: Geom::preset("hexagon"),
        fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0x10, 0xB9, 0x81)))),
        ..Default::default()
      };
      slide1.shapes.push(Shape {
        id: ShapeId(15),
        name: "Badge Group".into(),
        xfrm: Some(Xfrm::new(480.0, 220.0, 200.0, 120.0)),
        kind: ShapeKind::Group {
          children: vec![group_child_shape],
          child: Xfrm::new(0.0, 0.0, 100.0, 60.0),
        },
        ..Default::default()
      });

      // Cropped alpha-bearing picture (must bake crop to WebP)
      slide1.shapes.push(Shape {
        id: ShapeId(17),
        name: "Cropped Photo".into(),
        xfrm: Some(Xfrm::new(700.0, 220.0, 160.0, 120.0)),
        kind: ShapeKind::Picture {
          fill: PictureFill {
            media: media_id,
            crop: [0.1, 0.1, 0.2, 0.2],
            ..Default::default()
          },
        },
        descr: "Cropped diagram".into(),
        ..Default::default()
      });
    }

    // Slide 2: Hidden slide with Morph transition, Chart fallback, complex gradient shape fallback, and animation warning.
    let mut slide2 = Slide {
      id: SlideId(200),
      layout: layout_id,
      hidden: true,
      notes: TextBody::from_text("Backup slide for Q&A."),
      transition: Some(Transition {
        kind: "morph".into(),
        duration_ms: 900,
        ..Default::default()
      }),
      animations: vec![Animation {
        shape: ShapeId(21),
        effect: "fade".into(),
        duration_ms: 500,
        ..Default::default()
      }],
      ..Default::default()
    };

    slide2.shapes.push(Shape {
      id: ShapeId(21),
      name: "!!hero-title".into(),
      xfrm: Some(Xfrm::new(40.0, 24.0, 880.0, 64.0)),
      ph: Some(Placeholder {
        kind: PhType::Title,
        idx: 0,
        ..Default::default()
      }),
      text: Some(TextBody::from_text("Appendix Chart")),
      ..Default::default()
    });

    slide2.shapes.push(Shape {
      id: ShapeId(22),
      name: "Sales Chart".into(),
      xfrm: Some(Xfrm::new(60.0, 110.0, 420.0, 320.0)),
      kind: ShapeKind::Chart(Box::new(Chart::sample(ChartType::Bar))),
      ..Default::default()
    });

    slide2.shapes.push(Shape {
      id: ShapeId(23),
      name: "Gradient Wave".into(),
      xfrm: Some(Xfrm::new(520.0, 110.0, 360.0, 200.0)),
      fill: Some(Fill::Gradient(Gradient {
        stops: vec![
          GradientStop {
            pos: 0.0,
            color: ColorRef::scheme(SchemeSlot::Accent1),
          },
          GradientStop {
            pos: 1.0,
            color: ColorRef::scheme(SchemeSlot::Accent2),
          },
        ],
        shape: GradientShape::Linear {
          angle: 45.0,
          scaled: true,
        },
        flip: None,
        rotate_with_shape: true,
        tile: [0.0; 4],
      })),
      ..Default::default()
    });

    pres.slides.push(Arc::new(slide2));
    pres.fix_next_id();

    deckcraft_pptx::export(&pres).expect("export synthetic test pptx")
  }

  #[test]
  fn prepare_pptx_converts_multi_slide_deck_with_native_elements_and_webp_fallbacks() {
    let bytes = build_rich_test_pptx();
    let prepared = prepare_pptx(&bytes, "review.pptx", &[]).expect("prepare_pptx should succeed");

    assert_eq!(prepared.title(), "Quarterly Review Deck");
    assert_eq!(prepared.slide_count(), 2);

    let deck = read_edgeless_deck(prepared.snapshot()).expect("snapshot must decode cleanly");
    assert_eq!(deck.frames.len(), 2);

    let meta = deck.presentation_deck_meta.expect("deck meta must be present");
    assert_eq!(meta.aspect_ratio.as_deref(), Some("16:9"));
    assert_eq!(
      meta.slide_size.as_ref().map(|s| (s.width as i64, s.height as i64)),
      Some((960, 540))
    );

    // Slide 1 verification
    let f1 = &deck.frames[0];
    assert_eq!(f1.title, "Executive Summary");
    assert!(!f1.hidden);
    assert_eq!(f1.notes.as_deref(), Some("Welcome everyone to Q4 review."));
    assert_eq!(
      f1.transition,
      Some(SlideTransition {
        transition_type: SlideTransitionType::Push,
        duration_ms: 600,
        direction: Some(SlideTransitionDirection::Left),
      })
    );

    // Slide 2 positioned horizontally with gap
    let f2 = &deck.frames[1];
    assert_eq!(f2.title, "Appendix Chart");
    assert!(f2.hidden);
    assert_eq!(f2.notes.as_deref(), Some("Backup slide for Q&A."));
    assert!((f2.bound.x - (960.0 + SLIDE_FRAME_GAP_X)).abs() < 1e-6);
    assert_eq!(
      f2.transition,
      Some(SlideTransition {
        transition_type: SlideTransitionType::Morph,
        duration_ms: 900,
        direction: None,
      })
    );

    // Rich bullets + link + morphKey on slide 1
    assert!(
      f1.elements.iter().any(|el| matches!(
        el,
        EdgelessSlideElement::EdgelessText(t)
          if t.morph_key.as_deref() == Some("!!hero-title")
      )),
      "slide 1 must preserve !!hero-title morphKey"
    );

    let has_bullet_and_link = f1.elements.iter().any(|el| {
      let EdgelessSlideElement::EdgelessText(t) = el else {
        return false;
      };
      t.blocks.iter().any(|b| match b {
        EdgelessRichBlock::List {
          kind,
          segments,
          children,
          ..
        } => {
          kind == "bulleted"
            && segments
              .iter()
              .any(|s| s.link.as_deref() == Some("https://myoxus.example/report"))
            && children
              .iter()
              .any(|c| matches!(c, EdgelessRichBlock::List { kind, .. } if kind == "numbered"))
        }
        _ => false,
      })
    });
    assert!(
      has_bullet_and_link,
      "rich nested bullet/numbered lists and link must survive"
    );

    // Native table inside edgeless-text on slide 1
    let has_table = f1.elements.iter().any(|el| {
      let EdgelessSlideElement::EdgelessText(t) = el else {
        return false;
      };
      t.blocks.iter().any(|b| match b {
        EdgelessRichBlock::Table(tbl) => {
          tbl.header_rows == Some(1)
            && tbl.rows.len() == 2
            && tbl.rows[0][0].colspan == Some(2)
            && tbl.rows[0][0].background_color.as_deref() == Some("#1e3a8a")
        }
        _ => false,
      })
    });
    assert!(has_table, "native table must be placed inside myoxus:edgeless-text");

    // Rotated semi-transparent shape on slide 1 encodes fill alpha in #RRGGBBAA so
    // stroke and shape text remain crisp at opacity 1.0.
    let has_semi_transparent_shape = f1.elements.iter().any(|el| match el {
      EdgelessSlideElement::Shape(s) => {
        s.morph_key.as_deref() == Some("!!callout")
          && (s.rotate - 15.0).abs() < 0.5
          && (s.opacity - 1.0).abs() < 0.01
          && s.fill_color.eq_ignore_ascii_case("#2563eb80")
          && s.stroke_color.eq_ignore_ascii_case("#1e40af")
          && s.radius > 0.1
      }
      _ => false,
    });
    assert!(
      has_semi_transparent_shape,
      "rotated semi-transparent shape must survive with #RRGGBBAA fill alpha and opaque text"
    );

    // Connector and Group with hexagon contour on slide 1
    assert!(
      f1.elements
        .iter()
        .any(|el| matches!(el, EdgelessSlideElement::Connector(c) if c.rear_endpoint_style == "Triangle")),
      "connector with triangle head must survive"
    );
    assert!(
      f1.elements
        .iter()
        .any(|el| matches!(el, EdgelessSlideElement::Group(g) if g.child_ids.len() == 1)),
      "group container must wrap its transformed children"
    );
    assert!(
      f1.elements
        .iter()
        .any(|el| matches!(el, EdgelessSlideElement::Shape(s) if s.contour.len() == 6)),
      "hexagon polygon preset must map to 6-point normalized contour"
    );

    // Cropped alpha image encoded as WebP
    let cropped_img_source = f1.elements.iter().find_map(|el| match el {
      EdgelessSlideElement::Image(img) if img.caption == "Cropped diagram" => Some(img.source_id.clone()),
      _ => None,
    });
    let cropped_key = cropped_img_source.expect("cropped image must be present");
    assert!(
      cropped_key.ends_with(".webp"),
      "alpha-bearing cropped image must be encoded as WebP, got {cropped_key}"
    );
    let cropped_asset = prepared
      .assets()
      .iter()
      .find(|a| a.key == cropped_key)
      .expect("cropped asset bytes must be registered");
    assert_eq!(cropped_asset.mime, "image/webp");
    assert_eq!(&cropped_asset.bytes[0..4], b"RIFF");
    assert_eq!(&cropped_asset.bytes[8..12], b"WEBP");

    // Slide 2: Chart + gradient complex shape rasterized via vello_cpu into WebP images
    let f2_images: Vec<_> = f2
      .elements
      .iter()
      .filter_map(|el| match el {
        EdgelessSlideElement::Image(img) => Some(img),
        _ => None,
      })
      .collect();
    assert_eq!(
      f2_images.len(),
      2,
      "slide 2 must contain chart + gradient WebP fallbacks"
    );
    for img in f2_images {
      assert!(img.source_id.ends_with(".webp"));
      let asset = prepared
        .assets()
        .iter()
        .find(|a| a.key == img.source_id)
        .expect("fallback asset must exist");
      assert_eq!(asset.mime, "image/webp");
      assert_eq!(&asset.bytes[0..4], b"RIFF");
      assert_eq!(&asset.bytes[8..12], b"WEBP");
    }

    // ConversionWarning codes
    let warning_count = |code: &str| {
      prepared
        .warnings
        .iter()
        .find(|w| w.code == code)
        .map(|w| w.count)
        .unwrap_or(0)
    };
    assert_eq!(warning_count("chart_rendered_as_image"), 1);
    assert_eq!(warning_count("complex_shape_rendered_as_image"), 1);
    assert_eq!(warning_count("element_animations_omitted"), 1);
  }

  #[test]
  fn prepare_pptx_rejects_invalid_empty_and_oversized_inputs() {
    assert!(matches!(
      prepare_pptx(&[], "empty.pptx", &[]),
      Err(PptxImportError::Invalid)
    ));
    assert!(matches!(
      prepare_pptx(b"not a zip archive", "corrupt.pptx", &[]),
      Err(PptxImportError::Invalid)
    ));

    // Deck with zero slides
    let mut empty_pres = Presentation::default();
    empty_pres.slides.clear();
    let empty_bytes = deckcraft_pptx::export(&empty_pres).expect("export zero-slide deck");
    assert!(matches!(
      prepare_pptx(&empty_bytes, "noslides.pptx", &[]),
      Err(PptxImportError::Empty)
    ));

    // Reject slide count above MAX_IMPORT_SLIDES
    let mut huge_pres = Presentation::default();
    let template_slide = huge_pres.slides[0].clone();
    while huge_pres.slides.len() <= MAX_IMPORT_SLIDES {
      let mut clone = (*template_slide).clone();
      clone.id = SlideId(huge_pres.alloc_id().expect("alloc slide id"));
      huge_pres.slides.push(Arc::new(clone));
    }
    let huge_bytes = deckcraft_pptx::export(&huge_pres).expect("export oversized slide deck");
    assert!(matches!(
      prepare_pptx(&huge_bytes, "too-many-slides.pptx", &[]),
      Err(PptxImportError::TooLarge)
    ));
  }

  #[test]
  fn attached_connectors_use_relative_endpoints_and_mixed_blocks_and_cover_slugs_are_safe() {
    // 1. Attached connector roundtrip: connector declared BEFORE target shapes must attach with [0..1] relative endpoints
    // and export back with non-zero span (not collapsed to [0..1] world points).
    let mut pres = Presentation::default();
    let slide = Arc::make_mut(&mut pres.slides[0]);
    slide.shapes.clear();
    slide.shapes.push(Shape {
      id: ShapeId(100),
      name: "Link".into(),
      xfrm: Some(Xfrm::new(220.0, 150.0, 200.0, 40.0)),
      kind: ShapeKind::Connector {
        start: Some((ShapeId(101), 0)),
        end: Some((ShapeId(102), 0)),
      },
      geom: Geom::preset("straightConnector1"),
      line: Some(Line::solid(ColorRef::rgb(Rgba::rgb(0x11, 0x18, 0x27)), 2.0)),
      ..Default::default()
    });
    slide.shapes.push(Shape {
      id: ShapeId(101),
      name: "BoxA".into(),
      xfrm: Some(Xfrm::new(80.0, 110.0, 140.0, 80.0)),
      fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0x25, 0x63, 0xEB)))),
      ..Default::default()
    });
    slide.shapes.push(Shape {
      id: ShapeId(102),
      name: "BoxB".into(),
      xfrm: Some(Xfrm::new(420.0, 150.0, 140.0, 80.0)),
      fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0x0F, 0x17, 0x2A)))),
      ..Default::default()
    });

    let bytes = deckcraft_pptx::export(&pres).expect("export connector deck");
    let imported = prepare_pptx(&bytes, "connectors.pptx", &[]).expect("import connector deck");
    let deck = read_edgeless_deck(imported.snapshot()).expect("read imported deck");
    let conn = deck.frames[0]
      .elements
      .iter()
      .find_map(|el| match el {
        EdgelessSlideElement::Connector(c) => Some(c),
        _ => None,
      })
      .expect("connector must be present");
    assert!(
      conn.source.id.is_some(),
      "connector source must resolve even when declared first"
    );
    assert!(
      conn.target.id.is_some(),
      "connector target must resolve even when declared first"
    );
    let sp = conn.source.position.expect("relative source position");
    let tp = conn.target.position.expect("relative target position");
    assert!((0.0..=1.0).contains(&sp[0]) && (0.0..=1.0).contains(&sp[1]));
    assert!((0.0..=1.0).contains(&tp[0]) && (0.0..=1.0).contains(&tp[1]));

    let exported = encode_export(
      &CapturedPptx {
        title: "Connectors".into(),
        deck,
      },
      &std::collections::BTreeMap::new(),
      &PptxExportFonts::default(),
      None,
    )
    .expect("re-export connectors");
    let reparsed = deckcraft_pptx::import(&exported.bytes).expect("reparse exported connectors");
    let exported_conn = reparsed.slides[0]
      .shapes
      .iter()
      .find(|s| matches!(s.kind, ShapeKind::Connector { .. }))
      .expect("connector present after re-export");
    let conn_xfrm = exported_conn.xfrm.expect("connector xfrm");
    assert!(
      conn_xfrm.w >= 150.0,
      "exported connector width must preserve slide span, got {}",
      conn_xfrm.w
    );

    // 2. Mixed text + table in EdgelessText must separate vertically and overlapping table spans must not corrupt merges;
    // Note tables must emit `note_table_flattened`.
    let mut builder = yjs::edgeless::EdgelessDocumentBuilder::new("Mixed Blocks");
    let fid = builder.add_frame(yjs::edgeless::EdgelessFrameSpec {
      title: "Slide 1".into(),
      bound: yjs::edgeless::EdgelessBound::new(0.0, 0.0, 960.0, 540.0),
      ..Default::default()
    });
    builder.add_edgeless_text(
      Some(&fid),
      yjs::edgeless::EdgelessTextSpec {
        bound: yjs::edgeless::EdgelessBound::new(40.0, 40.0, 600.0, 320.0),
        blocks: vec![
          EdgelessRichBlock::Paragraph {
            kind: "h2".into(),
            segments: vec![yjs::YjsTextSegment::plain("Summary")],
            text_align: None,
          },
          EdgelessRichBlock::Table(yjs::edgeless::EdgelessTableSpec {
            rows: vec![
              vec![
                yjs::edgeless::EdgelessTableCellSpec {
                  segments: vec![yjs::YjsTextSegment::plain("A")],
                  colspan: Some(2),
                  rowspan: Some(2),
                  ..Default::default()
                },
                yjs::edgeless::EdgelessTableCellSpec {
                  segments: vec![yjs::YjsTextSegment::plain("B")],
                  colspan: Some(2),
                  ..Default::default()
                },
                yjs::edgeless::EdgelessTableCellSpec {
                  segments: vec![yjs::YjsTextSegment::plain("C")],
                  ..Default::default()
                },
              ],
              vec![
                yjs::edgeless::EdgelessTableCellSpec {
                  segments: vec![yjs::YjsTextSegment::plain("D")],
                  ..Default::default()
                },
                yjs::edgeless::EdgelessTableCellSpec {
                  segments: vec![yjs::YjsTextSegment::plain("E")],
                  ..Default::default()
                },
                yjs::edgeless::EdgelessTableCellSpec {
                  segments: vec![yjs::YjsTextSegment::plain("F")],
                  ..Default::default()
                },
              ],
            ],
            ..Default::default()
          }),
        ],
        ..Default::default()
      },
    );
    let mut mixed_deck = read_edgeless_deck(&builder.encode_update_v1()).expect("read mixed deck");
    mixed_deck.frames[0]
      .elements
      .push(EdgelessSlideElement::Note(yjs::edgeless::EdgelessNoteElement {
        id: "note-with-table".into(),
        index: "a9".into(),
        bound: yjs::edgeless::EdgelessBound::new(680.0, 40.0, 240.0, 180.0),
        background: "#ffffff".into(),
        blocks: vec![EdgelessRichBlock::Table(yjs::edgeless::EdgelessTableSpec {
          rows: vec![vec![
            yjs::edgeless::EdgelessTableCellSpec {
              segments: vec![yjs::YjsTextSegment::plain("Key")],
              ..Default::default()
            },
            yjs::edgeless::EdgelessTableCellSpec {
              segments: vec![yjs::YjsTextSegment::plain("Value")],
              ..Default::default()
            },
          ]],
          ..Default::default()
        })],
        locked_by_self: false,
        deck_role: None,
        morph_key: None,
      }));
    let mixed_out = encode_export(
      &CapturedPptx {
        title: "Mixed".into(),
        deck: mixed_deck,
      },
      &std::collections::BTreeMap::new(),
      &PptxExportFonts::default(),
      None,
    )
    .expect("export mixed deck");
    assert!(
      mixed_out.warnings.iter().any(|w| w.code == "note_table_flattened"),
      "note table must emit note_table_flattened warning"
    );
    let mixed_reparsed = deckcraft_pptx::import(&mixed_out.bytes).expect("reparse mixed deck");
    let text_y = mixed_reparsed.slides[0]
      .shapes
      .iter()
      .find(|s| s.text_box)
      .and_then(|s| s.xfrm)
      .map(|x| x.y)
      .expect("text box present");
    let table_y = mixed_reparsed.slides[0]
      .shapes
      .iter()
      .find(|s| matches!(s.kind, ShapeKind::Table(_)))
      .and_then(|s| s.xfrm)
      .map(|x| x.y)
      .expect("table present");
    assert!(
      table_y > text_y + 20.0,
      "table must be positioned below text box (text_y={text_y}, table_y={table_y})"
    );

    // 3. Layout named "Cover" must reserve "cover" and receive "cover-2" so previews/cover.webp never collides.
    let mut cover_master = deckcraft_model::Master::default();
    cover_master.layouts.push(deckcraft_model::Layout {
      id: deckcraft_model::LayoutId(99),
      name: "Cover".into(),
      kind: deckcraft_model::LayoutType::Custom,
      ..Default::default()
    });
    let slugs = crate::pptx::import::master_layout_slugs(&cover_master);
    assert!(
      slugs.iter().all(|(_, slug)| slug != "cover"),
      "master_layout_slugs must reserve 'cover': {slugs:?}"
    );
    assert!(slugs.iter().any(|(_, slug)| slug == "cover-2"));
  }

  #[test]
  fn export_deduplicates_group_dag_and_preserves_tables_nested_in_lists() {
    use yjs::edgeless::{
      EdgelessBound, EdgelessDocumentBuilder, EdgelessFrameSpec, EdgelessGroupElement, EdgelessRichBlock,
      EdgelessShapeElement, EdgelessSlideElement, EdgelessTableCellSpec, EdgelessTableSpec, EdgelessTextSpec,
      read_edgeless_deck,
    };

    let mut builder = EdgelessDocumentBuilder::new("DAG and Nested Table");
    let fid = builder.add_frame(EdgelessFrameSpec {
      title: "Slide 1".into(),
      bound: EdgelessBound::new(0.0, 0.0, 960.0, 540.0),
      background: "#ffffff".into(),
      ..Default::default()
    });
    builder.add_edgeless_text(
      Some(&fid),
      EdgelessTextSpec {
        bound: EdgelessBound::new(40.0, 40.0, 500.0, 320.0),
        blocks: vec![EdgelessRichBlock::List {
          kind: "bulleted".into(),
          segments: vec![yjs::YjsTextSegment::plain("Parent bullet")],
          checked: false,
          order: None,
          bullet_style: Some("disc".into()),
          children: vec![EdgelessRichBlock::Table(EdgelessTableSpec {
            rows: vec![vec![
              EdgelessTableCellSpec {
                segments: vec![yjs::YjsTextSegment::plain("NestedA")],
                ..Default::default()
              },
              EdgelessTableCellSpec {
                segments: vec![yjs::YjsTextSegment::plain("NestedB")],
                ..Default::default()
              },
            ]],
            ..Default::default()
          })],
        }],
        ..Default::default()
      },
    );

    let mut deck = read_edgeless_deck(&builder.encode_update_v1()).expect("read deck");
    // Construct a diamond group DAG referencing the same leaf shape twice across two groups.
    deck.frames[0]
      .elements
      .push(EdgelessSlideElement::Shape(EdgelessShapeElement {
        id: "leaf-shared".into(),
        index: "a1".into(),
        bound: EdgelessBound::new(600.0, 40.0, 120.0, 80.0),
        shape_type: "rect".into(),
        shape_style: "General".into(),
        filled: true,
        fill_color: "#2563eb".into(),
        stroke_color: "#1e40af".into(),
        stroke_width: 1.0,
        stroke_style: "solid".into(),
        radius: 0.0,
        rotate: 0.0,
        roughness: 1.4,
        opacity: 1.0,
        contour: Vec::new(),
        text: Some("Shared".into()),
        color: "#ffffff".into(),
        font_family: "myoxus:font:sans".into(),
        font_size: 16.0,
        font_weight: "400".into(),
        font_style: "normal".into(),
        text_align: "center".into(),
        text_vertical_align: "center".into(),
        locked_by_self: false,
        deck_role: None,
        morph_key: None,
      }));
    deck.frames[0]
      .elements
      .push(EdgelessSlideElement::Group(EdgelessGroupElement {
        id: "grp-a".into(),
        index: "a2".into(),
        bound: EdgelessBound::new(600.0, 40.0, 120.0, 80.0),
        title: "Group A".into(),
        child_ids: vec!["leaf-shared".into()],
        locked_by_self: false,
        deck_role: None,
        morph_key: None,
      }));
    deck.frames[0]
      .elements
      .push(EdgelessSlideElement::Group(EdgelessGroupElement {
        id: "grp-b".into(),
        index: "a3".into(),
        bound: EdgelessBound::new(600.0, 40.0, 120.0, 80.0),
        title: "Group B".into(),
        child_ids: vec!["leaf-shared".into()],
        locked_by_self: false,
        deck_role: None,
        morph_key: None,
      }));

    let exported = encode_export(
      &CapturedPptx {
        title: "DAG and Nested Table".into(),
        deck,
      },
      &std::collections::BTreeMap::new(),
      &PptxExportFonts::default(),
      None,
    )
    .expect("export DAG + nested table");
    let reparsed = deckcraft_pptx::import(&exported.bytes).expect("reparse exported pptx");
    assert!(
      reparsed.slides[0]
        .shapes
        .iter()
        .any(|s| matches!(s.kind, ShapeKind::Table(_))),
      "table nested under list children must be exported as native PPTX table"
    );
    // Shared leaf shape must appear only once across all groups (deduplicated DAG).
    let leaf_count = reparsed.slides[0]
      .shapes
      .iter()
      .filter_map(|s| match &s.kind {
        ShapeKind::Group { children, .. } => Some(children.len()),
        _ => None,
      })
      .sum::<usize>();
    assert_eq!(leaf_count, 1, "DAG-shared child shape must be emitted only once");
  }

  #[test]
  fn group_import_honors_nonzero_child_space_offset_and_roundtrips() {
    let mut pres = Presentation::default();
    let slide = Arc::make_mut(&mut pres.slides[0]);
    slide.shapes.clear();
    let child = Shape {
      id: ShapeId(41),
      name: "Offset Child".into(),
      xfrm: Some(Xfrm::new(320.0, 120.0, 80.0, 40.0)),
      geom: Geom::preset("rect"),
      fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0x25, 0x63, 0xEB)))),
      ..Default::default()
    };
    slide.shapes.push(Shape {
      id: ShapeId(40),
      name: "Offset Group".into(),
      xfrm: Some(Xfrm::new(300.0, 100.0, 200.0, 120.0)),
      kind: ShapeKind::Group {
        children: vec![child],
        // PowerPoint default: `chOff == off` (non-zero x/y)
        child: Xfrm::new(300.0, 100.0, 200.0, 120.0),
      },
      ..Default::default()
    });
    pres.fix_next_id();
    let pptx_bytes = deckcraft_pptx::export(&pres).expect("encode offset group pptx");

    let prepared = prepare_pptx(&pptx_bytes, "offset-group.pptx", &[]).expect("import offset group pptx");
    let deck = read_edgeless_deck(prepared.snapshot()).expect("read imported deck");
    let shape = deck.frames[0]
      .elements
      .iter()
      .find_map(|el| match el {
        EdgelessSlideElement::Shape(s) => Some(s),
        _ => None,
      })
      .expect("imported child shape present");
    assert!(
      (shape.bound.x - 320.0).abs() < 1.0
        && (shape.bound.y - 120.0).abs() < 1.0
        && (shape.bound.w - 80.0).abs() < 1.0
        && (shape.bound.h - 40.0).abs() < 1.0,
      "expected child bound near (320, 120, 80, 40), got {:?}",
      shape.bound
    );

    // Export → re-import roundtrip must keep the grouped child at the same coordinates.
    let exported = encode_export(
      &CapturedPptx {
        title: "Offset Group".into(),
        deck,
      },
      &std::collections::BTreeMap::new(),
      &PptxExportFonts::default(),
      None,
    )
    .expect("re-export offset group");
    let reimported = prepare_pptx(&exported.bytes, "roundtrip.pptx", &[]).expect("re-import offset group");
    let rt_deck = read_edgeless_deck(reimported.snapshot()).expect("read roundtripped deck");
    let rt_shape = rt_deck.frames[0]
      .elements
      .iter()
      .find_map(|el| match el {
        EdgelessSlideElement::Shape(s) => Some(s),
        _ => None,
      })
      .expect("roundtripped child shape present");
    assert!(
      (rt_shape.bound.x - 320.0).abs() < 2.0 && (rt_shape.bound.y - 120.0).abs() < 2.0,
      "expected roundtripped child near (320, 120), got {:?}",
      rt_shape.bound
    );
  }

  #[test]
  fn export_rejects_excessive_deck_wide_table_cells() {
    use yjs::edgeless::{
      EdgelessBound, EdgelessDeckSnapshot, EdgelessFrameSnapshot, EdgelessTableCellSpec, EdgelessTableSpec,
      EdgelessTextElement,
    };
    let big_table = EdgelessTableSpec {
      rows: vec![vec![EdgelessTableCellSpec::default(); 50]; 500], // 25,000 cells each
      ..Default::default()
    };
    let elements: Vec<EdgelessSlideElement> = (0..5)
      .map(|i| {
        EdgelessSlideElement::EdgelessText(EdgelessTextElement {
          id: format!("etxt-{i}"),
          index: format!("a{i}"),
          bound: EdgelessBound::new(20.0, 20.0, 800.0, 400.0),
          blocks: vec![EdgelessRichBlock::Table(big_table.clone())],
          color: "#111827".into(),
          font_family: "myoxus:font:sans".into(),
          font_style: "normal".into(),
          font_weight: "400".into(),
          text_align: "left".into(),
          has_max_width: false,
          scale: 1.0,
          rotate: 0.0,
          locked_by_self: false,
          deck_role: None,
          morph_key: None,
        })
      })
      .collect();
    let deck = EdgelessDeckSnapshot {
      page_title: "Huge Tables".into(),
      surface_id: Some("surf-1".into()),
      presentation_deck_meta: None,
      frames: vec![EdgelessFrameSnapshot {
        id: "frm-1".into(),
        title: "Slide 1".into(),
        bound: EdgelessBound::new(0.0, 0.0, 960.0, 540.0),
        index: "a0".into(),
        presentation_index: Some("a0".into()),
        background: "#ffffff".into(),
        notes: None,
        hidden: false,
        slide_layout: None,
        transition: None,
        locked_by_self: false,
        deck_role: None,
        morph_key: None,
        explicit_child_ids: vec![],
        elements,
      }],
      unframed_elements: vec![],
    };
    let err = encode_export(
      &CapturedPptx {
        title: "Huge Tables".into(),
        deck,
      },
      &std::collections::BTreeMap::new(),
      &PptxExportFonts::default(),
      None,
    )
    .expect_err("5 x 25,000 cells exceeds deck-wide 100,000 cell cap");
    assert!(matches!(err, PptxExportError::TooLarge));
  }

  #[test]
  fn group_import_scales_rotated_child_along_group_axes() {
    let mut pres = Presentation::default();
    let slide = Arc::make_mut(&mut pres.slides[0]);
    slide.shapes.clear();
    let rotated_child = Shape {
      id: ShapeId(51),
      name: "Rotated 90".into(),
      xfrm: Some(Xfrm {
        x: 50.0,
        y: 50.0,
        w: 100.0,
        h: 40.0,
        rot: 90.0,
        ..Default::default()
      }),
      geom: Geom::preset("rect"),
      fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0x10, 0xB9, 0x81)))),
      ..Default::default()
    };
    slide.shapes.push(Shape {
      id: ShapeId(50),
      name: "Stretched Group".into(),
      xfrm: Some(Xfrm::new(0.0, 0.0, 400.0, 200.0)),
      kind: ShapeKind::Group {
        children: vec![rotated_child],
        // Non-uniform 2x horizontal scaling (sx = 2, sy = 1)
        child: Xfrm::new(0.0, 0.0, 200.0, 200.0),
      },
      ..Default::default()
    });
    pres.fix_next_id();
    let pptx_bytes = deckcraft_pptx::export(&pres).expect("encode stretched group pptx");

    let prepared = prepare_pptx(&pptx_bytes, "stretched.pptx", &[]).expect("import stretched group");
    let deck = read_edgeless_deck(prepared.snapshot()).expect("read imported deck");
    let shape = deck.frames[0]
      .elements
      .iter()
      .find_map(|el| match el {
        EdgelessSlideElement::Shape(s) => Some(s),
        _ => None,
      })
      .expect("imported rotated shape present");
    // Exact affine composition yields w=100, h=80, center=(200, 70) -> x=150, y=30, rot=90°.
    assert!(
      (shape.bound.x - 150.0).abs() < 1.0
        && (shape.bound.y - 30.0).abs() < 1.0
        && (shape.bound.w - 100.0).abs() < 1.0
        && (shape.bound.h - 80.0).abs() < 1.0
        && (shape.rotate - 90.0).abs() < 1.0,
      "expected (150, 30, 100, 80, rot=90), got bound={:?} rot={}",
      shape.bound,
      shape.rotate
    );
  }

  #[test]
  fn import_preserves_sheared_connector_endpoints_nested_cancelling_rotations_and_connector_aabb() {
    let mut pres = Presentation::default();
    let slide = Arc::make_mut(&mut pres.slides[0]);
    slide.shapes.clear();

    // 1. Connector rotated 45° inside a 2x-horizontally-scaled group (creates shear):
    // Local box: x=10, y=10, w=100, h=0, rot=45° -> local center=(60, 10).
    // Local p0 = center + rot45(-50, 0) = (60 - 35.3553, 10 - 35.3553) = (24.6447, -25.3553)
    // Local p1 = center + rot45(+50, 0) = (60 + 35.3553, 10 + 35.3553) = (95.3553, 45.3553)
    // Under outer group scale (sx=2, sy=1) with chOff=(0,0), off=(0,0):
    // World p0 = (49.2893, -25.3553), World p1 = (190.7107, 45.3553).
    // Note: dropping shear would place the rotated connector at a wrong tilt/endpoints.
    let sheared_conn = Shape {
      id: ShapeId(61),
      name: "Sheared Connector".into(),
      xfrm: Some(Xfrm {
        x: 10.0,
        y: 10.0,
        w: 100.0,
        h: 0.0,
        rot: 45.0,
        ..Default::default()
      }),
      geom: Geom::preset("straightConnector1"),
      line: Some(deckcraft_model::style::Line {
        fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0x11, 0x18, 0x27)))),
        width: Some(2.0),
        ..Default::default()
      }),
      kind: ShapeKind::Connector { start: None, end: None },
      ..Default::default()
    };

    // 2. Nested group (+45°) inside non-uniformly scaled outer group (sx=2, sy=1)
    // containing a child rotated -45° so inner and outer rotations cancel cleanly!
    // Inner group: off=(0, 100, 100, 100), rot=45°, ch=(0, 0, 100, 100).
    // Child inside inner group: (25, 25, 50, 50), rot=-45° (centered at inner (50, 50) -> slide (100, 150)).
    // Exact combined affine scales only x by 2 around center (100, 150) -> upright rect (50, 125, 100, 50, rot=0°).
    let cancelling_child = Shape {
      id: ShapeId(63),
      name: "Cancelling Rect".into(),
      xfrm: Some(Xfrm {
        x: 25.0,
        y: 25.0,
        w: 50.0,
        h: 50.0,
        rot: 315.0,
        ..Default::default()
      }),
      geom: Geom::preset("rect"),
      fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0x25, 0x63, 0xEB)))),
      ..Default::default()
    };
    let inner_group = Shape {
      id: ShapeId(62),
      name: "Inner Rotated Group".into(),
      xfrm: Some(Xfrm {
        x: 0.0,
        y: 100.0,
        w: 100.0,
        h: 100.0,
        rot: 45.0,
        ..Default::default()
      }),
      kind: ShapeKind::Group {
        children: vec![cancelling_child],
        child: Xfrm::new(0.0, 0.0, 100.0, 100.0),
      },
      ..Default::default()
    };

    slide.shapes.push(Shape {
      id: ShapeId(60),
      name: "Outer Scaled Group".into(),
      xfrm: Some(Xfrm::new(0.0, 0.0, 400.0, 200.0)),
      kind: ShapeKind::Group {
        children: vec![sheared_conn, inner_group],
        child: Xfrm::new(0.0, 0.0, 200.0, 200.0),
      },
      ..Default::default()
    });
    pres.fix_next_id();
    let pptx_bytes = deckcraft_pptx::export(&pres).expect("encode nested affine pptx");

    let prepared = prepare_pptx(&pptx_bytes, "nested-affine.pptx", &[]).expect("import nested affine pptx");
    let deck = read_edgeless_deck(prepared.snapshot()).expect("read imported deck");

    let conn = deck.frames[0]
      .elements
      .iter()
      .find_map(|el| match el {
        EdgelessSlideElement::Connector(c) => Some(c),
        _ => None,
      })
      .expect("imported sheared connector present");
    let p0 = conn.source.position.expect("connector start position");
    let p1 = conn.target.position.expect("connector end position");
    let expected_x0 = 2.0 * (60.0 - 50.0 * std::f64::consts::FRAC_1_SQRT_2);
    let expected_y0 = 10.0 - 50.0 * std::f64::consts::FRAC_1_SQRT_2;
    let expected_x1 = 2.0 * (60.0 + 50.0 * std::f64::consts::FRAC_1_SQRT_2);
    let expected_y1 = 10.0 + 50.0 * std::f64::consts::FRAC_1_SQRT_2;
    assert!(
      (p0[0] - expected_x0).abs() < 1.0
        && (p0[1] - expected_y0).abs() < 1.0
        && (p1[0] - expected_x1).abs() < 1.0
        && (p1[1] - expected_y1).abs() < 1.0,
      "expected sheared endpoints ({expected_x0:.2},{expected_y0:.2})->({expected_x1:.2},{expected_y1:.2}), got {p0:?}->{p1:?}"
    );
    // Persisted connector bound must equal the transformed endpoints' AABB, not the unrotated xfrm box.
    assert!(
      (conn.bound.x - expected_x0.min(expected_x1)).abs() < 1.0
        && (conn.bound.y - expected_y0.min(expected_y1)).abs() < 1.0
        && (conn.bound.w - (expected_x1 - expected_x0).abs()).abs() < 1.0
        && (conn.bound.h - (expected_y1 - expected_y0).abs()).abs() < 1.0,
      "expected connector AABB bound near endpoints, got {:?}",
      conn.bound
    );

    let rect = deck.frames[0]
      .elements
      .iter()
      .find_map(|el| match el {
        EdgelessSlideElement::Shape(s) => Some(s),
        _ => None,
      })
      .expect("imported nested rect present");
    assert!(
      (rect.bound.x - 50.0).abs() < 1.0
        && (rect.bound.y - 125.0).abs() < 1.0
        && (rect.bound.w - 100.0).abs() < 1.0
        && (rect.bound.h - 50.0).abs() < 1.0
        && (rect.rotate.min(360.0 - rect.rotate)) < 1.0,
      "expected cancelling nested rotation rect (50, 125, 100, 50, rot=0), got bound={:?} rot={}",
      rect.bound,
      rect.rotate
    );
  }

  #[test]
  fn export_resolves_connector_attached_to_group_with_exact_flip_direction() {
    use yjs::edgeless::{
      EdgelessBound, EdgelessConnectorEndpoint, EdgelessConnectorSpec, EdgelessDocumentBuilder, EdgelessFrameSpec,
      EdgelessGroupSpec, EdgelessShapeSpec, read_edgeless_deck,
    };

    let mut builder = EdgelessDocumentBuilder::new("Group Connector Export");
    let fid = builder.add_frame(EdgelessFrameSpec {
      title: "Slide 1".into(),
      bound: EdgelessBound::new(0.0, 0.0, 960.0, 540.0),
      background: "#ffffff".into(),
      ..Default::default()
    });
    // Left target shape at x=[100..200], y=[200..260]
    let left_shape = builder.add_shape(
      Some(&fid),
      EdgelessShapeSpec {
        bound: EdgelessBound::new(100.0, 200.0, 100.0, 60.0),
        shape_type: "rect".into(),
        filled: true,
        fill_color: "#2563eb".into(),
        ..Default::default()
      },
    );
    // Right group at x=[600..760], y=[200..260]
    let right_child = builder.add_shape(
      None,
      EdgelessShapeSpec {
        bound: EdgelessBound::new(600.0, 200.0, 160.0, 60.0),
        shape_type: "rect".into(),
        filled: true,
        fill_color: "#10b981".into(),
        ..Default::default()
      },
    );
    let right_group = builder.add_group(
      Some(&fid),
      EdgelessGroupSpec {
        title: "Right Group".into(),
        child_ids: vec![right_child],
        ..Default::default()
      },
    );
    // Right-to-left connector from right_group's left edge (600, 230) to left_shape's right edge (200, 230).
    builder.add_connector(
      Some(&fid),
      EdgelessConnectorSpec {
        bound: EdgelessBound::new(200.0, 230.0, 400.0, 1.0),
        rear_endpoint_style: "Arrow".into(),
        source: EdgelessConnectorEndpoint {
          id: Some(right_group),
          position: Some([0.0, 0.5]),
        },
        target: EdgelessConnectorEndpoint {
          id: Some(left_shape),
          position: Some([1.0, 0.5]),
        },
        ..Default::default()
      },
    );

    let deck = read_edgeless_deck(&builder.encode_update_v1()).expect("read deck");
    let exported = encode_export(
      &CapturedPptx {
        title: "Group Connector Export".into(),
        deck,
      },
      &std::collections::BTreeMap::new(),
      &PptxExportFonts::default(),
      None,
    )
    .expect("export group connector");
    let reparsed = deckcraft_pptx::import(&exported.bytes).expect("reparse pptx");
    let conn_shape = reparsed.slides[0]
      .shapes
      .iter()
      .find(|s| matches!(s.kind, ShapeKind::Connector { .. }))
      .expect("exported connector present");
    let xfrm = conn_shape.xfrm.expect("connector xfrm");
    assert!(
      xfrm.flip_h,
      "right-to-left connector from Group to Shape must set flip_h = true, got {xfrm:?}"
    );
    assert!(
      (xfrm.x - 200.0).abs() < 2.0 && (xfrm.w - 400.0).abs() < 2.0,
      "expected connector span x=200 w=400, got {xfrm:?}"
    );
  }

  #[test]
  fn render_shape_isolates_thread_local_background_across_presentations() {
    use deckcraft_model::Background;
    use deckcraft_model::resolve::Owner;

    // 1. Render Tenant A's slide with a vivid red background to populate the thread-local Renderer.
    let mut pres_a = Presentation::default();
    Arc::make_mut(&mut pres_a.slides[0]).background = Some(Background::Fill {
      fill: Fill::solid(ColorRef::rgb(Rgba::rgb(0xFF, 0x00, 0x00))),
    });
    let _ = raster::render_slide_webp(&pres_a, 0, 0.25, false).expect("render tenant A slide");

    // 2. Render Tenant B's standalone shape with `Fill::Background` (`useBgFill="1"`) on a blue slide.
    let mut pres_b = Presentation::default();
    let slide_b = Arc::make_mut(&mut pres_b.slides[0]);
    slide_b.background = Some(Background::Fill {
      fill: Fill::solid(ColorRef::rgb(Rgba::rgb(0x00, 0x44, 0xFF))),
    });
    let bg_shape = Shape {
      id: ShapeId(77),
      name: "UseBgFill Shape".into(),
      xfrm: Some(Xfrm::new(20.0, 20.0, 100.0, 100.0)),
      geom: Geom::preset("rect"),
      fill: Some(Fill::Background),
      ..Default::default()
    };
    slide_b.shapes = vec![bg_shape.clone()];

    let rendered = raster::render_standalone_shape_webp(
      &pres_b,
      &pres_b.slides[0],
      &bg_shape,
      Xfrm::new(20.0, 20.0, 100.0, 100.0),
      Owner::Slide,
      1.0,
    )
    .expect("render tenant B useBgFill shape");
    let decoded = image::load_from_memory(&rendered.webp.bytes)
      .expect("decode rendered webp")
      .to_rgba8();
    let center = decoded.get_pixel(decoded.width() / 2, decoded.height() / 2);
    assert!(
      center[2] > 200 && center[0] < 30 && center[3] > 200,
      "expected blue slide B background fill, not leaked red from tenant A; got RGBA={center:?}"
    );
  }

  #[test]
  fn import_caches_shared_gradient_backdrop_and_supports_wide_56_inch_slides() {
    use deckcraft_model::Background;
    use deckcraft_model::style::{Gradient, GradientShape, GradientStop};

    let mut pres = Presentation {
      // 56" x 31.5" = 4032 x 2268 pt (valid PowerPoint max > 3840pt).
      slide_size: deckcraft_geom::Size::new(4032.0, 2268.0),
      ..Presentation::default()
    };
    let gradient = Fill::Gradient(Gradient {
      shape: GradientShape::Linear {
        angle: 45.0,
        scaled: true,
      },
      stops: vec![
        GradientStop {
          pos: 0.0,
          color: ColorRef::rgb(Rgba::rgb(0x0F, 0x17, 0x2A)),
        },
        GradientStop {
          pos: 1.0,
          color: ColorRef::rgb(Rgba::rgb(0x1D, 0x4E, 0xD8)),
        },
      ],
      flip: None,
      rotate_with_shape: true,
      tile: [0.0; 4],
    });
    Arc::make_mut(&mut pres.masters[0]).background = Some(Background::Fill { fill: gradient });
    let base_slide = pres.slides[0].clone();
    pres.slides = (0..5)
      .map(|i| {
        let mut s = (*base_slide).clone();
        s.id = deckcraft_model::SlideId(i as u32 + 1);
        s.shapes.clear();
        Arc::new(s)
      })
      .collect();
    pres.fix_next_id();
    let pptx_bytes = deckcraft_pptx::export(&pres).expect("encode wide gradient pptx");

    let prepared = prepare_pptx(&pptx_bytes, "wide-gradient.pptx", &[]).expect("import wide gradient pptx");
    assert_eq!(
      prepared.assets().len(),
      1,
      "5 slides sharing one master gradient must share a single cached MasterBackdrop asset"
    );
    let deck = read_edgeless_deck(prepared.snapshot()).expect("read imported deck");
    assert_eq!(deck.frames.len(), 5);
    for frame in &deck.frames {
      let has_backdrop = frame.elements.iter().any(|el| {
        matches!(
          el,
          EdgelessSlideElement::Image(img) if img.deck_role == Some(yjs::edgeless::DeckRole::MasterBackdrop)
        )
      });
      assert!(has_backdrop, "every 4032pt slide must retain its MasterBackdrop image");
    }
  }

  #[test]
  fn render_handles_extreme_group_scale_soft_edge_and_inner_shadow_without_oom_or_hang() {
    use deckcraft_model::style::{Effects, Glow, Shadow};
    use deckcraft_model::table::{Cell, Row, Table};
    use deckcraft_model::{Geom, ShapeKind};

    let mut pres = Presentation::default();
    let child_xfrm = Xfrm::new(0.0, 0.0, 0.0, 100.0);
    let child = Shape {
      id: ShapeId(2),
      name: "feathered-glow-contour".into(),
      xfrm: Some(child_xfrm),
      geom: Geom::preset("rect"),
      fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0x25, 0x63, 0xEB)))),
      effects: Some(Effects {
        soft_edge: Some(50.0),
        glow: Some(Glow {
          color: ColorRef::rgb(Rgba::rgb(0xEF, 0x44, 0x44)),
          radius: 50.0,
        }),
        raw3d: Some(
          r#"<a:sp3d contourW="635000"><a:contourClr><a:srgbClr val="FF0000"/></a:contourClr></a:sp3d>"#.into(),
        ),
        inner_shadow: Some(Shadow {
          color: ColorRef::rgb(Rgba::BLACK),
          blur: 50.0,
          dist: 10.0,
          dir: 45.0,
          inner: true,
          sx: 1.0,
          sy: 1.0,
          kx: 0.0,
          ky: 0.0,
          align: String::new(),
          rotate_with_shape: true,
        }),
        ..Effects::default()
      }),
      ..Default::default()
    };
    let table_shape = Shape {
      id: ShapeId(3),
      name: "zero-box-table".into(),
      xfrm: Some(Xfrm::new(0.0, 0.0, 0.0, 0.0)),
      kind: ShapeKind::Table(Table {
        cols: vec![100.0],
        rows: vec![Row {
          height: 30.0,
          cells: vec![Cell {
            text: TextBody::from_text("O"),
            ..Default::default()
          }],
        }],
        ..Default::default()
      }),
      ..Default::default()
    };
    let chart_shape = Shape {
      id: ShapeId(4),
      name: "zero-box-chart".into(),
      xfrm: Some(Xfrm::new(0.0, 0.0, 0.0, 0.0)),
      kind: ShapeKind::Chart(Box::new(Chart {
        kind: ChartType::Bar,
        title: Some("Title O".into()),
        categories: vec!["A".into()],
        series: vec![deckcraft_model::chart::Series {
          name: "S".into(),
          values: vec![Some(1.0)],
          ..Default::default()
        }],
        ..Default::default()
      })),
      ..Default::default()
    };
    let group = Shape {
      id: ShapeId(1),
      name: "anisotropic-1e15-scale-group".into(),
      // Use 1e15 (keeps f32 intermediates finite in vello_common::flatten_simd).
      xfrm: Some(Xfrm::new(0.0, 0.0, 1e15, 100.0)),
      kind: ShapeKind::Group {
        children: vec![child, table_shape, chart_shape],
        child: Xfrm::new(0.0, 0.0, 1.0, 100.0),
      },
      ..Default::default()
    };
    Arc::make_mut(&mut pres.slides[0]).shapes.push(group);

    // Track 9A Finding 3: missing-media Picture under 2-level nested ~1e11 group scale.
    let missing_pic = Shape {
      id: ShapeId(5),
      name: "missing-media-picture".into(),
      xfrm: Some(Xfrm::new(0.0, 0.0, 1e-4, 1e-4)),
      kind: ShapeKind::Picture {
        fill: deckcraft_model::style::PictureFill {
          media: deckcraft_model::MediaId(999),
          ..Default::default()
        },
      },
      ..Default::default()
    };
    let inner_pic_group = Shape {
      id: ShapeId(6),
      name: "inner-scale-group".into(),
      xfrm: Some(Xfrm::new(0.0, 0.0, 316_228.0, 316_228.0)),
      kind: ShapeKind::Group {
        children: vec![missing_pic],
        child: Xfrm::new(0.0, 0.0, 1.0, 1.0),
      },
      ..Default::default()
    };
    let outer_pic_group = Shape {
      id: ShapeId(7),
      name: "outer-scale-group".into(),
      xfrm: Some(Xfrm::new(0.0, 0.0, 316_228.0, 316_228.0)),
      kind: ShapeKind::Group {
        children: vec![inner_pic_group],
        child: Xfrm::new(0.0, 0.0, 1.0, 1.0),
      },
      ..Default::default()
    };
    Arc::make_mut(&mut pres.slides[0]).shapes.push(outer_pic_group);

    // Track 9A Finding 4: Table inside isotropic 1e5 group with 2000pt round-cap borders & 4000pt text.
    let heavy_border = Line {
      width: Some(2000.0),
      cap: Some(deckcraft_model::style::LineCap::Round),
      fill: Some(Fill::solid(ColorRef::rgb(Rgba::BLACK))),
      ..Default::default()
    };
    let mut big_run = Run::new("O");
    big_run.props.size = Some(4000.0);
    let scaled_table = Shape {
      id: ShapeId(8),
      name: "isotropic-1e5-table".into(),
      xfrm: Some(Xfrm::new(0.0, 0.0, 0.01, 0.01)),
      kind: ShapeKind::Table(Table {
        cols: vec![0.002; 5],
        rows: vec![
          Row {
            height: 0.002,
            cells: vec![
              Cell {
                text: TextBody {
                  paragraphs: vec![Paragraph {
                    runs: vec![big_run.clone()],
                    ..Default::default()
                  }],
                  ..Default::default()
                },
                borders: [
                  Some(heavy_border.clone()),
                  Some(heavy_border.clone()),
                  Some(heavy_border.clone()),
                  Some(heavy_border.clone()),
                ],
                ..Default::default()
              };
              5
            ],
          };
          5
        ],
        ..Default::default()
      }),
      ..Default::default()
    };
    let table_group = Shape {
      id: ShapeId(9),
      name: "isotropic-1e5-table-group".into(),
      xfrm: Some(Xfrm::new(0.0, 0.0, 1e5, 1e5)),
      kind: ShapeKind::Group {
        children: vec![scaled_table],
        child: Xfrm::new(0.0, 0.0, 1.0, 1.0),
      },
      ..Default::default()
    };
    Arc::make_mut(&mut pres.slides[0]).shapes.push(table_group);

    // Track 9A Finding 1: EMF with 1e9 bounds + PS_DOT pen must bound dash expansion cleanly.
    let mut emf = Vec::new();
    let push_u32 = |buf: &mut Vec<u8>, v: u32| buf.extend_from_slice(&v.to_le_bytes());
    let push_i32 = |buf: &mut Vec<u8>, v: i32| buf.extend_from_slice(&v.to_le_bytes());
    // EMR_HEADER (88 bytes)
    push_u32(&mut emf, 1); // EMR_HEADER
    push_u32(&mut emf, 88); // nSize
    push_i32(&mut emf, 0); // rclBounds left
    push_i32(&mut emf, 0); // top
    push_i32(&mut emf, 1_000_000_000); // right
    push_i32(&mut emf, 1_000_000_000); // bottom
    push_i32(&mut emf, 0); // rclFrame left
    push_i32(&mut emf, 0); // top
    push_i32(&mut emf, 10_000); // right
    push_i32(&mut emf, 10_000); // bottom
    push_u32(&mut emf, 0x464D_4520); // " EMF" signature
    push_u32(&mut emf, 0x0001_0000); // version
    push_u32(&mut emf, 0); // nBytes (patched below)
    push_u32(&mut emf, 6); // nRecords
    push_u32(&mut emf, 2); // nHandles (low 16) | reserved (high 16)
    push_u32(&mut emf, 0); // nDescription
    push_u32(&mut emf, 0); // offDescription
    push_u32(&mut emf, 0); // nPalEntries
    push_i32(&mut emf, 1000); // szlDevice cx
    push_i32(&mut emf, 1000); // cy
    push_i32(&mut emf, 100); // szlMillimeters cx
    push_i32(&mut emf, 100); // cy
    // EMR_CREATEPEN (28 bytes): ihPen=1, style=PS_DOT(2), width=(1,0), color=0
    push_u32(&mut emf, 38);
    push_u32(&mut emf, 28);
    push_u32(&mut emf, 1);
    push_u32(&mut emf, 2); // PS_DOT
    push_i32(&mut emf, 1);
    push_i32(&mut emf, 0);
    push_u32(&mut emf, 0);
    // EMR_SELECTOBJECT (12 bytes): ihObject=1
    push_u32(&mut emf, 37);
    push_u32(&mut emf, 12);
    push_u32(&mut emf, 1);
    // EMR_MOVETOEX (16 bytes): (0, 0)
    push_u32(&mut emf, 27);
    push_u32(&mut emf, 16);
    push_i32(&mut emf, 0);
    push_i32(&mut emf, 0);
    // EMR_LINETO (16 bytes): (1_000_000_000, 0)
    push_u32(&mut emf, 54);
    push_u32(&mut emf, 16);
    push_i32(&mut emf, 1_000_000_000);
    push_i32(&mut emf, 0);
    // EMR_EOF (20 bytes)
    push_u32(&mut emf, 14);
    push_u32(&mut emf, 20);
    push_u32(&mut emf, 0);
    push_u32(&mut emf, 16);
    push_u32(&mut emf, 20);
    let total_len = emf.len() as u32;
    emf[48..52].copy_from_slice(&total_len.to_le_bytes());

    let emf_id = pres
      .add_media("huge-bounds.emf", "image/x-emf", emf)
      .expect("add_media must accept emf bytes");
    Arc::make_mut(&mut pres.slides[0]).shapes.push(Shape {
      id: ShapeId(10),
      name: "emf-subpixel-dash".into(),
      xfrm: Some(Xfrm::new(10.0, 10.0, 200.0, 200.0)),
      kind: ShapeKind::Picture {
        fill: deckcraft_model::style::PictureFill {
          media: emf_id,
          ..Default::default()
        },
      },
      ..Default::default()
    });

    // Track 10A Finding 1: giant 1e11 chart with trendline inside shrinking group.
    let trendline_chart = Shape {
      id: ShapeId(11),
      name: "huge-trendline-chart".into(),
      xfrm: Some(Xfrm::new(0.0, 0.0, 1e11, 1e11)),
      kind: ShapeKind::Chart(Box::new(Chart {
        kind: ChartType::Line,
        categories: vec!["A".into(), "B".into()],
        series: vec![deckcraft_model::chart::Series {
          name: "S".into(),
          values: vec![Some(1.0), Some(2.0)],
          trendlines: vec![deckcraft_model::chart::Trendline {
            kind: deckcraft_model::chart::TrendlineType::Linear,
            name: None,
            order: None,
            period: None,
            forward: None,
            backward: None,
            intercept: None,
            disp_eq: false,
            disp_r_sqr: false,
          }],
          ..Default::default()
        }],
        ..Default::default()
      })),
      ..Default::default()
    };
    let shrinking_chart_group = Shape {
      id: ShapeId(12),
      name: "shrinking-chart-group".into(),
      xfrm: Some(Xfrm::new(0.0, 0.0, 400.0, 300.0)),
      kind: ShapeKind::Group {
        children: vec![trendline_chart],
        child: Xfrm::new(0.0, 0.0, 1e11, 1e11),
      },
      ..Default::default()
    };
    Arc::make_mut(&mut pres.slides[0]).shapes.push(shrinking_chart_group);

    // Track 10A Finding 2: huge QuadTo custom geometry with shape path gradient inside shrinking group.
    let quad_pathgrad_shape = Shape {
      id: ShapeId(13),
      name: "huge-quad-pathgrad".into(),
      xfrm: Some(Xfrm::new(0.0, 0.0, 1e14, 1e14)),
      geom: Geom::Custom {
        paths: vec![deckcraft_model::CustomPath {
          w: 1e14,
          h: 1e14,
          d: "M 0 0 Q 100000000000000 0 100000000000000 100000000000000 L 0 100000000000000 Z".into(),
          ..Default::default()
        }],
      },
      fill: Some(Fill::Gradient(Gradient {
        stops: vec![
          GradientStop {
            pos: 0.0,
            color: ColorRef::rgb(Rgba::WHITE),
          },
          GradientStop {
            pos: 1.0,
            color: ColorRef::rgb(Rgba::BLACK),
          },
        ],
        shape: GradientShape::Path {
          path: "shape".into(),
          focus: [0.5, 0.5, 0.5, 0.5],
        },
        flip: None,
        rotate_with_shape: true,
        tile: [0.0; 4],
      })),
      ..Default::default()
    };
    let shrinking_quad_group = Shape {
      id: ShapeId(14),
      name: "shrinking-quad-group".into(),
      xfrm: Some(Xfrm::new(0.0, 0.0, 400.0, 300.0)),
      kind: ShapeKind::Group {
        children: vec![quad_pathgrad_shape],
        child: Xfrm::new(0.0, 0.0, 1e14, 1e14),
      },
      ..Default::default()
    };
    Arc::make_mut(&mut pres.slides[0]).shapes.push(shrinking_quad_group);
    // Track 11A Finding 1 & 2: giant WordArt warp (textInflate + textCircle) and dense dotted underline warp stay bounded.
    let huge_warp_shape = Shape {
      id: ShapeId(15),
      name: "huge-wordart-warp".into(),
      xfrm: Some(Xfrm::new(0.0, 0.0, 7e14, 7e14)),
      geom: Geom::preset("rect"),
      text: Some(TextBody {
        body: deckcraft_model::text::BodyProps {
          warp: Some("textInflate".into()),
          ..Default::default()
        },
        paragraphs: vec![Paragraph {
          runs: vec![Run::with(
            "A",
            RunProps {
              size: Some(18.0),
              underline: Some("dotted".into()),
              ..Default::default()
            },
          )],
          ..Default::default()
        }],
        ..Default::default()
      }),
      ..Default::default()
    };
    let shrinking_warp_group = Shape {
      id: ShapeId(16),
      name: "shrinking-warp-group".into(),
      xfrm: Some(Xfrm::new(0.0, 0.0, 400.0, 300.0)),
      kind: ShapeKind::Group {
        children: vec![huge_warp_shape],
        child: Xfrm::new(0.0, 0.0, 7e14, 7e14),
      },
      ..Default::default()
    };
    Arc::make_mut(&mut pres.slides[0]).shapes.push(shrinking_warp_group);

    let dense_deco_warp = Shape {
      id: ShapeId(17),
      name: "dense-dotted-warp".into(),
      xfrm: Some(Xfrm::new(0.0, 0.0, 960.0, 540.0)),
      geom: Geom::preset("rect"),
      text: Some(TextBody {
        body: deckcraft_model::text::BodyProps {
          warp: Some("textInflate".into()),
          ..Default::default()
        },
        paragraphs: vec![Paragraph {
          runs: (0..20)
            .map(|_| {
              Run::with(
                "aaaaaaaaaaaaaaaaaaaa",
                RunProps {
                  size: Some(1.0),
                  underline: Some("dotted".into()),
                  ..Default::default()
                },
              )
            })
            .collect(),
          ..Default::default()
        }],
        ..Default::default()
      }),
      ..Default::default()
    };
    Arc::make_mut(&mut pres.slides[0]).shapes.push(dense_deco_warp);

    // Track 11A Finding 3: patterned bar chart with sparse None values and many categories stays bounded.
    let sparse_bar_chart = Shape {
      id: ShapeId(18),
      name: "sparse-pattern-bars".into(),
      xfrm: Some(Xfrm::new(10.0, 10.0, 300.0, 200.0)),
      kind: ShapeKind::Chart(Box::new(Chart {
        kind: ChartType::Bar,
        categories: (0..2_000).map(|i| format!("C{i}")).collect(),
        series: (0..10)
          .map(|si| deckcraft_model::chart::Series {
            name: format!("S{si}"),
            values: vec![None; 2_000],
            fill: Some(Fill::Pattern(deckcraft_model::style::PatternFill {
              preset: "pct50".into(),
              fg: ColorRef::rgb(Rgba::BLACK),
              bg: ColorRef::rgb(Rgba::WHITE),
            })),
            ..Default::default()
          })
          .collect(),
        ..Default::default()
      })),
      ..Default::default()
    };
    Arc::make_mut(&mut pres.slides[0]).shapes.push(sparse_bar_chart);
    pres.fix_next_id();

    let rendered = render_slide_fit_webp(&pres, 0, 320).expect("must finish cleanly without OOM or hang");
    assert!(rendered.width > 0 && rendered.height > 0);
  }

  #[test]
  fn prepare_pptx_preserves_rich_shape_overlays_bullet_styles_real_fonts_zoom_and_hidden_slide_numbers() {
    let mut pres = Presentation::default();
    let layout_id = pres.slides[0].layout;
    pres.header_footer.slide_number = true;

    // Slide 1 (visible -> slide number 1): Filled rounded card with mixed sizes, bullet styles, hyperlink, and mono font.
    {
      let slide1 = Arc::make_mut(&mut pres.slides[0]);
      slide1.shapes.clear();
      slide1.transition = Some(Transition {
        kind: "shape".into(),
        option: "in".into(),
        duration_ms: 700,
        ..Default::default()
      });

      let p_title = Paragraph {
        runs: vec![Run::with(
          "Card Heading",
          RunProps {
            size: Some(24.0),
            bold: Some(true),
            font: Some("Poppins".into()),
            ..Default::default()
          },
        )],
        ..Default::default()
      };
      let mut p_bullet = Paragraph {
        runs: vec![Run::with(
          "Arrow bullet with link",
          RunProps {
            size: Some(13.0),
            font: Some("JetBrains Mono".into()),
            link: Some(Hyperlink {
              action: Action::Url {
                url: "https://myoxus.example/docs".into(),
              },
              tooltip: String::new(),
              highlight_click: false,
              sound: None,
              stop_sound: false,
              zoom_return: None,
            }),
            ..Default::default()
          },
        )],
        ..Default::default()
      };
      p_bullet.props.bullet = Some(Bullet::Char { char: "▸".into() });

      let mut p_num = Paragraph {
        runs: vec![Run::with(
          "Roman numbered item",
          RunProps {
            size: Some(13.0),
            ..Default::default()
          },
        )],
        ..Default::default()
      };
      p_num.props.bullet = Some(Bullet::AutoNum {
        scheme: "romanUcPeriod".into(),
        start_at: 1,
      });

      slide1.shapes.push(Shape {
        id: ShapeId(101),
        name: "!!rich-card".into(),
        xfrm: Some(Xfrm::new(40.0, 60.0, 420.0, 220.0)),
        geom: Geom::Preset {
          name: "roundRect".into(),
          adj: vec![12_000.0],
        },
        fill: Some(Fill::solid(ColorRef::rgb(Rgba::rgb(0x1E, 0x29, 0x3B)))),
        text: Some(TextBody {
          paragraphs: vec![p_title, p_bullet, p_num],
          ..Default::default()
        }),
        ..Default::default()
      });
      slide1.shapes.push(Shape {
        id: ShapeId(102),
        name: "Slide Number".into(),
        xfrm: Some(Xfrm::new(880.0, 500.0, 50.0, 24.0)),
        ph: Some(Placeholder {
          kind: PhType::SlideNum,
          idx: 0,
          ..Default::default()
        }),
        text: Some(TextBody {
          paragraphs: vec![Paragraph {
            runs: vec![Run {
              text: "1".into(),
              kind: RunKind::Field {
                field: "slidenum".into(),
              },
              props: RunProps::default(),
            }],
            ..Default::default()
          }],
          ..Default::default()
        }),
        ..Default::default()
      });
    }

    // Slide 2 (hidden -> empty slide number)
    let mut slide2 = Slide {
      id: SlideId(201),
      layout: layout_id,
      hidden: true,
      ..Default::default()
    };
    slide2.shapes.push(Shape {
      id: ShapeId(202),
      name: "Slide Number".into(),
      xfrm: Some(Xfrm::new(880.0, 500.0, 50.0, 24.0)),
      ph: Some(Placeholder {
        kind: PhType::SlideNum,
        idx: 0,
        ..Default::default()
      }),
      text: Some(TextBody {
        paragraphs: vec![Paragraph {
          runs: vec![Run {
            text: "2".into(),
            kind: RunKind::Field {
              field: "slidenum".into(),
            },
            props: RunProps::default(),
          }],
          ..Default::default()
        }],
        ..Default::default()
      }),
      ..Default::default()
    });
    pres.slides.push(Arc::new(slide2));

    // Slide 3 (visible -> slide number 2, NOT 3!)
    let mut slide3 = Slide {
      id: SlideId(301),
      layout: layout_id,
      hidden: false,
      ..Default::default()
    };
    slide3.shapes.push(Shape {
      id: ShapeId(302),
      name: "Slide Number".into(),
      xfrm: Some(Xfrm::new(880.0, 500.0, 50.0, 24.0)),
      ph: Some(Placeholder {
        kind: PhType::SlideNum,
        idx: 0,
        ..Default::default()
      }),
      text: Some(TextBody {
        paragraphs: vec![Paragraph {
          runs: vec![Run {
            text: "3".into(),
            kind: RunKind::Field {
              field: "slidenum".into(),
            },
            props: RunProps::default(),
          }],
          ..Default::default()
        }],
        ..Default::default()
      }),
      ..Default::default()
    });
    pres.slides.push(Arc::new(slide3));
    pres.fix_next_id();

    let pptx_bytes = deckcraft_pptx::export(&pres).expect("export synthetic deck");
    let font_profile = PptxExportFonts {
      heading: "Inter".into(),
      body: "Inter".into(),
      mono: "JetBrains Mono".into(),
      available: vec!["Inter".into(), "Poppins".into(), "JetBrains Mono".into(), "Lora".into()],
    };
    let prepared = prepare_pptx_with_fonts(&pptx_bytes, "rich-overlay.pptx", &font_profile, &[])
      .expect("prepare_pptx_with_fonts must succeed");
    let deck = read_edgeless_deck(prepared.snapshot()).expect("decode snapshot");
    assert_eq!(deck.frames.len(), 3);

    // Zoom transition mapped cleanly from `<p:zoom dir="in"/>` (`shape` + `in`)
    assert_eq!(
      deck.frames[0].transition,
      Some(SlideTransition {
        transition_type: SlideTransitionType::Zoom,
        duration_ms: 700,
        direction: None,
      })
    );

    // Rich card splits into background shape (`text: None`, `!!rich-card`) + inset overlay (`!!rich-card::text`)
    let bg_shape = deck.frames[0]
      .elements
      .iter()
      .find_map(|el| match el {
        EdgelessSlideElement::Shape(s) if s.morph_key.as_deref() == Some("!!rich-card") => Some(s),
        _ => None,
      })
      .expect("background shape must exist");
    assert!(
      bg_shape.text.is_none(),
      "rich card background must not duplicate flattened text"
    );
    assert_eq!(bg_shape.font_family, "Inter");

    let overlay = deck.frames[0]
      .elements
      .iter()
      .find_map(|el| match el {
        EdgelessSlideElement::EdgelessText(t) if t.morph_key.as_deref() == Some("!!rich-card::text") => Some(t),
        _ => None,
      })
      .expect("rich card overlay edgeless-text must exist");
    assert_eq!(overlay.font_family, "Poppins");
    assert_eq!(overlay.blocks.len(), 3);
    assert!(matches!(
      &overlay.blocks[0],
      EdgelessRichBlock::Paragraph { segments, .. } if segments.iter().any(|s| s.font_size == Some(24))
    ));
    assert!(matches!(
      &overlay.blocks[1],
      EdgelessRichBlock::List { kind, bullet_style, segments, .. }
        if kind == "bulleted"
          && bullet_style.as_deref() == Some("arrow")
          && segments.iter().any(|s| s.font_family.as_deref() == Some("JetBrains Mono")
            && s.font_size == Some(13)
            && s.link.as_deref() == Some("https://myoxus.example/docs"))
    ));
    assert!(matches!(
      &overlay.blocks[2],
      EdgelessRichBlock::List { kind, bullet_style, .. }
        if kind == "numbered" && bullet_style.as_deref() == Some("upper-roman")
    ));

    // Hidden slide 2 emits blank slide number; visible slide 3 emits "2" (not duplicate "2"/"3").
    let slide_num_text = |frame: &yjs::edgeless::EdgelessFrameSnapshot| -> String {
      frame
        .elements
        .iter()
        .find_map(|el| match el {
          EdgelessSlideElement::EdgelessText(t) if t.deck_role == Some(yjs::edgeless::DeckRole::SlideNumber) => Some(
            t.blocks
              .iter()
              .flat_map(|b| match b {
                EdgelessRichBlock::Paragraph { segments, .. } => {
                  segments.iter().map(|s| s.text.as_str()).collect::<Vec<_>>()
                }
                _ => vec![],
              })
              .collect::<String>(),
          ),
          _ => None,
        })
        .unwrap_or_default()
    };
    assert_eq!(slide_num_text(&deck.frames[0]), "1");
    assert_eq!(slide_num_text(&deck.frames[1]), "");
    assert_eq!(slide_num_text(&deck.frames[2]), "2");

    // Roundtrip export preserves bullet glyph ("▸"), roman numbering ("romanUcPeriod"), link, and exact sizes!
    let referenced = collect_referenced_font_families(&deck);
    assert!(referenced.contains("Poppins") && referenced.contains("JetBrains Mono"));
    let exported = encode_export(
      &CapturedPptx {
        title: "Rich Overlay".into(),
        deck,
      },
      &std::collections::BTreeMap::new(),
      &font_profile,
      None,
    )
    .expect("export roundtrip must succeed");
    let (re_pres, _, _) = deckcraft_pptx::import_report(&exported.bytes).expect("re-parse exported pptx");
    let has_arrow_bullet_and_link = re_pres.slides[0].shapes.iter().any(|sh| {
      sh.text.as_ref().is_some_and(|body| {
        body.paragraphs.iter().any(|p| {
          matches!(&p.props.bullet, Some(Bullet::Char { char }) if char == "▸")
            && p.runs.iter().any(|r| {
              r.props.size == Some(13.0)
                && r.props.font.as_deref() == Some("JetBrains Mono")
                && matches!(&r.props.link, Some(h) if matches!(&h.action, Action::Url { url } if url == "https://myoxus.example/docs"))
            })
        })
      })
    });
    assert!(
      has_arrow_bullet_and_link,
      "exported PPTX must retain arrow bullet, Mono font, 13pt size, and hyperlink"
    );
    let has_roman_num = re_pres.slides[0].shapes.iter().any(|sh| {
      sh.text.as_ref().is_some_and(|body| {
        body
          .paragraphs
          .iter()
          .any(|p| matches!(&p.props.bullet, Some(Bullet::AutoNum { scheme, .. }) if scheme == "romanUcPeriod"))
      })
    });
    assert!(
      has_roman_num,
      "exported PPTX must retain romanUcPeriod numbering scheme"
    );
  }

  #[test]
  fn legacy_ppt_fixture_imports_to_edgeless_and_builds_bounded_preview() {
    let fixture = include_bytes!("../../../../../vendor/craft-libs/crates/ppt-binary/tests/fixtures/old-talk.pps");
    let prepared = prepare_pptx(fixture, "old-talk.pps", &[]).expect("legacy .pps must import cleanly");
    assert_eq!(prepared.title(), "old-talk");
    assert!(prepared.slide_count() >= 1);

    let deck = read_edgeless_deck(prepared.snapshot()).expect("legacy .pps snapshot must decode");
    assert_eq!(deck.frames.len(), prepared.slide_count());

    let preview = prepare_pptx_preview(fixture, "old-talk.pps", &[]).expect("legacy .pps preview must succeed");
    assert_eq!(preview.format, "PPS");
    assert_eq!(preview.slide_count, prepared.slide_count());
    assert!(!preview.slides.is_empty());
    assert!(
      preview.slides[0]
        .thumbnail_data_uri
        .as_deref()
        .is_some_and(|uri| uri.starts_with("data:image/webp;base64,")),
      "preview slide must carry a base64 WebP thumbnail"
    );
  }

  #[test]
  fn vector_svg_picture_imports_as_sanitized_svg_and_exports_with_paired_svg_blip() {
    let mut pres = Presentation::default();
    pres.props.title = "Vector Deck".into();
    let svg_raw = br##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80" viewBox="0 0 120 80"><rect x="4" y="4" width="112" height="72" rx="8" fill="#2563eb"/><script>alert(1)</script></svg>"##;
    let png_raw = make_rgba_png(40, 30);
    let png_id = pres.add_media("fallback.png", "image/png", png_raw).expect("add png");
    let svg_id = pres
      .add_media("diagram.svg", "image/svg+xml", svg_raw.to_vec())
      .expect("add svg");
    {
      let slide = Arc::make_mut(&mut pres.slides[0]);
      slide.shapes.clear();
      slide.shapes.push(Shape {
        id: ShapeId(42),
        name: "Vector Diagram".into(),
        xfrm: Some(Xfrm::new(80.0, 80.0, 240.0, 160.0)),
        kind: ShapeKind::Picture {
          fill: PictureFill {
            media: png_id,
            svg: Some(svg_id),
            ..Default::default()
          },
        },
        descr: "Crisp Vector".into(),
        ..Default::default()
      });
    }
    let pptx_bytes = deckcraft_pptx::export(&pres).expect("export pptx with paired svgBlip");
    let imported = prepare_pptx(&pptx_bytes, "vector.pptx", &[]).expect("import vector pptx");

    let svg_asset = imported
      .assets()
      .iter()
      .find(|a| a.mime == "image/svg+xml")
      .expect("uncropped SVG picture must be preserved as image/svg+xml, not rasterized to WebP");
    let svg_text = std::str::from_utf8(&svg_asset.bytes).expect("utf-8 svg");
    assert!(svg_text.contains("viewBox="), "sanitized SVG must preserve viewBox");
    assert!(!svg_text.contains("<script"), "sanitized SVG must strip scripts");

    // Re-exporting back to PPTX must emit BOTH a PNG fallback and paired asvg:svgBlip SVG.
    let deck = read_edgeless_deck(imported.snapshot()).expect("decode deck");
    let mut blobs = std::collections::BTreeMap::new();
    for asset in imported.assets() {
      blobs.insert(
        asset.key.clone(),
        PptxExportBlob {
          bytes: asset.bytes.to_vec(),
          mime: asset.mime.to_string(),
        },
      );
    }
    let re_exported = encode_export(
      &CapturedPptx {
        title: "Vector Deck".into(),
        deck,
      },
      &blobs,
      &PptxExportFonts::default(),
      None,
    )
    .expect("re-export vector deck");
    let reparsed = deckcraft_pptx::import(&re_exported.bytes).expect("reparse exported vector deck");
    let pic_fill = reparsed.slides[0]
      .shapes
      .iter()
      .find_map(|s| match &s.kind {
        ShapeKind::Picture { fill } => Some(fill),
        _ => None,
      })
      .expect("picture shape must roundtrip");
    let paired_svg_id = pic_fill.svg.expect("exported PPTX must retain paired asvg:svgBlip");
    let paired_svg = reparsed.media(paired_svg_id).expect("svg media part must exist");
    assert_eq!(paired_svg.content_type, "image/svg+xml");
  }
}
