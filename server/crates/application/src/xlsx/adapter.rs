// SPDX-License-Identifier: AGPL-3.0-or-later

use gridcraft_engine::{calc::is_known_function, io::XLSX_FUNCTIONS, model::Workbook};
use gridcraft_xlsx::{IoError, ReadOptions, ReadReport, XlsxKind, read_xlsx_with, write_xlsx_named_with};

use super::{PreparedWorkbook, WorkbookError};
mod package;
mod preview;
pub(super) mod view;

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
  let inspection = package::inspect(bytes)?;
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
  let bytes = write(&Opened::default(), "Book1.xlsx")?;
  let Opened { book, report, .. } = read(&bytes).map_err(|_| WorkbookError::InvalidOutput)?;
  if !report.warnings.is_empty()
    || !matches!(book.sheets.as_slice(), [sheet] if sheet.name == "Sheet1" && sheet.cells.is_empty())
  {
    return Err(WorkbookError::InvalidOutput);
  }
  Ok(bytes)
}

#[cfg(test)]
mod tests {
  use super::*;
  use gridcraft_engine::{
    core::{CellRef, RangeRef, Value},
    model::{Cell, Formula, Sheet},
  };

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

    let Opened { book: saved, .. } = read(&write(&source, "Sequence.xlsx").unwrap()).unwrap();
    let sheet = saved.sheet(0).unwrap();
    assert_eq!(sheet.spill_anchor(end), Some(start));
    assert_eq!(sheet.value(end), Value::Number(2.0));
    assert!(sheet.cell(end).is_none_or(|cell| cell.value.is_empty()));
  }

  #[test]
  fn cross_sheet_formula_and_cache_survive_package_reopen() {
    let mut source = read(&crate::xlsx::blank_workbook().unwrap()).unwrap();
    let book = &mut source.book;
    let a1 = CellRef::new(0, 0);
    let mut inputs = Sheet::new("Unit prices");
    inputs.set_value(a1, Value::Number(37.0));
    book.sheets.push(inputs.into());
    let mut total = Cell::formula(Formula::new("SUM('Unit prices'!A1:A2)+1"));
    total.value = Value::Number(38.0);
    book.sheet_mut(0).unwrap().set_cell(a1, total);

    let Opened {
      book: saved, report, ..
    } = read(&write(&source, "Prices.xlsx").unwrap()).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
    assert_eq!(saved.sheet(1).unwrap().name, "Unit prices");
    assert_eq!(saved.sheet(1).unwrap().value(a1), Value::Number(37.0));
    let cell = saved.sheet(0).unwrap().cell(a1).unwrap();
    assert_eq!(cell.formula.as_ref().unwrap().text, "SUM('Unit prices'!A1:A2)+1");
    assert_eq!(cell.value, Value::Number(38.0));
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

  #[tokio::test]
  async fn broken_sheet_relationship_never_creates_a_blank_replacement() {
    use crate::xlsx::prepare_xlsx;
    use std::io::{Cursor, Read, Write};

    let bytes = blank().unwrap();
    let mut source = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
    let mut damaged = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..source.len() {
      let mut part = source.by_index(index).unwrap();
      let name = part.name().unwrap().into_owned();
      damaged
        .start_file(&name, zip::write::SimpleFileOptions::default())
        .unwrap();
      if name == "xl/_rels/workbook.xml.rels" {
        let mut xml = String::new();
        part.read_to_string(&mut xml).unwrap();
        damaged
          .write_all(xml.replace("sheet1.xml", "missing.xml").as_bytes())
          .unwrap();
      } else {
        std::io::copy(&mut part, &mut damaged).unwrap();
      }
    }
    let damaged = damaged.finish().unwrap().into_inner();
    assert!(matches!(
      prepare_xlsx(damaged.into(), "bad.xlsx", None).await,
      Err(WorkbookError::InvalidPackage)
    ));
    let valid = prepare_xlsx(bytes.clone().into(), "ok.xlsx", None).await.unwrap();
    assert_eq!(valid.original().as_ref(), bytes);
  }
}
