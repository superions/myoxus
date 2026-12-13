// SPDX-License-Identifier: AGPL-3.0-or-later

use std::{collections::BTreeSet, io::Cursor};

use bytes::Bytes;
use gridcraft_engine::{
  calc::is_known_function,
  core::CellRef,
  display::value_text,
  formula::Expr,
  model::{Sheet, ShowObjects, Visibility, Workbook},
};
use gridcraft_xlsx::ReadReport;
use image::{ImageFormat, ImageReader};

use super::package::Inspection;
use crate::xlsx::{
  PreviewCell, SheetInventory, SheetPreview, SheetVisibility, WorkbookInventory, WorkbookLimitation::*, WorkbookPreview,
};

const ROWS: u32 = 20;
const COLUMNS: u32 = 10;
const SHEETS: usize = 4;
const MAX_PICTURES: usize = 4;

/// Never pass through original media, active formats, metadata or animated frames.
fn thumbnail(data: &[u8], mime: &str) -> Option<Bytes> {
  let media = crate::pptx::prepare_picture_media(data, "picture", mime, [0.; 4], 4 << 20).ok()?;
  let mut reader = ImageReader::new(Cursor::new(media.bytes)).with_guessed_format().ok()?;
  let mut limits = image::Limits::default();
  limits.max_alloc = Some(32 << 20);
  limits.max_image_width = Some(4096);
  limits.max_image_height = Some(4096);
  reader.limits(limits);
  let mut output = Cursor::new(Vec::new());
  reader
    .decode()
    .ok()?
    .thumbnail(160, 96)
    .to_rgba8()
    .write_to(&mut output, ImageFormat::WebP)
    .ok()?;
  Some(output.into_inner().into())
}

fn visible(sheet: &Sheet, pos: CellRef) -> bool {
  !sheet.is_row_hidden(pos.row)
    && !sheet.is_col_hidden(pos.col)
    && sheet.row_height(pos.row) > 0.
    && sheet.col_width(pos.col) > 0.
}

fn sheet_preview(
  book: &Workbook,
  sheet: &Sheet,
  preview: &mut WorkbookPreview,
  pictures: &mut usize,
  allow_drawings: bool,
) -> SheetPreview {
  let mut cells = Vec::new();
  for row in 0..ROWS {
    for column in 0..COLUMNS {
      let pos = CellRef::new(row, column);
      if !visible(sheet, pos) {
        continue;
      }
      let display = value_text(book, sheet, pos);
      let picture = sheet
        .cell_pictures
        .get(&pos)
        .map(|p| (p.data.as_slice(), p.mime.as_str()))
        .or_else(|| {
          if !allow_drawings {
            return None;
          }
          sheet
            .images
            .iter()
            .find(|p| p.anchor.cell == pos)
            .map(|p| (p.data.as_slice(), p.mime.as_str()))
        });
      if display.is_empty() && picture.is_none() {
        continue;
      }
      let thumbnail_webp = picture.and_then(|(data, mime)| {
        *pictures += 1;
        let thumb = if *pictures <= MAX_PICTURES {
          thumbnail(data, mime)
        } else {
          None
        };
        if thumb.is_none() {
          preview.limitations.insert(PictureOmitted);
        }
        thumb
      });
      let text: String = display.chars().take(256).collect();
      preview.truncated |= text.len() != display.len();
      cells.push(PreviewCell {
        row,
        column,
        text,
        thumbnail_webp,
      });
    }
  }
  SheetPreview {
    name: sheet.name.clone(),
    cells,
  }
}

pub(super) fn build(
  book: &Workbook,
  report: &ReadReport,
  inspection: Inspection,
) -> (WorkbookInventory, WorkbookPreview) {
  let mut inventory = WorkbookInventory {
    sheets: Vec::new(),
    defined_names: book.names.len(),
    formats: book.styles.len(),
    external_targets: inspection.external,
    signed: inspection.signed,
  };
  let mut preview = WorkbookPreview {
    sheets: Vec::new(),
    truncated: false,
    limitations: BTreeSet::new(),
  };
  if inspection.signed {
    preview.limitations.insert(SignedReadOnly);
  }
  if inspection.external != 0 {
    preview.limitations.insert(ExternalDataDisabled);
  }
  if inspection.embedded {
    preview.limitations.insert(EmbeddedObjectsDisabled);
  }
  if inspection.unsupported || !report.warnings.is_empty() {
    preview.limitations.insert(UnsupportedFeatures);
  }
  let mut pictures = 0;
  for sheet in &book.sheets {
    let visibility = match sheet.visibility {
      Visibility::Visible => SheetVisibility::Visible,
      Visibility::Hidden => SheetVisibility::Hidden,
      Visibility::VeryHidden => SheetVisibility::VeryHidden,
    };
    let mut formulas = 0;
    for (pos, cell) in sheet.cells.iter() {
      if visibility == SheetVisibility::Visible && (pos.row >= ROWS || pos.col >= COLUMNS) && visible(sheet, pos) {
        preview.truncated = true;
      }
      if cell.py.is_some() {
        preview.limitations.insert(EmbeddedObjectsDisabled);
      }
      let Some(formula) = &cell.formula else { continue };
      formulas += 1;
      preview.limitations.insert(CachedResultsOnly);
      if let Some(expr) = &formula.expr {
        expr.walk(&mut |node| {
          if let Expr::Call(name, _) = node {
            if !is_known_function(name) {
              preview.limitations.insert(UnsupportedFunctions);
            }
            if matches!(
              name.to_ascii_uppercase().as_str(),
              "WEBSERVICE" | "RTD" | "IMAGE" | "STOCKHISTORY"
            ) {
              preview.limitations.insert(ExternalDataDisabled);
            }
          }
        });
      } else {
        preview.limitations.insert(UnsupportedFunctions);
      }
    }
    inventory.sheets.push(SheetInventory {
      file_id: sheet.file_id,
      name: sheet.name.clone(),
      visibility,
      tables: sheet.tables.len(),
      formulas,
      conditional_formats: sheet.cond_formats.len(),
      objects: sheet.images.len()
        + sheet.charts.len()
        + sheet.shapes.len()
        + sheet.cell_pictures.len()
        + sheet.controls.len()
        + sheet.slicers.len()
        + sheet.pivots.len(),
    });
    if visibility == SheetVisibility::Visible {
      if inspection.omit_previews.contains(&sheet.name) {
        preview.truncated = true;
        preview.limitations.insert(UnsupportedFeatures);
        continue;
      }
      let allow_drawings = !inspection.omit_drawings && book.show_objects == ShowObjects::All;
      if !allow_drawings && !sheet.images.is_empty() {
        preview.limitations.insert(PictureOmitted);
      }
      if preview.sheets.len() < SHEETS {
        let view = sheet_preview(book, sheet, &mut preview, &mut pictures, allow_drawings);
        preview.sheets.push(view);
      } else {
        preview.truncated = true;
      }
    }
  }
  (inventory, preview)
}
