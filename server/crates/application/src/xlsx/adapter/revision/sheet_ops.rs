// SPDX-License-Identifier: AGPL-3.0-or-later

//! Lossless worksheet-level operations (Freeze Panes, Merge/Unmerge, Sort,
//! AutoFilter, Conditional Formatting, and Find & Replace). Every operation
//! patches only targeted XML parts and passes `Revision::finish`'s cold-read
//! equality check (`self.opened.book == saved.opened.book`).

use super::{
  Block, Candidate, EditError, Evaluation, InvalidOutput, InvalidPackage, LimitExceeded, PackageArchive, Revision,
  archive, calculate_and_save, calculation, cells, delta, detach_string, encode_model_delta, format, metadata, part,
  sheet::{Worksheet, prefix},
  validate_sheets, worksheet, xml_options,
};
use crate::xlsx::{
  AutoFilterCommand, CfColorScalePreset, CfHighlightOp, CfHighlightPreset, ConditionalFormatCommand, MergeMode,
  ReplaceCommand, SortKey, adapter::view::text_matches,
};
use craft_xml::{El, Event, Local, Node};
use gridcraft_engine::{
  core::{CellError, CellRef, RangeRef, Value, sort_compare},
  display::value_text,
  formula::{self, adjust::shift_relative},
  io::XLSX_FUNCTIONS,
  model::{
    AutoFilter, Cell, CfOperator, CfRule, CfValueKind, Color, CondFormat, Fill, FilterCriterion, Font, Formula,
    LineInfo, Sheet, Style, StyleId, Visibility, Workbook,
  },
  selection::{current_region, current_region_outside_tables},
};
use myoxus_domain::workbook::{CellRange, FormulaResults, SheetIdentity};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use uuid::Uuid;

