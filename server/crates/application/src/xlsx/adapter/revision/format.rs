// SPDX-License-Identifier: AGPL-3.0-or-later

//! Style-only commands keep content, calculation state and dependency
//! order intact. Mirror each change in GridCraft and in the original xfs,
//! then require the two independent representations to agree on cold read.
mod table;
use super::{
  Block, Candidate, EditError, InvalidPackage, LimitExceeded, PackageArchive, Revision, archive, cells, metadata, part,
  sheet::prefix, validate_sheets, worksheet, xml_options,
};
use crate::xlsx::{
  BorderPreset, DecimalStep, NumberPreset as Preset, StyleChange as Change,
  view::{Horizontal, Vertical},
};
use craft_xml::{El, Local, Node};
use gridcraft_engine::{
  core::{CellRef, RangeRef},
  model::{
    BorderLine, BorderStyle, Color, Fill, Font, HAlign, NumFmt, Style, StyleId, Underline, VAlign, Visibility, Workbook,
  },
};
use myoxus_domain::workbook::{CellRange, FormulaResults, SheetIdentity};
use std::collections::{BTreeMap, HashMap, HashSet};
use table::Group;

type Result<T> = std::result::Result<T, EditError>;
const PATH: &str = "xl/styles.xml";
const MAX_DECIMALS: usize = 6;
const FONT_CHILD_ORDER: &[&str] = &[
  "b",
  "i",
  "strike",
  "condense",
  "extend",
  "outline",
  "shadow",
  "u",
  "vertAlign",
  "sz",
  "color",
  "name",
  "family",
  "charset",
  "scheme",
];

