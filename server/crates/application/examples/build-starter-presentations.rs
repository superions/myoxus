// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Deterministic generator for the two shipped external Myoxus starter presentation bundles:
//! - `server/templates/presentations/myoxus-clean-16x9/1.0.1.zip`
//! - `server/templates/presentations/myoxus-executive-16x9/1.0.1.zip`

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use deckcraft_color::{Rgba, SchemeSlot};
use deckcraft_geom::Xfrm;
use deckcraft_model::style::{ColorRef, Fill, Line};
use deckcraft_model::text::{Align, Paragraph, Run, RunProps, TextBody};
use deckcraft_model::{
  Background, Geom, Layout, LayoutId, LayoutType, Master, MasterId, PhType, Placeholder, Presentation, Shape, ShapeId,
  Slide, SlideId, Theme,
};
use myoxus_application::pptx::{PotxTemplateOverrides, normalize_potx_to_presentation_bundle};
use yjs::edgeless::{SlideTransition, SlideTransitionType};

struct StarterPalette {
  bg: Rgba,
  cover_bg: Rgba,
  text: Rgba,
  cover_text: Rgba,
  muted: Rgba,
  cover_muted: Rgba,
  accent: Rgba,
  accent_soft: Rgba,
  divider: Rgba,
  font: &'static str,
}

fn solid_rect(id: u32, x: f64, y: f64, w: f64, h: f64, color: Rgba) -> Shape {
  Shape {
    id: ShapeId(id),
    name: format!("chrome-{id}"),
    xfrm: Some(Xfrm::new(x, y, w, h)),
    geom: Geom::Preset {
      name: "rect".into(),
      adj: Vec::new(),
    },
    fill: Some(Fill::solid(ColorRef::rgb(color))),
    line: Some(Line {
      fill: Some(Fill::None),
      ..Default::default()
    }),
    ..Default::default()
  }
}

fn styled_text_body(text: &str, font: &str, size_pt: f64, bold: bool, color: Rgba, align: Align) -> TextBody {
  let mut para = Paragraph {
    runs: vec![Run::with(
      text,
      RunProps {
        size: Some(size_pt),
        bold: Some(bold),
        fill: Some(Fill::solid(ColorRef::rgb(color))),
        font: Some(font.into()),
        ..Default::default()
      },
    )],
    ..Default::default()
  };
  para.props.align = Some(align);
  TextBody {
    paragraphs: vec![para],
    ..Default::default()
  }
}

#[allow(clippy::too_many_arguments)]
fn ph_shape(
  id: u32,
  name: &str,
  kind: PhType,
  idx: u32,
  xfrm: Xfrm,
  text: &str,
  font: &str,
  size_pt: f64,
  bold: bool,
  color: Rgba,
  align: Align,
) -> Shape {
  Shape {
    id: ShapeId(id),
    name: name.into(),
    xfrm: Some(xfrm),
    ph: Some(Placeholder {
      kind,
      idx,
      ..Default::default()
    }),
    fill: Some(Fill::None),
    line: Some(Line {
      fill: Some(Fill::None),
      ..Default::default()
    }),
    text: Some(styled_text_body(text, font, size_pt, bold, color, align)),
    ..Default::default()
  }
}

