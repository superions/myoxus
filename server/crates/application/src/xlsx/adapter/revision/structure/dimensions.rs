// SPDX-License-Identifier: AGPL-3.0-or-later

//! Header drags size one visible line. Splitting a column run must not
//! change the formatting, outline or geometry of either neighbor.
use super::super::{PackageArchive, cells::blocked, sheet::prefix};
use super::package_edit::{Changes, edit_part};
use super::{
  Block, Candidate, CellRef, DocState, EditError, FormulaResults, InvalidPackage, LineAxis, Result, Revision, Session,
  SheetIdentity, Uuid, Visibility, archive, validate_sheets,
};
use craft_xml::{El, Local, Node};
use gridcraft_engine::core::col_to_letters;
use myoxus_domain::workbook::CellRange;
use serde_json::json;

pub(in crate::xlsx::adapter) fn resize(
  source: &[u8],
  previous: &FormulaResults,
  sheets: &[SheetIdentity],
  sheet_id: Uuid,
  axis: LineAxis,
  at: u32,
  pixels: u32,
) -> Result<Option<Candidate>> {
  let mut revision = Revision::open(source)?;
  let mut zip = archive(source)?;
  let Some(changes) = resize_in_place(&mut revision, &mut zip, sheets, sheet_id, axis, at, pixels)? else {
    return Ok(None);
  };
  // No cell address, formula or calculation order changed.
  revision.opened.inspection.chain = None;
  Ok(Some(Candidate {
    package: revision.finish(changes)?,
    results: previous.clone(),
    warnings: 0,
  }))
}

pub(in crate::xlsx::adapter::revision) fn resize_in_place(
  revision: &mut Revision<'_>,
  zip: &mut PackageArchive<'_>,
  sheets: &[SheetIdentity],
  sheet_id: Uuid,
  axis: LineAxis,
  at: u32,
  pixels: u32,
) -> Result<Option<Changes>> {
  let book = &revision.opened.book;
  validate_sheets(book, sheets)?;
  let i = sheets.iter().position(|s| s.id == sheet_id).ok_or(EditError::Invalid)?;
  let sheet = &book.sheets[i];
  let (command, params, old, cell) = match axis {
    LineAxis::Rows if at < CellRange::MAX_ROWS && (1..=546).contains(&pixels) => (
      "home.rowHeight",
      json!({"sheet":i,"rows":format!("{0}:{0}",at+1),"height":pixels}),
      sheet.row_height(at),
      CellRef::new(at, 0),
    ),
    LineAxis::Columns if at < CellRange::MAX_COLUMNS && (1..=1785).contains(&pixels) => (
      "home.columnWidth",
      json!({"sheet":i,"cols":format!("{0}:{0}",col_to_letters(at)),"width":pixels}),
      sheet.col_width(at),
      CellRef::new(0, at),
    ),
    _ => return Err(EditError::Invalid),
  };
  if old <= 0.
    || sheet.visibility != Visibility::Visible
    || revision.opened.inspection.omit_previews.contains(&sheet.name)
  {
    return Err(blocked(sheet, cell, Block::Unsupported));
  }
  if old == pixels as f32 {
    return Ok(None);
  }
  if axis == LineAxis::Columns && super::super::format::observes_format(book) {
    return Err(blocked(sheet, cell, Block::Unsupported));
  }
  let mut session = Session::new();
  session.add_document(DocState::for_structure(book.clone()));
  session
    .execute_headless(command, params)
    .map_err(|_| blocked(sheet, cell, Block::Protected))?;
  let mut changes = Changes::new();
  let path = &revision.opened.inspection.worksheets[i];
  edit_part(zip, path, &mut changes, |root| match axis {
    LineAxis::Rows => row(root, at + 1, pixels),
    LineAxis::Columns => column(root, at + 1, pixels),
  })?;
  if changes.is_empty() {
    return Ok(None);
  }
  revision.opened.book = session.doc().map_err(|_| InvalidPackage)?.wb.as_ref().clone();
  Ok(Some(changes))
}

fn row(root: &mut El, number: u32, pixels: u32) -> Result<()> {
  let data = root.child_mut(Local("sheetData")).ok_or(InvalidPackage)?;
  let mut pos = data.children.len();
  let mut exists = false;
  for (i, node) in data.children.iter().enumerate() {
    if let Node::El(el) = node {
      let current = el.attr_u32("r").ok_or(InvalidPackage)?;
      if current >= number {
        pos = i;
        exists = current == number;
        break;
      }
    }
  }
  if !exists {
    let new = El::new(format!("{}row", prefix(&data.name))).with_attr("r", number);
    data.children.insert(pos, Node::El(new));
  }
  let Node::El(el) = &mut data.children[pos] else {
    return Err(InvalidPackage.into());
  };
  el.set_attr("ht", gridcraft_xlsx::px_to_pt(pixels as f32));
  el.set_attr("customHeight", "1");
  Ok(())
}

fn column(root: &mut El, number: u32, pixels: u32) -> Result<()> {
  if root.child(Local("cols")).is_none() {
    let pos = root
      .children
      .iter()
      .position(|n| matches!(n,Node::El(e) if e.local()=="sheetData"))
      .ok_or(InvalidPackage)?;
    root
      .children
      .insert(pos, Node::El(El::new(format!("{}cols", prefix(&root.name)))));
  }
  let cols = root.child_mut(Local("cols")).ok_or(InvalidPackage)?;
  let mut resized = El::new(format!("{}col", prefix(&cols.name)));
  let mut inserted = false;
  let mut last = 0;
  let write = |el: &mut El| {
    el.set_attr("min", number);
    el.set_attr("max", number);
    el.set_attr("width", gridcraft_xlsx::px_to_col_width(pixels as f32));
    el.set_attr("customWidth", "1");
    el.remove_attr("bestFit");
  };
  for node in std::mem::take(&mut cols.children) {
    let Node::El(mut col) = node else {
      cols.push(node);
      continue;
    };
    let min = col.attr_u32("min").ok_or(InvalidPackage)?;
    let max = col.attr_u32("max").ok_or(InvalidPackage)?;
    if min <= last || max < min || col.local() != "col" {
      return Err(InvalidPackage.into());
    }
    last = max;
    if max < number || inserted {
      cols.push(col);
      continue;
    }
    if min <= number {
      if col.elements().next().is_some() {
        return Err(InvalidPackage.into());
      }
      resized = col.clone();
      if min < number {
        let mut left = col.clone();
        left.set_attr("max", number - 1);
        cols.push(left);
      }
    }
    write(&mut resized);
    cols.push(resized.clone());
    inserted = true;
    if max > number {
      if min <= number {
        col.set_attr("min", number + 1);
      }
      cols.push(col);
    }
  }
  if !inserted {
    write(&mut resized);
    cols.push(resized);
  }
  Ok(())
}
