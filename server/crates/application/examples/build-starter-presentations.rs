// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Deterministic generator for the five shipped Myoxus starter presentation bundles:
//! - `server/templates/presentations/myoxus-clean-16x9/1.0.3.zip`
//! - `server/templates/presentations/myoxus-executive-16x9/1.0.3.zip`
//! - `server/templates/presentations/myoxus-midnight-16x9/1.0.1.zip`
//! - `server/templates/presentations/myoxus-bold-brand-16x9/1.0.1.zip`
//! - `server/templates/presentations/myoxus-split-studio-16x9/1.0.1.zip`
//!
//! Every starter template authors its backgrounds, chrome, cards, dividers, and text using
//! OOXML theme scheme slots (`SchemeSlot::Lt1`, `Dk1`, `Lt2`, `Dk2`, `Accent1`–`Accent6`) and
//! declares the `"theme-adaptive"` tag so the Myoxus server dynamically projects each
//! workspace's active branding palette and typography across previews, layouts, and `.pptx`
//! exports while preserving native PowerPoint theme-switching compatibility.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use deckcraft_color::SchemeSlot;
use deckcraft_geom::Xfrm;
use deckcraft_model::style::{ColorRef, Fill, Line};
use deckcraft_model::text::{Align, Bullet, Paragraph, Run, RunProps, TextBody};
use deckcraft_model::{
  Background, Geom, Layout, LayoutId, LayoutType, Master, MasterId, PhType, Placeholder, Presentation, Shape, ShapeId,
  Slide, SlideId, Theme,
};
use myoxus_application::pptx::{
  PotxTemplateOverrides, PresentationSchemeColors, THEME_ADAPTIVE_TAG, ThemePaletteInput,
  normalize_potx_to_presentation_bundle, resolve_adaptive_scheme,
};
use yjs::edgeless::{SlideTransition, SlideTransitionType};

#[derive(Clone, Copy, PartialEq, Eq)]
enum TemplateStyle {
  Clean,
  Executive,
  Midnight,
  BoldBrand,
  SplitStudio,
}

fn scheme_rect(id: u32, x: f64, y: f64, w: f64, h: f64, slot: SchemeSlot) -> Shape {
  Shape {
    id: ShapeId(id),
    name: format!("chrome-{id}"),
    xfrm: Some(Xfrm::new(x, y, w, h)),
    geom: Geom::Preset {
      name: "rect".into(),
      adj: Vec::new(),
    },
    fill: Some(Fill::solid(ColorRef::scheme(slot))),
    line: Some(Line {
      fill: Some(Fill::None),
      ..Default::default()
    }),
    ..Default::default()
  }
}

fn make_paragraph(
  text: &str,
  font: &str,
  size_pt: f64,
  bold: bool,
  slot: SchemeSlot,
  align: Align,
  bullet: Option<Bullet>,
) -> Paragraph {
  let mut para = Paragraph {
    runs: vec![Run::with(
      text,
      RunProps {
        size: Some(size_pt),
        bold: Some(bold),
        fill: Some(Fill::solid(ColorRef::scheme(slot))),
        font: Some(font.into()),
        ..Default::default()
      },
    )],
    ..Default::default()
  };
  para.props.align = Some(align);
  para.props.bullet = bullet;
  para
}

fn styled_text_body(text: &str, font: &str, size_pt: f64, bold: bool, slot: SchemeSlot, align: Align) -> TextBody {
  TextBody {
    paragraphs: vec![make_paragraph(text, font, size_pt, bold, slot, align, None)],
    ..Default::default()
  }
}

fn bullet_list_body(items: &[&str], font: &str, size_pt: f64, slot: SchemeSlot) -> TextBody {
  TextBody {
    paragraphs: items
      .iter()
      .map(|item| {
        make_paragraph(
          item,
          font,
          size_pt,
          false,
          slot,
          Align::Left,
          Some(Bullet::Char { char: "• ".into() }),
        )
      })
      .collect(),
    ..Default::default()
  }
}

