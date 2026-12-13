// SPDX-License-Identifier: AGPL-3.0-or-later

use craft_xml::{El, Local, Node};
use gridcraft_engine::{
  core::{CellRef, RangeRef, Value},
  formula::{self, adjust::shift_relative},
  io::XLSX_FUNCTIONS,
  model::{Cell, Formula, Sheet, Workbook},
};
use myoxus_domain::workbook::CellRange;
use std::collections::BTreeMap;

use super::super::view::preserved_only;
use super::{
  Block, EditError, InvalidOutput, LimitExceeded,
  sheet::{Worksheet, prefix},
};
use crate::xlsx::{CellCommand, CellInput, WorkbookEdit};

type Result<T> = std::result::Result<T, EditError>;

pub(super) fn blocked(sh: &Sheet, cell: CellRef, reason: Block) -> EditError {
  EditError::Blocked {
    sheet: sh.name.clone(),
    cell,
    reason,
  }
}

fn rectangle(target: CellRange) -> Result<RangeRef> {
  if !target.is_valid() {
    return Err(EditError::Invalid);
  }
  let start = CellRef::new(target.row, target.column);
  let end = CellRef::new(target.row + target.rows - 1, target.column + target.columns - 1);
  let area = RangeRef::new(start, end);
  if area.count() > 16384 {
    return Err(LimitExceeded.into());
  }
  Ok(area)
}

fn translate(f: &Formula, source: CellRef, destination: CellRef) -> Result<Formula> {
  let expr = f.expr().ok_or(EditError::Invalid)?;
  let shifted = shift_relative(
    expr,
    i64::from(destination.row) - i64::from(source.row),
    i64::from(destination.col) - i64::from(source.col),
  );
  Ok(Formula::from_expr(shifted))
}

fn input(value: &CellInput, origin: Option<CellRef>, at: CellRef) -> Result<Cell> {
  Ok(match value {
    CellInput::Clear => Cell::default(),
    CellInput::Number(n) if n.is_finite() => Cell::value(Value::Number(*n)),
    CellInput::Boolean(b) => Cell::value(Value::Bool(*b)),
    CellInput::Text(s) if s.encode_utf16().count() <= 32767 => Cell::value(Value::text(s.as_str())),
    CellInput::Formula(text) => {
      let body = text.strip_prefix('=').ok_or(EditError::Invalid)?;
      if body.starts_with('=')
        || body.encode_utf16().count() > formula::MAX_FORMULA_LEN
        || !body.chars().all(craft_xml::is_xml_char)
      {
        return Err(EditError::Invalid);
      }
      let f = Formula::from_expr(formula::parse(body).map_err(|_| EditError::Invalid)?);
      Cell::formula(match origin {
        Some(from) => translate(&f, from, at)?,
        None => f,
      })
    }
    _ => return Err(EditError::Invalid),
  })
}

/// Validate every protected area against the rectangle before constructing any
/// replacement. A follower can look like an ordinary cached scalar on disk.
fn guard(book: &Workbook, sh: &Sheet, xml: &Worksheet, target: RangeRef, dynamic: Option<u32>) -> Result<()> {
  let denied = |cell, reason| blocked(sh, cell, reason);
  if book.write_reservation.as_ref().is_some_and(|r| r.password.is_some()) {
    return Err(denied(target.start, Block::Protected));
  }
  for area in &sh.merges {
    if let Some(hit) = area.intersection(&target) {
      return Err(denied(hit.start, Block::Merged));
    }
  }
  for (area, reason) in xml.restrictions() {
    let Some(hit) = area.intersection(&target) else {
      continue;
    };
    if reason == Block::Shared {
      return Err(denied(hit.start, reason));
    }
    let supported = sh
      .cell(area.start)
      .and_then(|cell| cell.formula.as_ref())
      .is_some_and(|f| f.dynamic && f.array.is_none() && !preserved_only(f));
    if !supported {
      return Err(denied(hit.start, Block::Array));
    }
    if !hit.is_single() || hit.start != area.start {
      return Err(denied(area.start, Block::Spill));
    }
  }
  for table in &sh.tables {
    if let Some(hit) = target.intersection(&table.range)
      && table.header_row
      && hit.start.row == table.range.start.row
    {
      return Err(denied(hit.start, Block::Metadata));
    }
  }
  for at in target.iter() {
    if sh.is_protected() && book.styles.get(sh.style_id(at)).protection.locked {
      return Err(denied(at, Block::Protected));
    }
    if sh.cell_pictures.contains_key(&at) {
      return Err(denied(at, Block::RichValue));
    }
    if let Some(cell) = sh.cell(at) {
      if cell.py.is_some() {
        return Err(denied(at, Block::Unsupported));
      }
      if let Some(f) = &cell.formula
        && (f.array.is_some() || f.dynamic && preserved_only(f))
      {
        return Err(denied(at, Block::Array));
      }
    }
    if let Some(node) = xml.cell(at)? {
      check_payload(&node, dynamic, false).map_err(|reason| denied(at, reason))?;
      if node.has_attr("cm") && !sh.cell(at).and_then(|c| c.formula.as_ref()).is_some_and(|f| f.dynamic) {
        return Err(denied(at, Block::Metadata));
      }
    }
  }
  Ok(())
}

