// SPDX-License-Identifier: AGPL-3.0-or-later

use gridcraft_engine::{calc::is_known_function, io::XLSX_FUNCTIONS, model::Workbook};
use gridcraft_xlsx::{IoError, ReadOptions, ReadReport, XlsxKind, read_xlsx_with, write_xlsx_named_with};

use super::{PreparedWorkbook, WorkbookError};
mod anchors;
mod language;
mod package;
mod preview;
mod revision;
pub use language::{Function, Language};
pub(super) mod view;

pub(super) enum Preparation {
  Unchanged,
  Confirm(super::StructureImpact),
  Blocked(super::Block),
  Verified(super::VerifiedRevision, usize),
}

pub(super) fn prepare_revision(
  mut current: super::WorkbookRevision,
  command: super::WorkbookMutation,
) -> crate::auth::AuthResult<Preparation> {
  use crate::auth::AuthError;
  use myoxus_domain::workbook::CalculationState;
  let previous = match current.calculation {
    CalculationState::Imported => Default::default(),
    CalculationState::Calculated { results } => results,
  };
  use super::WorkbookMutation;
  let prepared = match command {
    WorkbookMutation::Structure { change, confirmation } => revision::structure::prepare(
      &current.package,
      &previous,
      &mut current.sheets,
      current.revision_id,
      change,
      confirmation.as_deref(),
    ),
    WorkbookMutation::Format { target, change } => {
      revision::format::prepare(&current.package, &previous, &current.sheets, target, change)
    }
    WorkbookMutation::Resize {
      sheet_id,
      axis,
      at,
      pixels,
    } => revision::structure::resize(&current.package, &previous, &current.sheets, sheet_id, axis, at, pixels),
    WorkbookMutation::Freeze {
      sheet_id,
      rows,
      columns,
    } => revision::sheet_ops::freeze(&current.package, &previous, &current.sheets, sheet_id, rows, columns),
    WorkbookMutation::Merge { target, mode } => {
      revision::sheet_ops::merge(&current.package, &previous, &current.sheets, target, mode)
    }
    WorkbookMutation::PaintFormat { source, target } => {
      revision::format::paint_format(&current.package, &previous, &current.sheets, source, target)
    }
    WorkbookMutation::Sort {
      target,
      keys,
      has_header,
      match_case,
      auto_expand,
    } => revision::sheet_ops::sort(
      &current.package,
      &previous,
      &current.sheets,
      target,
      &keys,
      has_header,
      match_case,
      auto_expand,
    ),
    WorkbookMutation::AutoFilter(cmd) => {
      revision::sheet_ops::autofilter(&current.package, &previous, &current.sheets, cmd)
    }
    WorkbookMutation::ConditionalFormat(cmd) => {
      revision::sheet_ops::conditional_format(&current.package, &previous, &current.sheets, cmd)
    }
    WorkbookMutation::Replace(cmd) => revision::sheet_ops::replace(&current.package, &previous, &current.sheets, &cmd),
    WorkbookMutation::Recalculate => revision::prepare_change(&current.package, &previous, &current.sheets, None),
    WorkbookMutation::Edit(edit) => {
      let index = current
        .sheets
        .iter()
        .position(|s| s.id == edit.target.sheet_id)
        .ok_or_else(|| AuthError::NotFound("worksheet".into()))?;
      revision::prepare_change(&current.package, &previous, &current.sheets, Some((index, &edit)))
    }
    WorkbookMutation::AddSheetWithId { after, id, name } => revision::prepare_batch(
      &current.package,
      &previous,
      &mut current.sheets,
      current.revision_id,
      vec![WorkbookMutation::AddSheetWithId { after, id, name }],
    ),
    WorkbookMutation::Undo | WorkbookMutation::Redo => Err(revision::EditError::Invalid),
  };
  map_preparation(prepared, current.sheets)
}

pub(super) fn prepare_batch(
  mut current: super::WorkbookRevision,
  commands: Vec<super::WorkbookMutation>,
) -> crate::auth::AuthResult<Preparation> {
  use myoxus_domain::workbook::CalculationState;
  let previous = match current.calculation {
    CalculationState::Imported => Default::default(),
    CalculationState::Calculated { results } => results,
  };
  let prepared = revision::prepare_batch(
    &current.package,
    &previous,
    &mut current.sheets,
    current.revision_id,
    commands,
  );
  map_preparation(prepared, current.sheets)
}