fn build_starter_presentation(title: &str, subtitle: &str, palette: &StarterPalette) -> Presentation {
  let mut theme = Theme {
    name: title.into(),
    ..Default::default()
  };
  theme.colors.set(SchemeSlot::Lt1, palette.bg);
  theme.colors.set(SchemeSlot::Dk1, palette.text);
  theme.colors.set(SchemeSlot::Lt2, palette.accent_soft);
  theme.colors.set(SchemeSlot::Dk2, palette.cover_bg);
  theme.colors.set(SchemeSlot::Accent1, palette.accent);
  theme.colors.set(SchemeSlot::Accent2, palette.muted);
  theme.colors.set(SchemeSlot::Accent3, palette.divider);
  theme.fonts.major.latin = palette.font.into();
  theme.fonts.minor.latin = palette.font.into();

  let slide_num = |id: u32, color: Rgba| {
    ph_shape(
      id,
      "Slide Number",
      PhType::SlideNum,
      10,
      Xfrm::new(876.0, 498.0, 48.0, 22.0),
      "1",
      palette.font,
      11.0,
      false,
      color,
      Align::Right,
    )
  };

  let header_title = |id: u32, label: &str| {
    ph_shape(
      id,
      "Title",
      PhType::Title,
      0,
      Xfrm::new(56.0, 38.0, 848.0, 48.0),
      label,
      palette.font,
      26.0,
      true,
      palette.text,
      Align::Left,
    )
  };

  let master_shapes = vec![
    solid_rect(1, 0.0, 0.0, 960.0, 6.0, palette.accent),
    solid_rect(2, 56.0, 488.0, 848.0, 1.5, palette.divider),
  ];

  // 1. Title Slide
  let title_layout = Layout {
    id: LayoutId(1),
    name: "Title Slide".into(),
    kind: LayoutType::Title,
    show_master_shapes: false,
    background: Some(Background::Fill {
      fill: Fill::solid(ColorRef::rgb(palette.cover_bg)),
    }),
    shapes: vec![
      solid_rect(101, 0.0, 0.0, 14.0, 540.0, palette.accent),
      solid_rect(102, 72.0, 148.0, 64.0, 5.0, palette.accent),
      ph_shape(
        103,
        "Cover Title",
        PhType::CtrTitle,
        0,
        Xfrm::new(72.0, 174.0, 816.0, 110.0),
        title,
        palette.font,
        42.0,
        true,
        palette.cover_text,
        Align::Left,
      ),
      ph_shape(
        104,
        "Cover Subtitle",
        PhType::SubTitle,
        1,
        Xfrm::new(72.0, 300.0, 740.0, 60.0),
        subtitle,
        palette.font,
        20.0,
        false,
        palette.cover_muted,
        Align::Left,
      ),
    ],
    ..Default::default()
  };

  // 2. Section Header
  let section_layout = Layout {
    id: LayoutId(2),
    name: "Section Header".into(),
    kind: LayoutType::SectionHeader,
    show_master_shapes: false,
    background: Some(Background::Fill {
      fill: Fill::solid(ColorRef::rgb(palette.cover_bg)),
    }),
    shapes: vec![
      solid_rect(201, 72.0, 210.0, 72.0, 5.0, palette.accent),
      ph_shape(
        202,
        "Section Title",
        PhType::Title,
        0,
        Xfrm::new(72.0, 232.0, 816.0, 76.0),
        "Section Title",
        palette.font,
        36.0,
        true,
        palette.cover_text,
        Align::Left,
      ),
      ph_shape(
        203,
        "Section Subtitle",
        PhType::SubTitle,
        1,
        Xfrm::new(72.0, 316.0, 720.0, 48.0),
        "Key focus and chapter overview",
        palette.font,
        18.0,
        false,
        palette.cover_muted,
        Align::Left,
      ),
      slide_num(204, palette.cover_muted),
    ],
    ..Default::default()
  };

  // 3. Title & Content
  let content_layout = Layout {
    id: LayoutId(3),
    name: "Title & Content".into(),
    kind: LayoutType::TitleAndContent,
    show_master_shapes: true,
    shapes: vec![
      solid_rect(301, 56.0, 96.0, 848.0, 1.5, palette.divider),
      header_title(302, "Slide Title"),
      ph_shape(
        303,
        "Body",
        PhType::Body,
        1,
        Xfrm::new(56.0, 118.0, 848.0, 344.0),
        "Add your key points, insights, or structured narrative here.",
        palette.font,
        17.0,
        false,
        palette.text,
        Align::Left,
      ),
      slide_num(304, palette.muted),
    ],
    ..Default::default()
  };

  // 4. Two Columns
  let two_col_layout = Layout {
    id: LayoutId(4),
    name: "Two Columns".into(),
    kind: LayoutType::TwoContent,
    show_master_shapes: true,
    shapes: vec![
      solid_rect(401, 56.0, 96.0, 848.0, 1.5, palette.divider),
      solid_rect(402, 56.0, 118.0, 408.0, 344.0, palette.accent_soft),
      solid_rect(403, 496.0, 118.0, 408.0, 344.0, palette.accent_soft),
      header_title(404, "Two Columns"),
      ph_shape(
        405,
        "Left Column",
        PhType::Body,
        1,
        Xfrm::new(74.0, 136.0, 372.0, 308.0),
        "Left column highlights",
        palette.font,
        16.0,
        false,
        palette.text,
        Align::Left,
      ),
      ph_shape(
        406,
        "Right Column",
        PhType::Body,
        2,
        Xfrm::new(514.0, 136.0, 372.0, 308.0),
        "Right column highlights",
        palette.font,
        16.0,
        false,
        palette.text,
        Align::Left,
      ),
      slide_num(407, palette.muted),
    ],
    ..Default::default()
  };

  // 5. Media & Text
  let media_text_layout = Layout {
    id: LayoutId(5),
    name: "Media & Text".into(),
    kind: LayoutType::ContentWithCaption,
    show_master_shapes: true,
    shapes: vec![
      solid_rect(501, 56.0, 96.0, 848.0, 1.5, palette.divider),
      solid_rect(502, 56.0, 118.0, 468.0, 344.0, palette.accent_soft),
      header_title(503, "Media & Text"),
      ph_shape(
        504,
        "Media Area",
        PhType::Obj,
        1,
        Xfrm::new(76.0, 260.0, 428.0, 60.0),
        "Drop visual, diagram, or chart",
        palette.font,
        15.0,
        false,
        palette.muted,
        Align::Center,
      ),
      ph_shape(
        505,
        "Caption",
        PhType::Body,
        2,
        Xfrm::new(552.0, 126.0, 352.0, 328.0),
        "Add supporting commentary and takeaways beside your visual.",
        palette.font,
        16.0,
        false,
        palette.text,
        Align::Left,
      ),
      slide_num(506, palette.muted),
    ],
    ..Default::default()
  };

  // 6. Table
  let table_layout = Layout {
    id: LayoutId(6),
    name: "Table".into(),
    kind: LayoutType::Custom,
    show_master_shapes: true,
    shapes: vec![
      solid_rect(601, 56.0, 96.0, 848.0, 1.5, palette.divider),
      solid_rect(602, 56.0, 118.0, 848.0, 44.0, palette.accent),
      solid_rect(603, 56.0, 162.0, 848.0, 296.0, palette.accent_soft),
      header_title(604, "Data & Metrics"),
      ph_shape(
        605,
        "Table Content",
        PhType::Table,
        1,
        Xfrm::new(72.0, 180.0, 816.0, 260.0),
        "Insert or edit structured metrics table",
        palette.font,
        16.0,
        false,
        palette.text,
        Align::Left,
      ),
      slide_num(606, palette.muted),
    ],
    ..Default::default()
  };

  // 7. Blank
  let blank_layout = Layout {
    id: LayoutId(7),
    name: "Blank".into(),
    kind: LayoutType::Blank,
    show_master_shapes: true,
    shapes: vec![slide_num(701, palette.muted)],
    ..Default::default()
  };

  let master = Master {
    id: MasterId(1),
    name: title.into(),
    theme,
    shapes: master_shapes,
    background: Some(Background::Fill {
      fill: Fill::solid(ColorRef::rgb(palette.bg)),
    }),
    layouts: vec![
      title_layout,
      section_layout,
      content_layout,
      two_col_layout,
      media_text_layout,
      table_layout,
      blank_layout,
    ],
    ..Default::default()
  };

  // Cover slide for crisp cover.webp rendering (`show_master_shapes: true` allows the Title Slide
  // layout's accent bars to render while `title_layout.show_master_shapes: false` keeps master bars hidden).
  let cover_slide = Slide {
    id: SlideId(1),
    layout: LayoutId(1),
    show_master_shapes: true,
    shapes: vec![
      ph_shape(
        901,
        "Cover Title",
        PhType::CtrTitle,
        0,
        Xfrm::new(72.0, 174.0, 816.0, 110.0),
        title,
        palette.font,
        42.0,
        true,
        palette.cover_text,
        Align::Left,
      ),
      ph_shape(
        902,
        "Cover Subtitle",
        PhType::SubTitle,
        1,
        Xfrm::new(72.0, 300.0, 740.0, 60.0),
        subtitle,
        palette.font,
        20.0,
        false,
        palette.cover_muted,
        Align::Left,
      ),
    ],
    ..Default::default()
  };

  let mut pres = Presentation {
    masters: vec![Arc::new(master)],
    slides: vec![Arc::new(cover_slide)],
    ..Default::default()
  };
  pres.props.title = title.into();
  pres.props.subject = subtitle.into();
  pres
}

