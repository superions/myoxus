// SPDX-License-Identifier: AGPL-3.0-or-later

//! Style-only commands keep content, calculation state and dependency
//! order intact. Mirror each change in GridCraft and in the original xfs,
//! then require the two independent representations to agree on cold read.
mod table;
use super::{
  Block, Candidate, EditError, InvalidPackage, LimitExceeded, Revision, archive, cells, metadata, part, sheet::prefix,
  validate_sheets, worksheet, xml_options,
};
use crate::xlsx::{NumberPreset as Preset, StyleChange as Change, view::Horizontal};
use craft_xml::{El, Local, Node};
use gridcraft_engine::model::{HAlign, NumFmt, Style, Underline, Visibility, Workbook};
use myoxus_domain::workbook::{CellRange, FormulaResults, SheetIdentity};
use std::collections::{BTreeMap, HashMap};
use table::Group;

type Result<T> = std::result::Result<T, EditError>;
const PATH: &str = "xl/styles.xml";
impl Preset {
  fn specification(self) -> (Option<u32>, &'static str) {
    match self {
      Self::General => (Some(0), "General"),
      Self::Number => (Some(2), "0.00"),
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
  [General, Number, Date, Percentage, Euro, Dollar, Pound]
    .into_iter()
    .find(|p| p.specification().1 == code)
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

fn derive(style: &mut Style, change: Change) {
  match change {
    Change::Number(p) => style.num_fmt = NumFmt::new(p.specification().1),
    Change::Horizontal(value) => style.align.h = align(value).0,
    Change::Bold(value) => style.font.bold = value,
    Change::Italic(value) => style.font.italic = value,
    Change::Underline(value) => {
      if !value {
        style.font.underline = Underline::None
      } else if style.font.underline == Underline::None {
        style.font.underline = Underline::Single
      }
    }
  }
}

struct Styles<'a> {
  xfs: Group<'a>,
  fonts: Group<'a>,
  number: Option<u32>,
}
impl<'a> Styles<'a> {
  fn load(root: &'a El, bytes: &mut Vec<u8>, change: Change) -> Result<Self> {
    let number = if let Change::Number(p) = change {
      let (id, code) = p.specification();
      if let Some(id) = id {
        Some(id)
      } else {
        let (id, tag) = table::number(root, code)?;
        if let Some(tag) = tag {
          let count = root
            .child(Local("numFmts"))
            .map_or(0, |t| t.children(Local("numFmt")).count());
          table::append(bytes, "numFmts", count + 1, &tag.to_xml())?;
        }
        Some(id)
      }
    } else {
      None
    };
    Ok(Self {
      xfs: Group::new(root, "cellXfs", "xf", 65490),
      fonts: Group::new(root, "fonts", "font", 512),
      number,
    })
  }

  fn index(&mut self, source: u32, change: Change) -> Result<usize> {
    let mut xf = self.xfs.base(source)?.clone();
    match change {
      Change::Number(_) => {
        xf.set_attr("numFmtId", self.number.ok_or(InvalidPackage)?);
        xf.set_attr("applyNumberFormat", 1);
      }
      Change::Horizontal(value) => {
        if xf.child(Local("alignment")).is_none() {
          let name = format!("{}alignment", prefix(&xf.name));
          xf.children.insert(0, Node::El(El::new(name)));
        }
        xf.child_mut(Local("alignment"))
          .ok_or(InvalidPackage)?
          .set_attr("horizontal", align(value).1);
        xf.set_attr("applyAlignment", 1);
      }
      Change::Bold(enabled) | Change::Italic(enabled) | Change::Underline(enabled) => {
        let tag = match change {
          Change::Bold(_) => "b",
          Change::Italic(_) => "i",
          _ => "u",
        };
        let mut font = self.fonts.base(xf.attr_u32("fontId").unwrap_or(0))?.clone();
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
        } else if enabled {
          font.push(El::new(format!("{}{tag}", prefix(&font.name))));
        }
        xf.set_attr("fontId", self.fonts.index(&font)?);
        xf.set_attr("applyFont", 1);
      }
    }
    self.xfs.index(&xf)
  }
  fn finish(self, bytes: &mut Vec<u8>) -> Result<()> {
    table::append(bytes, "fonts", self.fonts.count, &self.fonts.added)?;
    table::append(bytes, "cellXfs", self.xfs.count, &self.xfs.added)
  }
}

/// Dates pasted into a General cell derive from the file's Normal xf.
pub(super) fn date_xf(
  archive: &mut craft_zip::Archive<'_>,
  changes: &mut HashMap<String, Vec<u8>>,
  path: &str,
) -> Result<usize> {
  let mut bytes = part(archive, path)?;
  let root = xml_options().parse(&bytes).map_err(|_| InvalidPackage)?;
  let change = Change::Number(Preset::Date);
  let mut styles = Styles::load(&root, &mut bytes, change)?;
  let id = styles.index(0, change)?;
  if !styles.xfs.added.is_empty() {
    styles.finish(&mut bytes)?;
    changes.insert(path.to_owned(), bytes);
  }
  Ok(id)
}

// A stylesheet is optional. For a minimal workbook start with GridCraft's
// Normal style and the two reserved fills, without inserting a UI font.
fn initial() -> Vec<u8> {
  format!(r#"<styleSheet xmlns="{}"><fonts count="1"><font><scheme val="minor"/></font></fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border/></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs></styleSheet>"#,super::package::NS).into_bytes()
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

pub(in crate::xlsx::adapter) fn prepare(
  source: &[u8],
  previous: &FormulaResults,
  sheets: &[SheetIdentity],
  target: CellRange,
  change: Change,
) -> Result<Option<Candidate>> {
  let area = cells::rectangle(target)?;
  let mut rev = Revision::open(source)?;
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
  if matches!(change, Change::Number(_) | Change::Horizontal(_)) && observes_format(book) {
    return Err(cells::blocked(sheet, area.start, Block::Unsupported));
  }
  let mut zip = archive(source)?;
  let xml = worksheet(&mut zip, &rev.opened.inspection, i)?;
  let mut changes = HashMap::new();
  let path = rev.opened.inspection.styles.as_deref();
  let mut bytes = if let Some(path) = path {
    part(&mut zip, path)?
  } else {
    initial()
  };
  let root = xml_options().parse(&bytes).map_err(|_| InvalidPackage)?;
  let mut styles = Styles::load(&root, &mut bytes, change)?;
  let mut model = book.clone();
  let mut modified = BTreeMap::new();
  let mut mapped = HashMap::new();
  for pos in area.iter() {
    if sheet.is_row_hidden(pos.row) || sheet.is_col_hidden(pos.col) {
      return Err(cells::blocked(sheet, pos, Block::Unsupported));
    }
    let old = sheet.style_id(pos);
    let from = xml.style_index(pos, sheet.cell(pos).is_some())?;
    let (next, id) = if let Some(&known) = mapped.get(&(from, old)) {
      known
    } else {
      let next = model.styles.derive(old, |s| derive(s, change));
      if old == next {
        continue;
      }
      let id = styles.index(from, change)?;
      mapped.insert((from, old), (next, id));
      (next, id)
    };
    model.sheet_mut(i).ok_or(InvalidPackage)?.set_style(pos, next);
    modified.insert(pos, xml.styled(pos, id)?);
  }
  if modified.is_empty() {
    return Ok(None);
  }
  super::super::check_candidate(&model)?;
  changes.insert(rev.opened.inspection.worksheets[i].clone(), xml.apply(modified)?);
  styles.finish(&mut bytes)?;
  if path.is_none() {
    metadata::link(&mut zip, &mut changes, "rIdMyoxusStyles", "styles", "styles.xml")?
  }
  changes.insert(path.unwrap_or(PATH).to_owned(), bytes);
  let added = path.is_none().then_some(PATH);
  rev.opened.book = model;
  rev.opened.inspection.chain = None;
  Ok(Some(Candidate {
    package: rev.finish_sheet(changes, added, None)?,
    results: previous.clone(),
    warnings: 0,
  }))
}