type Result<T> = std::result::Result<T, EditError>;
type PatchedParts = HashMap<String, Vec<u8>>;
type PatchedPartsWithStyles = (PatchedParts, Option<&'static str>);
type SortCoreOutput = (PatchedParts, FormulaResults, usize);
type AutoFilterCoreOutput = (PatchedParts, bool, FormulaResults, usize);
type CfXmlRuleBuilder = Box<dyn FnOnce(&str) -> El>;
type ReplacePlanOutput = (Workbook, Vec<(usize, CellRef)>, Option<(usize, Worksheet)>);

/// ECMA-376 Part 1 `CT_Worksheet` child element order.
const WORKSHEET_CHILD_ORDER: &[&str] = &[
  "sheetPr",
  "dimension",
  "sheetViews",
  "sheetFormatPr",
  "cols",
  "sheetData",
  "sheetCalcPr",
  "sheetProtection",
  "protectedRanges",
  "scenarios",
  "autoFilter",
  "sortState",
  "dataConsolidate",
  "customSheetViews",
  "mergeCells",
  "phoneticPr",
  "conditionalFormatting",
  "dataValidations",
  "hyperlinks",
  "printOptions",
  "pageMargins",
  "pageSetup",
  "headerFooter",
  "rowBreaks",
  "colBreaks",
  "customProperties",
  "cellWatches",
  "ignoredErrors",
  "smartTags",
  "drawing",
  "legacyDrawing",
  "legacyDrawingHF",
  "drawingHF",
  "picture",
  "oleObjects",
  "controls",
  "webPublishItems",
  "tableParts",
  "extLst",
];

fn worksheet_slot(local: &str) -> usize {
  WORKSHEET_CHILD_ORDER
    .iter()
    .position(|&tag| tag == local)
    .unwrap_or(WORKSHEET_CHILD_ORDER.len())
}

fn insert_worksheet_child(root: &mut El, child: El) {
  let slot = worksheet_slot(child.local());
  let pos = root
    .children
    .iter()
    .position(|node| matches!(node, Node::El(el) if worksheet_slot(el.local()) > slot))
    .unwrap_or(root.children.len());
  root.children.insert(pos, Node::El(child));
}

fn edit_xml_bytes(bytes: &[u8], apply: impl FnOnce(&mut El) -> Result<()>) -> Result<Vec<u8>> {
  let opts = craft_xml::Options {
    comments: true,
    pis: true,
    cdata: true,
    drop_blank_text: false,
    ..xml_options()
  };
  let mut root = opts.parse(bytes).map_err(|_| InvalidPackage)?;
  apply(&mut root)?;
  let xml = root.to_xml();
  if xml.len() as u64 > gridcraft_xlsx::MAX_PART {
    return Err(LimitExceeded.into());
  }
  if opts.parse(xml.as_bytes()).map_err(|_| InvalidOutput)? != root {
    return Err(InvalidOutput.into());
  }
  let mut ev = opts.events(bytes);
  let mut start = None;
  let mut end = 0;
  while let Some(event) = ev.next().map_err(|_| InvalidPackage)? {
    match event {
      Event::Start { .. } => {
        start.get_or_insert(ev.span().start);
      }
      Event::End { .. } => end = ev.span().end,
      _ => (),
    }
  }
  Ok([&bytes[..start.ok_or(InvalidPackage)?], xml.as_bytes(), &bytes[end..]].concat())
}

fn resolve_visible_sheet(rev: &Revision<'_>, sheets: &[SheetIdentity], sheet_id: Uuid) -> Result<usize> {
  validate_sheets(&rev.opened.book, sheets)?;
  let index = sheets.iter().position(|s| s.id == sheet_id).ok_or(EditError::Invalid)?;
  let sheet = &rev.opened.book.sheets[index];
  if sheet.visibility != Visibility::Visible || rev.opened.inspection.omit_previews.contains(&sheet.name) {
    return Err(cells::blocked(sheet, CellRef::new(0, 0), Block::Unsupported));
  }
  Ok(index)
}

// ---------------------------------------------------------------------------
// 1. Freeze Panes
// ---------------------------------------------------------------------------

pub(in crate::xlsx::adapter) fn freeze(
  source: &[u8],
  previous: &FormulaResults,
  sheets: &[SheetIdentity],
  sheet_id: Uuid,
  rows: u32,
  columns: u32,
) -> Result<Option<Candidate>> {
  let mut rev = Revision::open(source)?;
  let mut zip = archive(source)?;
  let Some(changes) = freeze_in_place(&mut rev, &mut zip, sheets, sheet_id, rows, columns)? else {
    return Ok(None);
  };
  rev.opened.inspection.chain = None;
  Ok(Some(Candidate {
    package: rev.finish(changes)?,
    results: previous.clone(),
    warnings: 0,
  }))
}

pub(super) fn freeze_in_place(
  rev: &mut Revision<'_>,
  zip: &mut PackageArchive<'_>,
  sheets: &[SheetIdentity],
  sheet_id: Uuid,
  rows: u32,
  columns: u32,
) -> Result<Option<HashMap<String, Vec<u8>>>> {
  if rows >= CellRange::MAX_ROWS || columns >= CellRange::MAX_COLUMNS {
    return Err(EditError::Invalid);
  }
  let index = resolve_visible_sheet(rev, sheets, sheet_id)?;
  let target = (rows > 0 || columns > 0).then_some((rows, columns));
  let sheet = &rev.opened.book.sheets[index];
  if sheet.freeze == target {
    return Ok(None);
  }
  let active = sheet.view_active;
  let mut model = rev.opened.book.clone();
  let dest = model.sheet_mut(index).ok_or(InvalidPackage)?;
  dest.freeze = target;
  dest.view_top_left = match target {
    Some((r, c)) => CellRef::new(r, c),
    None => CellRef::default(),
  };

  let path = rev.opened.inspection.worksheets[index].clone();
  let raw = part(zip, &path)?;
  let patched = edit_xml_bytes(&raw, |root| {
    let ns = prefix(&root.name).to_owned();
    if root.child(Local("sheetViews")).is_none() {
      let mut views = El::new(format!("{ns}sheetViews"));
      let mut view = El::new(format!("{ns}sheetView"));
      view.set_attr("workbookViewId", 0);
      views.push(view);
      insert_worksheet_child(root, views);
    }
    let views = root.child_mut(Local("sheetViews")).ok_or(InvalidPackage)?;
    if views.child(Local("sheetView")).is_none() {
      let mut view = El::new(format!("{ns}sheetView"));
      view.set_attr("workbookViewId", 0);
      views.push(view);
    }
    let view = views.child_mut(Local("sheetView")).ok_or(InvalidPackage)?;
    let vns = prefix(&view.name).to_owned();
    view.remove_attr("topLeftCell");
    view
      .children
      .retain(|n| !matches!(n, Node::El(e) if matches!(e.local(), "pane" | "selection")));
    let active_a1 = active.a1();
    if let Some((r, c)) = target {
      let pane_name = match (r > 0, c > 0) {
        (true, true) => "bottomRight",
        (true, false) => "bottomLeft",
        _ => "topRight",
      };
      let mut pane = El::new(format!("{vns}pane"));
      if c > 0 {
        pane.set_attr("xSplit", c);
      }
      if r > 0 {
        pane.set_attr("ySplit", r);
      }
      pane.set_attr("topLeftCell", CellRef::new(r, c).a1());
      pane.set_attr("activePane", pane_name);
      pane.set_attr("state", "frozen");
      let mut sel = El::new(format!("{vns}selection"));
      sel.set_attr("pane", pane_name);
      sel.set_attr("activeCell", &active_a1);
      sel.set_attr("sqref", &active_a1);
      view.children.insert(0, Node::El(pane));
      view.children.insert(1, Node::El(sel));
    } else {
      let mut sel = El::new(format!("{vns}selection"));
      sel.set_attr("activeCell", &active_a1);
      sel.set_attr("sqref", &active_a1);
      view.children.insert(0, Node::El(sel));
    }
    Ok(())
  })?;

  let mut changes = HashMap::new();
  changes.insert(path, patched);
  rev.opened.book = model;
  Ok(Some(changes))
}

// ---------------------------------------------------------------------------
// 2. Merge & Center / Merge / Unmerge
// ---------------------------------------------------------------------------

pub(in crate::xlsx::adapter) fn merge(
  source: &[u8],
  previous: &FormulaResults,
  sheets: &[SheetIdentity],
  target: CellRange,
  mode: MergeMode,
) -> Result<Option<Candidate>> {
  let deadline = calculation::deadline();
  let mut rev = Revision::open(source)?;
  let mut zip = archive(source)?;
  let mut metadata = metadata::Metadata::load(&rev, &mut zip)?;
  let mut dirty = Vec::new();
  let mut detached = false;
  let Some((mut changes, added_styles)) = merge_core(
    &mut rev,
    &mut zip,
    &mut metadata,
    sheets,
    target,
    mode,
    Some((previous, deadline)),
    &mut dirty,
    &mut detached,
  )?
  else {
    return Ok(None);
  };
  let (results, warnings) = changes.calc;
  if detached {
    let strings = rev.opened.inspection.strings.as_ref().ok_or(InvalidPackage)?;
    if let Some(sst) = detach_string(part(&mut zip, strings)?)? {
      changes.parts.insert(strings.clone(), sst);
    }
  }
  if !dirty.is_empty() {
    if let Some((id, path)) = &rev.opened.inspection.chain {
      metadata::remove_relationship(&mut zip, &mut changes.parts, id, path)?;
    }
  } else {
    rev.opened.inspection.chain = None;
  }
  Ok(Some(Candidate {
    package: rev.finish_sheet(changes.parts, added_styles, None)?,
    results,
    warnings,
  }))
}

pub(super) struct MergeOutput {
  pub parts: HashMap<String, Vec<u8>>,
  calc: (FormulaResults, usize),
}

#[allow(clippy::too_many_arguments)]
pub(super) fn merge_in_place(
  rev: &mut Revision<'_>,
  zip: &mut PackageArchive<'_>,
  metadata: &mut metadata::Metadata,
  sheets: &[SheetIdentity],
  target: CellRange,
  mode: MergeMode,
  dirty: &mut Vec<(usize, CellRef)>,
  detached: &mut bool,
) -> Result<Option<PatchedPartsWithStyles>> {
  let Some((out, added_styles)) = merge_core(rev, zip, metadata, sheets, target, mode, None, dirty, detached)? else {
    return Ok(None);
  };
  if added_styles.is_some() {
    rev.opened.inspection.styles = Some("xl/styles.xml".to_owned());
  }
  Ok(Some((out.parts, added_styles)))
}

#[allow(clippy::too_many_arguments)]
fn merge_core(
  rev: &mut Revision<'_>,
  zip: &mut PackageArchive<'_>,
  metadata: &mut metadata::Metadata,
  sheets: &[SheetIdentity],
  target: CellRange,
  mode: MergeMode,
  calc_now: Option<(&FormulaResults, std::time::Instant)>,
  dirty_out: &mut Vec<(usize, CellRef)>,
  detached_out: &mut bool,
) -> Result<Option<(MergeOutput, Option<&'static str>)>> {
  let area = cells::rectangle(target)?;
  let index = resolve_visible_sheet(rev, sheets, target.sheet_id)?;
  let book = &rev.opened.book;
  let sheet = &book.sheets[index];

  if book.write_reservation.as_ref().is_some_and(|r| r.password.is_some()) {
    return Err(cells::blocked(sheet, area.start, Block::Protected));
  }
  if sheet.protection.as_ref().is_some_and(|p| !p.format_cells) {
    return Err(cells::blocked(sheet, area.start, Block::Protected));
  }
  if mode != MergeMode::Unmerge {
    if area.is_single() {
      return Ok(None);
    }
    if sheet.tables.iter().any(|t| t.range.intersects(&area)) {
      return Err(cells::blocked(sheet, area.start, Block::Unsupported));
    }
  } else if !sheet.merges.iter().any(|m| m.intersects(&area)) {
    return Ok(None);
  }

  let xml = worksheet(zip, &rev.opened.inspection, index)?;

  // Guard against spills, shared/array formulas, and non-clearable followers.
  if mode != MergeMode::Unmerge {
    for (restricted, reason) in xml.restrictions() {
      if restricted.intersects(&area) {
        return Err(cells::blocked(sheet, restricted.start, reason));
      }
    }
    for spill_range in sheet.spill_ranges.values() {
      if spill_range.intersects(&area) {
        return Err(cells::blocked(sheet, spill_range.start, Block::Spill));
      }
    }
    for pos in area.iter() {
      if sheet.is_row_hidden(pos.row) || sheet.is_col_hidden(pos.col) {
        return Err(cells::blocked(sheet, pos, Block::Unsupported));
      }
      if pos == area.start {
        continue;
      }
      let has_content = sheet
        .cell(pos)
        .is_some_and(|c| !c.value.is_empty() || c.formula.is_some() || c.py.is_some())
        || sheet.cell_pictures.contains_key(&pos);
      if !has_content {
        continue;
      }
      if sheet.is_protected() && book.styles.get(sheet.style_id(pos)).protection.locked {
        return Err(cells::blocked(sheet, pos, Block::Protected));
      }
      if sheet.cell_pictures.contains_key(&pos) {
        return Err(cells::blocked(sheet, pos, Block::RichValue));
      }
      if let Some(cell) = sheet.cell(pos) {
        if cell.py.is_some() {
          return Err(cells::blocked(sheet, pos, Block::Unsupported));
        }
        if let Some(f) = &cell.formula
          && (f.array.is_some() || f.dynamic && super::super::view::preserved_only(f))
        {
          return Err(cells::blocked(sheet, pos, Block::Array));
        }
      }
      if let Some(node) = xml.cell(pos)? {
        cells::check_payload_public(&node, metadata.dynamic, false)
          .map_err(|reason| cells::blocked(sheet, pos, reason))?;
      }
    }
  }

  let mut model = book.clone();
  let mut changed: Vec<(usize, CellRef)> = Vec::new();
  let mut style_changes = HashMap::new();
  let mut added_styles = None;
  let mut anchor_xf_override = None;

  {
    let dest = model.sheet_mut(index).ok_or(InvalidPackage)?;
    dest.merges.retain(|m| !m.intersects(&area));
    if mode != MergeMode::Unmerge {
      dest.merges.push(area);
      for pos in area.iter() {
        if pos == area.start {
          continue;
        }
        if let Some(mut cell) = dest.cell(pos).cloned()
          && (!cell.value.is_empty() || cell.formula.is_some())
        {
          cell.clear_content();
          dest.set_cell(pos, cell);
          changed.push((index, pos));
        }
      }
    }
    // Check if any #SPILL! anchor could be affected by merge/unmerge.
    for (pos, cell) in dest.cells.iter() {
      if cell.formula.is_some() && cell.value == Value::Error(CellError::Spill) {
        changed.push((index, pos));
      }
    }
  }

  if mode == MergeMode::MergeCenter && !format::observes_format(book) {
    let source_xf = xml.style_index(area.start, sheet.cell(area.start).is_some())?;
    let styles_path = rev.opened.inspection.styles.as_deref();
    let (added, maybe_xf) = format::center_style(
      zip,
      styles_path,
      &mut style_changes,
      &mut model,
      index,
      area.start,
      source_xf,
    )?;
    added_styles = added;
    anchor_xf_override = maybe_xf;
  }

  let calc = if let Some((previous, deadline)) = calc_now {
    if !changed.is_empty() {
      calculation::calculate(&mut model, calculation::Change::Cells(&changed), previous, deadline)?
    } else {
      (previous.clone(), 0)
    }
  } else {
    (FormulaResults::default(), 0)
  };
  super::super::check_candidate(&model)?;

  let mut changes = style_changes;
  let mut target_xml_opt = Some(xml);
  for si in 0..model.sheets.len() {
    let mut positions = delta(&rev.opened.book, &model, si)?;
    if si == index && anchor_xf_override.is_some() {
      positions.insert(area.start);
    }
    if positions.is_empty() && si != index {
      continue;
    }
    let sheet_xml = if si == index {
      target_xml_opt.take().ok_or(InvalidPackage)?
    } else {
      worksheet(zip, &rev.opened.inspection, si)?
    };
    let patched_cells_bytes = if positions.is_empty() {
      part(zip, &rev.opened.inspection.worksheets[si])?
    } else {
      let mut patches = BTreeMap::new();
      for at in positions {
        let mut node = match sheet_xml.cell(at)? {
          Some(n) => n,
          None => sheet_xml.new_cell(at)?,
        };
        if si == index
          && at == area.start
          && let Some(xf) = anchor_xf_override
        {
          node.set_attr("s", xf);
        }
        *detached_out |= node.attr("t") == Some("s");
        let formula = cells::formula_patch(&rev.opened.book, &mut model, si, at, || {
          metadata.ensure_dynamic(rev, zip, &mut changes)
        })?;
        let bytes = cells::encode(node, formula, metadata.dynamic, &model.sheets[si], at)?;
        patches.insert(at, bytes);
      }
      sheet_xml.apply(patches)?
    };
    let final_bytes = if si == index {
      let merges = model.sheets[index].merges.clone();
      edit_xml_bytes(&patched_cells_bytes, |root| {
        let ns = prefix(&root.name).to_owned();
        root
          .children
          .retain(|n| !matches!(n, Node::El(e) if e.local() == "mergeCells"));
        if !merges.is_empty() {
          let mut container = El::new(format!("{ns}mergeCells"));
          container.set_attr("count", merges.len());
          for m in &merges {
            let mut item = El::new(format!("{ns}mergeCell"));
            item.set_attr("ref", m.a1());
            container.push(item);
          }
          insert_worksheet_child(root, container);
        }
        Ok(())
      })?
    } else {
      patched_cells_bytes
    };
    changes.insert(rev.opened.inspection.worksheets[si].clone(), final_bytes);
  }

  dirty_out.extend(changed);
  rev.opened.book = model;
  Ok(Some((MergeOutput { parts: changes, calc }, added_styles)))
}

// ---------------------------------------------------------------------------
// 3. Sort
// ---------------------------------------------------------------------------

fn guess_header(wb: &Workbook, sh: &Sheet, r: RangeRef) -> bool {
  if let Some(t) = sh.table_at(r.start) {
    return t.header_row && r.start.row == t.range.start.row;
  }
  if r.height() < 2 {
    return false;
  }
  let mut votes = 0i32;
  for c in r.start.col..=r.end.col {
    let a = sh.value(CellRef::new(r.start.row, c));
    let b = sh.value(CellRef::new(r.start.row + 1, c));
    if a.is_text() && !b.is_text() && !b.is_empty() {
      votes += 1;
    }
    if wb.styles.get(sh.style_id(CellRef::new(r.start.row, c))).font.bold
      != wb.styles.get(sh.style_id(CellRef::new(r.start.row + 1, c))).font.bold
    {
      votes += 1;
    }
  }
  votes > 0
}

fn case_order(a: &str, b: &str) -> std::cmp::Ordering {
  for (ca, cb) in a.chars().zip(b.chars()) {
    if ca != cb {
      return ca.is_uppercase().cmp(&cb.is_uppercase()).then_with(|| ca.cmp(&cb));
    }
  }
  a.len().cmp(&b.len())
}

#[allow(clippy::too_many_arguments)]
pub(in crate::xlsx::adapter) fn sort(
  source: &[u8],
  previous: &FormulaResults,
  sheets: &[SheetIdentity],
  target: CellRange,
  keys: &[SortKey],
  has_header: Option<bool>,
  match_case: bool,
  auto_expand: bool,
) -> Result<Option<Candidate>> {
  let deadline = calculation::deadline();
  let mut rev = Revision::open(source)?;
  let mut zip = archive(source)?;
  let mut metadata = metadata::Metadata::load(&rev, &mut zip)?;
  let mut dirty = Vec::new();
  let mut detached = false;
  let Some((mut changes, results, warnings)) = sort_core(
    &mut rev,
    &mut zip,
    &mut metadata,
    sheets,
    target,
    keys,
    has_header,
    match_case,
    auto_expand,
    Some((previous, deadline)),
    &mut dirty,
    &mut detached,
  )?
  else {
    return Ok(None);
  };
  if detached {
    let strings = rev.opened.inspection.strings.as_ref().ok_or(InvalidPackage)?;
    if let Some(sst) = detach_string(part(&mut zip, strings)?)? {
      changes.insert(strings.clone(), sst);
    }
  }
  if let Some((id, path)) = &rev.opened.inspection.chain {
    metadata::remove_relationship(&mut zip, &mut changes, id, path)?;
  }
  Ok(Some(Candidate {
    package: rev.finish(changes)?,
    results,
    warnings,
  }))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn sort_in_place(
  rev: &mut Revision<'_>,
  zip: &mut PackageArchive<'_>,
  metadata: &mut metadata::Metadata,
  sheets: &[SheetIdentity],
  target: CellRange,
  keys: &[SortKey],
  has_header: Option<bool>,
  match_case: bool,
  auto_expand: bool,
  dirty: &mut Vec<(usize, CellRef)>,
  detached: &mut bool,
) -> Result<Option<HashMap<String, Vec<u8>>>> {
  let Some((changes, _, _)) = sort_core(
    rev,
    zip,
    metadata,
    sheets,
    target,
    keys,
    has_header,
    match_case,
    auto_expand,
    None,
    dirty,
    detached,
  )?
  else {
    return Ok(None);
  };
  Ok(Some(changes))
}

#[allow(clippy::too_many_arguments)]
fn sort_core(
  rev: &mut Revision<'_>,
  zip: &mut PackageArchive<'_>,
  metadata: &mut metadata::Metadata,
  sheets: &[SheetIdentity],
  target: CellRange,
  keys: &[SortKey],
  has_header: Option<bool>,
  match_case: bool,
  auto_expand: bool,
  calc_now: Option<(&FormulaResults, std::time::Instant)>,
  dirty_out: &mut Vec<(usize, CellRef)>,
  detached_out: &mut bool,
) -> Result<Option<SortCoreOutput>> {
  if keys.is_empty() || keys.len() > 8 {
    return Err(EditError::Invalid);
  }
  let raw_area = cells::rectangle(target)?;
  let index = resolve_visible_sheet(rev, sheets, target.sheet_id)?;
  let book = &rev.opened.book;
  let sheet = &book.sheets[index];

  if book.write_reservation.as_ref().is_some_and(|r| r.password.is_some())
    || sheet.protection.as_ref().is_some_and(|p| !p.sort)
  {
    return Err(cells::blocked(sheet, raw_area.start, Block::Protected));
  }

  let area = if auto_expand && raw_area.is_single() {
    if let Some(table) = sheet.table_at(raw_area.start) {
      table
        .data_range()
        .map(|dr| RangeRef::new(table.range.start, dr.end))
        .unwrap_or(table.range)
    } else {
      current_region(sheet, raw_area.start)
    }
  } else {
    raw_area
  };
  if area.count() > 16_384 {
    return Err(LimitExceeded.into());
  }
  let header = has_header.unwrap_or_else(|| guess_header(book, sheet, area));
  let body = if header && area.height() > 1 {
    RangeRef::new(CellRef::new(area.start.row + 1, area.start.col), area.end)
  } else {
    area
  };
  if body.height() <= 1 {
    return Ok(None);
  }
  for key in keys {
    if key.column < body.start.col || key.column > body.end.col {
      return Err(EditError::Invalid);
    }
  }

  let xml = worksheet(zip, &rev.opened.inspection, index)?;

  // Safety guards on sorted region.
  if sheet.merges.iter().any(|m| m.intersects(&body) && !m.is_single()) {
    return Err(cells::blocked(sheet, body.start, Block::Merged));
  }
  for (restricted, reason) in xml.restrictions() {
    if restricted.intersects(&body) {
      return Err(cells::blocked(sheet, restricted.start, reason));
    }
  }
  for spill_range in sheet.spill_ranges.values() {
    if spill_range.intersects(&body) {
      return Err(cells::blocked(sheet, spill_range.start, Block::Spill));
    }
  }
  for row in body.start.row..=body.end.row {
    if sheet.is_row_hidden(row) {
      return Err(cells::blocked(
        sheet,
        CellRef::new(row, body.start.col),
        Block::Unsupported,
      ));
    }
  }
  for col in body.start.col..=body.end.col {
    if sheet.is_col_hidden(col) {
      return Err(cells::blocked(
        sheet,
        CellRef::new(body.start.row, col),
        Block::Unsupported,
      ));
    }
  }
  if sheet.object_anchors().any(|a| body.contains(a.cell))
    || sheet.comments.keys().any(|c| body.contains(*c))
    || sheet.hyperlinks.keys().any(|c| body.contains(*c))
  {
    return Err(cells::blocked(sheet, body.start, Block::Unsupported));
  }
  for pos in body.iter() {
    if sheet.is_protected() && book.styles.get(sheet.style_id(pos)).protection.locked {
      return Err(cells::blocked(sheet, pos, Block::Protected));
    }
    if sheet.cell_pictures.contains_key(&pos) {
      return Err(cells::blocked(sheet, pos, Block::RichValue));
    }
    if let Some(cell) = sheet.cell(pos) {
      if cell.py.is_some() {
        return Err(cells::blocked(sheet, pos, Block::Unsupported));
      }
      if let Some(f) = &cell.formula
        && (f.array.is_some() || f.dynamic || super::super::view::preserved_only(f) || f.expr().is_none())
      {
        return Err(cells::blocked(sheet, pos, Block::Formula));
      }
    }
    if let Some(node) = xml.cell(pos)? {
      cells::check_payload_public(&node, metadata.dynamic, false)
        .map_err(|reason| cells::blocked(sheet, pos, reason))?;
    }
  }

  let row_count = body.height();
  let keyed: Vec<Vec<Value>> = (0..row_count)
    .map(|offset| {
      keys
        .iter()
        .map(|k| sheet.value(CellRef::new(body.start.row + offset, k.column)))
        .collect()
    })
    .collect();
  let mut order: Vec<u32> = (0..row_count).collect();
  order.sort_by(|&a, &b| {
    for (ki, key) in keys.iter().enumerate() {
      let va = &keyed[a as usize][ki];
      let vb = &keyed[b as usize][ki];
      let base = if match_case && va.is_text() && vb.is_text() {
        sort_compare(va, vb).then_with(|| case_order(va.as_text().unwrap_or(""), vb.as_text().unwrap_or("")))
      } else {
        sort_compare(va, vb)
      };
      // Blanks always sort last, whether ascending or descending (Excel rule).
      let cmp = if key.descending && !(va.is_empty() || vb.is_empty()) {
        base.reverse()
      } else {
        base
      };
      if cmp != std::cmp::Ordering::Equal {
        return cmp;
      }
    }
    std::cmp::Ordering::Equal
  });
  if order.iter().enumerate().all(|(i, &o)| i as u32 == o) {
    return Ok(None);
  }

  // Capture source file xf indices and construct permuted model cells.
  let mut model = book.clone();
  let mut moved_xfs: BTreeMap<CellRef, u32> = BTreeMap::new();
  let mut changed: Vec<(usize, CellRef)> = Vec::new();
  {
    let dest = model.sheet_mut(index).ok_or(InvalidPackage)?;
    for (dst_offset, &src_offset) in order.iter().enumerate() {
      let dst_row = body.start.row + dst_offset as u32;
      let src_row = body.start.row + src_offset;
      for col in body.start.col..=body.end.col {
        let src = CellRef::new(src_row, col);
        let dst = CellRef::new(dst_row, col);
        let src_style = sheet.style_id(src);
        let src_xf = xml.style_index(src, sheet.cell(src).is_some())?;
        moved_xfs.insert(dst, src_xf);
        let mut next = sheet.cell(src).cloned();
        if let Some(c) = next.as_mut() {
          c.style = src_style;
          if let Some(f) = &c.formula
            && let Some(expr) = f.expr()
          {
            let shifted = shift_relative(expr, i64::from(dst_row) - i64::from(src_row), 0);
            c.formula = Some(std::sync::Arc::new(Formula::from_expr(shifted)));
          }
          dest.set_cell(dst, c.clone());
        } else if src_style != StyleId::DEFAULT {
          dest.set_cell(
            dst,
            Cell {
              style: src_style,
              ..Cell::default()
            },
          );
        } else {
          dest.remove_cell(dst);
        }
        changed.push((index, dst));
      }
    }
  }

  let (results, warnings) = if let Some((previous, deadline)) = calc_now {
    calculation::calculate(&mut model, calculation::Change::Cells(&changed), previous, deadline)?
  } else {
    (FormulaResults::default(), 0)
  };
  super::super::check_candidate(&model)?;

  let mut changes = HashMap::new();
  let mut target_xml_opt = Some(xml);
  for si in 0..model.sheets.len() {
    let mut positions = delta(&rev.opened.book, &model, si)?;
    if si == index {
      positions.extend(moved_xfs.keys().copied());
    }
    if positions.is_empty() {
      continue;
    }
    let sheet_xml = if si == index {
      target_xml_opt.take().ok_or(InvalidPackage)?
    } else {
      worksheet(zip, &rev.opened.inspection, si)?
    };
    let mut patches = BTreeMap::new();
    for at in positions {
      if si == index
        && let Some(&src_xf) = moved_xfs.get(&at)
      {
        if let Some(old_node) = sheet_xml.cell(at)? {
          *detached_out |= old_node.attr("t") == Some("s");
        }
        let mut node = sheet_xml.new_cell(at)?;
        let inherited_xf = sheet_xml.style_index(at, false)?;
        if src_xf != 0 || inherited_xf != 0 {
          node.set_attr("s", src_xf);
        }
        let formula = if let Some(f) = model.sheets[si].cell(at).and_then(|c| c.formula.as_ref()) {
          let (text, array) = gridcraft_xlsx::cell_formula(&model, si, at, f, XLSX_FUNCTIONS);
          if array {
            return Err(cells::blocked(&model.sheets[si], at, Block::Formula));
          }
          cells::FormulaPatch::Replace(text, None)
        } else {
          cells::FormulaPatch::Remove
        };
        let bytes = cells::encode(node, formula, metadata.dynamic, &model.sheets[si], at)?;
        patches.insert(at, bytes);
      } else {
        let node = match sheet_xml.cell(at)? {
          Some(n) => n,
          None => sheet_xml.new_cell(at)?,
        };
        *detached_out |= node.attr("t") == Some("s");
        let formula = cells::formula_patch(&rev.opened.book, &mut model, si, at, || {
          metadata.ensure_dynamic(rev, zip, &mut changes)
        })?;
        let bytes = cells::encode(node, formula, metadata.dynamic, &model.sheets[si], at)?;
        patches.insert(at, bytes);
      }
    }
    changes.insert(rev.opened.inspection.worksheets[si].clone(), sheet_xml.apply(patches)?);
  }
  dirty_out.extend(changed);
  rev.opened.book = model;
  Ok(Some((changes, results, warnings)))
}

// ---------------------------------------------------------------------------
// 4. AutoFilter
// ---------------------------------------------------------------------------

fn row_matches_criteria(
  book: &Workbook,
  sheet: &Sheet,
  range: RangeRef,
  row: u32,
  criteria: &[(u32, FilterCriterion)],
) -> Result<bool> {
  for (offset, crit) in criteria {
    let col = range.start.col.saturating_add(*offset);
    let pos = CellRef::new(row, col);
    let text = value_text(book, sheet, pos);
    match crit {
      FilterCriterion::Values { values, blanks, .. } => {
        if text.trim().is_empty() {
          if !blanks {
            return Ok(false);
          }
        } else if !values
          .iter()
          .any(|v| v.eq_ignore_ascii_case(&text) || v.to_lowercase() == text.to_lowercase())
        {
          return Ok(false);
        }
      }
      _ => return Err(cells::blocked(sheet, pos, Block::Unsupported)),
    }
  }
  Ok(true)
}

fn observes_visibility(book: &Workbook) -> bool {
  let uses = |text: &str| {
    let u = text.to_ascii_uppercase();
    u.contains("SUBTOTAL(") || u.contains("AGGREGATE(")
  };
  book.sheets.iter().any(|s| {
    s.cells
      .iter()
      .any(|(_, c)| c.formula.as_ref().is_some_and(|f| uses(&f.text)))
  })
}

fn patch_row_visibility(root: &mut El, hidden_updates: &BTreeMap<u32, bool>) -> Result<()> {
  if hidden_updates.is_empty() {
    return Ok(());
  }
  let data = root.child_mut(Local("sheetData")).ok_or(InvalidPackage)?;
  let rns = prefix(&data.name).to_owned();
  let mut remaining = hidden_updates.clone();
  for node in &mut data.children {
    let Node::El(row_el) = node else { continue };
    if row_el.local() != "row" {
      continue;
    }
    let Some(r_one) = row_el.attr_u32("r") else { continue };
    let r = r_one.saturating_sub(1);
    if let Some(hide) = remaining.remove(&r) {
      if hide {
        row_el.set_attr("hidden", 1);
      } else {
        row_el.remove_attr("hidden");
      }
    }
  }
  // Materialize minimal hidden rows for previously empty data rows inside the filter range.
  for (r, hide) in remaining {
    if !hide {
      continue;
    }
    let target_r = r + 1;
    let mut el = El::new(format!("{rns}row"));
    el.set_attr("r", target_r);
    el.set_attr("hidden", 1);
    let pos = data
      .children
      .iter()
      .position(|n| matches!(n, Node::El(e) if e.local() == "row" && e.attr_u32("r").is_some_and(|cur| cur > target_r)))
      .unwrap_or(data.children.len());
    data.children.insert(pos, Node::El(el));
  }
  Ok(())
}

fn build_autofilter_el(ns: &str, af: &AutoFilter, preserved_columns: &HashMap<u32, El>) -> El {
  let mut el = El::new(format!("{ns}autoFilter"));
  el.set_attr("ref", af.range.a1());
  for (col_id, crit) in &af.criteria {
    if let Some(existing) = preserved_columns.get(col_id) {
      el.push(existing.clone());
      continue;
    }
    if let FilterCriterion::Values { values, blanks, .. } = crit {
      let mut fc = El::new(format!("{ns}filterColumn"));
      fc.set_attr("colId", *col_id);
      let mut filters = El::new(format!("{ns}filters"));
      if *blanks {
        filters.set_attr("blank", 1);
      }
      for v in values {
        let mut f = El::new(format!("{ns}filter"));
        f.set_attr("val", v);
        filters.push(f);
      }
      fc.push(filters);
      el.push(fc);
    }
  }
  el
}

pub(in crate::xlsx::adapter) fn autofilter(
  source: &[u8],
  previous: &FormulaResults,
  sheets: &[SheetIdentity],
  command: AutoFilterCommand,
) -> Result<Option<Candidate>> {
  let deadline = calculation::deadline();
  let mut rev = Revision::open(source)?;
  let mut zip = archive(source)?;
  let mut metadata = metadata::Metadata::load(&rev, &mut zip)?;
  let mut detached = false;
  let Some((mut changes, need_recalc, results, warnings)) = autofilter_core(
    &mut rev,
    &mut zip,
    &mut metadata,
    sheets,
    command,
    Some((previous, deadline)),
    &mut detached,
  )?
  else {
    return Ok(None);
  };
  if detached {
    let strings = rev.opened.inspection.strings.as_ref().ok_or(InvalidPackage)?;
    if let Some(sst) = detach_string(part(&mut zip, strings)?)? {
      changes.insert(strings.clone(), sst);
    }
  }
  if need_recalc {
    if let Some((id, path)) = &rev.opened.inspection.chain {
      metadata::remove_relationship(&mut zip, &mut changes, id, path)?;
    }
  } else {
    rev.opened.inspection.chain = None;
  }
  Ok(Some(Candidate {
    package: rev.finish(changes)?,
    results,
    warnings,
  }))
}

pub(super) fn autofilter_in_place(
  rev: &mut Revision<'_>,
  zip: &mut PackageArchive<'_>,
  metadata: &mut metadata::Metadata,
  sheets: &[SheetIdentity],
  command: AutoFilterCommand,
  force_recalc: &mut bool,
  detached: &mut bool,
) -> Result<Option<HashMap<String, Vec<u8>>>> {
  let Some((changes, need_recalc, _, _)) = autofilter_core(rev, zip, metadata, sheets, command, None, detached)? else {
    return Ok(None);
  };
  *force_recalc |= need_recalc;
  Ok(Some(changes))
}

fn autofilter_core(
  rev: &mut Revision<'_>,
  zip: &mut PackageArchive<'_>,
  metadata: &mut metadata::Metadata,
  sheets: &[SheetIdentity],
  command: AutoFilterCommand,
  calc_now: Option<(&FormulaResults, std::time::Instant)>,
  detached_out: &mut bool,
) -> Result<Option<AutoFilterCoreOutput>> {
  let sheet_id = match &command {
    AutoFilterCommand::Toggle { target } => target.sheet_id,
    AutoFilterCommand::FilterValues { sheet_id, .. }
    | AutoFilterCommand::ClearColumn { sheet_id, .. }
    | AutoFilterCommand::ClearAll { sheet_id } => *sheet_id,
  };
  let index = resolve_visible_sheet(rev, sheets, sheet_id)?;
  let book = &rev.opened.book;
  let sheet = &book.sheets[index];

  if book.write_reservation.as_ref().is_some_and(|r| r.password.is_some())
    || sheet.protection.as_ref().is_some_and(|p| !p.autofilter)
  {
    return Err(cells::blocked(sheet, CellRef::new(0, 0), Block::Protected));
  }

  let mut model = book.clone();
  let mut hidden_updates: BTreeMap<u32, bool> = BTreeMap::new();
  let mut untouched_cols: BTreeSet<u32> = BTreeSet::new();

  match command {
    AutoFilterCommand::Toggle { target } => {
      if let Some(existing) = sheet.autofilter.clone() {
        // Turn AutoFilter off and unhide rows within its data range.
        let dest = model.sheet_mut(index).ok_or(InvalidPackage)?;
        dest.autofilter = None;
        let data_start = existing.range.start.row.saturating_add(1);
        for r in data_start..=existing.range.end.row {
          if let Some(info) = dest.rows.get_mut(&r)
            && info.hidden
          {
            info.hidden = false;
            if *info == LineInfo::default() {
              dest.rows.remove(&r);
            }
            hidden_updates.insert(r, false);
          }
        }
      } else {
        let mut r = cells::rectangle(target)?;
        if r.is_single() {
          r = current_region_outside_tables(sheet, r.start);
        } else if r.height() == 1 {
          let region = current_region_outside_tables(sheet, r.start);
          if region.end.row > r.end.row {
            r = RangeRef::new(r.start, CellRef::new(region.end.row, r.end.col));
          }
        }
        if sheet.tables.iter().any(|t| t.range.intersects(&r)) {
          return Err(cells::blocked(sheet, r.start, Block::Unsupported));
        }
        if r.height() < 2 || r.count() > 500_000 {
          return Err(cells::blocked(sheet, r.start, Block::Unsupported));
        }
        let dest = model.sheet_mut(index).ok_or(InvalidPackage)?;
        dest.autofilter = Some(AutoFilter {
          range: r,
          criteria: Vec::new(),
        });
      }
    }
    AutoFilterCommand::FilterValues {
      column,
      values,
      include_blanks,
      ..
    } => {
      let Some(mut af) = sheet.autofilter.clone() else {
        return Err(EditError::Invalid);
      };
      if column < af.range.start.col || column > af.range.end.col {
        return Err(EditError::Invalid);
      }
      if values.len() > 2000 {
        return Err(LimitExceeded.into());
      }
      let offset = column - af.range.start.col;
      for (col_id, _) in &af.criteria {
        if *col_id != offset {
          untouched_cols.insert(*col_id);
        }
      }
      af.criteria.retain(|(col_id, _)| *col_id != offset);
      af.criteria.push((
        offset,
        FilterCriterion::Values {
          values,
          blanks: include_blanks,
          identities: Vec::new(),
        },
      ));
      af.criteria.sort_by_key(|(col_id, _)| *col_id);
      let data_start = af.range.start.row.saturating_add(1);
      if af.range.end.row.saturating_sub(data_start) > 50_000 {
        return Err(LimitExceeded.into());
      }
      for r in data_start..=af.range.end.row {
        let keep = row_matches_criteria(book, sheet, af.range, r, &af.criteria)?;
        let hide = !keep;
        let was_hidden = sheet.is_row_hidden(r);
        if hide != was_hidden {
          hidden_updates.insert(r, hide);
        }
      }
      let dest = model.sheet_mut(index).ok_or(InvalidPackage)?;
      for (&r, &hide) in &hidden_updates {
        if hide {
          dest.rows.entry(r).or_default().hidden = true;
        } else if let Some(info) = dest.rows.get_mut(&r) {
          info.hidden = false;
          if *info == LineInfo::default() {
            dest.rows.remove(&r);
          }
        }
      }
      dest.autofilter = Some(af);
    }
    AutoFilterCommand::ClearColumn { column, .. } => {
      let Some(mut af) = sheet.autofilter.clone() else {
        return Ok(None);
      };
      if column < af.range.start.col || column > af.range.end.col {
        return Err(EditError::Invalid);
      }
      let offset = column - af.range.start.col;
      let before_len = af.criteria.len();
      af.criteria.retain(|(col_id, _)| *col_id != offset);
      if af.criteria.len() == before_len {
        return Ok(None);
      }
      for (col_id, _) in &af.criteria {
        untouched_cols.insert(*col_id);
      }
      let data_start = af.range.start.row.saturating_add(1);
      for r in data_start..=af.range.end.row {
        let keep = row_matches_criteria(book, sheet, af.range, r, &af.criteria)?;
        let hide = !keep;
        if hide != sheet.is_row_hidden(r) {
          hidden_updates.insert(r, hide);
        }
      }
      let dest = model.sheet_mut(index).ok_or(InvalidPackage)?;
      for (&r, &hide) in &hidden_updates {
        if hide {
          dest.rows.entry(r).or_default().hidden = true;
        } else if let Some(info) = dest.rows.get_mut(&r) {
          info.hidden = false;
          if *info == LineInfo::default() {
            dest.rows.remove(&r);
          }
        }
      }
      dest.autofilter = Some(af);
    }
    AutoFilterCommand::ClearAll { .. } => {
      let Some(mut af) = sheet.autofilter.clone() else {
        return Ok(None);
      };
      if af.criteria.is_empty() {
        return Ok(None);
      }
      af.criteria.clear();
      let data_start = af.range.start.row.saturating_add(1);
      let dest = model.sheet_mut(index).ok_or(InvalidPackage)?;
      for r in data_start..=af.range.end.row {
        if let Some(info) = dest.rows.get_mut(&r)
          && info.hidden
        {
          info.hidden = false;
          if *info == LineInfo::default() {
            dest.rows.remove(&r);
          }
          hidden_updates.insert(r, false);
        }
      }
      dest.autofilter = Some(af);
    }
  }

  let need_recalc = !hidden_updates.is_empty() && observes_visibility(&model);
  let (results, warnings) = if let Some((previous, deadline)) = calc_now {
    if need_recalc {
      calculation::calculate(&mut model, calculation::Change::Explicit, previous, deadline)?
    } else {
      (previous.clone(), 0)
    }
  } else {
    (FormulaResults::default(), 0)
  };
  super::super::check_candidate(&model)?;

  let mut changes = HashMap::new();
  for si in 0..model.sheets.len() {
    let positions = if need_recalc && calc_now.is_some() {
      delta(&rev.opened.book, &model, si)?
    } else {
      BTreeSet::new()
    };
    if positions.is_empty() && si != index {
      continue;
    }
    let sheet_bytes = if positions.is_empty() {
      part(zip, &rev.opened.inspection.worksheets[si])?
    } else {
      let sheet_xml = worksheet(zip, &rev.opened.inspection, si)?;
      let mut patches = BTreeMap::new();
      for at in positions {
        let node = match sheet_xml.cell(at)? {
          Some(n) => n,
          None => sheet_xml.new_cell(at)?,
        };
        *detached_out |= node.attr("t") == Some("s");
        let formula = cells::formula_patch(&rev.opened.book, &mut model, si, at, || {
          metadata.ensure_dynamic(rev, zip, &mut changes)
        })?;
        patches.insert(
          at,
          cells::encode(node, formula, metadata.dynamic, &model.sheets[si], at)?,
        );
      }
      sheet_xml.apply(patches)?
    };
    let final_bytes = if si == index {
      let af_after = model.sheets[index].autofilter.clone();
      edit_xml_bytes(&sheet_bytes, |root| {
        let ns = prefix(&root.name).to_owned();
        let mut preserved = HashMap::new();
        if let Some(existing_af) = root.child(Local("autoFilter")) {
          if existing_af.find(Local("sortState")).is_some() {
            return Err(cells::blocked(sheet, CellRef::new(0, 0), Block::Unsupported));
          }
          for fc in existing_af.children(Local("filterColumn")) {
            if let Some(col_id) = fc.attr_u32("colId")
              && untouched_cols.contains(&col_id)
            {
              preserved.insert(col_id, fc.clone());
            }
          }
        }
        root
          .children
          .retain(|n| !matches!(n, Node::El(e) if e.local() == "autoFilter"));
        if let Some(af) = &af_after {
          insert_worksheet_child(root, build_autofilter_el(&ns, af, &preserved));
        }
        patch_row_visibility(root, &hidden_updates)?;
        Ok(())
      })?
    } else {
      sheet_bytes
    };
    changes.insert(rev.opened.inspection.worksheets[si].clone(), final_bytes);
  }

  rev.opened.book = model;
  Ok(Some((changes, need_recalc, results, warnings)))
}

// ---------------------------------------------------------------------------
// 5. Conditional Formatting
// ---------------------------------------------------------------------------

fn highlight_colors(preset: CfHighlightPreset) -> (u32, u32) {
  match preset {
    CfHighlightPreset::Red => (0x9C_00_06, 0xFF_C7_CE),
    CfHighlightPreset::Yellow => (0x9C_65_00, 0xFF_EB_9C),
    CfHighlightPreset::Green => (0x00_61_00, 0xC6_EF_CE),
    CfHighlightPreset::Blue => (0x18_64_AB, 0xE0_F2_FE),
  }
}

fn color_scale_stops(preset: CfColorScalePreset) -> Vec<(CfValueKind, Color)> {
  let (lo, mid, hi) = match preset {
    CfColorScalePreset::GreenYellowRed => (0xF8_69_6B, 0xFF_EB_84, 0x63_BE_7B),
    CfColorScalePreset::RedYellowGreen => (0x63_BE_7B, 0xFF_EB_84, 0xF8_69_6B),
    CfColorScalePreset::BlueWhiteRed => (0x5A_8A_C6, 0xFC_FC_FF, 0xF8_69_6B),
  };
  vec![
    (CfValueKind::Min, Color::Rgb(lo)),
    (CfValueKind::Percentile(50.0), Color::Rgb(mid)),
    (CfValueKind::Max, Color::Rgb(hi)),
  ]
}

fn cf_formula_literal(raw: &str) -> Result<String> {
  let trimmed = raw.trim();
  if trimmed.is_empty() || trimmed.len() > 256 || !trimmed.chars().all(craft_xml::is_xml_char) {
    return Err(EditError::Invalid);
  }
  if let Ok(n) = trimmed.parse::<f64>()
    && n.is_finite()
  {
    return Ok(trimmed.to_owned());
  }
  if let Some(body) = trimmed.strip_prefix('=') {
    let expr = formula::parse(body).map_err(|_| EditError::Invalid)?;
    return Ok(formula::print(&expr));
  }
  Ok(format!("\"{}\"", trimmed.replace('"', "\"\"")))
}

fn make_dxf_style(fg_rgb: u32, bg_rgb: u32) -> Style {
  Style {
    font: Font {
      color: Color::Rgb(fg_rgb),
      ..Font::default()
    },
    fill: Fill::solid(Color::Rgb(bg_rgb)),
    ..Style::default()
  }
}

pub(in crate::xlsx::adapter) fn conditional_format(
  source: &[u8],
  previous: &FormulaResults,
  sheets: &[SheetIdentity],
  command: ConditionalFormatCommand,
) -> Result<Option<Candidate>> {
  let mut rev = Revision::open(source)?;
  let mut zip = archive(source)?;
  let Some((changes, added_styles)) = conditional_format_in_place(&mut rev, &mut zip, sheets, command)? else {
    return Ok(None);
  };
  rev.opened.inspection.chain = None;
  Ok(Some(Candidate {
    package: rev.finish_sheet(changes, added_styles, None)?,
    results: previous.clone(),
    warnings: 0,
  }))
}

pub(super) fn conditional_format_in_place(
  rev: &mut Revision<'_>,
  zip: &mut PackageArchive<'_>,
  sheets: &[SheetIdentity],
  command: ConditionalFormatCommand,
) -> Result<Option<PatchedPartsWithStyles>> {
  let sheet_id = match &command {
    ConditionalFormatCommand::Highlight { target, .. }
    | ConditionalFormatCommand::ColorScale { target, .. }
    | ConditionalFormatCommand::DataBar { target, .. }
    | ConditionalFormatCommand::ClearRange { target } => target.sheet_id,
    ConditionalFormatCommand::ClearSheet { sheet_id } => *sheet_id,
  };
  let index = resolve_visible_sheet(rev, sheets, sheet_id)?;
  let book = &rev.opened.book;
  let sheet = &book.sheets[index];

  if book.write_reservation.as_ref().is_some_and(|r| r.password.is_some())
    || sheet.protection.as_ref().is_some_and(|p| !p.format_cells)
  {
    return Err(cells::blocked(sheet, CellRef::new(0, 0), Block::Protected));
  }

  let path = rev.opened.inspection.worksheets[index].clone();
  let raw = part(zip, &path)?;
  let mut model = book.clone();
  let mut changes = HashMap::new();
  let mut added_styles = None;

  match command {
    ConditionalFormatCommand::ClearSheet { .. } => {
      if sheet.cond_formats.is_empty() {
        return Ok(None);
      }
      let patched = edit_xml_bytes(&raw, |root| {
        if root.descendants().any(|e| e.local() == "conditionalFormattings") {
          return Err(cells::blocked(sheet, CellRef::new(0, 0), Block::Unsupported));
        }
        root
          .children
          .retain(|n| !matches!(n, Node::El(e) if e.local() == "conditionalFormatting"));
        Ok(())
      })?;
      model.sheet_mut(index).ok_or(InvalidPackage)?.cond_formats.clear();
      changes.insert(path, patched);
    }
    ConditionalFormatCommand::ClearRange { target } => {
      let area = cells::rectangle(target)?;
      if !sheet
        .cond_formats
        .iter()
        .any(|cf| cf.ranges.iter().any(|r| r.intersects(&area)))
      {
        return Ok(None);
      }
      let patched = edit_xml_bytes(&raw, |root| {
        if root.descendants().any(|e| e.local() == "conditionalFormattings") {
          return Err(cells::blocked(sheet, area.start, Block::Unsupported));
        }
        let mut next_children = Vec::with_capacity(root.children.len());
        for node in std::mem::take(&mut root.children) {
          let Node::El(mut el) = node else {
            next_children.push(node);
            continue;
          };
          if el.local() != "conditionalFormatting" {
            next_children.push(Node::El(el));
            continue;
          }
          let kept: Vec<RangeRef> = el
            .attr("sqref")
            .unwrap_or("")
            .split_ascii_whitespace()
            .filter_map(RangeRef::parse)
            .filter(|r| !r.intersects(&area))
            .collect();
          if !kept.is_empty() {
            let sqref = kept.iter().map(RangeRef::a1).collect::<Vec<_>>().join(" ");
            el.set_attr("sqref", sqref);
            next_children.push(Node::El(el));
          }
        }
        root.children = next_children;
        Ok(())
      })?;
      let dest = model.sheet_mut(index).ok_or(InvalidPackage)?;
      for cf in &mut dest.cond_formats {
        cf.ranges.retain(|r| !r.intersects(&area));
      }
      dest.cond_formats.retain(|cf| !cf.ranges.is_empty());
      changes.insert(path, patched);
    }
    ConditionalFormatCommand::Highlight {
      target,
      op,
      value_a,
      value_b,
      preset,
    } => {
      let area = cells::rectangle(target)?;
      let priority = sheet
        .cond_formats
        .iter()
        .map(|cf| cf.priority)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
      let (fg, bg) = highlight_colors(preset);
      let style = Box::new(make_dxf_style(fg, bg));
      let (dxf_id, added) = format::append_dxf(
        zip,
        rev.opened.inspection.styles.as_deref(),
        &mut changes,
        Some(fg),
        Some(bg),
      )?;
      added_styles = added;

      let (cf_rule, xml_rule_builder): (CfRule, CfXmlRuleBuilder) = match op {
        CfHighlightOp::Duplicate => (
          CfRule::Duplicate { style },
          Box::new(move |ns: &str| {
            let mut r = El::new(format!("{ns}cfRule"));
            r.set_attr("type", "duplicateValues");
            r.set_attr("dxfId", dxf_id);
            r.set_attr("priority", priority);
            r
          }),
        ),
        CfHighlightOp::ContainsText => {
          let needle = value_a.unwrap_or_default();
          if needle.is_empty() || needle.len() > 256 || !needle.chars().all(craft_xml::is_xml_char) {
            return Err(EditError::Invalid);
          }
          let escaped = needle.replace('"', "\"\"");
          let formula_text = format!("NOT(ISERROR(SEARCH(\"{escaped}\",{})))", area.start.a1());
          let needle_xml = needle.clone();
          (
            CfRule::ContainsText { text: needle, style },
            Box::new(move |ns: &str| {
              let mut r = El::new(format!("{ns}cfRule"));
              r.set_attr("type", "containsText");
              r.set_attr("dxfId", dxf_id);
              r.set_attr("priority", priority);
              r.set_attr("operator", "containsText");
              r.set_attr("text", &needle_xml);
              r.push(El::new(format!("{ns}formula")).with_text(formula_text));
              r
            }),
          )
        }
        CfHighlightOp::Greater
        | CfHighlightOp::Less
        | CfHighlightOp::Equal
        | CfHighlightOp::NotEqual
        | CfHighlightOp::Between => {
          let a = cf_formula_literal(value_a.as_deref().unwrap_or(""))?;
          let b = if op == CfHighlightOp::Between {
            Some(cf_formula_literal(value_b.as_deref().unwrap_or(""))?)
          } else {
            None
          };
          let (model_op, xml_op) = match op {
            CfHighlightOp::Greater => (CfOperator::Greater, "greaterThan"),
            CfHighlightOp::Less => (CfOperator::Less, "lessThan"),
            CfHighlightOp::Equal => (CfOperator::Equal, "equal"),
            CfHighlightOp::NotEqual => (CfOperator::NotEqual, "notEqual"),
            CfHighlightOp::Between => (CfOperator::Between, "between"),
            _ => unreachable!(),
          };
          let a_xml = a.clone();
          let b_xml = b.clone();
          (
            CfRule::CellIs {
              op: model_op,
              a,
              b,
              style,
            },
            Box::new(move |ns: &str| {
              let mut r = El::new(format!("{ns}cfRule"));
              r.set_attr("type", "cellIs");
              r.set_attr("dxfId", dxf_id);
              r.set_attr("priority", priority);
              r.set_attr("operator", xml_op);
              r.push(El::new(format!("{ns}formula")).with_text(a_xml));
              if let Some(bv) = b_xml {
                r.push(El::new(format!("{ns}formula")).with_text(bv));
              }
              r
            }),
          )
        }
      };

      let patched = edit_xml_bytes(&raw, |root| {
        let ns = prefix(&root.name).to_owned();
        let mut block = El::new(format!("{ns}conditionalFormatting"));
        block.set_attr("sqref", area.a1());
        block.push(xml_rule_builder(&ns));
        insert_worksheet_child(root, block);
        Ok(())
      })?;
      model
        .sheet_mut(index)
        .ok_or(InvalidPackage)?
        .cond_formats
        .push(CondFormat {
          ranges: vec![area],
          rule: cf_rule,
          priority,
          stop_if_true: false,
        });
      changes.insert(path, patched);
    }
    ConditionalFormatCommand::ColorScale { target, preset } => {
      let area = cells::rectangle(target)?;
      let priority = sheet
        .cond_formats
        .iter()
        .map(|cf| cf.priority)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
      let stops = color_scale_stops(preset);
      let stops_xml = stops.clone();
      let patched = edit_xml_bytes(&raw, |root| {
        let ns = prefix(&root.name).to_owned();
        let mut block = El::new(format!("{ns}conditionalFormatting"));
        block.set_attr("sqref", area.a1());
        let mut rule = El::new(format!("{ns}cfRule"));
        rule.set_attr("type", "colorScale");
        rule.set_attr("priority", priority);
        let mut cs = El::new(format!("{ns}colorScale"));
        for (kind, _) in &stops_xml {
          let mut cfvo = El::new(format!("{ns}cfvo"));
          match kind {
            CfValueKind::Min => cfvo.set_attr("type", "min"),
            CfValueKind::Max => cfvo.set_attr("type", "max"),
            CfValueKind::Percentile(p) => {
              cfvo.set_attr("type", "percentile");
              cfvo.set_attr("val", *p as u32);
            }
            _ => cfvo.set_attr("type", "min"),
          }
          cs.push(cfvo);
        }
        for (_, color) in &stops_xml {
          let mut c = El::new(format!("{ns}color"));
          if let Color::Rgb(rgb) = color {
            c.set_attr("rgb", format!("FF{:06X}", rgb & 0xFF_FFFF));
          }
          cs.push(c);
        }
        rule.push(cs);
        block.push(rule);
        insert_worksheet_child(root, block);
        Ok(())
      })?;
      model
        .sheet_mut(index)
        .ok_or(InvalidPackage)?
        .cond_formats
        .push(CondFormat {
          ranges: vec![area],
          rule: CfRule::ColorScale { stops },
          priority,
          stop_if_true: false,
        });
      changes.insert(path, patched);
    }
    ConditionalFormatCommand::DataBar { target, color } => {
      let area = cells::rectangle(target)?;
      let priority = sheet
        .cond_formats
        .iter()
        .map(|cf| cf.priority)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
      let rgb = color & 0xFF_FFFF;
      let patched = edit_xml_bytes(&raw, |root| {
        let ns = prefix(&root.name).to_owned();
        let mut block = El::new(format!("{ns}conditionalFormatting"));
        block.set_attr("sqref", area.a1());
        let mut rule = El::new(format!("{ns}cfRule"));
        rule.set_attr("type", "dataBar");
        rule.set_attr("priority", priority);
        let mut db = El::new(format!("{ns}dataBar"));
        db.push(El::new(format!("{ns}cfvo")).with_attr("type", "min"));
        db.push(El::new(format!("{ns}cfvo")).with_attr("type", "max"));
        db.push(El::new(format!("{ns}color")).with_attr("rgb", format!("FF{rgb:06X}")));
        rule.push(db);
        block.push(rule);
        insert_worksheet_child(root, block);
        Ok(())
      })?;
      model
        .sheet_mut(index)
        .ok_or(InvalidPackage)?
        .cond_formats
        .push(CondFormat {
          ranges: vec![area],
          rule: CfRule::DataBar {
            min: CfValueKind::Min,
            max: CfValueKind::Max,
            color: Color::Rgb(rgb),
            gradient: true,
            show_value: true,
          },
          priority,
          stop_if_true: false,
        });
      changes.insert(path, patched);
    }
  }

  super::super::check_candidate(&model)?;
  if added_styles.is_some() {
    rev.opened.inspection.styles = Some("xl/styles.xml".to_owned());
  }
  rev.opened.book = model;
  Ok(Some((changes, added_styles)))
}

// ---------------------------------------------------------------------------
// 6. Find & Replace
// ---------------------------------------------------------------------------

fn replace_text(text: &str, needle: &str, replacement: &str, match_case: bool, whole_cell: bool) -> Option<String> {
  if !text_matches(text, needle, match_case, whole_cell) {
    return None;
  }
  if whole_cell {
    return Some(replacement.to_owned());
  }
  if match_case {
    return Some(text.replace(needle, replacement));
  }
  // Case-insensitive literal replacement preserving original casing outside matches.
  let needle_lower: Vec<char> = needle.to_lowercase().chars().collect();
  if needle_lower.is_empty() {
    return None;
  }
  let chars: Vec<char> = text.chars().collect();
  let mut out = String::with_capacity(text.len());
  let mut i = 0;
  while i < chars.len() {
    let mut matched_end = None;
    let mut j = i;
    let mut k = 0;
    while j < chars.len() && k < needle_lower.len() {
      let lower_c: Vec<char> = chars[j].to_lowercase().collect();
      if k + lower_c.len() <= needle_lower.len() && needle_lower[k..k + lower_c.len()] == lower_c[..] {
        k += lower_c.len();
        j += 1;
        if k == needle_lower.len() {
          matched_end = Some(j);
          break;
        }
      } else {
        break;
      }
    }
    if let Some(end) = matched_end {
      out.push_str(replacement);
      i = end;
    } else {
      out.push(chars[i]);
      i += 1;
    }
  }
  Some(out)
}

pub(in crate::xlsx::adapter) fn replace(
  source: &[u8],
  previous: &FormulaResults,
  sheets: &[SheetIdentity],
  command: &ReplaceCommand,
) -> Result<Option<Candidate>> {
  let deadline = calculation::deadline();
  let revision = Revision::open(source)?;
  let mut zip = archive(source)?;
  let metadata = metadata::Metadata::load(&revision, &mut zip)?;
  let Some((model, changed, single_xml)) = replace_plan(&revision, &mut zip, &metadata, sheets, command)? else {
    return Ok(None);
  };
  calculate_and_save(
    revision,
    zip,
    metadata,
    single_xml,
    model,
    Evaluation {
      change: calculation::Change::Cells(&changed),
      previous,
      deadline,
    },
  )
}

pub(super) fn replace_in_place(
  rev: &mut Revision<'_>,
  zip: &mut PackageArchive<'_>,
  metadata: &mut metadata::Metadata,
  sheets: &[SheetIdentity],
  command: &ReplaceCommand,
  dirty: &mut Vec<(usize, CellRef)>,
  detached: &mut bool,
) -> Result<Option<HashMap<String, Vec<u8>>>> {
  let Some((mut model, changed, single_xml)) = replace_plan(rev, zip, metadata, sheets, command)? else {
    return Ok(None);
  };
  let mut changes = HashMap::new();
  let before = rev.opened.book.clone();
  encode_model_delta(
    &before,
    &mut model,
    rev,
    zip,
    metadata,
    single_xml,
    &mut changes,
    detached,
  )?;
  if metadata.dynamic.is_some() && rev.opened.inspection.metadata.is_none() && changes.contains_key(metadata::PATH) {
    rev.opened.inspection.metadata = Some(metadata::PATH.to_owned());
  }
  dirty.extend(changed);
  rev.opened.book = model;
  Ok(Some(changes))
}

fn replace_plan(
  revision: &Revision<'_>,
  zip: &mut PackageArchive<'_>,
  metadata: &metadata::Metadata,
  sheets: &[SheetIdentity],
  command: &ReplaceCommand,
) -> Result<Option<ReplacePlanOutput>> {
  if command.find.is_empty() || command.find.chars().count() > 256 || command.replace.chars().count() > 1024 {
    return Err(EditError::Invalid);
  }
  let before = &revision.opened.book;
  validate_sheets(before, sheets)?;
  if before.write_reservation.as_ref().is_some_and(|r| r.password.is_some()) {
    return Err(cells::blocked(&before.sheets[0], CellRef::new(0, 0), Block::Protected));
  }

  let sheet_indices: Vec<usize> = if let Some(target) = command.target {
    vec![resolve_visible_sheet(revision, sheets, target.sheet_id)?]
  } else if let Some(id) = command.sheet_id {
    vec![resolve_visible_sheet(revision, sheets, id)?]
  } else {
    before
      .sheets
      .iter()
      .enumerate()
      .filter(|(_, s)| {
        s.visibility == Visibility::Visible && !revision.opened.inspection.omit_previews.contains(&s.name)
      })
      .map(|(i, _)| i)
      .collect()
  };

  let mut model = before.clone();
  let mut changed = Vec::new();
  let mut single_xml: Option<(usize, Worksheet)> = None;
  let restrict_area = command.target.map(cells::rectangle).transpose()?;

  for si in sheet_indices {
    let sh = &before.sheets[si];
    let xml = worksheet(zip, &revision.opened.inspection, si)?;
    let candidates: Vec<CellRef> = sh
      .cells
      .iter()
      .map(|(pos, _)| pos)
      .filter(|pos| restrict_area.is_none_or(|area| area.contains(*pos)))
      .collect();
    for pos in candidates {
      if sh.row_height(pos.row) <= 0. || sh.col_width(pos.col) <= 0. {
        continue;
      }
      let formula_hidden = sh.is_protected() && before.styles.get(sh.style_id(pos)).protection.hidden;
      let Some(cell) = sh.cell(pos) else { continue };
      if formula_hidden && cell.formula.is_some() {
        continue;
      }
      let current_text = if let Some(f) = &cell.formula {
        format!("={}", command.language.print(f, before, si))
      } else {
        match &cell.value {
          Value::Text(t) => t.to_string(),
          Value::Number(_) | Value::Bool(_) => value_text(before, sh, pos),
          _ => continue,
        }
      };
      let Some(next_text) = replace_text(
        &current_text,
        &command.find,
        &command.replace,
        command.match_case,
        command.whole_cell,
      ) else {
        continue;
      };
      if next_text == current_text {
        continue;
      }
      let input = command.language.entry(next_text);
      let single_edit = crate::xlsx::WorkbookEdit {
        target: CellRange {
          sheet_id: sheets[si].id,
          row: pos.row,
          column: pos.col,
          rows: 1,
          columns: 1,
        },
        command: crate::xlsx::CellCommand::Set(input),
      };
      let plan = match cells::plan(before, si, &xml, &single_edit, metadata.dynamic, None) {
        Ok(p) => p,
        Err(EditError::Blocked { .. }) if command.replace_all => continue,
        Err(e) => return Err(e),
      };
      for (at, next_cell) in plan {
        model.sheet_mut(si).ok_or(InvalidPackage)?.set_cell(at, next_cell);
        changed.push((si, at));
      }
      if changed.len() > 16_384 {
        return Err(LimitExceeded.into());
      }
      if !command.replace_all {
        break;
      }
    }
    if single_xml.is_none() && changed.iter().any(|(i, _)| *i == si) {
      single_xml = Some((si, xml));
    }
    if !command.replace_all && !changed.is_empty() {
      break;
    }
  }

  if changed.is_empty() {
    return Ok(None);
  }
  Ok(Some((model, changed, single_xml)))
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::xlsx::{CellCommand, CellInput, Language, WorkbookEdit, adapter};

  fn sheet_ids(bytes: &[u8]) -> Vec<SheetIdentity> {
    let opened = Revision::open(bytes).unwrap();
    opened
      .opened
      .book
      .sheets
      .iter()
      .map(|s| SheetIdentity {
        id: Uuid::new_v4(),
        file_id: s.file_id,
        anchors: Vec::new(),
        name: s.name.clone(),
      })
      .collect()
  }

  fn set_cell(bytes: &[u8], ids: &[SheetIdentity], row: u32, col: u32, input: CellInput) -> Vec<u8> {
    let target = CellRange {
      sheet_id: ids[0].id,
      row,
      column: col,
      rows: 1,
      columns: 1,
    };
    super::super::prepare_change(
      bytes,
      &FormulaResults::default(),
      ids,
      Some((
        0,
        &WorkbookEdit {
          target,
          command: CellCommand::Set(input),
        },
      )),
    )
    .unwrap()
    .unwrap()
    .package
  }

  #[test]
  fn stage3_operations_roundtrip_losslessly_through_cold_read() {
    let mut pkg = adapter::blank().unwrap();
    let ids = sheet_ids(&pkg);
    let sid = ids[0].id;
    let res = FormulaResults::default();

    // Seed table: A1:C4 (headers + 3 rows)
    pkg = set_cell(&pkg, &ids, 0, 0, CellInput::Text("Name".into()));
    pkg = set_cell(&pkg, &ids, 0, 1, CellInput::Text("Amount".into()));
    pkg = set_cell(&pkg, &ids, 0, 2, CellInput::Text("Double".into()));
    pkg = set_cell(&pkg, &ids, 1, 0, CellInput::Text("Charlie".into()));
    pkg = set_cell(&pkg, &ids, 1, 1, CellInput::Number(300.0));
    pkg = set_cell(&pkg, &ids, 1, 2, CellInput::Formula("=B2*2".into()));
    pkg = set_cell(&pkg, &ids, 2, 0, CellInput::Text("Alice".into()));
    pkg = set_cell(&pkg, &ids, 2, 1, CellInput::Number(100.0));
    pkg = set_cell(&pkg, &ids, 2, 2, CellInput::Formula("=B3*2".into()));
    pkg = set_cell(&pkg, &ids, 3, 0, CellInput::Text("Bob".into()));
    pkg = set_cell(&pkg, &ids, 3, 1, CellInput::Number(200.0));
    pkg = set_cell(&pkg, &ids, 3, 2, CellInput::Formula("=B4*2".into()));

    // 1. Freeze top row + first column, then unfreeze
    pkg = freeze(&pkg, &res, &ids, sid, 1, 1).unwrap().unwrap().package;
    assert_eq!(Revision::open(&pkg).unwrap().opened.book.sheets[0].freeze, Some((1, 1)));
    pkg = freeze(&pkg, &res, &ids, sid, 1, 0).unwrap().unwrap().package;
    assert_eq!(Revision::open(&pkg).unwrap().opened.book.sheets[0].freeze, Some((1, 0)));
    pkg = freeze(&pkg, &res, &ids, sid, 0, 0).unwrap().unwrap().package;
    assert_eq!(Revision::open(&pkg).unwrap().opened.book.sheets[0].freeze, None);

    // 2. Sort ascending by Name (A1:C4 with header) + verify shifted formula values
    let table_range = CellRange {
      sheet_id: sid,
      row: 0,
      column: 0,
      rows: 4,
      columns: 3,
    };
    pkg = sort(
      &pkg,
      &res,
      &ids,
      table_range,
      &[SortKey {
        column: 0,
        descending: false,
      }],
      Some(true),
      false,
      false,
    )
    .unwrap()
    .unwrap()
    .package;
    let book = Revision::open(&pkg).unwrap().opened.book;
    assert_eq!(book.sheets[0].value(CellRef::new(1, 0)), Value::text("Alice"));
    assert_eq!(book.sheets[0].value(CellRef::new(1, 1)), Value::Number(100.0));
    assert_eq!(book.sheets[0].value(CellRef::new(1, 2)), Value::Number(200.0));
    assert_eq!(book.sheets[0].value(CellRef::new(3, 0)), Value::text("Charlie"));
    assert_eq!(book.sheets[0].value(CellRef::new(3, 2)), Value::Number(600.0));

    // 3. AutoFilter: Toggle ON, filter to Alice + Charlie (hides Bob), ClearAll, Toggle OFF
    pkg = autofilter(
      &pkg,
      &res,
      &ids,
      AutoFilterCommand::Toggle {
        target: CellRange {
          sheet_id: sid,
          row: 0,
          column: 0,
          rows: 1,
          columns: 1,
        },
      },
    )
    .unwrap()
    .unwrap()
    .package;
    assert!(Revision::open(&pkg).unwrap().opened.book.sheets[0].autofilter.is_some());

    pkg = autofilter(
      &pkg,
      &res,
      &ids,
      AutoFilterCommand::FilterValues {
        sheet_id: sid,
        column: 0,
        values: vec!["Alice".into(), "Charlie".into()],
        include_blanks: false,
      },
    )
    .unwrap()
    .unwrap()
    .package;
    let book = Revision::open(&pkg).unwrap().opened.book;
    assert!(!book.sheets[0].is_row_hidden(1)); // Alice
    assert!(book.sheets[0].is_row_hidden(2)); // Bob hidden
    assert!(!book.sheets[0].is_row_hidden(3)); // Charlie

    pkg = autofilter(&pkg, &res, &ids, AutoFilterCommand::ClearAll { sheet_id: sid })
      .unwrap()
      .unwrap()
      .package;
    assert!(!Revision::open(&pkg).unwrap().opened.book.sheets[0].is_row_hidden(2));

    pkg = autofilter(&pkg, &res, &ids, AutoFilterCommand::Toggle { target: table_range })
      .unwrap()
      .unwrap()
      .package;
    assert!(Revision::open(&pkg).unwrap().opened.book.sheets[0].autofilter.is_none());

    // 4. Format Painter: bold + fill A1, paint onto B1:C1
    pkg = format::prepare(
      &pkg,
      &res,
      &ids,
      CellRange {
        sheet_id: sid,
        row: 0,
        column: 0,
        rows: 1,
        columns: 1,
      },
      crate::xlsx::StyleChange::Background(Some(0x1E_3A_5F)),
    )
    .unwrap()
    .unwrap()
    .package;
    pkg = format::paint_format(
      &pkg,
      &res,
      &ids,
      CellRange {
        sheet_id: sid,
        row: 0,
        column: 0,
        rows: 1,
        columns: 1,
      },
      CellRange {
        sheet_id: sid,
        row: 0,
        column: 1,
        rows: 1,
        columns: 2,
      },
    )
    .unwrap()
    .unwrap()
    .package;
    let book = Revision::open(&pkg).unwrap().opened.book;
    assert_eq!(
      book.sheets[0].style_id(CellRef::new(0, 0)),
      book.sheets[0].style_id(CellRef::new(0, 2))
    );

    // 5. Merge & Center E1:G1, edit anchor E1, then Unmerge
    pkg = set_cell(&pkg, &ids, 0, 4, CellInput::Text("Banner".into()));
    pkg = set_cell(&pkg, &ids, 0, 5, CellInput::Text("Discarded".into()));
    let banner = CellRange {
      sheet_id: sid,
      row: 0,
      column: 4,
      rows: 1,
      columns: 3,
    };
    pkg = merge(&pkg, &res, &ids, banner, MergeMode::MergeCenter)
      .unwrap()
      .unwrap()
      .package;
    let book = Revision::open(&pkg).unwrap().opened.book;
    assert_eq!(book.sheets[0].merges.len(), 1);
    assert_eq!(book.sheets[0].value(CellRef::new(0, 4)), Value::text("Banner"));
    assert_eq!(book.sheets[0].value(CellRef::new(0, 5)), Value::Empty);
    assert_eq!(
      book.styles.get(book.sheets[0].style_id(CellRef::new(0, 4))).align.h,
      gridcraft_engine::model::HAlign::Center
    );
    // Anchor cell can still be edited directly while merged!
    pkg = set_cell(&pkg, &ids, 0, 4, CellInput::Text("Updated Banner".into()));
    assert_eq!(
      Revision::open(&pkg).unwrap().opened.book.sheets[0].value(CellRef::new(0, 4)),
      Value::text("Updated Banner")
    );
    pkg = merge(&pkg, &res, &ids, banner, MergeMode::Unmerge)
      .unwrap()
      .unwrap()
      .package;
    assert!(Revision::open(&pkg).unwrap().opened.book.sheets[0].merges.is_empty());

    // 6. Conditional Formatting: Highlight (>150), ColorScale, DataBar, ClearRange, ClearSheet
    let amounts = CellRange {
      sheet_id: sid,
      row: 1,
      column: 1,
      rows: 3,
      columns: 1,
    };
    pkg = conditional_format(
      &pkg,
      &res,
      &ids,
      ConditionalFormatCommand::Highlight {
        target: amounts,
        op: CfHighlightOp::Greater,
        value_a: Some("150".into()),
        value_b: None,
        preset: CfHighlightPreset::Green,
      },
    )
    .unwrap()
    .unwrap()
    .package;
    pkg = conditional_format(
      &pkg,
      &res,
      &ids,
      ConditionalFormatCommand::DataBar {
        target: amounts,
        color: 0x3B_82_F6,
      },
    )
    .unwrap()
    .unwrap()
    .package;
    pkg = conditional_format(
      &pkg,
      &res,
      &ids,
      ConditionalFormatCommand::ColorScale {
        target: CellRange {
          sheet_id: sid,
          row: 1,
          column: 2,
          rows: 3,
          columns: 1,
        },
        preset: CfColorScalePreset::GreenYellowRed,
      },
    )
    .unwrap()
    .unwrap()
    .package;
    let book = Revision::open(&pkg).unwrap().opened.book;
    assert_eq!(book.sheets[0].cond_formats.len(), 3);
    // Verify live CfCache evaluation matches!
    let mut cache = gridcraft_engine::cf::CfCache::new();
    let look_b4 = cache
      .look(&book, 0, CellRef::new(3, 1))
      .expect("CF should match 300 > 150");
    assert!(look_b4.style.is_some());
    assert!(look_b4.bar.is_some());

    pkg = conditional_format(
      &pkg,
      &res,
      &ids,
      ConditionalFormatCommand::ClearRange { target: amounts },
    )
    .unwrap()
    .unwrap()
    .package;
    assert_eq!(
      Revision::open(&pkg).unwrap().opened.book.sheets[0].cond_formats.len(),
      1
    );
    pkg = conditional_format(&pkg, &res, &ids, ConditionalFormatCommand::ClearSheet { sheet_id: sid })
      .unwrap()
      .unwrap()
      .package;
    assert!(
      Revision::open(&pkg).unwrap().opened.book.sheets[0]
        .cond_formats
        .is_empty()
    );

    // 7. Find & Replace
    pkg = replace(
      &pkg,
      &res,
      &ids,
      &ReplaceCommand {
        sheet_id: Some(sid),
        target: None,
        find: "Alice".into(),
        replace: "Alicia".into(),
        match_case: false,
        whole_cell: false,
        replace_all: true,
        language: Language::En,
      },
    )
    .unwrap()
    .unwrap()
    .package;
    assert_eq!(
      Revision::open(&pkg).unwrap().opened.book.sheets[0].value(CellRef::new(1, 0)),
      Value::text("Alicia")
    );
  }
}