fn check_payload(node: &El, dynamic: Option<u32>, cache_only: bool) -> std::result::Result<(), Block> {
  if node.has_attr("vm") {
    return Err(Block::RichValue);
  }
  if node.has_attr("cm") && (dynamic.is_none() || node.attr_u32("cm") != dynamic) {
    return Err(Block::Metadata);
  }
  for child in node.elements() {
    if prefix(&child.name) != prefix(&node.name) {
      return Err(Block::Metadata);
    }
    match child.local() {
      "f" if cache_only => continue,
      "f" => {
        if child
          .attrs
          .iter()
          .any(|(a, _)| !matches!(a.as_str(), "t" | "ref" | "ca" | "aca"))
          || !matches!(child.attr("t"), None | Some("normal" | "array"))
          || child.elements().next().is_some()
        {
          return Err(Block::Formula);
        }
      }
      "v" if child.attrs.is_empty() && child.elements().next().is_none() => (),
      "is"
        if child.attrs.is_empty()
          && child.elements().all(|e| {
            e.local() == "t"
              && prefix(&e.name) == prefix(&node.name)
              && e.attrs.iter().all(|(k, _)| k == "xml:space")
              && e.elements().next().is_none()
          }) =>
      {
        ()
      }
      _ => return Err(Block::Metadata),
    }
  }
  Ok(())
}

/// Freeze a fill source and validate all inputs before touching the model.
pub(super) fn plan(
  book: &Workbook,
  index: usize,
  xml: &Worksheet,
  edit: &WorkbookEdit,
  dynamic: Option<u32>,
) -> Result<BTreeMap<CellRef, Cell>> {
  let sh = book.sheet(index).ok_or(EditError::Invalid)?;
  let area = rectangle(edit.target)?;
  let base = area.start;
  guard(book, sh, xml, area, dynamic)?;
  let source = if let CellCommand::Fill { source } = &edit.command {
    if source.sheet_id != edit.target.sheet_id {
      return Err(EditError::Invalid);
    }
    let origin = rectangle(*source)?;
    guard(book, sh, xml, origin, dynamic)?;
    Some(origin)
  } else {
    None
  };
  let mut budget = craft_zip::Budget::new("input bytes", 1 << 20);
  let mut result = BTreeMap::new();
  for (i, pos) in area.iter().enumerate() {
    let mut next = match &edit.command {
      CellCommand::Set(v) if area.is_single() => input(v, None, pos)?,
      CellCommand::Clear => Cell::default(),
      CellCommand::Paste { cells, origin } if cells.len() as u64 == area.count() => {
        let from = if let Some((r, c)) = origin {
          let start = CellRef::new(*r, *c);
          Some(
            start
              .offset((pos.row - base.row).into(), (pos.col - base.col).into())
              .ok_or(EditError::Invalid)?,
          )
        } else {
          None
        };
        input(&cells[i], from, pos)?
      }
      CellCommand::Fill { .. } => {
        let origin = source.ok_or(EditError::Invalid)?;
        let from = CellRef::new(
          origin.start.row + (pos.row - base.row) % origin.height(),
          origin.start.col + (pos.col - base.col) % origin.width(),
        );
        let cell = sh.cell(from);
        if sh.spill.contains_key(&from) {
          return Err(blocked(sh, from, Block::Unsupported));
        }
        match cell.and_then(|c| c.formula.as_ref()) {
          Some(f) if f.array.is_none() && !preserved_only(f) => Cell::formula(translate(f, from, pos)?),
          Some(_) => return Err(blocked(sh, from, Block::Formula)),
          None => Cell::value(sh.value(from)),
        }
      }
      _ => return Err(EditError::Invalid),
    };
    next.style = sh.cell(pos).map(|c| c.style).unwrap_or_default();
    let bytes = next
      .formula
      .as_ref()
      .map_or_else(|| next.value.as_text().map_or(0, str::len), |f| f.text.len());
    budget.charge(bytes as u64).map_err(|_| LimitExceeded)?;
    if next.formula.as_ref().is_some_and(|f| preserved_only(f)) {
      return Err(blocked(sh, pos, Block::Formula));
    }
    let previous = sh.cell(pos);
    // Re-entering a formula must not refresh a volatile cache or consume undo.
    if let Some(f) = &next.formula
      && previous
        .and_then(|c| c.formula.as_ref())
        .is_some_and(|old| old.text == f.text)
    {
      continue;
    }
    if previous.map_or(!next.is_blank(), |cell| *cell != next) {
      result.insert(pos, next);
    }
  }
  Ok(result)
}