fn map_preparation(
  prepared: Result<Option<revision::Candidate>, revision::EditError>,
  sheets: Vec<myoxus_domain::workbook::SheetIdentity>,
) -> crate::auth::AuthResult<Preparation> {
  use crate::auth::AuthError;
  use myoxus_domain::workbook::CalculationState;
  match prepared {
    Err(revision::EditError::Confirm(impact)) => Ok(Preparation::Confirm(*impact)),
    Ok(None) => Ok(Preparation::Unchanged),
    Ok(Some(candidate)) => Ok(Preparation::Verified(
      super::VerifiedRevision {
        package: candidate.package.into(),
        sheets,
        calculation: CalculationState::Calculated {
          results: candidate.results,
        },
      },
      candidate.warnings,
    )),
    Err(revision::EditError::Blocked { reason, .. }) => Ok(Preparation::Blocked(reason)),
    Err(revision::EditError::Invalid) => Err(AuthError::InvalidInput("MIX_WORKBOOK_INVALID_COMMAND".into())),
    Err(revision::EditError::Package(e)) => Err(super::mutation::processing(e)),
  }
}

/// Keep source restrictions attached to the transient model until candidate generation.
#[derive(Default)]
struct Opened {
  book: Workbook,
  report: ReadReport,
  inspection: package::Inspection,
}

pub(super) fn prepare(original: bytes::Bytes) -> Result<PreparedWorkbook, WorkbookError> {
  let Opened {
    book,
    report,
    inspection,
  } = read(&original)?;
  let (inventory, preview) = preview::build(&book, &report, inspection);
  Ok(PreparedWorkbook {
    original,
    inventory,
    preview,
  })
}

/// Keep the reader and writer on identical implicit-intersection and spill rules.
/// Opening must leave imported results intact, without starting a calculation session.
fn read(bytes: &[u8]) -> Result<Opened, WorkbookError> {
  decode(bytes, package::inspect(bytes)?)
}

fn decode(bytes: &[u8], inspection: package::Inspection) -> Result<Opened, WorkbookError> {
  let (book, report) = read_xlsx_with(
    bytes,
    ReadOptions {
      functions: XLSX_FUNCTIONS,
      known_function: Some(&is_known_function),
    },
  )
  .map_err(|error| match error {
    IoError::TooLarge(_) => WorkbookError::LimitExceeded,
    _ => WorkbookError::InvalidPackage,
  })?;
  if book.vba_project.is_some() {
    return Err(WorkbookError::Macros);
  }
  if book.sheets.iter().map(|s| &s.name).ne(&inspection.sheets)
    || !book
      .sheets
      .iter()
      .any(|s| s.visibility == gridcraft_engine::model::Visibility::Visible)
  {
    return Err(WorkbookError::InvalidPackage);
  }
  Ok(Opened {
    book,
    report,
    inspection,
  })
}

/// Charge repeated values and linked resources before the writer can expand them.
/// The package writer independently counts each actual part as it is assembled.
fn check_candidate(book: &Workbook) -> Result<(), WorkbookError> {
  use WorkbookError::LimitExceeded;
  use gridcraft_engine::core::Value;

  if book.sheets.len() > 256 || book.sheets.iter().map(|s| s.cells.len() + s.spill.len()).sum::<usize>() > 250_000 {
    return Err(LimitExceeded);
  }
  let mut total = craft_zip::Budget::new("workbook output", gridcraft_xlsx::MAX_TOTAL);
  let mut work = craft_zip::Budget::new("expanded ranges", 2_000_000);
  for sheet in &book.sheets {
    for size in sheet
      .images
      .iter()
      .map(|image| image.data.len())
      .chain(sheet.cell_pictures.values().map(|picture| picture.data.len()))
    {
      if size as u64 > gridcraft_xlsx::MAX_PART {
        return Err(LimitExceeded);
      }
      total.charge(size as u64).map_err(|_| LimitExceeded)?;
    }
    for range in sheet.spill_ranges.values() {
      work.charge(range.count()).map_err(|_| LimitExceeded)?;
    }
    for table in &sheet.tables {
      work.charge(u64::from(table.range.width())).map_err(|_| LimitExceeded)?;
    }
    let mut part = craft_zip::Budget::new("worksheet output", gridcraft_xlsx::MAX_PART);
    for (_, cell) in sheet.cells.iter() {
      let mut size = cell.formula.as_ref().map_or(0, |f| f.text.len());
      if let Value::Text(value) = &cell.value {
        size += value.len();
      }
      part.charge(size as u64).map_err(|_| LimitExceeded)?;
    }
    total
      .charge(gridcraft_xlsx::MAX_PART - part.remaining())
      .map_err(|_| LimitExceeded)?;
  }
  Ok(())
}