fn load_fonts(fonts_dir: &std::path::Path) -> Vec<Vec<u8>> {
  let names = [
    "inter-word-400.ttf",
    "inter-word-700.ttf",
    "source-sans-3-word-400.ttf",
    "source-sans-3-word-700.ttf",
  ];
  names
    .iter()
    .filter_map(|name| std::fs::read(fonts_dir.join(name)).ok())
    .collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
  let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    .parent()
    .and_then(|p| p.parent())
    .and_then(|p| p.parent())
    .expect("resolve repo root")
    .to_path_buf();
  let fonts = load_fonts(&repo_root.join("server/static/fonts"));
  let out_root = repo_root.join("server/templates/presentations");

  let clean_palette = StarterPalette {
    bg: Rgba::rgb(0xFF, 0xFF, 0xFF),
    cover_bg: Rgba::rgb(0xF8, 0xFA, 0xFC),
    text: Rgba::rgb(0x0F, 0x17, 0x2A),
    cover_text: Rgba::rgb(0x0F, 0x17, 0x2A),
    muted: Rgba::rgb(0x47, 0x55, 0x69),
    cover_muted: Rgba::rgb(0x47, 0x55, 0x69),
    accent: Rgba::rgb(0x25, 0x63, 0xEB),
    accent_soft: Rgba::rgb(0xF1, 0xF5, 0xF9),
    divider: Rgba::rgb(0xE2, 0xE8, 0xF0),
    font: "Inter",
  };
  let clean_pres = build_starter_presentation(
    "Myoxus Clean 16:9",
    "Clear widescreen structure for product updates, workshops, and team decks",
    &clean_palette,
  );
  let clean_potx = deckcraft_pptx::export_as(&clean_pres, "potx")?;
  let clean_bundle = normalize_potx_to_presentation_bundle(
    &clean_potx,
    "myoxus-clean-16x9.potx",
    &fonts,
    &PotxTemplateOverrides {
      template_id: Some("myoxus-clean-16x9".into()),
      version: Some("1.0.1".into()),
      title: Some("Myoxus Clean 16:9".into()),
      description: Some("Clean light widescreen presentation template with 7 layouts.".into()),
      category: Some("presentations".into()),
      tags: vec!["presentation".into(), "widescreen".into(), "clean".into()],
      locale: Some("en".into()),
      localized_titles: BTreeMap::from([
        ("en".into(), "Myoxus Clean 16:9".into()),
        ("de".into(), "Myoxus Klar 16:9".into()),
        ("fr".into(), "Myoxus Épuré 16:9".into()),
        ("es".into(), "Myoxus Claro 16:9".into()),
      ]),
      localized_descriptions: BTreeMap::from([
        (
          "en".into(),
          "Clean light widescreen presentation template with 7 layouts.".into(),
        ),
        (
          "de".into(),
          "Klare helle Breitbild-Präsentationsvorlage mit 7 Layouts.".into(),
        ),
        (
          "fr".into(),
          "Modèle de présentation grand écran clair et épuré avec 7 mises en page.".into(),
        ),
        (
          "es".into(),
          "Plantilla de presentación panorámica clara con 7 diseños.".into(),
        ),
      ]),
      default_transition: Some(SlideTransition {
        transition_type: SlideTransitionType::Fade,
        duration_ms: 350,
        direction: None,
      }),
    },
  )?;

  let executive_palette = StarterPalette {
    bg: Rgba::rgb(0xF8, 0xFA, 0xFC),
    cover_bg: Rgba::rgb(0x0F, 0x17, 0x2A),
    text: Rgba::rgb(0x1E, 0x29, 0x3B),
    cover_text: Rgba::rgb(0xF8, 0xFA, 0xFC),
    muted: Rgba::rgb(0x47, 0x55, 0x69),
    cover_muted: Rgba::rgb(0x94, 0xA3, 0xB8),
    accent: Rgba::rgb(0xD9, 0x77, 0x06),
    accent_soft: Rgba::rgb(0xE2, 0xE8, 0xF0),
    divider: Rgba::rgb(0xCB, 0xD5, 0xE1),
    font: "Source Sans 3",
  };
  let executive_pres = build_starter_presentation(
    "Myoxus Executive 16:9",
    "High-contrast boardroom template for leadership briefings and quarterly reviews",
    &executive_palette,
  );
  let executive_potx = deckcraft_pptx::export_as(&executive_pres, "potx")?;
  let executive_bundle = normalize_potx_to_presentation_bundle(
    &executive_potx,
    "myoxus-executive-16x9.potx",
    &fonts,
    &PotxTemplateOverrides {
      template_id: Some("myoxus-executive-16x9".into()),
      version: Some("1.0.1".into()),
      title: Some("Myoxus Executive 16:9".into()),
      description: Some("High-contrast executive widescreen presentation template with 7 layouts.".into()),
      category: Some("presentations".into()),
      tags: vec!["presentation".into(), "widescreen".into(), "executive".into()],
      locale: Some("en".into()),
      localized_titles: BTreeMap::from([
        ("en".into(), "Myoxus Executive 16:9".into()),
        ("de".into(), "Myoxus Executive 16:9".into()),
        ("fr".into(), "Myoxus Direction 16:9".into()),
        ("es".into(), "Myoxus Ejecutivo 16:9".into()),
      ]),
      localized_descriptions: BTreeMap::from([
        (
          "en".into(),
          "High-contrast executive widescreen presentation template with 7 layouts.".into(),
        ),
        (
          "de".into(),
          "Kontrastreiche Executive-Breitbildvorlage für Reviews und Briefings mit 7 Layouts.".into(),
        ),
        (
          "fr".into(),
          "Modèle exécutif grand écran à fort contraste avec 7 mises en page.".into(),
        ),
        (
          "es".into(),
          "Plantilla ejecutiva panorámica de alto contraste con 7 diseños.".into(),
        ),
      ]),
      default_transition: Some(SlideTransition {
        transition_type: SlideTransitionType::Fade,
        duration_ms: 400,
        direction: None,
      }),
    },
  )?;

  for (slug, normalized) in [
    ("myoxus-clean-16x9", clean_bundle),
    ("myoxus-executive-16x9", executive_bundle),
  ] {
    let dest = out_root.join(slug).join("1.0.1.zip");
    std::fs::create_dir_all(dest.parent().expect("parent"))?;
    std::fs::write(&dest, &normalized.bundle_bytes)?;
    println!(
      "Wrote {} ({} bytes, {} layouts)",
      dest.display(),
      normalized.bundle_bytes.len(),
      normalized.layout_count
    );
  }

  Ok(())
}