pub(super) enum FormulaPatch {
  Keep,
  Remove,
  Replace(String, Option<(u32, RangeRef)>),
}

pub(super) fn formula_patch(
  before: &Workbook,
  model: &mut Workbook,
  index: usize,
  at: CellRef,
  dynamic: impl FnOnce() -> Result<u32>,
) -> Result<FormulaPatch> {
  let sh = &model.sheets[index];
  let prev = &before.sheets[index];
  let Some(f) = sh.cell(at).and_then(|c| c.formula.as_ref()) else {
    return Ok(FormulaPatch::Remove);
  };
  if prev.cell(at).and_then(|c| c.formula.as_ref()) == Some(f) && prev.spill_ranges.get(&at) == sh.spill_ranges.get(&at)
  {
    return Ok(FormulaPatch::Keep);
  }
  if f.array.is_some() || preserved_only(f) {
    return Err(blocked(sh, at, Block::Formula));
  }
  let (text, array) = gridcraft_xlsx::cell_formula(model, index, at, f, XLSX_FUNCTIONS);
  if !array {
    return Ok(FormulaPatch::Replace(text, None));
  }
  let cm = dynamic()?;
  // Match the file reader: the anchor always carries cm, but only a
  // multi-cell spill has a separate range in the sparse sheet model.
  let sh = model.sheet_mut(index).ok_or(InvalidOutput)?;
  let area = sh.spill_ranges.get(&at).copied().unwrap_or(RangeRef::cell(at));
  if area.is_single() {
    sh.spill_ranges.remove(&at);
  }
  let formula = sh
    .cells
    .get_mut(at)
    .and_then(|c| c.formula.as_mut())
    .ok_or(InvalidOutput)?;
  std::sync::Arc::make_mut(formula).dynamic = true;
  Ok(FormulaPatch::Replace(text, Some((cm, area))))
}

/// Reencode only the explicitly changed value, formula and its cache. Styles
/// refer to source xf indices, which need not equal GridCraft style IDs.
pub(super) fn encode(
  mut node: El,
  formula: FormulaPatch,
  dynamic: Option<u32>,
  sheet: &Sheet,
  at: CellRef,
) -> Result<Vec<u8>> {
  let cache_only = matches!(formula, FormulaPatch::Keep);
  check_payload(&node, dynamic, cache_only).map_err(|reason| blocked(sheet, at, reason))?;
  let p = prefix(&node.name).to_owned();
  let replace = |n: &Node| matches!(n,Node::El(e) if matches!(e.local(),"is"|"v") || (!cache_only && e.local()=="f"));
  let mut offset = node.children.iter().position(replace).unwrap_or(node.children.len());
  node.children.retain(|n| !replace(n));
  if !cache_only {
    node.remove_attr("cm");
  }
  if let FormulaPatch::Replace(text, spill) = formula {
    let mut f = El::new(format!("{p}f")).with_text(text);
    if let Some((cm, range)) = spill {
      f.set_attr("t", "array");
      f.set_attr("ref", range.a1());
      node.set_attr("cm", cm);
    }
    node.children.insert(offset, f.into());
    offset += 1;
  }
  let is_formula = node.child(Local("f")).is_some();
  let (kind, content) = match &sheet.value(at) {
    Value::Number(v) if v.is_finite() => (None, Some(v.to_string())),
    Value::Bool(v) => (Some("b"), Some(if *v { "1" } else { "0" }.to_owned())),
    Value::Text(v) if is_formula => (Some("str"), Some(gridcraft_xlsx::encode_xstring(v))),
    Value::Text(v) => {
      let t = El::new(format!("{p}t"))
        .with_attr("xml:space", "preserve")
        .with_text(gridcraft_xlsx::encode_xstring(v));
      node
        .children
        .insert(offset, El::new(format!("{p}is")).with_child(t).into());
      (Some("inlineStr"), None)
    }
    Value::Error(e) => (Some("e"), Some(e.as_str().into())),
    Value::Empty => (None, None),
    _ => return Err(InvalidOutput.into()),
  };
  if let Some(t) = kind {
    node.set_attr("t", t);
  } else {
    node.remove_attr("t");
  }
  if let Some(content) = content {
    node
      .children
      .insert(offset, El::new(format!("{p}v")).with_text(content).into());
  }
  if node.children.is_empty() && node.attrs.iter().all(|(k, _)| k == "r") {
    return Ok(Vec::new());
  }
  Ok(node.to_xml().into_bytes())
}