#[allow(clippy::too_many_arguments)]
fn heading_and_bullets_body(
  heading: &str,
  heading_size_pt: f64,
  items: &[&str],
  body_size_pt: f64,
  font: &str,
  heading_slot: SchemeSlot,
  body_slot: SchemeSlot,
) -> TextBody {
  let mut paragraphs = Vec::with_capacity(items.len() + 2);
  paragraphs.push(make_paragraph(
    heading,
    font,
    heading_size_pt,
    true,
    heading_slot,
    Align::Left,
    None,
  ));
  paragraphs.push(make_paragraph("", font, 8.0, false, body_slot, Align::Left, None));
  for item in items {
    paragraphs.push(make_paragraph(
      item,
      font,
      body_size_pt,
      false,
      body_slot,
      Align::Left,
      Some(Bullet::Char { char: "• ".into() }),
    ));
  }
  TextBody {
    paragraphs,
    ..Default::default()
  }
}

fn ph_shape_body(id: u32, name: &str, kind: PhType, idx: u32, xfrm: Xfrm, body: TextBody) -> Shape {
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
    text: Some(body),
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
  slot: SchemeSlot,
  align: Align,
) -> Shape {
  ph_shape_body(
    id,
    name,
    kind,
    idx,
    xfrm,
    styled_text_body(text, font, size_pt, bold, slot, align),
  )
}