impl Preset {
  fn specification(self) -> (Option<u32>, &'static str) {
    match self {
      Self::General => (Some(0), "General"),
      Self::Number => (Some(2), "0.00"),
      Self::Comma => (Some(4), "#,##0.00"),
      Self::Date => (Some(14), "m/d/yyyy"),
      Self::Percentage => (Some(10), "0.00%"),
      Self::Euro => (None, r##"#,##0.00" €""##),
      Self::Dollar => (None, r##""$"#,##0.00"##),
      Self::Pound => (None, r##""£"#,##0.00"##),
    }
  }
}

pub(in crate::xlsx::adapter) fn preset(code: &str) -> Option<Preset> {
  use Preset::*;
  [General, Number, Comma, Date, Percentage, Euro, Dollar, Pound]
    .into_iter()
    .find(|p| p.specification().1 == code)
}

fn builtin_number_id(code: &str) -> Option<u32> {
  match code {
    "General" => Some(0),
    "0" => Some(1),
    "0.00" => Some(2),
    "#,##0" => Some(3),
    "#,##0.00" => Some(4),
    "0%" => Some(9),
    "0.00%" => Some(10),
    "m/d/yyyy" => Some(14),
    _ => None,
  }
}

fn align(value: Horizontal) -> (HAlign, &'static str) {
  match value {
    Horizontal::General => (HAlign::General, "general"),
    Horizontal::Left => (HAlign::Left, "left"),
    Horizontal::Center => (HAlign::Center, "center"),
    Horizontal::Right => (HAlign::Right, "right"),
    Horizontal::Fill => (HAlign::Fill, "fill"),
    Horizontal::Justify => (HAlign::Justify, "justify"),
    Horizontal::Distributed => (HAlign::Distributed, "distributed"),
    Horizontal::CenterAcross => (HAlign::CenterAcross, "centerContinuous"),
  }
}

fn valign(value: Vertical) -> (VAlign, &'static str) {
  match value {
    Vertical::Top => (VAlign::Top, "top"),
    Vertical::Center => (VAlign::Center, "center"),
    Vertical::Bottom => (VAlign::Bottom, "bottom"),
    Vertical::Justify => (VAlign::Justify, "justify"),
    Vertical::Distributed => (VAlign::Distributed, "distributed"),
  }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct BorderMask {
  left: Option<BorderStyle>,
  right: Option<BorderStyle>,
  top: Option<BorderStyle>,
  bottom: Option<BorderStyle>,
}

impl BorderMask {
  fn for_cell(preset: BorderPreset, pos: CellRef, area: &RangeRef) -> Option<Self> {
    let at_top = pos.row == area.start.row;
    let at_bottom = pos.row == area.end.row;
    let at_left = pos.col == area.start.col;
    let at_right = pos.col == area.end.col;
    let mask = match preset {
      BorderPreset::None => Self {
        left: Some(BorderStyle::None),
        right: Some(BorderStyle::None),
        top: Some(BorderStyle::None),
        bottom: Some(BorderStyle::None),
      },
      BorderPreset::All => Self {
        left: Some(BorderStyle::Thin),
        right: Some(BorderStyle::Thin),
        top: Some(BorderStyle::Thin),
        bottom: Some(BorderStyle::Thin),
      },
      BorderPreset::Outside => Self {
        left: at_left.then_some(BorderStyle::Thin),
        right: at_right.then_some(BorderStyle::Thin),
        top: at_top.then_some(BorderStyle::Thin),
        bottom: at_bottom.then_some(BorderStyle::Thin),
      },
      BorderPreset::Top => Self {
        left: None,
        right: None,
        top: at_top.then_some(BorderStyle::Thin),
        bottom: None,
      },
      BorderPreset::Bottom => Self {
        left: None,
        right: None,
        top: None,
        bottom: at_bottom.then_some(BorderStyle::Thin),
      },
      BorderPreset::BottomDouble => Self {
        left: None,
        right: None,
        top: None,
        bottom: at_bottom.then_some(BorderStyle::Double),
      },
      BorderPreset::TopAndBottomDouble => Self {
        left: None,
        right: None,
        top: at_top.then_some(BorderStyle::Thin),
        bottom: at_bottom.then_some(BorderStyle::Double),
      },
      BorderPreset::Left => Self {
        left: at_left.then_some(BorderStyle::Thin),
        right: None,
        top: None,
        bottom: None,
      },
      BorderPreset::Right => Self {
        left: None,
        right: at_right.then_some(BorderStyle::Thin),
        top: None,
        bottom: None,
      },
    };
    (mask.left.is_some() || mask.right.is_some() || mask.top.is_some() || mask.bottom.is_some()).then_some(mask)
  }
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum ResolvedChange {
  NumberCode(String),
  Horizontal(Horizontal),
  Vertical(Vertical),
  Wrap(bool),
  Bold(bool),
  Italic(bool),
  Underline(bool),
  Strike(bool),
  FontFamily(Option<String>),
  FontSize(u16),
  Foreground(Option<u32>),
  Background(Option<u32>),
  Border(BorderMask),
}

fn border_line(style: BorderStyle) -> BorderLine {
  if style == BorderStyle::None {
    BorderLine::default()
  } else {
    BorderLine {
      style,
      color: Color::Auto,
    }
  }
}

fn border_style_str(style: BorderStyle) -> &'static str {
  match style {
    BorderStyle::None => "none",
    BorderStyle::Thin => "thin",
    BorderStyle::Medium => "medium",
    BorderStyle::Thick => "thick",
    BorderStyle::Double => "double",
    BorderStyle::Dashed => "dashed",
    BorderStyle::Dotted => "dotted",
    BorderStyle::Hair => "hair",
    _ => "thin",
  }
}

fn derive(style: &mut Style, change: &ResolvedChange, base_font: &Font, minor_font: &str) {
  match change {
    ResolvedChange::NumberCode(code) => style.num_fmt = NumFmt::new(code.as_str()),
    ResolvedChange::Horizontal(value) => style.align.h = align(*value).0,
    ResolvedChange::Vertical(value) => style.align.v = valign(*value).0,
    ResolvedChange::Wrap(value) => style.align.wrap = *value,
    ResolvedChange::Bold(value) => style.font.bold = *value,
    ResolvedChange::Italic(value) => style.font.italic = *value,
    ResolvedChange::Underline(value) => {
      if !value {
        style.font.underline = Underline::None
      } else if style.font.underline == Underline::None {
        style.font.underline = Underline::Single
      }
    }
    ResolvedChange::Strike(value) => style.font.strike = *value,
    ResolvedChange::FontFamily(Some(name)) => {
      style.font.name = name.clone();
      style.font.minor = name.as_str() != minor_font;
    }
    ResolvedChange::FontFamily(None) => {
      style.font.name = base_font.name.clone();
      style.font.minor = base_font.minor || base_font.name.as_str() != minor_font;
    }
    ResolvedChange::FontSize(size) => style.font.size = f32::from(*size),
    ResolvedChange::Foreground(Some(rgb)) => style.font.color = Color::Rgb(*rgb),
    ResolvedChange::Foreground(None) => style.font.color = Color::Auto,
    ResolvedChange::Background(Some(rgb)) => style.fill = Fill::solid(Color::Rgb(*rgb)),
    ResolvedChange::Background(None) => style.fill = Fill::default(),
    ResolvedChange::Border(mask) => {
      if let Some(s) = mask.left {
        style.borders.left = border_line(s);
      }
      if let Some(s) = mask.right {
        style.borders.right = border_line(s);
      }
      if let Some(s) = mask.top {
        style.borders.top = border_line(s);
      }
      if let Some(s) = mask.bottom {
        style.borders.bottom = border_line(s);
      }
    }
  }
}

/// Adjust decimal precision on a standard numeric/currency/percentage format
/// string while refusing to touch date/time or text-only formats.
fn adjust_decimals(code: &str, step: DecimalStep) -> Option<String> {
  if code.eq_ignore_ascii_case("general") {
    return Some(match step {
      DecimalStep::Increase => "0.0".to_string(),
      DecimalStep::Decrease => "0".to_string(),
    });
  }
  let sections = split_format_sections(code);
  let mut out = Vec::with_capacity(sections.len());
  let mut changed = false;
  for (index, section) in sections.iter().enumerate() {
    if index >= 3 || section.contains('@') {
      out.push(section.to_string());
      continue;
    }
    if let Some(updated) = adjust_section_decimals(section, step) {
      changed |= updated != *section;
      out.push(updated);
    } else {
      out.push(section.to_string());
    }
  }
  changed.then(|| out.join(";"))
}

fn split_format_sections(code: &str) -> Vec<&str> {
  let mut parts = Vec::new();
  let mut start = 0;
  let mut in_quotes = false;
  let mut escaped = false;
  for (i, ch) in code.char_indices() {
    if escaped {
      escaped = false;
      continue;
    }
    if ch == '\\' && !in_quotes {
      escaped = true;
      continue;
    }
    if ch == '"' {
      in_quotes = !in_quotes;
      continue;
    }
    if ch == ';' && !in_quotes {
      parts.push(&code[start..i]);
      start = i + 1;
    }
  }
  parts.push(&code[start..]);
  parts
}

fn adjust_section_decimals(section: &str, step: DecimalStep) -> Option<String> {
  let bytes = section.as_bytes();
  let mut in_quotes = false;
  let mut in_bracket = false;
  let mut escaped = false;
  let mut dot_pos: Option<usize> = None;
  let mut last_digit_pos: Option<usize> = None;
  let mut decimal_end: Option<usize> = None;
  let mut decimal_count: usize = 0;
  let mut i = 0;
  while i < bytes.len() {
    let b = bytes[i];
    if escaped {
      escaped = false;
      i += 1;
      continue;
    }
    if !in_quotes && !in_bracket && (b == b'\\' || b == b'_' || b == b'*') {
      escaped = true;
      i += 1;
      continue;
    }
    if b == b'"' && !in_bracket {
      in_quotes = !in_quotes;
      i += 1;
      continue;
    }
    if !in_quotes {
      if b == b'[' {
        in_bracket = true;
        i += 1;
        continue;
      }
      if b == b']' && in_bracket {
        in_bracket = false;
        i += 1;
        continue;
      }
      if !in_bracket {
        if b == b'.' && last_digit_pos.is_some() && dot_pos.is_none() {
          dot_pos = Some(i);
          decimal_end = Some(i + 1);
        } else if matches!(b, b'0' | b'#' | b'?') {
          if dot_pos.is_some() && decimal_end == Some(i) {
            decimal_count += 1;
            decimal_end = Some(i + 1);
          } else if dot_pos.is_none() {
            last_digit_pos = Some(i);
          }
        }
      }
    }
    i += 1;
  }
  let anchor = last_digit_pos?;
  let mut updated = section.to_string();
  match (dot_pos, step) {
    (Some(_dot), DecimalStep::Increase) => {
      if decimal_count >= MAX_DECIMALS {
        return None;
      }
      let at = decimal_end?;
      updated.insert(at, '0');
    }
    (Some(dot), DecimalStep::Decrease) => {
      if decimal_count <= 1 {
        let end = decimal_end?;
        updated.replace_range(dot..end, "");
      } else {
        let end = decimal_end?;
        updated.remove(end - 1);
      }
    }
    (None, DecimalStep::Increase) => {
      updated.insert_str(anchor + 1, ".0");
    }
    (None, DecimalStep::Decrease) => return None,
  }
  Some(updated)
}

fn local_name(name: &str) -> &str {
  name.rsplit(':').next().unwrap_or(name)
}

fn font_slot(tag: &str) -> usize {
  FONT_CHILD_ORDER
    .iter()
    .position(|&candidate| candidate == tag)
    .unwrap_or(FONT_CHILD_ORDER.len())
}

fn remove_el(parent: &mut El, tag: &str) {
  parent
    .children
    .retain(|node| !matches!(node, Node::El(el) if local_name(&el.name) == tag));
}

fn set_font_el(font: &mut El, replacement: El) {
  let tag = local_name(&replacement.name).to_owned();
  if let Some(pos) = font
    .children
    .iter()
    .position(|node| matches!(node, Node::El(el) if local_name(&el.name) == tag))
  {
    font.children[pos] = Node::El(replacement);
    return;
  }
  let target_slot = font_slot(&tag);
  let insert_at = font
    .children
    .iter()
    .position(|node| matches!(node, Node::El(el) if font_slot(local_name(&el.name)) > target_slot))
    .unwrap_or(font.children.len());
  font.children.insert(insert_at, Node::El(replacement));
}

fn border_edge_el(ns_prefix: &str, name: &str, style: BorderStyle) -> El {
  let mut el = El::new(format!("{ns_prefix}{name}"));
  if style != BorderStyle::None {
    el.set_attr("style", border_style_str(style));
    let mut color = El::new(format!("{ns_prefix}color"));
    color.set_attr("indexed", 64);
    el.push(color);
  }
  el
}

fn extract_border_edge(border: &El, primary: &str, alias: Option<&str>) -> Option<El> {
  border
    .child(Local(primary))
    .or_else(|| alias.and_then(|alt| border.child(Local(alt))))
    .cloned()
}

struct Styles<'a> {
  xfs: Group<'a>,
  fonts: Group<'a>,
  fills: Group<'a>,
  borders: Group<'a>,
  num_fmts_used: HashSet<u32>,
  num_fmts_by_code: HashMap<String, u32>,
  num_fmts_count: usize,
  num_fmts_added: String,
  num_fmt_prefix: String,
}

impl<'a> Styles<'a> {
  fn load(root: &'a El) -> Result<Self> {
    let mut num_fmts_used = HashSet::new();
    for el in root.descendants() {
      if let Some(id) = el.attr_u32("numFmtId") {
        num_fmts_used.insert(id);
      }
    }
    let formats = root.child(Local("numFmts")).unwrap_or(root);
    let num_fmt_prefix = prefix(&formats.name).to_owned();
    let mut num_fmts_by_code = HashMap::new();
    let mut num_fmts_count = 0;
    for n in formats.children(Local("numFmt")) {
      num_fmts_count += 1;
      if let (Some(id), Some(code)) = (n.attr_u32("numFmtId"), n.attr("formatCode")) {
        num_fmts_by_code.insert(code.to_owned(), id);
      }
    }
    Ok(Self {
      xfs: Group::new(root, "cellXfs", "xf", 65490),
      fonts: Group::new(root, "fonts", "font", 512),
      fills: Group::new(root, "fills", "fill", 512),
      borders: Group::new(root, "borders", "border", 512),
      num_fmts_used,
      num_fmts_by_code,
      num_fmts_count,
      num_fmts_added: String::new(),
      num_fmt_prefix,
    })
  }

  fn number_id(&mut self, code: &str) -> Result<u32> {
    if let Some(id) = builtin_number_id(code) {
      return Ok(id);
    }
    if let Some(&id) = self.num_fmts_by_code.get(code) {
      return Ok(id);
    }
    if self.num_fmts_count >= 250 {
      return Err(LimitExceeded.into());
    }
    let id = (164..=65535)
      .find(|n| !self.num_fmts_used.contains(n))
      .ok_or(LimitExceeded)?;
    let tag = El::new(format!("{}numFmt", self.num_fmt_prefix))
      .with_attr("numFmtId", id)
      .with_attr("formatCode", code);
    self.num_fmts_used.insert(id);
    self.num_fmts_by_code.insert(code.to_owned(), id);
    self.num_fmts_count += 1;
    self.num_fmts_added.push_str(&tag.to_xml());
    Ok(id)
  }

  fn ensure_alignment(xf: &mut El) -> Result<&mut El> {
    if xf.child(Local("alignment")).is_none() {
      let name = format!("{}alignment", prefix(&xf.name));
      xf.children.insert(0, Node::El(El::new(name)));
    }
    xf.child_mut(Local("alignment")).ok_or_else(|| InvalidPackage.into())
  }

  fn index(&mut self, source: u32, change: &ResolvedChange, base_font: &Font) -> Result<usize> {
    let mut xf = self.xfs.base(source)?.clone();
    match change {
      ResolvedChange::NumberCode(code) => {
        let id = self.number_id(code)?;
        xf.set_attr("numFmtId", id);
        xf.set_attr("applyNumberFormat", 1);
      }
      ResolvedChange::Horizontal(value) => {
        Self::ensure_alignment(&mut xf)?.set_attr("horizontal", align(*value).1);
        xf.set_attr("applyAlignment", 1);
      }
      ResolvedChange::Vertical(value) => {
        Self::ensure_alignment(&mut xf)?.set_attr("vertical", valign(*value).1);
        xf.set_attr("applyAlignment", 1);
      }
      ResolvedChange::Wrap(enabled) => {
        let al = Self::ensure_alignment(&mut xf)?;
        if *enabled {
          al.set_attr("wrapText", 1);
        } else {
          al.attrs.retain(|(k, _)| k != "wrapText");
        }
        xf.set_attr("applyAlignment", 1);
      }
      ResolvedChange::Bold(enabled)
      | ResolvedChange::Italic(enabled)
      | ResolvedChange::Underline(enabled)
      | ResolvedChange::Strike(enabled) => {
        let tag = match change {
          ResolvedChange::Bold(_) => "b",
          ResolvedChange::Italic(_) => "i",
          ResolvedChange::Strike(_) => "strike",
          _ => "u",
        };
        let mut font = self.fonts.base(xf.attr_u32("fontId").unwrap_or(0))?.clone();
        let ns_prefix = prefix(&font.name).to_owned();
        if let Some(property) = font.child_mut(Local(tag)) {
          property.set_attr(
            "val",
            if !enabled {
              if tag == "u" { "none" } else { "0" }
            } else if tag == "u" {
              "single"
            } else {
              "1"
            },
          );
        } else if *enabled {
          set_font_el(&mut font, El::new(format!("{ns_prefix}{tag}")));
        }
        xf.set_attr("fontId", self.fonts.index(&font)?);
        xf.set_attr("applyFont", 1);
      }
      ResolvedChange::FontFamily(family) => {
        let mut font = self.fonts.base(xf.attr_u32("fontId").unwrap_or(0))?.clone();
        let ns_prefix = prefix(&font.name).to_owned();
        let (target_name, keep_minor) = match family {
          Some(name) => (name.as_str(), false),
          None => (base_font.name.as_str(), base_font.minor),
        };
        let mut name_el = El::new(format!("{ns_prefix}name"));
        name_el.set_attr("val", target_name);
        set_font_el(&mut font, name_el);
        remove_el(&mut font, "rFont");
        if keep_minor {
          let mut scheme_el = El::new(format!("{ns_prefix}scheme"));
          scheme_el.set_attr("val", "minor");
          set_font_el(&mut font, scheme_el);
        } else {
          remove_el(&mut font, "scheme");
        }
        xf.set_attr("fontId", self.fonts.index(&font)?);
        xf.set_attr("applyFont", 1);
      }
      ResolvedChange::FontSize(size) => {
        let mut font = self.fonts.base(xf.attr_u32("fontId").unwrap_or(0))?.clone();
        let ns_prefix = prefix(&font.name).to_owned();
        let mut sz_el = El::new(format!("{ns_prefix}sz"));
        sz_el.set_attr("val", *size);
        set_font_el(&mut font, sz_el);
        xf.set_attr("fontId", self.fonts.index(&font)?);
        xf.set_attr("applyFont", 1);
      }
      ResolvedChange::Foreground(color) => {
        let mut font = self.fonts.base(xf.attr_u32("fontId").unwrap_or(0))?.clone();
        let ns_prefix = prefix(&font.name).to_owned();
        if let Some(rgb) = color {
          let mut color_el = El::new(format!("{ns_prefix}color"));
          color_el.set_attr("rgb", format!("FF{:06X}", rgb & 0xFF_FFFF));
          set_font_el(&mut font, color_el);
        } else {
          remove_el(&mut font, "color");
        }
        xf.set_attr("fontId", self.fonts.index(&font)?);
        xf.set_attr("applyFont", 1);
      }
      ResolvedChange::Background(color) => {
        let base_fill = self.fills.base(0)?;
        let ns_prefix = prefix(&base_fill.name).to_owned();
        let mut fill = El::new(format!("{ns_prefix}fill"));
        let mut pattern = El::new(format!("{ns_prefix}patternFill"));
        if let Some(rgb) = color {
          pattern.set_attr("patternType", "solid");
          let mut fg = El::new(format!("{ns_prefix}fgColor"));
          fg.set_attr("rgb", format!("FF{:06X}", rgb & 0xFF_FFFF));
          let mut bg = El::new(format!("{ns_prefix}bgColor"));
          bg.set_attr("indexed", 64);
          pattern.push(fg);
          pattern.push(bg);
        } else {
          pattern.set_attr("patternType", "none");
        }
        fill.push(pattern);
        xf.set_attr("fillId", self.fills.index(&fill)?);
        xf.set_attr("applyFill", 1);
      }
      ResolvedChange::Border(mask) => {
        let base_border = self.borders.base(xf.attr_u32("borderId").unwrap_or(0))?;
        let ns_prefix = prefix(&base_border.name).to_owned();
        let mut border = base_border.clone();
        let left = match mask.left {
          Some(style) => border_edge_el(&ns_prefix, "left", style),
          None => extract_border_edge(base_border, "left", Some("start"))
            .unwrap_or_else(|| El::new(format!("{ns_prefix}left"))),
        };
        let right = match mask.right {
          Some(style) => border_edge_el(&ns_prefix, "right", style),
          None => extract_border_edge(base_border, "right", Some("end"))
            .unwrap_or_else(|| El::new(format!("{ns_prefix}right"))),
        };
        let top = match mask.top {
          Some(style) => border_edge_el(&ns_prefix, "top", style),
          None => extract_border_edge(base_border, "top", None).unwrap_or_else(|| El::new(format!("{ns_prefix}top"))),
        };
        let bottom = match mask.bottom {
          Some(style) => border_edge_el(&ns_prefix, "bottom", style),
          None => {
            extract_border_edge(base_border, "bottom", None).unwrap_or_else(|| El::new(format!("{ns_prefix}bottom")))
          }
        };
        let diagonal = extract_border_edge(base_border, "diagonal", None);
        border.children.clear();
        border.push(left);
        border.push(right);
        border.push(top);
        border.push(bottom);
        if let Some(diag) = diagonal {
          border.push(diag);
        }
        xf.set_attr("borderId", self.borders.index(&border)?);
        xf.set_attr("applyBorder", 1);
      }
    }
    self.xfs.index(&xf)
  }

  fn finish(self, bytes: &mut Vec<u8>) -> Result<()> {
    table::append(bytes, "numFmts", self.num_fmts_count, &self.num_fmts_added)?;
    table::append(bytes, "fonts", self.fonts.count, &self.fonts.added)?;
    table::append(bytes, "fills", self.fills.count, &self.fills.added)?;
    table::append(bytes, "borders", self.borders.count, &self.borders.added)?;
    table::append(bytes, "cellXfs", self.xfs.count, &self.xfs.added)
  }
}

/// Dates pasted into a General cell derive from the file's Normal xf.
pub(super) fn date_xf(
  archive: &mut PackageArchive<'_>,
  changes: &mut HashMap<String, Vec<u8>>,
  path: &str,
) -> Result<usize> {
  let mut bytes = part(archive, path)?;
  let root = xml_options().parse(&bytes).map_err(|_| InvalidPackage)?;
  let change = ResolvedChange::NumberCode(Preset::Date.specification().1.to_owned());
  let mut styles = Styles::load(&root)?;
  let id = styles.index(0, &change, &Font::default())?;
  if !styles.xfs.added.is_empty() {
    styles.finish(&mut bytes)?;
    changes.insert(path.to_owned(), bytes);
  }
  Ok(id)
}

// A stylesheet is optional. For a minimal workbook start with GridCraft's
// Normal style and the two reserved fills, without inserting a UI font.
fn initial() -> Vec<u8> {
  format!(r#"<styleSheet xmlns="{}"><fonts count="1"><font><scheme val="minor"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs></styleSheet>"#, super::package::NS).into_bytes()
}

/// CELL can observe number format, alignment and dimensions, even via
/// a defined name. A style-only revision cannot certify such a cache.
pub(super) fn observes_format(book: &Workbook) -> bool {
  let observes = |text: &str| text.to_ascii_uppercase().contains("CELL(");
  book.names.iter().any(|n| observes(&n.formula))
    || book.sheets.iter().any(|s| {
      s.cells
        .iter()
        .any(|(_, c)| c.formula.as_ref().is_some_and(|f| observes(&f.text)))
    })
}

fn resolve_for_cell(change: &Change, pos: CellRef, area: &RangeRef, current_num_fmt: &str) -> Option<ResolvedChange> {
  match change {
    Change::Number(preset) => Some(ResolvedChange::NumberCode(preset.specification().1.to_owned())),
    Change::Decimals(step) => adjust_decimals(current_num_fmt, *step).map(ResolvedChange::NumberCode),
    Change::Horizontal(v) => Some(ResolvedChange::Horizontal(*v)),
    Change::Vertical(v) => Some(ResolvedChange::Vertical(*v)),
    Change::Wrap(v) => Some(ResolvedChange::Wrap(*v)),
    Change::Bold(v) => Some(ResolvedChange::Bold(*v)),
    Change::Italic(v) => Some(ResolvedChange::Italic(*v)),
    Change::Underline(v) => Some(ResolvedChange::Underline(*v)),
    Change::Strike(v) => Some(ResolvedChange::Strike(*v)),
    Change::FontFamily(v) => Some(ResolvedChange::FontFamily(v.clone())),
    Change::FontSize(v) => Some(ResolvedChange::FontSize(*v)),
    Change::Foreground(v) => Some(ResolvedChange::Foreground(*v)),
    Change::Background(v) => Some(ResolvedChange::Background(*v)),
    Change::Border(preset) => BorderMask::for_cell(*preset, pos, area).map(ResolvedChange::Border),
  }
}

pub(in crate::xlsx::adapter) fn prepare(
  source: &[u8],
  previous: &FormulaResults,
  sheets: &[SheetIdentity],
  target: CellRange,
  change: Change,
) -> Result<Option<Candidate>> {
  let mut rev = Revision::open(source)?;
  let mut zip = archive(source)?;
  let Some((changes, added)) = apply_in_place(&mut rev, &mut zip, sheets, target, change)? else {
    return Ok(None);
  };
  rev.opened.inspection.chain = None;
  Ok(Some(Candidate {
    package: rev.finish_sheet(changes, added, None)?,
    results: previous.clone(),
    warnings: 0,
  }))
}

pub(super) type InPlacePartPatch = (HashMap<String, Vec<u8>>, Option<&'static str>);

pub(super) fn apply_in_place(
  rev: &mut Revision<'_>,
  zip: &mut PackageArchive<'_>,
  sheets: &[SheetIdentity],
  target: CellRange,
  change: Change,
) -> Result<Option<InPlacePartPatch>> {
  let area = cells::rectangle(target)?;
  let book = &rev.opened.book;
  validate_sheets(book, sheets)?;
  let i = sheets
    .iter()
    .position(|s| s.id == target.sheet_id)
    .ok_or(EditError::Invalid)?;
  let sheet = &book.sheets[i];
  if sheet.visibility != Visibility::Visible || rev.opened.inspection.omit_previews.contains(&sheet.name) {
    return Err(cells::blocked(sheet, area.start, Block::Unsupported));
  }
  if sheet.protection.as_ref().is_some_and(|p| !p.format_cells) {
    return Err(cells::blocked(sheet, area.start, Block::Protected));
  }
  if matches!(change, Change::Number(_) | Change::Decimals(_) | Change::Horizontal(_)) && observes_format(book) {
    return Err(cells::blocked(sheet, area.start, Block::Unsupported));
  }
  let xml = worksheet(zip, &rev.opened.inspection, i)?;
  let mut changes = HashMap::new();
  let path = rev.opened.inspection.styles.as_deref();
  let mut bytes = if let Some(path) = path {
    part(zip, path)?
  } else {
    initial()
  };
  let root = xml_options().parse(&bytes).map_err(|_| InvalidPackage)?;
  let mut styles = Styles::load(&root)?;
  let mut model = book.clone();
  let base_font = book.styles.get(StyleId(0)).font.clone();
  let minor_font = book.theme.minor_font.clone();
  let mut modified = BTreeMap::new();
  let mut mapped: HashMap<(u32, StyleId, ResolvedChange), (StyleId, usize)> = HashMap::new();
  for pos in area.iter() {
    if sheet.is_row_hidden(pos.row) || sheet.is_col_hidden(pos.col) {
      return Err(cells::blocked(sheet, pos, Block::Unsupported));
    }
    let old = sheet.style_id(pos);
    let current_code = book.styles.get(old).num_fmt.as_str();
    let Some(resolved) = resolve_for_cell(&change, pos, &area, current_code) else {
      continue;
    };
    let from = xml.style_index(pos, sheet.cell(pos).is_some())?;
    let cache_key = (from, old, resolved.clone());
    let (next, id) = if let Some(&known) = mapped.get(&cache_key) {
      known
    } else {
      let next = model
        .styles
        .derive(old, |s| derive(s, &resolved, &base_font, &minor_font));
      if old == next {
        continue;
      }
      let id = styles.index(from, &resolved, &base_font)?;
      mapped.insert(cache_key, (next, id));
      (next, id)
    };
    model.sheet_mut(i).ok_or(InvalidPackage)?.set_style(pos, next);
    modified.insert(pos, xml.styled(pos, id)?);
  }
  if modified.is_empty() {
    return Ok(None);
  }
  let row_heights = if matches!(change, Change::Wrap(true) | Change::FontSize(_)) {
    let candidate_rows: std::collections::BTreeSet<u32> = modified.keys().map(|pos| pos.row).collect();
    super::auto_row_heights(&mut model, i, &candidate_rows)?
  } else {
    BTreeMap::new()
  };
  super::super::check_candidate(&model)?;
  changes.insert(
    rev.opened.inspection.worksheets[i].clone(),
    xml.apply_with_row_heights(modified, row_heights)?,
  );
  styles.finish(&mut bytes)?;
  if path.is_none() {
    metadata::link(zip, &mut changes, "rIdMyoxusStyles", "styles", "styles.xml")?;
  }
  changes.insert(path.unwrap_or(PATH).to_owned(), bytes);
  let added = path.is_none().then_some(PATH);
  if added.is_some() {
    rev.opened.inspection.styles = Some(PATH.to_owned());
  }
  rev.opened.book = model;
  Ok(Some((changes, added)))
}

/// Copy cell formatting from `source` to `target` (tiling to fit `target`, or
/// expanding a 1×1 `target` to `source`'s shape) without bloating `xl/styles.xml`.
pub(in crate::xlsx::adapter) fn paint_format(
  package_bytes: &[u8],
  previous: &FormulaResults,
  sheets: &[SheetIdentity],
  source: CellRange,
  target: CellRange,
) -> Result<Option<Candidate>> {
  let mut rev = Revision::open(package_bytes)?;
  let mut zip = archive(package_bytes)?;
  let Some(changes) = paint_format_in_place(&mut rev, &mut zip, sheets, source, target)? else {
    return Ok(None);
  };
  rev.opened.inspection.chain = None;
  Ok(Some(Candidate {
    package: rev.finish(changes)?,
    results: previous.clone(),
    warnings: 0,
  }))
}

pub(super) fn paint_format_in_place(
  rev: &mut Revision<'_>,
  zip: &mut PackageArchive<'_>,
  sheets: &[SheetIdentity],
  source: CellRange,
  target: CellRange,
) -> Result<Option<HashMap<String, Vec<u8>>>> {
  let src_area = cells::rectangle(source)?;
  let mut dst_area = cells::rectangle(target)?;
  if dst_area.is_single() && !src_area.is_single() {
    let end_row = dst_area
      .start
      .row
      .saturating_add(src_area.height() - 1)
      .min(CellRange::MAX_ROWS - 1);
    let end_col = dst_area
      .start
      .col
      .saturating_add(src_area.width() - 1)
      .min(CellRange::MAX_COLUMNS - 1);
    dst_area = RangeRef::new(dst_area.start, CellRef::new(end_row, end_col));
  }
  if dst_area.count() > 16384 {
    return Err(LimitExceeded.into());
  }
  let book = &rev.opened.book;
  validate_sheets(book, sheets)?;
  let src_i = sheets
    .iter()
    .position(|s| s.id == source.sheet_id)
    .ok_or(EditError::Invalid)?;
  let dst_i = sheets
    .iter()
    .position(|s| s.id == target.sheet_id)
    .ok_or(EditError::Invalid)?;
  let src_sheet = &book.sheets[src_i];
  let dst_sheet = &book.sheets[dst_i];
  if src_sheet.visibility != Visibility::Visible
    || dst_sheet.visibility != Visibility::Visible
    || rev.opened.inspection.omit_previews.contains(&src_sheet.name)
    || rev.opened.inspection.omit_previews.contains(&dst_sheet.name)
  {
    return Err(cells::blocked(dst_sheet, dst_area.start, Block::Unsupported));
  }
  if dst_sheet.protection.as_ref().is_some_and(|p| !p.format_cells) {
    return Err(cells::blocked(dst_sheet, dst_area.start, Block::Protected));
  }
  if observes_format(book) {
    return Err(cells::blocked(dst_sheet, dst_area.start, Block::Unsupported));
  }
  let src_xml = worksheet(zip, &rev.opened.inspection, src_i)?;
  let dst_xml = if dst_i == src_i {
    None
  } else {
    Some(worksheet(zip, &rev.opened.inspection, dst_i)?)
  };
  let dst_xml_ref = dst_xml.as_ref().unwrap_or(&src_xml);
  let mut model = book.clone();
  let mut modified = BTreeMap::new();
  let src_h = src_area.height();
  let src_w = src_area.width();
  let guarded = dst_sheet.is_protected();
  let mut grow_rows = std::collections::BTreeSet::new();
  for pos in dst_area.iter() {
    if dst_sheet.is_row_hidden(pos.row) || dst_sheet.is_col_hidden(pos.col) {
      return Err(cells::blocked(dst_sheet, pos, Block::Unsupported));
    }
    let src_pos = CellRef::new(
      src_area.start.row + (pos.row - dst_area.start.row) % src_h,
      src_area.start.col + (pos.col - dst_area.start.col) % src_w,
    );
    if src_sheet.is_row_hidden(src_pos.row) || src_sheet.is_col_hidden(src_pos.col) {
      return Err(cells::blocked(src_sheet, src_pos, Block::Unsupported));
    }
    let src_style_id = src_sheet.style_id(src_pos);
    let dst_style_id = dst_sheet.style_id(pos);
    if guarded && book.styles.get(src_style_id).protection != book.styles.get(dst_style_id).protection {
      return Err(cells::blocked(dst_sheet, pos, Block::Protected));
    }
    let src_xf = src_xml.style_index(src_pos, src_sheet.cell(src_pos).is_some())?;
    let dst_xf = dst_xml_ref.style_index(pos, dst_sheet.cell(pos).is_some())?;
    if src_style_id == dst_style_id && src_xf == dst_xf {
      continue;
    }
    let copied = book.styles.get(src_style_id);
    if copied.align.wrap || copied.font.size >= 13.0 {
      grow_rows.insert(pos.row);
    }
    model
      .sheet_mut(dst_i)
      .ok_or(InvalidPackage)?
      .set_style(pos, src_style_id);
    modified.insert(pos, dst_xml_ref.styled(pos, src_xf as usize)?);
  }
  if modified.is_empty() {
    return Ok(None);
  }
  let row_heights = super::auto_row_heights(&mut model, dst_i, &grow_rows)?;
  super::super::check_candidate(&model)?;
  let mut changes = HashMap::new();
  changes.insert(
    rev.opened.inspection.worksheets[dst_i].clone(),
    dst_xml_ref.apply_with_row_heights(modified, row_heights)?,
  );
  rev.opened.book = model;
  Ok(Some(changes))
}

/// Derive a horizontally centered xf for `pos` (used by Merge & Center).
pub(super) fn center_style(
  zip: &mut PackageArchive<'_>,
  styles_path: Option<&str>,
  changes: &mut HashMap<String, Vec<u8>>,
  model: &mut Workbook,
  sheet_idx: usize,
  pos: CellRef,
  source_xf: u32,
) -> Result<(Option<&'static str>, Option<usize>)> {
  let old = model.sheets[sheet_idx].style_id(pos);
  let base_font = model.styles.get(StyleId(0)).font.clone();
  let minor_font = model.theme.minor_font.clone();
  let resolved = ResolvedChange::Horizontal(Horizontal::Center);
  let next = model
    .styles
    .derive(old, |s| derive(s, &resolved, &base_font, &minor_font));
  if old == next {
    return Ok((None, None));
  }
  let mut bytes = if let Some(p) = styles_path {
    part(zip, p)?
  } else {
    initial()
  };
  let root = xml_options().parse(&bytes).map_err(|_| InvalidPackage)?;
  let mut styles = Styles::load(&root)?;
  let xf = styles.index(source_xf, &resolved, &base_font)?;
  styles.finish(&mut bytes)?;
  let added = if styles_path.is_none() {
    metadata::link(zip, changes, "rIdMyoxusStyles", "styles", "styles.xml")?;
    Some(PATH)
  } else {
    None
  };
  changes.insert(styles_path.unwrap_or(PATH).to_owned(), bytes);
  model.sheet_mut(sheet_idx).ok_or(InvalidPackage)?.set_style(pos, next);
  Ok((added, Some(xf)))
}

/// Append a differential format `<dxf>` (font color + solid fill) to `xl/styles.xml`
/// and return its 0-based `dxfId` plus any newly added stylesheet part path.
pub(super) fn append_dxf(
  zip: &mut PackageArchive<'_>,
  styles_path: Option<&str>,
  changes: &mut HashMap<String, Vec<u8>>,
  fg_rgb: Option<u32>,
  bg_rgb: Option<u32>,
) -> Result<(u32, Option<&'static str>)> {
  let mut bytes = if let Some(p) = styles_path {
    part(zip, p)?
  } else {
    initial()
  };
  let root = xml_options().parse(&bytes).map_err(|_| InvalidPackage)?;
  let ns_prefix = prefix(&root.name).to_owned();
  let mut dxfs = Group::new(&root, "dxfs", "dxf", 512);
  let mut dxf = El::new(format!("{ns_prefix}dxf"));
  if let Some(rgb) = fg_rgb {
    let mut font = El::new(format!("{ns_prefix}font"));
    let mut color = El::new(format!("{ns_prefix}color"));
    color.set_attr("rgb", format!("FF{:06X}", rgb & 0xFF_FFFF));
    font.push(color);
    dxf.push(font);
  }
  if let Some(rgb) = bg_rgb {
    let mut fill = El::new(format!("{ns_prefix}fill"));
    let mut pattern = El::new(format!("{ns_prefix}patternFill"));
    pattern.set_attr("patternType", "solid");
    let hex = format!("FF{:06X}", rgb & 0xFF_FFFF);
    let mut fg = El::new(format!("{ns_prefix}fgColor"));
    fg.set_attr("rgb", &hex);
    let mut bg = El::new(format!("{ns_prefix}bgColor"));
    bg.set_attr("rgb", &hex);
    pattern.push(fg);
    pattern.push(bg);
    fill.push(pattern);
    dxf.push(fill);
  }
  let id = dxfs.index(&dxf)? as u32;
  table::append(&mut bytes, "dxfs", dxfs.count, &dxfs.added)?;
  let added = if styles_path.is_none() {
    metadata::link(zip, changes, "rIdMyoxusStyles", "styles", "styles.xml")?;
    Some(PATH)
  } else {
    None
  };
  changes.insert(styles_path.unwrap_or(PATH).to_owned(), bytes);
  Ok((id, added))
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::xlsx::{
    MergeMode,
    adapter::{
      self,
      revision::{prepare_change, sheet_ops, structure},
    },
  };

  #[test]
  fn adjust_decimals_handles_standard_currency_percent_and_dates() {
    assert_eq!(
      adjust_decimals("General", DecimalStep::Increase).as_deref(),
      Some("0.0")
    );
    assert_eq!(adjust_decimals("General", DecimalStep::Decrease).as_deref(), Some("0"));
    assert_eq!(adjust_decimals("0", DecimalStep::Increase).as_deref(), Some("0.0"));
    assert_eq!(adjust_decimals("0", DecimalStep::Decrease), None);
    assert_eq!(adjust_decimals("0.00", DecimalStep::Increase).as_deref(), Some("0.000"));
    assert_eq!(adjust_decimals("0.00", DecimalStep::Decrease).as_deref(), Some("0.0"));
    assert_eq!(adjust_decimals("0.0", DecimalStep::Decrease).as_deref(), Some("0"));
    assert_eq!(adjust_decimals("0.00%", DecimalStep::Decrease).as_deref(), Some("0.0%"));
    assert_eq!(adjust_decimals("0%", DecimalStep::Increase).as_deref(), Some("0.0%"));
    assert_eq!(
      adjust_decimals(r##"#,##0.00" €""##, DecimalStep::Decrease).as_deref(),
      Some(r##"#,##0.0" €""##)
    );
    assert_eq!(
      adjust_decimals(r##""$"#,##0.00"##, DecimalStep::Increase).as_deref(),
      Some(r##""$"#,##0.000"##)
    );
    assert_eq!(adjust_decimals("m/d/yyyy", DecimalStep::Increase), None);
    assert_eq!(adjust_decimals("0.000000", DecimalStep::Increase), None);
  }

  #[test]
  fn extended_style_changes_roundtrip_cleanly_through_cold_read() {
    let mut package = adapter::blank().expect("blank workbook");
    let opened = Revision::open(&package).expect("open blank workbook");
    let sheet_id = uuid::Uuid::new_v4();
    let sheets = vec![SheetIdentity {
      id: sheet_id,
      file_id: 1,
      anchors: Vec::new(),
      name: opened.opened.book.sheets[0].name.clone(),
    }];
    let range = CellRange {
      sheet_id,
      row: 0,
      column: 0,
      rows: 2,
      columns: 2,
    };
    let results = FormulaResults::default();
    let sequence = vec![
      Change::Number(Preset::Comma),
      Change::Decimals(DecimalStep::Decrease),
      Change::Decimals(DecimalStep::Increase),
      Change::Vertical(Vertical::Top),
      Change::Wrap(true),
      Change::Strike(true),
      Change::FontFamily(Some("Arial".to_string())),
      Change::FontSize(14),
      Change::Foreground(Some(0x1F_4E_79)),
      Change::Background(Some(0xE8_F0_FE)),
      Change::Border(BorderPreset::Outside),
      Change::Border(BorderPreset::TopAndBottomDouble),
      Change::Border(BorderPreset::All),
      Change::Border(BorderPreset::None),
      Change::Foreground(None),
      Change::Background(None),
      Change::FontFamily(None),
      Change::Wrap(false),
      Change::Strike(false),
    ];
    for change in sequence {
      let candidate = prepare(&package, &results, &sheets, range, change.clone())
        .unwrap_or_else(|e| panic!("format prepare failed on {change:?}: {e}"))
        .unwrap_or_else(|| panic!("format change produced None on {change:?}"));
      package = candidate.package;
    }
  }

  #[test]
  fn auto_row_height_grows_for_wrap_large_font_and_edits_while_respecting_manual_and_protected() {
    use crate::xlsx::{CellCommand, CellInput, WorkbookEdit};
    use myoxus_domain::workbook::LineAxis;

    let mut package = adapter::blank().expect("blank workbook");
    let opened = Revision::open(&package).expect("open blank workbook");
    let sheet_id = uuid::Uuid::new_v4();
    let sheets = vec![SheetIdentity {
      id: sheet_id,
      file_id: 1,
      anchors: Vec::new(),
      name: opened.opened.book.sheets[0].name.clone(),
    }];
    let results = FormulaResults::default();
    let a1 = CellRange {
      sheet_id,
      row: 0,
      column: 0,
      rows: 1,
      columns: 1,
    };
    let a2 = CellRange {
      sheet_id,
      row: 1,
      column: 0,
      rows: 1,
      columns: 1,
    };
    let a3 = CellRange {
      sheet_id,
      row: 2,
      column: 0,
      rows: 1,
      columns: 1,
    };

    // 1. Set long text in A1, then enable Wrap(true) -> row 0 grows beyond 24px without customHeight="1".
    package = prepare_change(
      &package,
      &results,
      &sheets,
      Some((
        0,
        &WorkbookEdit {
          target: a1,
          command: CellCommand::Set(CellInput::Text(
            "Quarterly operating budget breakdown across departments and regions".into(),
          )),
        },
      )),
    )
    .expect("set A1")
    .expect("A1 changed")
    .package;
    package = prepare(&package, &results, &sheets, a1, Change::Wrap(true))
      .expect("wrap A1")
      .expect("wrap changed")
      .package;
    let after_wrap = Revision::open(&package).expect("reopen after wrap");
    let h_row0 = after_wrap.opened.book.sheets[0].row_height(0);
    assert!(h_row0 > 40.0, "expected wrapped row 0 to grow above 40px, got {h_row0}");
    assert!(
      !after_wrap.opened.book.sheets[0]
        .rows
        .get(&0)
        .is_some_and(|info| info.custom),
      "auto-sized row must not set customHeight=1"
    );

    // 2. Apply FontSize(18) to A2 -> row 1 grows cleanly; later typing long wrapped text into A2 grows further.
    package = prepare(&package, &results, &sheets, a2, Change::FontSize(18))
      .expect("font size A2")
      .expect("font size changed")
      .package;
    let after_font = Revision::open(&package).expect("reopen after font");
    let h_row1_font = after_font.opened.book.sheets[0].row_height(1);
    assert!(
      h_row1_font >= 32.0,
      "expected 18pt row 1 to grow >= 32px, got {h_row1_font}"
    );
    package = prepare(&package, &results, &sheets, a2, Change::Wrap(true))
      .expect("wrap A2")
      .expect("wrap A2 changed")
      .package;
    package = prepare_change(
      &package,
      &results,
      &sheets,
      Some((
        0,
        &WorkbookEdit {
          target: a2,
          command: CellCommand::Set(CellInput::Text(
            "Extended 18pt heading spanning multiple wrapped lines inside a standard column".into(),
          )),
        },
      )),
    )
    .expect("edit wrapped A2")
    .expect("A2 edit changed")
    .package;
    let after_edit = Revision::open(&package).expect("reopen after wrapped edit");
    let h_row1_wrapped = after_edit.opened.book.sheets[0].row_height(1);
    assert!(
      h_row1_wrapped > h_row1_font,
      "expected wrapped edit on auto-sized row 1 to grow further: {h_row1_wrapped} <= {h_row1_font}"
    );

    // 3. Manually resize row 2 (customHeight="1") -> subsequent FontSize(24) must preserve manual height.
    package = structure::resize(&package, &results, &sheets, sheet_id, LineAxis::Rows, 2, 26)
      .expect("manual resize row 2")
      .expect("resize changed")
      .package;
    package = prepare(&package, &results, &sheets, a3, Change::FontSize(24))
      .expect("font size on manual row 2")
      .expect("font size changed")
      .package;
    let after_manual = Revision::open(&package).expect("reopen after manual row edit");
    let h_row2 = after_manual.opened.book.sheets[0].row_height(2);
    assert!(
      (h_row2 - 26.0).abs() < 0.5,
      "manual customHeight=1 row must stay ~26px, got {h_row2}"
    );
    assert!(
      after_manual.opened.book.sheets[0]
        .rows
        .get(&2)
        .is_some_and(|info| info.custom),
      "manual row must retain custom=true"
    );

    // 4. Protected sheet with formatCells=1 and formatRows=0 must not auto-grow row height.
    let protected_pkg = {
      let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&package)).unwrap();
      let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
      for idx in 0..archive.len() {
        let mut part = archive.by_index(idx).unwrap();
        let name = part.name().unwrap().to_string();
        if name == "xl/worksheets/sheet1.xml" {
          let mut xml = String::new();
          std::io::Read::read_to_string(&mut part, &mut xml).unwrap();
          let patched = xml.replace(
            "</sheetData>",
            r#"</sheetData><sheetProtection sheet="1" formatCells="0" formatRows="1"/>"#,
          );
          out.start_file(&name, zip::write::SimpleFileOptions::default()).unwrap();
          std::io::Write::write_all(&mut out, patched.as_bytes()).unwrap();
        } else {
          out.raw_copy_file(part).unwrap();
        }
      }
      out.finish().unwrap().into_inner()
    };
    let a4 = CellRange {
      sheet_id,
      row: 3,
      column: 0,
      rows: 1,
      columns: 1,
    };
    let protected_after = prepare(&protected_pkg, &results, &sheets, a4, Change::FontSize(24))
      .expect("format on protected sheet with formatCells allowed")
      .expect("font size applied");
    let cold_protected = Revision::open(&protected_after.package).expect("reopen protected");
    assert_eq!(
      cold_protected.opened.book.sheets[0].row_height(3),
      24.0,
      "sheet with format_rows=false must skip auto row-height growth"
    );

    // 5. Horizontal single-row merge sums column widths (fewer wrapped lines than 1-col, still > 24px),
    // while multi-row merge is skipped.
    let h_merge = CellRange {
      sheet_id,
      row: 4,
      column: 0,
      rows: 1,
      columns: 4,
    };
    package = sheet_ops::merge(&package, &results, &sheets, h_merge, MergeMode::Merge)
      .expect("merge A5:D5")
      .expect("merge changed")
      .package;
    package = prepare_change(
      &package,
      &results,
      &sheets,
      Some((
        0,
        &WorkbookEdit {
          target: CellRange {
            sheet_id,
            row: 4,
            column: 0,
            rows: 1,
            columns: 1,
          },
          command: CellCommand::Set(CellInput::Text(
            "Quarterly operating budget breakdown across departments, regions, infrastructure, compliance, and customer support teams".into(),
          )),
        },
      )),
    )
    .expect("set A5")
    .expect("A5 changed")
    .package;
    package = prepare(
      &package,
      &results,
      &sheets,
      CellRange {
        sheet_id,
        row: 4,
        column: 0,
        rows: 1,
        columns: 1,
      },
      Change::Wrap(true),
    )
    .expect("wrap A5")
    .expect("wrap A5 changed")
    .package;
    let after_h_merge = Revision::open(&package).expect("reopen after h-merge");
    let h_row4 = after_h_merge.opened.book.sheets[0].row_height(4);
    assert!(
      h_row4 > 24.0 && h_row4 < h_row0,
      "4-column horizontal merge row height ({h_row4}) must grow above 24px yet stay smaller than 1-column wrap ({h_row0})"
    );

    let v_merge = CellRange {
      sheet_id,
      row: 5,
      column: 0,
      rows: 2,
      columns: 1,
    };
    package = sheet_ops::merge(&package, &results, &sheets, v_merge, MergeMode::Merge)
      .expect("merge A6:A7")
      .expect("v-merge changed")
      .package;
    package = prepare(
      &package,
      &results,
      &sheets,
      CellRange {
        sheet_id,
        row: 5,
        column: 0,
        rows: 1,
        columns: 1,
      },
      Change::FontSize(22),
    )
    .expect("font size on vertical merge A6:A7")
    .expect("v-merge font size changed")
    .package;
    let after_v_merge = Revision::open(&package).expect("reopen after v-merge");
    assert_eq!(
      after_v_merge.opened.book.sheets[0].row_height(5),
      24.0,
      "multi-row vertical merge must not inflate its anchor row"
    );

    // 6. Imported `<row r="8" customHeight="1">` without `ht` must strip `customHeight` when auto-sized
    // so cold-read parity succeeds instead of failing with InvalidOutput.
    let custom_without_ht_pkg = {
      let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&package)).unwrap();
      let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
      for idx in 0..archive.len() {
        let mut part = archive.by_index(idx).unwrap();
        let name = part.name().unwrap().to_string();
        if name == "xl/worksheets/sheet1.xml" {
          let mut xml = String::new();
          std::io::Read::read_to_string(&mut part, &mut xml).unwrap();
          let patched = xml.replace("</sheetData>", r#"<row r="8" customHeight="1"/></sheetData>"#);
          out.start_file(&name, zip::write::SimpleFileOptions::default()).unwrap();
          std::io::Write::write_all(&mut out, patched.as_bytes()).unwrap();
        } else {
          out.raw_copy_file(part).unwrap();
        }
      }
      out.finish().unwrap().into_inner()
    };
    let a8 = CellRange {
      sheet_id,
      row: 7,
      column: 0,
      rows: 1,
      columns: 1,
    };
    let after_custom_no_ht = prepare(&custom_without_ht_pkg, &results, &sheets, a8, Change::FontSize(18))
      .expect("auto-sizing row with customHeight=1 and no ht must pass cold-read check")
      .expect("A8 font size changed");
    let cold_row7 = Revision::open(&after_custom_no_ht.package).expect("reopen row 8");
    assert!(cold_row7.opened.book.sheets[0].row_height(7) >= 32.0);
    assert!(
      !cold_row7.opened.book.sheets[0]
        .rows
        .get(&7)
        .is_some_and(|info| info.custom),
      "auto-sized row must clear stale customHeight=1"
    );
  }
}
