// SPDX-License-Identifier: AGPL-3.0-or-later

//! An Excel name is a reference only when it denotes one unambiguous,
//! absolute rectangle. Never evaluate arbitrary formulas to discover links.
use super::Workbook;
use crate::xlsx::{CalcRange, StructureImpact};
use gridcraft_engine::{
  core::RangeRef,
  formula::{Expr, RefKind, SheetSel, parse_name},
  model::Visibility,
};
use myoxus_domain::workbook::{AnchorKind, CellRange, SheetIdentity};
use std::collections::HashMap;

fn rect(sheet: &SheetIdentity, r: RangeRef) -> CellRange {
  CellRange {
    sheet_id: sheet.id,
    row: r.start.row,
    column: r.start.col,
    rows: r.height(),
    columns: r.width(),
  }
}

pub(super) fn catalog(book: &Workbook, sheets: &[SheetIdentity]) -> Vec<CalcRange> {
  let mut entries = Vec::new();
  for (sheet, id) in book.sheets.iter().zip(sheets) {
    for table in &sheet.tables {
      entries.push(CalcRange {
        area: rect(id, table.range),
        kind: AnchorKind::Table {
          file_id: table.id,
          name: table.name.clone(),
        },
      });
    }
  }
  for n in &book.names {
    if n.hidden || n.name.starts_with("_xlnm.") {
      continue;
    }
    let scope = if let Some(i) = n.scope {
      if !book.sheets.get(i).is_some_and(|s| s.visibility == Visibility::Visible) {
        continue;
      }
      Some(sheets[i].id)
    } else {
      None
    };
    let Ok(Expr::Ref(r)) = parse_name(n.formula.trim_start_matches('=')) else {
      continue;
    };
    match &r.kind {
      RefKind::Cell(a) if a.row_abs && a.col_abs => {}
      RefKind::Range(a, b) if a.row_abs && a.col_abs && b.row_abs && b.col_abs => {}
      _ => continue,
    }
    let Some(i) = (match &r.sheet {
      SheetSel::Current => n.scope,
      SheetSel::Named(name) => book.sheet_index(name),
      SheetSel::Span(..) => None,
    }) else {
      continue;
    };
    entries.push(CalcRange {
      area: rect(&sheets[i], r.range()),
      kind: AnchorKind::Name {
        scope,
        name: n.name.clone(),
      },
    });
  }
  let mut counts = HashMap::new();
  for entry in &entries {
    *counts.entry(entry.kind.clone()).or_insert(0_u32) += 1;
  }
  entries.retain(|entry| counts[&entry.kind] == 1);
  entries
}

pub(super) fn reconcile(book: &Workbook, sheets: &mut [SheetIdentity], impact: &mut StructureImpact) {
  if !sheets
    .iter()
    .flat_map(|s| &s.anchors)
    .any(|a| a.kind != AnchorKind::Rectangle && a.area.is_some())
  {
    return;
  }
  let destinations: HashMap<_, _> = catalog(book, sheets).into_iter().map(|r| (r.kind, r.area)).collect();
  for sheet in sheets {
    for anchor in &mut sheet.anchors {
      if anchor.area.is_some() && anchor.kind != AnchorKind::Rectangle {
        anchor.area = destinations
          .get(&anchor.kind)
          .filter(|r| r.sheet_id == sheet.id)
          .copied();
        if anchor.area.is_none() {
          impact.deleted_anchors += 1;
        }
      }
    }
  }
}