/// The file name participates in PivotChart references. This produces a candidate only.
fn write(source: &Opened, filename: &str) -> Result<Vec<u8>, WorkbookError> {
  if source.inspection.signed {
    return Err(WorkbookError::SignedReadOnly);
  }
  let book = &source.book;
  check_candidate(book)?;
  let candidate =
    write_xlsx_named_with(book, XlsxKind::Workbook, filename, XLSX_FUNCTIONS).map_err(|error| match error {
      IoError::TooLarge(_) => WorkbookError::LimitExceeded,
      _ => WorkbookError::InvalidOutput,
    })?;
  package::inspect(&candidate).map_err(|error| match error {
    WorkbookError::LimitExceeded => error,
    _ => WorkbookError::InvalidOutput,
  })?;
  Ok(candidate)
}

pub(super) fn blank() -> Result<Vec<u8>, WorkbookError> {
  let mut opened = Opened::default();
  if let Some(sheet) = opened.book.sheets.first_mut() {
    // Use comfortable modern defaults for newly created Myoxus workbooks
    // without altering imported Excel files.
    let sheet = std::sync::Arc::make_mut(sheet);
    sheet.default_col_width = 112.0;
    sheet.default_row_height = 24.0;
  }
  let bytes = write(&opened, "Book1.xlsx")?;
  let Opened { book, report, .. } = read(&bytes).map_err(|_| WorkbookError::InvalidOutput)?;
  if !report.warnings.is_empty()
    || !matches!(book.sheets.as_slice(), [sheet] if sheet.name == "Sheet1" && sheet.cells.is_empty())
  {
    return Err(WorkbookError::InvalidOutput);
  }
  Ok(bytes)
}

/// Build a single-sheet XLSX package from literal scalar values (used by CSV import).
/// Formula strings are never parsed into formulas on this path; all text stays literal.
pub(super) fn build_xlsx_from_matrix(
  sheet_name: &str,
  rows: &[Vec<super::CellInput>],
) -> Result<Vec<u8>, WorkbookError> {
  use gridcraft_engine::{
    core::{CellRef, Value},
    model::Cell,
  };

  let mut opened = Opened::default();
  let sheet = opened.book.sheet_mut(0).ok_or(WorkbookError::InvalidOutput)?;
  sheet.name = sheet_name.to_owned();
  sheet.default_col_width = 112.0;
  sheet.default_row_height = 24.0;
  for (r, row) in rows.iter().enumerate() {
    for (c, input) in row.iter().enumerate() {
      let cell = match input {
        super::CellInput::Clear => continue,
        super::CellInput::Text(value) => Cell::value(Value::Text(value.clone().into())),
        super::CellInput::Number(value) => {
          if !value.is_finite() {
            return Err(WorkbookError::InvalidPackage);
          }
          Cell::value(Value::Number(*value))
        }
        super::CellInput::Boolean(value) => Cell::value(Value::Bool(*value)),
        super::CellInput::Calendar(value) | super::CellInput::Formula(value) => {
          Cell::value(Value::Text(value.clone().into()))
        }
        super::CellInput::LocalizedFormula(value, _) => Cell::value(Value::Text(value.clone().into())),
      };
      sheet.set_cell(CellRef::new(r as u32, c as u32), cell);
    }
  }
  let bytes = write(&opened, "import.xlsx")?;
  let Opened { book, report, .. } = read(&bytes).map_err(|_| WorkbookError::InvalidOutput)?;
  if !report.warnings.is_empty() || !matches!(book.sheets.as_slice(), [s] if s.name == sheet_name) {
    return Err(WorkbookError::InvalidOutput);
  }
  Ok(bytes)
}