fn build_starter_presentation(
  title: &str,
  subtitle: &str,
  style: TemplateStyle,
  scheme: PresentationSchemeColors,
  font: &str,
) -> Presentation {
  let mut theme = Theme {
    name: title.into(),
    ..Default::default()
  };
  scheme.apply_to_theme(&mut theme, font, font);

  // Executive uses `Accent2` (primary brand hue) for crisp light-slide chrome and `Accent1` (warm highlight)
  // for dark cover highlights; all other templates use `Accent1` as primary and `Accent2` as secondary.
  let content_primary = match style {
    TemplateStyle::Executive => SchemeSlot::Accent2,
    _ => SchemeSlot::Accent1,
  };
  let content_secondary = match style {
    TemplateStyle::Executive => SchemeSlot::Accent1,
    _ => SchemeSlot::Accent2,
  };

  let slide_num = |id: u32, slot: SchemeSlot| {
    ph_shape(
      id,
      "Slide Number",
      PhType::SlideNum,
      10,
      Xfrm::new(868.0, 498.0, 56.0, 24.0),
      "1",
      font,
      12.0,
      false,
      slot,
      Align::Right,
    )
  };

  let content_left_x = match style {
    TemplateStyle::BoldBrand => 64.0,
    _ => 56.0,
  };
  let content_w = 904.0 - content_left_x;
  let title_text_x = match style {
    TemplateStyle::BoldBrand => 64.0,
    TemplateStyle::SplitStudio => 56.0,
    _ => 72.0,
  };
  let title_text_w = 904.0 - title_text_x;

  let header_title = |id: u32, label: &str| {
    ph_shape(
      id,
      "Title",
      PhType::Title,
      0,
      Xfrm::new(title_text_x, 28.0, title_text_w, 50.0),
      label,
      font,
      28.0,
      true,
      SchemeSlot::Dk1,
      Align::Left,
    )
  };

  let master_shapes = match style {
    TemplateStyle::BoldBrand => vec![
      scheme_rect(1, 0.0, 0.0, 14.0, 540.0, SchemeSlot::Accent1),
      scheme_rect(2, 14.0, 0.0, 946.0, 96.0, SchemeSlot::Lt2),
      scheme_rect(3, 64.0, 488.0, 840.0, 1.5, SchemeSlot::Accent3),
    ],
    TemplateStyle::SplitStudio => vec![
      scheme_rect(1, 0.0, 28.0, 18.0, 46.0, SchemeSlot::Accent1),
      scheme_rect(2, 56.0, 94.0, 848.0, 1.5, SchemeSlot::Accent3),
      scheme_rect(3, 56.0, 488.0, 848.0, 1.5, SchemeSlot::Accent3),
    ],
    TemplateStyle::Midnight => vec![
      scheme_rect(1, 0.0, 0.0, 960.0, 5.0, SchemeSlot::Accent1),
      scheme_rect(2, 56.0, 34.0, 5.0, 36.0, SchemeSlot::Accent1),
      scheme_rect(3, 56.0, 94.0, 848.0, 1.5, SchemeSlot::Accent3),
      scheme_rect(4, 56.0, 488.0, 848.0, 1.5, SchemeSlot::Accent3),
    ],
    TemplateStyle::Executive => vec![
      scheme_rect(1, 0.0, 0.0, 960.0, 6.0, SchemeSlot::Accent2),
      scheme_rect(2, 56.0, 34.0, 5.0, 36.0, SchemeSlot::Accent2),
      scheme_rect(3, 56.0, 94.0, 848.0, 1.5, SchemeSlot::Accent3),
      scheme_rect(4, 56.0, 488.0, 848.0, 1.5, SchemeSlot::Accent3),
    ],
    TemplateStyle::Clean => vec![
      scheme_rect(1, 0.0, 0.0, 960.0, 5.0, SchemeSlot::Accent1),
      scheme_rect(2, 56.0, 34.0, 5.0, 36.0, SchemeSlot::Accent1),
      scheme_rect(3, 56.0, 94.0, 848.0, 1.5, SchemeSlot::Accent3),
      scheme_rect(4, 56.0, 488.0, 848.0, 1.5, SchemeSlot::Accent3),
    ],
  };

  // Safe text zone invariant across ALL 5 templates:
  // Cover & Section titles/subtitles live strictly within `x = 72..640` on a uniform-contrast
  // background, so switching deck designs between any two templates never collides text with a
  // contrasting decorative panel.
  let cover_title_xfrm = Xfrm::new(72.0, 164.0, 568.0, 124.0);
  let cover_sub_xfrm = Xfrm::new(72.0, 302.0, 548.0, 80.0);

  let title_chrome: Vec<Shape> = match style {
    TemplateStyle::SplitStudio => vec![
      // Architectural right-side brand panel strictly outside `x = 72..640`.
      scheme_rect(101, 684.0, 0.0, 276.0, 540.0, SchemeSlot::Accent1),
      scheme_rect(102, 676.0, 0.0, 8.0, 540.0, SchemeSlot::Accent2),
      scheme_rect(105, 722.0, 72.0, 84.0, 6.0, SchemeSlot::Accent2),
      scheme_rect(106, 722.0, 438.0, 152.0, 4.0, SchemeSlot::Lt2),
      scheme_rect(107, 72.0, 136.0, 56.0, 5.0, SchemeSlot::Accent1),
    ],
    TemplateStyle::BoldBrand => vec![
      scheme_rect(101, 0.0, 524.0, 960.0, 16.0, SchemeSlot::Accent2),
      scheme_rect(102, 72.0, 136.0, 84.0, 6.0, SchemeSlot::Accent2),
    ],
    TemplateStyle::Midnight => vec![
      scheme_rect(101, 700.0, 0.0, 260.0, 540.0, SchemeSlot::Lt2),
      scheme_rect(102, 700.0, 0.0, 1.5, 540.0, SchemeSlot::Accent3),
      scheme_rect(105, 0.0, 0.0, 960.0, 6.0, SchemeSlot::Accent1),
      scheme_rect(106, 72.0, 136.0, 76.0, 5.0, SchemeSlot::Accent2),
    ],
    TemplateStyle::Executive => vec![
      scheme_rect(101, 0.0, 0.0, 14.0, 540.0, SchemeSlot::Accent1),
      scheme_rect(102, 712.0, 0.0, 248.0, 540.0, SchemeSlot::Accent2),
      scheme_rect(105, 708.0, 0.0, 4.0, 540.0, SchemeSlot::Accent1),
      scheme_rect(106, 72.0, 136.0, 76.0, 5.0, SchemeSlot::Accent1),
    ],
    TemplateStyle::Clean => vec![
      scheme_rect(102, 884.0, 0.0, 76.0, 540.0, SchemeSlot::Lt2),
      scheme_rect(105, 884.0, 0.0, 1.5, 540.0, SchemeSlot::Accent3),
      scheme_rect(101, 0.0, 0.0, 960.0, 6.0, SchemeSlot::Accent1),
      scheme_rect(106, 72.0, 136.0, 68.0, 5.0, SchemeSlot::Accent2),
      scheme_rect(107, 72.0, 476.0, 760.0, 1.5, SchemeSlot::Accent3),
    ],
  };

  // 1. Title Slide layout (instantiated into user decks with clean editable placeholder copy).
  let mut title_shapes = title_chrome;
  title_shapes.push(ph_shape(
    103,
    "Cover Title",
    PhType::CtrTitle,
    0,
    cover_title_xfrm,
    "Presentation Title",
    font,
    44.0,
    true,
    SchemeSlot::Accent4,
    Align::Left,
  ));
  title_shapes.push(ph_shape(
    104,
    "Cover Subtitle",
    PhType::SubTitle,
    1,
    cover_sub_xfrm,
    "Subtitle · Author · Date",
    font,
    20.0,
    false,
    SchemeSlot::Accent5,
    Align::Left,
  ));

  let title_layout = Layout {
    id: LayoutId(1),
    name: "Title Slide".into(),
    kind: LayoutType::Title,
    show_master_shapes: false,
    background: Some(Background::Fill {
      fill: Fill::solid(ColorRef::scheme(SchemeSlot::Dk2)),
    }),
    shapes: title_shapes,
    ..Default::default()
  };

  // 2. Section Header (same `x = 72..640` safe text zone invariant across all 5 styles).
  let section_title_xfrm = Xfrm::new(72.0, 200.0, 568.0, 92.0);
  let section_sub_xfrm = Xfrm::new(72.0, 304.0, 548.0, 60.0);
  let mut section_shapes: Vec<Shape> = match style {
    TemplateStyle::SplitStudio => vec![
      scheme_rect(201, 684.0, 0.0, 276.0, 540.0, SchemeSlot::Accent1),
      scheme_rect(205, 676.0, 0.0, 8.0, 540.0, SchemeSlot::Accent2),
      scheme_rect(206, 72.0, 174.0, 56.0, 5.0, SchemeSlot::Accent1),
    ],
    TemplateStyle::BoldBrand => vec![
      scheme_rect(201, 0.0, 0.0, 22.0, 540.0, SchemeSlot::Accent2),
      scheme_rect(205, 72.0, 174.0, 84.0, 6.0, SchemeSlot::Accent2),
    ],
    TemplateStyle::Midnight => vec![
      scheme_rect(201, 0.0, 0.0, 16.0, 540.0, SchemeSlot::Accent1),
      scheme_rect(205, 72.0, 174.0, 84.0, 5.0, SchemeSlot::Accent2),
    ],
    TemplateStyle::Executive => vec![
      scheme_rect(201, 0.0, 0.0, 14.0, 540.0, SchemeSlot::Accent1),
      scheme_rect(205, 72.0, 174.0, 76.0, 5.0, SchemeSlot::Accent1),
    ],
    TemplateStyle::Clean => vec![
      scheme_rect(201, 0.0, 0.0, 960.0, 6.0, SchemeSlot::Accent1),
      scheme_rect(205, 72.0, 174.0, 68.0, 5.0, SchemeSlot::Accent2),
    ],
  };
  section_shapes.push(ph_shape(
    202,
    "Section Title",
    PhType::Title,
    0,
    section_title_xfrm,
    "Section Title",
    font,
    38.0,
    true,
    SchemeSlot::Accent4,
    Align::Left,
  ));
  section_shapes.push(ph_shape(
    203,
    "Section Subtitle",
    PhType::SubTitle,
    1,
    section_sub_xfrm,
    "Key focus and chapter overview",
    font,
    19.0,
    false,
    SchemeSlot::Accent5,
    Align::Left,
  ));
  section_shapes.push(slide_num(
    204,
    if style == TemplateStyle::SplitStudio {
      SchemeSlot::Lt2
    } else {
      SchemeSlot::Accent5
    },
  ));

  let section_layout = Layout {
    id: LayoutId(2),
    name: "Section Header".into(),
    kind: LayoutType::SectionHeader,
    show_master_shapes: false,
    background: Some(Background::Fill {
      fill: Fill::solid(ColorRef::scheme(SchemeSlot::Dk2)),
    }),
    shapes: section_shapes,
    ..Default::default()
  };

  // 3. Title & Content
  let mut content_shapes = Vec::new();
  if style == TemplateStyle::SplitStudio {
    content_shapes.push(scheme_rect(
      301,
      content_left_x,
      118.0,
      content_w,
      344.0,
      SchemeSlot::Lt2,
    ));
    content_shapes.push(scheme_rect(
      305,
      content_left_x,
      118.0,
      content_w,
      4.0,
      SchemeSlot::Accent1,
    ));
  }
  content_shapes.push(header_title(302, "Slide Title"));
  content_shapes.push(ph_shape_body(
    303,
    "Body",
    PhType::Body,
    1,
    if style == TemplateStyle::SplitStudio {
      Xfrm::new(content_left_x + 28.0, 146.0, content_w - 56.0, 292.0)
    } else {
      Xfrm::new(content_left_x, 126.0, content_w, 336.0)
    },
    bullet_list_body(
      &[
        "Core message or strategic insight",
        "Supporting evidence, milestone, or context",
        "Recommended next step and owner",
      ],
      font,
      20.0,
      SchemeSlot::Dk1,
    ),
  ));
  content_shapes.push(slide_num(304, SchemeSlot::Accent6));

  let content_layout = Layout {
    id: LayoutId(3),
    name: "Title & Content".into(),
    kind: LayoutType::TitleAndContent,
    show_master_shapes: true,
    shapes: content_shapes,
    ..Default::default()
  };

  // 4. Two Columns
  let col_left_x = content_left_x;
  let col_w = (content_w - 28.0) / 2.0;
  let col_right_x = col_left_x + col_w + 28.0;
  let two_col_shapes = vec![
    scheme_rect(402, col_left_x, 118.0, col_w, 344.0, SchemeSlot::Lt2),
    scheme_rect(403, col_right_x, 118.0, col_w, 344.0, SchemeSlot::Lt2),
    scheme_rect(408, col_left_x, 118.0, col_w, 5.0, content_primary),
    scheme_rect(409, col_right_x, 118.0, col_w, 5.0, content_secondary),
    header_title(404, "Two Columns"),
    ph_shape_body(
      405,
      "Left Column",
      PhType::Body,
      1,
      Xfrm::new(col_left_x + 24.0, 146.0, col_w - 48.0, 294.0),
      heading_and_bullets_body(
        "Key Highlights",
        20.0,
        &[
          "Primary finding or achievement",
          "Supporting metrics and context",
          "Impact on team goals",
        ],
        16.0,
        font,
        SchemeSlot::Dk1,
        SchemeSlot::Dk1,
      ),
    ),
    ph_shape_body(
      406,
      "Right Column",
      PhType::Body,
      2,
      Xfrm::new(col_right_x + 24.0, 146.0, col_w - 48.0, 294.0),
      heading_and_bullets_body(
        "Next Steps",
        20.0,
        &[
          "Immediate priority for this cycle",
          "Open decisions or dependencies",
          "Target milestone and timeline",
        ],
        16.0,
        font,
        SchemeSlot::Dk1,
        SchemeSlot::Dk1,
      ),
    ),
    slide_num(407, SchemeSlot::Accent6),
  ];

  let two_col_layout = Layout {
    id: LayoutId(4),
    name: "Two Columns".into(),
    kind: LayoutType::TwoContent,
    show_master_shapes: true,
    shapes: two_col_shapes,
    ..Default::default()
  };

  // 5. Media & Text
  let media_w = 456.0;
  let media_shapes = vec![
    scheme_rect(502, content_left_x, 118.0, media_w, 344.0, SchemeSlot::Lt2),
    scheme_rect(507, content_left_x, 118.0, media_w, 4.0, content_primary),
    header_title(503, "Media & Text"),
    ph_shape(
      504,
      "Media Area",
      PhType::Obj,
      1,
      Xfrm::new(content_left_x + 24.0, 268.0, media_w - 48.0, 48.0),
      "Visual · Diagram · Chart",
      font,
      17.0,
      false,
      SchemeSlot::Accent6,
      Align::Center,
    ),
    ph_shape_body(
      505,
      "Caption",
      PhType::Body,
      2,
      Xfrm::new(
        content_left_x + media_w + 30.0,
        126.0,
        content_w - media_w - 30.0,
        332.0,
      ),
      heading_and_bullets_body(
        "Key Takeaway",
        21.0,
        &[
          "Highlight the main visual insight or trend",
          "Provide supporting context for your audience",
          "Connect directly to the decision needed",
        ],
        16.5,
        font,
        SchemeSlot::Dk1,
        SchemeSlot::Dk1,
      ),
    ),
    slide_num(506, SchemeSlot::Accent6),
  ];

  let media_text_layout = Layout {
    id: LayoutId(5),
    name: "Media & Text".into(),
    kind: LayoutType::ContentWithCaption,
    show_master_shapes: true,
    shapes: media_shapes,
    ..Default::default()
  };

  // 6. Data & Metrics (Table) — Y-locked rows with `Dk1` on `Lt2`/`Lt1` + primary top accent rule
  // for guaranteed WCAG AAA contrast and exact vertical alignment inside every row band.
  let metric_col_w = content_w * 0.46;
  let val_col_w = content_w * 0.27;
  let col2_x = content_left_x + metric_col_w;
  let col3_x = col2_x + val_col_w;
  let mut table_shapes = vec![
    // Header band (118..168) + crisp top accent bar
    scheme_rect(602, content_left_x, 118.0, content_w, 50.0, SchemeSlot::Lt2),
    scheme_rect(603, content_left_x, 118.0, content_w, 4.0, content_primary),
    scheme_rect(607, content_left_x, 168.0, content_w, 1.5, SchemeSlot::Accent3),
    // 3 evenly spaced data rows: Row 1 (168..258), Row 2 (258..348, tinted), Row 3 (348..438)
    scheme_rect(608, content_left_x, 258.0, content_w, 90.0, SchemeSlot::Lt2),
    scheme_rect(609, content_left_x, 258.0, content_w, 1.0, SchemeSlot::Accent3),
    scheme_rect(610, content_left_x, 348.0, content_w, 1.0, SchemeSlot::Accent3),
    scheme_rect(611, content_left_x, 438.0, content_w, 1.5, SchemeSlot::Accent3),
    header_title(604, "Data & Metrics"),
    // Header row labels (vertically centered in 118..168)
    ph_shape(
      620,
      "Header Metric",
      PhType::Table,
      1,
      Xfrm::new(content_left_x + 18.0, 134.0, metric_col_w - 28.0, 26.0),
      "Metric",
      font,
      16.0,
      true,
      SchemeSlot::Dk1,
      Align::Left,
    ),
    ph_shape(
      621,
      "Header Current",
      PhType::Body,
      2,
      Xfrm::new(col2_x + 14.0, 134.0, val_col_w - 24.0, 26.0),
      "Current",
      font,
      16.0,
      true,
      SchemeSlot::Dk1,
      Align::Left,
    ),
    ph_shape(
      622,
      "Header Target",
      PhType::Body,
      3,
      Xfrm::new(col3_x + 14.0, 134.0, val_col_w - 24.0, 26.0),
      "Target",
      font,
      16.0,
      true,
      SchemeSlot::Dk1,
      Align::Left,
    ),
  ];

  let metric_rows: [(f64, &str, &str, &str); 3] = [
    (200.0, "Active Adoption", "74%", "85%"),
    (290.0, "Delivery Velocity", "14 days", "10 days"),
    (380.0, "Customer Satisfaction", "4.6 / 5", "4.8 / 5"),
  ];
  for (row_idx, (row_y, metric, current, target)) in metric_rows.into_iter().enumerate() {
    let base_id = 630 + (row_idx as u32) * 3;
    let base_ph = 10 + (row_idx as u32) * 3;
    table_shapes.push(ph_shape(
      base_id,
      "Metric Name",
      PhType::Body,
      base_ph,
      Xfrm::new(content_left_x + 18.0, row_y, metric_col_w - 28.0, 28.0),
      metric,
      font,
      17.0,
      false,
      SchemeSlot::Dk1,
      Align::Left,
    ));
    table_shapes.push(ph_shape(
      base_id + 1,
      "Metric Current",
      PhType::Body,
      base_ph + 1,
      Xfrm::new(col2_x + 14.0, row_y, val_col_w - 24.0, 28.0),
      current,
      font,
      17.0,
      false,
      SchemeSlot::Accent6,
      Align::Left,
    ));
    table_shapes.push(ph_shape(
      base_id + 2,
      "Metric Target",
      PhType::Body,
      base_ph + 2,
      Xfrm::new(col3_x + 14.0, row_y, val_col_w - 24.0, 28.0),
      target,
      font,
      17.0,
      true,
      SchemeSlot::Dk1,
      Align::Left,
    ));
  }
  table_shapes.push(slide_num(606, SchemeSlot::Accent6));

  let table_layout = Layout {
    id: LayoutId(6),
    name: "Table".into(),
    kind: LayoutType::Custom,
    show_master_shapes: true,
    shapes: table_shapes,
    ..Default::default()
  };

  // 7. Blank
  let blank_layout = Layout {
    id: LayoutId(7),
    name: "Blank".into(),
    kind: LayoutType::Blank,
    show_master_shapes: true,
    shapes: vec![slide_num(701, SchemeSlot::Accent6)],
    ..Default::default()
  };

  let master = Master {
    id: MasterId(1),
    name: title.into(),
    theme,
    shapes: master_shapes,
    background: Some(Background::Fill {
      fill: Fill::solid(ColorRef::scheme(SchemeSlot::Lt1)),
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

  // Cover preview slide (`slides[0]`) renders `previews/cover.webp` for the Design Picker so each
  // starter template displays its name and aesthetic while instantiated decks start with clean copy.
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
        cover_title_xfrm,
        title,
        font,
        42.0,
        true,
        SchemeSlot::Accent4,
        Align::Left,
      ),
      ph_shape(
        902,
        "Cover Subtitle",
        PhType::SubTitle,
        1,
        cover_sub_xfrm,
        subtitle,
        font,
        19.0,
        false,
        SchemeSlot::Accent5,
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

struct StarterSpec {
  slug: &'static str,
  version: &'static str,
  style: TemplateStyle,
  title: &'static str,
  subtitle: &'static str,
  description: &'static str,
  font: &'static str,
  extra_tag: &'static str,
  transition_ms: u32,
  localized_titles: [(&'static str, &'static str); 4],
  localized_descriptions: [(&'static str, &'static str); 4],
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
  let base_theme = ThemePaletteInput::default();

  let specs = [
    StarterSpec {
      slug: "myoxus-clean-16x9",
      version: "1.0.3",
      style: TemplateStyle::Clean,
      title: "Myoxus Clean 16:9",
      subtitle: "Clear widescreen structure for product updates, workshops, and team decks",
      description: "Clean light widescreen presentation template adapting dynamically to your workspace theme.",
      font: "Inter",
      extra_tag: "clean",
      transition_ms: 350,
      localized_titles: [
        ("en", "Myoxus Clean 16:9"),
        ("de", "Myoxus Klar 16:9"),
        ("fr", "Myoxus Épuré 16:9"),
        ("es", "Myoxus Claro 16:9"),
      ],
      localized_descriptions: [
        (
          "en",
          "Clean light widescreen presentation template adapting dynamically to your workspace theme.",
        ),
        (
          "de",
          "Klare helle Breitbild-Präsentationsvorlage, die sich dynamisch an die Theme-Farben anpasst.",
        ),
        (
          "fr",
          "Modèle de présentation grand écran clair qui s'adapte dynamiquement aux couleurs du thème.",
        ),
        (
          "es",
          "Plantilla panorámica clara que adopta dinámicamente los colores del tema.",
        ),
      ],
    },
    StarterSpec {
      slug: "myoxus-executive-16x9",
      version: "1.0.3",
      style: TemplateStyle::Executive,
      title: "Myoxus Executive 16:9",
      subtitle: "High-contrast boardroom template for leadership briefings and quarterly reviews",
      description: "High-contrast executive widescreen template with dark cover and theme-adaptive highlights.",
      font: "Source Sans 3",
      extra_tag: "executive",
      transition_ms: 400,
      localized_titles: [
        ("en", "Myoxus Executive 16:9"),
        ("de", "Myoxus Executive 16:9"),
        ("fr", "Myoxus Direction 16:9"),
        ("es", "Myoxus Ejecutivo 16:9"),
      ],
      localized_descriptions: [
        (
          "en",
          "High-contrast executive widescreen template with dark cover and theme-adaptive highlights.",
        ),
        (
          "de",
          "Kontrastreiche Executive-Vorlage mit dunkler Titelfolie und dynamischen Theme-Akzenten.",
        ),
        (
          "fr",
          "Modèle exécutif contrasté avec couverture sombre et accents adaptés au thème.",
        ),
        (
          "es",
          "Plantilla ejecutiva de alto contraste con portada oscura y acentos del tema.",
        ),
      ],
    },
    StarterSpec {
      slug: "myoxus-midnight-16x9",
      version: "1.0.1",
      style: TemplateStyle::Midnight,
      title: "Myoxus Midnight 16:9",
      subtitle: "Deep dark-mode deck with luminous theme accents for keynotes and demos",
      description: "Full dark-mode widescreen presentation template adopting your dark theme accents.",
      font: "Inter",
      extra_tag: "dark",
      transition_ms: 350,
      localized_titles: [
        ("en", "Myoxus Midnight 16:9"),
        ("de", "Myoxus Dunkel 16:9"),
        ("fr", "Myoxus Sombre 16:9"),
        ("es", "Myoxus Oscuro 16:9"),
      ],
      localized_descriptions: [
        (
          "en",
          "Full dark-mode widescreen presentation template adopting your dark theme accents.",
        ),
        (
          "de",
          "Durchgehend dunkle Breitbildvorlage mit leuchtenden Akzenten aus dem dunklen Theme.",
        ),
        (
          "fr",
          "Modèle de présentation entièrement sombre reprenant les accents du thème sombre.",
        ),
        (
          "es",
          "Plantilla panorámica oscura que adopta los acentos del tema oscuro.",
        ),
      ],
    },
    StarterSpec {
      slug: "myoxus-bold-brand-16x9",
      version: "1.0.1",
      style: TemplateStyle::BoldBrand,
      title: "Myoxus Bold Brand 16:9",
      subtitle: "Full-color brand cover paired with structured light content slides",
      description: "Full-bleed brand-color cover and section slides with left-rail structured layouts.",
      font: "Inter",
      extra_tag: "brand",
      transition_ms: 350,
      localized_titles: [
        ("en", "Myoxus Bold Brand 16:9"),
        ("de", "Myoxus Markenstark 16:9"),
        ("fr", "Myoxus Marque 16:9"),
        ("es", "Myoxus Marca 16:9"),
      ],
      localized_descriptions: [
        (
          "en",
          "Full-bleed brand-color cover and section slides with left-rail structured layouts.",
        ),
        (
          "de",
          "Vollflächige Titelfolie in der Primärfarbe kombiniert mit klar gerahmten Inhaltsfolien.",
        ),
        (
          "fr",
          "Couverture pleine couleur de marque associée à des diapositives de contenu structurées.",
        ),
        (
          "es",
          "Portada en el color principal del tema combinada con diapositivas estructuradas.",
        ),
      ],
    },
    StarterSpec {
      slug: "myoxus-split-studio-16x9",
      version: "1.0.1",
      style: TemplateStyle::SplitStudio,
      title: "Myoxus Split Studio 16:9",
      subtitle: "Asymmetric split cover and modern studio framing for pitches and concepts",
      description: "Modern asymmetric split cover and framed studio cards driven by your theme palette.",
      font: "Inter",
      extra_tag: "studio",
      transition_ms: 350,
      localized_titles: [
        ("en", "Myoxus Split Studio 16:9"),
        ("de", "Myoxus Split Studio 16:9"),
        ("fr", "Myoxus Studio 16:9"),
        ("es", "Myoxus Estudio 16:9"),
      ],
      localized_descriptions: [
        (
          "en",
          "Modern asymmetric split cover and framed studio cards driven by your theme palette.",
        ),
        (
          "de",
          "Moderne asymmetrische Titelfolie und gerahmte Studio-Karten in deinen Theme-Farben.",
        ),
        (
          "fr",
          "Couverture asymétrique moderne et cartes encadrées aux couleurs du thème.",
        ),
        (
          "es",
          "Portada asimétrica moderna y tarjetas enmarcadas con la paleta del tema.",
        ),
      ],
    },
  ];

  for spec in specs {
    let scheme = resolve_adaptive_scheme(spec.slug, &base_theme);
    let pres = build_starter_presentation(spec.title, spec.subtitle, spec.style, scheme, spec.font);
    let potx = deckcraft_pptx::export_as(&pres, "potx")?;
    let normalized = normalize_potx_to_presentation_bundle(
      &potx,
      &format!("{}.potx", spec.slug),
      &fonts,
      &PotxTemplateOverrides {
        template_id: Some(spec.slug.into()),
        version: Some(spec.version.into()),
        title: Some(spec.title.into()),
        description: Some(spec.description.into()),
        category: Some("presentations".into()),
        tags: vec![
          "presentation".into(),
          "widescreen".into(),
          spec.extra_tag.into(),
          THEME_ADAPTIVE_TAG.into(),
        ],
        locale: Some("en".into()),
        localized_titles: BTreeMap::from_iter(spec.localized_titles.into_iter().map(|(k, v)| (k.into(), v.into()))),
        localized_descriptions: BTreeMap::from_iter(
          spec
            .localized_descriptions
            .into_iter()
            .map(|(k, v)| (k.into(), v.into())),
        ),
        default_transition: Some(SlideTransition {
          transition_type: SlideTransitionType::Fade,
          duration_ms: spec.transition_ms,
          direction: None,
        }),
      },
    )?;

    let dest = out_root.join(spec.slug).join(format!("{}.zip", spec.version));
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