/// Extract formatted visible display values for one visible worksheet (used by CSV export).
/// Rejects hidden, very-hidden, and `omit_previews` sheets fail-closed and omits hidden rows/cols.
pub(super) fn export_sheet_rows(
  revision: &super::WorkbookRevision,
  sheet_selector: Option<&str>,
  language: Language,
) -> Result<(uuid::Uuid, String, Vec<Vec<String>>), super::AddressError> {
  use super::AddressError;
  use gridcraft_engine::{
    core::{CellRef, Value},
    display::value_text,
    model::Visibility,
  };

  let opened = read(&revision.package).map_err(|_| AddressError::InvalidPackage)?;
  if opened.book.sheets.len() != revision.sheets.len()
    || opened
      .book
      .sheets
      .iter()
      .zip(&revision.sheets)
      .any(|(s, id)| s.name != id.name || s.file_id != id.file_id)
  {
    return Err(AddressError::InvalidPackage);
  }
  let index = match sheet_selector {
    Some(selector) => {
      if selector.is_empty() {
        return Err(AddressError::EmptySheetSelector);
      }
      let by_id = uuid::Uuid::parse_str(selector)
        .ok()
        .and_then(|u| revision.sheets.iter().position(|s| s.id == u));
      let mut by_name = revision
        .sheets
        .iter()
        .enumerate()
        .filter_map(|(idx, s)| (s.name == selector).then_some(idx));
      let first_name = by_name.next();
      if by_name.next().is_some() {
        return Err(AddressError::AmbiguousSheet);
      }
      match (by_id, first_name) {
        (Some(i1), Some(i2)) if i1 != i2 => return Err(AddressError::AmbiguousSheet),
        (Some(i), _) | (None, Some(i)) => i,
        (None, None) => return Err(AddressError::SheetNotFound),
      }
    }
    None => {
      let active = opened.book.active_sheet();
      if opened
        .book
        .sheets
        .get(active)
        .is_some_and(|s| s.visibility == Visibility::Visible && !opened.inspection.omit_previews.contains(&s.name))
      {
        active
      } else {
        opened
          .book
          .sheets
          .iter()
          .position(|s| s.visibility == Visibility::Visible && !opened.inspection.omit_previews.contains(&s.name))
          .ok_or(AddressError::SheetNotFound)?
      }
    }
  };
  let sheet = &opened.book.sheets[index];
  if sheet.visibility != Visibility::Visible || opened.inspection.omit_previews.contains(&sheet.name) {
    return Err(AddressError::HiddenSheet);
  }
  let sheet_id = revision.sheets[index].id;
  let sheet_name = sheet.name.clone();
  let Some(used) = sheet.used_range() else {
    return Ok((sheet_id, sheet_name, Vec::new()));
  };
  let visible_rows: Vec<u32> = (0..=used.end.row).filter(|&r| sheet.row_height(r) > 0.0).collect();
  let visible_cols: Vec<u32> = (0..=used.end.col).filter(|&c| sheet.col_width(c) > 0.0).collect();
  if visible_rows.len() > super::address::MAX_CSV_ROWS
    || visible_cols.len() > super::address::MAX_CSV_COLUMNS
    || visible_rows.len().saturating_mul(visible_cols.len()) > super::address::MAX_CSV_CELLS
  {
    return Err(AddressError::LimitExceeded);
  }
  let mut out = Vec::with_capacity(visible_rows.len());
  for &r in &visible_rows {
    let mut row_vals = Vec::with_capacity(visible_cols.len());
    for &c in &visible_cols {
      let pos = CellRef::new(r, c);
      let val = sheet.value(pos);
      let display = if matches!(val.scalar(), Value::Empty) {
        String::new()
      } else if !sheet.show_zeros && matches!(val.scalar(), Value::Number(0.0)) {
        String::new()
      } else {
        let mut cell = super::view::Cell {
          entry: None,
          row: r,
          column: c,
          value: match val.scalar() {
            Value::Empty => super::view::CellValue::Empty,
            Value::Number(n) => super::view::CellValue::Number(n),
            Value::Text(t) => super::view::CellValue::Text(t.to_string()),
            Value::Bool(b) => super::view::CellValue::Boolean(b),
            Value::Error(e) => super::view::CellValue::Error(e.to_string()),
            _ => super::view::CellValue::Empty,
          },
          display: value_text(&opened.book, sheet, pos),
          style_id: sheet.style_id(pos).0,
          has_formula: false,
          result: super::view::ResultOrigin::Literal,
          preserved_only: false,
          spill: false,
          conditional: None,
        };
        let general = opened
          .book
          .styles
          .get(sheet.style_id(pos))
          .num_fmt
          .as_str()
          .eq_ignore_ascii_case("General");
        language.present(&mut cell, general);
        cell.display
      };
      row_vals.push(display);
    }
    out.push(row_vals);
  }
  Ok((sheet_id, sheet_name, out))
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkbookFunctionEntry {
  pub canonical: String,
  pub name: String,
  pub category: String,
  pub signature: String,
  pub description: String,
}

/// Return the full GridCraft spreadsheet function catalog (490+ functions) with
/// locale-localized function names and optional case-insensitive filtering.
pub fn function_catalog(language: Language, category: Option<&str>, query: Option<&str>) -> Vec<WorkbookFunctionEntry> {
  let syntax = language.syntax();
  let cat_filter = category
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_ascii_lowercase);
  let query_filter = query.map(str::trim).filter(|s| !s.is_empty()).map(str::to_lowercase);
  gridcraft_engine::cmd::formulas::function_list()
    .into_iter()
    .filter_map(|item| {
      let canonical = item.get("name")?.as_str()?.to_owned();
      let cat = item.get("category")?.as_str()?.to_owned();
      let signature = item.get("signature")?.as_str()?.to_owned();
      let description = item.get("description")?.as_str()?.to_owned();
      let localized = syntax.function_name(&canonical).to_owned();
      if let Some(ref wanted_cat) = cat_filter {
        if !cat.to_ascii_lowercase().contains(wanted_cat) {
          return None;
        }
      }
      if let Some(ref q) = query_filter {
        let matches = canonical.to_lowercase().contains(q)
          || localized.to_lowercase().contains(q)
          || cat.to_lowercase().contains(q)
          || description.to_lowercase().contains(q);
        if !matches {
          return None;
        }
      }
      Some(WorkbookFunctionEntry {
        canonical,
        name: localized,
        category: cat,
        signature,
        description,
      })
    })
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;
  use gridcraft_engine::{
    core::{CellRef, RangeRef, Value},
    model::{Cell, Formula, Sheet},
  };

  fn identities(bytes: &[u8]) -> Vec<myoxus_domain::workbook::SheetIdentity> {
    read(bytes)
      .unwrap()
      .book
      .sheets
      .iter()
      .map(|s| myoxus_domain::workbook::SheetIdentity {
        id: uuid::Uuid::new_v4(),
        name: s.name.clone(),
        file_id: s.file_id,
        anchors: Vec::new(),
      })
      .collect()
  }

  fn candidate(bytes: &[u8], sheet: usize, at: CellRef, input: crate::xlsx::CellInput) -> revision::Candidate {
    let sheets = identities(bytes);
    let target = myoxus_domain::workbook::CellRange {
      sheet_id: sheets[sheet].id,
      row: at.row,
      column: at.col,
      rows: 1,
      columns: 1,
    };
    revision::prepare_change(
      bytes,
      &Default::default(),
      &sheets,
      Some((
        sheet,
        &crate::xlsx::WorkbookEdit {
          target,
          command: crate::xlsx::CellCommand::Set(input),
        },
      )),
    )
    .unwrap()
    .unwrap()
  }

  fn apply(bytes: &[u8], sheet: usize, at: CellRef, input: crate::xlsx::CellInput) -> Vec<u8> {
    let candidate = candidate(bytes, sheet, at, input);
    assert_eq!(candidate.warnings, 0);
    assert!(!candidate.results.has(myoxus_domain::workbook::FormulaState::Pending));
    candidate.package
  }

  #[test]
  fn opening_without_recalculation_keeps_spill_results_out_of_input_cells() {
    let mut source = Opened::default();
    let book = &mut source.book;
    let sheet = book.sheet_mut(0).unwrap();
    let start = CellRef::new(0, 0);
    let end = CellRef::new(1, 0);
    let mut formula = Formula::new("SEQUENCE(2)");
    formula.dynamic = true;
    let mut origin = Cell::formula(formula);
    origin.value = Value::Number(1.0);
    sheet.set_cell(start, origin);
    sheet.spill_ranges.insert(start, RangeRef::new(start, end));
    sheet.spill.insert(end, Value::Number(2.0));

    let initial = write(&source, "Sequence.xlsx").unwrap();
    let Opened { book: saved, .. } = read(&initial).unwrap();
    let sheet = saved.sheet(0).unwrap();
    assert_eq!(sheet.spill_anchor(end), Some(start));
    assert_eq!(sheet.value(end), Value::Number(2.0));
    assert!(sheet.cell(end).is_none_or(|cell| cell.value.is_empty()));

    use crate::xlsx::CellInput::{Formula as Input, Number};
    let third = CellRef::new(2, 0);
    let grown = apply(&initial, 0, start, Input("=SEQUENCE(3)".into()));
    assert_eq!(read(&grown).unwrap().book.sheets[0].value(third), Value::Number(3.));
    let shrunk = apply(&grown, 0, start, Input("=SEQUENCE(2)".into()));
    assert_eq!(read(&shrunk).unwrap().book.sheets[0].value(third), Value::Empty);
    let occupied = apply(&shrunk, 0, third, Number(17.));
    let obstructed = apply(&occupied, 0, start, Input("=SEQUENCE(3)".into()));
    let final_book = read(&obstructed).unwrap().book;
    let sheet = &final_book.sheets[0];
    assert_eq!(
      sheet.value(start),
      Value::Error(gridcraft_engine::core::CellError::Spill)
    );
    assert_eq!(sheet.value(end), Value::Empty);
    assert_eq!(sheet.value(third), Value::Number(17.));
  }

  #[test]
  fn cross_sheet_formula_and_cache_survive_package_reopen() {
    let mut source = read(&crate::xlsx::blank_workbook().unwrap()).unwrap();
    let book = &mut source.book;
    let a1 = CellRef::new(0, 0);
    let mut inputs = Sheet::new("Unit prices");
    inputs.set_value(a1, Value::Number(37.0));
    let b1 = CellRef::new(0, 1);
    let c1 = CellRef::new(0, 2);
    inputs.set_value(b1, Value::Number(1.0));
    inputs.set_value(c1, Value::Number(2.0));
    let d1 = CellRef::new(0, 3);
    inputs.set_value(d1, Value::Number(5.));
    book.sheets.push(inputs.into());
    let mut total = Cell::formula(Formula::new("SUM('Unit prices'!A1:A2)+1"));
    total.value = Value::Number(38.0);
    book.sheet_mut(0).unwrap().set_cell(a1, total);
    let mut random = Cell::formula(Formula::new("RAND()"));
    random.value = Value::Number(0.375);
    book.sheet_mut(0).unwrap().set_cell(b1, random);

    let initial = write(&source, "Prices.xlsx").unwrap();
    assert!(read(&initial).unwrap().report.warnings.is_empty());
    // A cached total can survive even if the reference silently retargets.
    // Check both the saved address and the value after independent cold reads.
    use myoxus_domain::workbook::{CellRange, LineAction, LineAxis, LineEdit, RangeAnchor};
    let mut ids = identities(&initial);
    // Two file xfs may intern to the same GridCraft ID. Preserve opaque
    // xf flags and the formula/cache when deriving a style for one cell.
    let styles = "xl/styles.xml";
    let styled = patch_xml(&initial, styles, r#"<cellXfs count="1">"#, r#"<cellXfs count="2">"#);
    let styled = patch_xml(
      &styled,
      styles,
      "</cellXfs>",
      r#"<xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0" pivotButton="1"/></cellXfs>"#,
    );
    let styled = patch_xml(
      &styled,
      "xl/worksheets/sheet1.xml",
      r#"<c r="A1""#,
      r#"<c r="A1" s="1""#,
    );
    let target = CellRange {
      sheet_id: ids[0].id,
      row: 0,
      column: 0,
      rows: 1,
      columns: 1,
    };
    let formatted = revision::format::prepare(
      &styled,
      &Default::default(),
      &ids,
      target,
      crate::xlsx::StyleChange::Bold(true),
    )
    .unwrap()
    .unwrap();
    let cold = read(&formatted.package).unwrap().book;
    let sh = &cold.sheets[0];
    assert!(cold.styles.get(sh.style_id(a1)).font.bold);
    assert!(!cold.styles.get(sh.style_id(b1)).font.bold);
    assert_eq!(
      sh.cell(a1).unwrap().formula,
      source.book.sheets[0].cell(a1).unwrap().formula
    );
    assert_eq!(sh.value(a1), Value::Number(38.));
    let bytes = craft_zip::Archive::open(
      &formatted.package,
      craft_zip::Limits {
        max_entries: 64,
        max_total_bytes: gridcraft_xlsx::MAX_TOTAL,
      },
    )
    .unwrap()
    .read(styles, gridcraft_xlsx::MAX_PART)
    .unwrap()
    .unwrap();
    let style_root = package::xml_options().parse(&bytes).unwrap();
    let xfs = style_root.child(craft_xml::Local("cellXfs")).unwrap();
    assert_eq!(
      xfs.children(craft_xml::Local("xf")).last().unwrap().attr("pivotButton"),
      Some("1")
    );

    let sheet_id = ids[1].id;
    let area = CellRange {
      sheet_id,
      row: 0,
      column: 0,
      rows: 2,
      columns: 1,
    };
    ids[1].anchors.push(RangeAnchor {
      kind: Default::default(),
      id: uuid::Uuid::new_v4(),
      area: Some(area),
    });
    let change = |action, count| {
      crate::xlsx::StructureCommand::Lines(LineEdit {
        sheet_id,
        axis: LineAxis::Rows,
        at: 0,
        action,
        count,
      })
    };
    let head = uuid::Uuid::new_v4();
    let previous = Default::default();
    // Quoted names must follow the same sheet even when its old ordinal
    // now belongs to the formula host. Verify the link, cache and anchor.
    use crate::xlsx::{SheetCommand, StructureCommand};
    let mut moved = ids.clone();
    let host = moved[0].id;
    let rename = StructureCommand::Sheet(SheetCommand::Rename {
      sheet_id,
      name: "Mary's rates".into(),
    });
    let renamed = revision::structure::prepare(&initial, &previous, &mut moved, head, rename, None)
      .unwrap()
      .unwrap();
    let reorder = StructureCommand::Sheet(SheetCommand::Move { sheet_id, to: host });
    let reordered = revision::structure::prepare(
      &renamed.package,
      &renamed.results,
      &mut moved,
      uuid::Uuid::new_v4(),
      reorder,
      None,
    )
    .unwrap()
    .unwrap();
    let cold = read(&reordered.package).unwrap().book;
    assert_eq!(moved[0].id, sheet_id);
    assert_eq!(moved[0].anchors, ids[1].anchors);
    assert_eq!(moved[1].id, host);
    assert_eq!(cold.sheets[0].name, "Mary's rates");
    assert_eq!(
      cold.sheets[1].cell(a1).unwrap().formula.as_ref().unwrap().text,
      "SUM('Mary''s rates'!A1:A2)+1"
    );
    assert_eq!(cold.sheets[1].value(a1), Value::Number(38.));
    let shifted =
      revision::structure::prepare(&initial, &previous, &mut ids, head, change(LineAction::Insert, 1), None)
        .unwrap()
        .unwrap();
    let mut parts = zip::ZipArchive::new(std::io::Cursor::new(&shifted.package)).unwrap();
    let text = std::io::read_to_string(parts.by_name("xl/worksheets/sheet1.xml").unwrap()).unwrap();
    assert!(text.replace("&apos;", "'").contains("SUM('Unit prices'!A2:A3)+1"));
    assert_eq!(ids[1].anchors[0].area.unwrap().row, 1);
    let reopened = read(&shifted.package).unwrap().book;
    assert_eq!(reopened.sheets[0].value(a1), Value::Number(38.));
    assert_eq!(reopened.sheets[1].value(CellRef::new(1, 0)), Value::Number(37.));
    let deletion = change(LineAction::Delete, 3);
    let head = uuid::Uuid::new_v4();
    let apply_delete = |ids: &mut Vec<myoxus_domain::workbook::SheetIdentity>, confirm: Option<&str>| {
      revision::structure::prepare(&shifted.package, &shifted.results, ids, head, deletion.clone(), confirm)
    };
    let Err(revision::EditError::Confirm(impact)) = apply_delete(&mut ids, None) else {
      panic!("unconfirmed reference deletion")
    };
    assert_eq!((impact.broken, impact.deleted_anchors), (1, 1));
    assert_eq!(ids[1].anchors[0].area.unwrap().row, 1);
    let deleted = apply_delete(&mut ids, Some(&impact.confirmation)).unwrap().unwrap();
    assert_eq!(ids[1].anchors[0].area, None);
    let reopened = read(&deleted.package).unwrap().book;
    assert_eq!(
      reopened.sheets[0].value(a1),
      Value::Error(gridcraft_engine::core::CellError::Ref)
    );
    assert!(
      reopened.sheets[0]
        .cell(a1)
        .unwrap()
        .formula
        .as_ref()
        .unwrap()
        .text
        .contains("#REF!")
    );

    // Excel extensions can exist inside a sheet that the engine rewrites.
    let marker = r#"<extLst><ext uri="urn:prices"><p:stamp xmlns:p="urn:private">Q4</p:stamp></ext></extLst>"#;
    let path = "xl/worksheets/sheet2.xml";
    let initial = patch_xml(&initial, path, "</worksheet>", &format!("{marker}</worksheet>"));
    let initial = patch_xml(&initial, path, "<v>37</v>", "<f>_xlfn.SOMETHING(D1)</f><v>37</v>");
    let baseline = read(&initial).unwrap().report;
    let first = apply(&initial, 1, b1, crate::xlsx::CellInput::Number(3.));
    let second = apply(&first, 1, c1, crate::xlsx::CellInput::Number(4.));
    let Opened {
      book: saved, report, ..
    } = read(&second).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&second)).unwrap();
    let xml = std::io::read_to_string(archive.by_name(path).unwrap()).unwrap();
    assert!(xml.contains(marker));
    assert_eq!(saved.sheet(1).unwrap().value(b1), Value::Number(3.));
    assert_eq!(saved.sheet(1).unwrap().value(c1), Value::Number(4.));
    // A warning about the engine model says nothing about the retained package.
    assert_eq!(report.warnings, baseline.warnings);
    assert_eq!(saved.sheet(1).unwrap().name, "Unit prices");
    assert_eq!(saved.sheet(1).unwrap().value(a1), Value::Number(37.0));
    assert_eq!(saved.sheet(0).unwrap().value(b1), Value::Number(0.375));
    let cell = saved.sheet(0).unwrap().cell(a1).unwrap();
    assert_eq!(cell.formula.as_ref().unwrap().text, "SUM('Unit prices'!A1:A2)+1");
    assert_eq!(cell.value, Value::Number(38.0));

    // Only the entry and display boundaries use translated syntax. Look
    // inside the actual output part so inverse parser bugs cannot cancel out.
    let localized = [
      (Language::En, "SUM('Unit prices'!$B1:C$1,1.5)"),
      (Language::De, "SUMME('Unit prices'!$B1:C$1;1,5)"),
      (Language::Fr, "SOMME('Unit prices'!$B1:C$1;1,5)"),
      (Language::Es, "SUMA('Unit prices'!$B1:C$1;1,5)"),
    ];
    for (language, text) in localized {
      let output = apply(&second, 0, c1, language.entry(format!("={text}")));
      let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&output)).unwrap();
      let xml = std::io::read_to_string(archive.by_name("xl/worksheets/sheet1.xml").unwrap()).unwrap();
      assert!(xml.replace("&apos;", "'").contains(localized[0].1), "{xml}");
      let reopened = read(&output).unwrap().book;
      let computed = reopened.sheets[0].cell(c1).unwrap();
      assert_eq!(computed.value, Value::Number(8.5));
      let preserved = reopened.sheets[1].cell(a1).unwrap().formula.as_ref().unwrap();
      for (other, expected) in localized {
        assert_eq!(other.print(computed.formula.as_ref().unwrap(), &reopened, 0), expected);
        assert_eq!(other.print(preserved, &reopened, 1), preserved.text);
      }
    }

    let affected = candidate(&second, 1, d1, crate::xlsx::CellInput::Number(6.));
    assert_eq!(affected.warnings, 2);
    let reopened = read(&affected.package).unwrap().book;
    for index in [0, 1] {
      assert_eq!(
        affected.results.get(index, 0, 0),
        Some(myoxus_domain::workbook::FormulaState::RequiresExcel)
      );
      assert_eq!(reopened.sheets[index].value(a1), Value::Empty);
      assert_eq!(
        reopened.sheets[index].cell(a1).unwrap().formula,
        saved.sheets[index].cell(a1).unwrap().formula
      );
    }
  }

  #[test]
  fn preview_is_sparse_and_excludes_hidden_cells_and_formula_source() {
    use gridcraft_engine::model::Visibility;

    let mut source = Opened::default();
    let book = &mut source.book;
    let sheet = book.sheet_mut(0).unwrap();
    sheet.set_value(CellRef::parse("XFD1048576").unwrap(), Value::text("far"));
    sheet.set_value(CellRef::new(1, 0), Value::text("hidden row"));
    sheet.rows.entry(1).or_default().hidden = true;
    sheet.set_value(CellRef::new(0, 1), Value::text("hidden column"));
    sheet.cols.entry(1).or_default().hidden = true;
    let mut cell = Cell::formula(Formula::new("Secret!A1+1"));
    cell.value = Value::Number(42.);
    sheet.set_cell(CellRef::new(0, 0), cell);
    let mut other = Sheet::new("Secret");
    other.visibility = Visibility::VeryHidden;
    other.set_value(CellRef::new(0, 0), Value::Number(41.));
    book.sheets.push(other.into());

    let source = write(&source, "hidden.xlsx").unwrap();
    let prepared = prepare(source.clone().into()).unwrap();
    assert_eq!(prepared.original().as_ref(), source);
    assert_eq!(prepared.inventory.sheets.len(), 2);
    assert_eq!(prepared.inventory.sheets[0].formulas, 1);
    assert!(prepared.preview.truncated);
    let [sheet] = prepared.preview.sheets.as_slice() else {
      panic!("only the visible sheet should be shown")
    };
    assert_eq!(sheet.name, "Sheet1");
    assert_eq!(sheet.cells.len(), 1);
    assert_eq!(sheet.cells[0].text, "42");
  }

  fn patch_xml(bytes: &[u8], path: &str, from: &str, to: &str) -> Vec<u8> {
    use std::io::{Cursor, Read, Write};
    let mut source = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut result = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..source.len() {
      let mut part = source.by_index(index).unwrap();
      if part.name().unwrap() == path {
        let mut xml = String::new();
        part.read_to_string(&mut xml).unwrap();
        assert!(xml.contains(from));
        result
          .start_file(path, zip::write::SimpleFileOptions::default())
          .unwrap();
        result.write_all(xml.replace(from, to).as_bytes()).unwrap();
      } else {
        result.raw_copy_file(part).unwrap();
      }
    }
    result.finish().unwrap().into_inner()
  }

  #[tokio::test]
  async fn broken_sheet_relationship_never_creates_a_blank_replacement() {
    use crate::xlsx::prepare_xlsx;

    let bytes = blank().unwrap();
    let damaged = patch_xml(&bytes, "xl/_rels/workbook.xml.rels", "sheet1.xml", "missing.xml");
    assert!(matches!(
      prepare_xlsx(damaged.into(), "bad.xlsx", None).await,
      Err(WorkbookError::InvalidPackage)
    ));
    let valid = prepare_xlsx(bytes.clone().into(), "ok.xlsx", None).await.unwrap();
    assert_eq!(valid.original().as_ref(), bytes);
  }
}
