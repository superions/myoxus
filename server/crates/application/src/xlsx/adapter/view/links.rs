// SPDX-License-Identifier: AGPL-3.0-or-later

//! Validate an authorized selection against the immutable package. Link
//! allocations are read separately, never out of the decoded model cache.
use super::*;
use crate::xlsx::CalcRange;
use myoxus_domain::workbook::AnchorKind;

impl Decoded {
  fn visible(&self, area: CellRange) -> bool {
    if !area.is_valid() {
      return false;
    }
    let Ok((_, sheet, _)) = self.sheet(area.sheet_id) else {
      return false;
    };
    sheet.default_row_height > 0.
      && sheet.default_col_width > 0.
      && sheet
        .rows
        .range(area.row..area.row + area.rows)
        .all(|(&r, _)| sheet.row_height(r) > 0.)
      && sheet
        .cols
        .range(area.column..area.column + area.columns)
        .all(|(&c, _)| sheet.col_width(c) > 0.)
  }
  pub(in crate::xlsx) fn choices(&self) -> Vec<CalcRange> {
    super::super::anchors::catalog(&self.book, &self.sheets)
      .into_iter()
      .filter(|r| self.visible(r.area))
      .collect()
  }
  pub(in crate::xlsx) fn validate_link(&self, link: &CalcRange) -> AuthResult<()> {
    if !self.visible(link.area) || (link.kind != AnchorKind::Rectangle && !self.choices().contains(link)) {
      return Err(invalid_range());
    }
    Ok(())
  }
  pub(in crate::xlsx) fn scoped_formula(
    &self,
    revision: Uuid,
    bounds: CellRange,
    at: CellRange,
    language: crate::xlsx::Language,
  ) -> AuthResult<FormulaDetail> {
    let mut result = self.formula(revision, at.sheet_id, at.row, at.column, language)?;
    if let Some(anchor) = result.anchor.as_deref() {
      let anchor = CellRef::parse(anchor).ok_or_else(invalid_range)?;
      if !bounds.contains(CellRange {
        row: anchor.row,
        column: anchor.col,
        ..at
      }) {
        result.anchor = None;
        result.formula = None;
        result.hidden = true;
      }
    }
    Ok(result)
  }

  /// Materialize visible cells of an authorized Calc Table into static
  /// `myoxus:table` blocks for public HTML and PDF output. Excludes hidden
  /// sheets, hidden rows/columns, formulas, source keys and live endpoints,
  /// and splits wide ranges into horizontal column bands so portrait PDFs
  /// paginate cleanly without horizontal clipping.
  pub(in crate::xlsx) fn static_tables(
    &self,
    link: &CalcRange,
    language: crate::xlsx::Language,
  ) -> AuthResult<Vec<yjs::PortableSnapshotBlock>> {
    const MAX_STATIC_ROWS: usize = 256;
    const MAX_STATIC_COLS: usize = 64;
    const BAND_MAX_COLS: usize = 7;
    const MAX_TEXT_BYTES: usize = 512 << 10;

    if !link.area.is_valid() {
      return Err(invalid_range());
    }
    let (sheet_index, sheet, _) = self.sheet(link.area.sheet_id)?;
    if link.kind != AnchorKind::Rectangle
      && !super::super::anchors::catalog(&self.book, &self.sheets)
        .iter()
        .any(|c| c == link)
    {
      return Err(invalid_range());
    }
    let visible_rows: Vec<u32> = (link.area.row..link.area.row + link.area.rows)
      .filter(|&r| sheet.row_height(r) > 0.)
      .take(MAX_STATIC_ROWS)
      .collect();
    let visible_cols: Vec<u32> = (link.area.column..link.area.column + link.area.columns)
      .filter(|&c| sheet.col_width(c) > 0.)
      .take(MAX_STATIC_COLS)
      .collect();
    if visible_rows.is_empty() || visible_cols.is_empty() {
      return Err(invalid_range());
    }

    let mut text_bytes = 0usize;
    let mut grid: Vec<Vec<(String, Option<&'static str>)>> = Vec::with_capacity(visible_rows.len());
    for &r in &visible_rows {
      let mut row_cells = Vec::with_capacity(visible_cols.len());
      for &c in &visible_cols {
        let pos = CellRef::new(r, c);
        if sheet.cell(pos).is_none() && !sheet.spill.contains_key(&pos) {
          row_cells.push((String::new(), None));
          continue;
        }
        let cell = cell(&self.book, sheet, pos, &self.calculation, sheet_index, language)?;
        let st = style(&self.book, sheet.style_id(pos));
        let align = match st.horizontal {
          Horizontal::Right => Some("right"),
          Horizontal::Center | Horizontal::CenterAcross => Some("center"),
          Horizontal::Left => Some("left"),
          _ => matches!(cell.value, CellValue::Number(_)).then_some("right"),
        };
        text_bytes = text_bytes.saturating_add(cell.display.len());
        if text_bytes > MAX_TEXT_BYTES {
          return Err(view_limit());
        }
        row_cells.push((cell.display, align));
      }
      grid.push(row_cells);
    }

    // Use first visible row as a repeating header when the range is a table or
    // has >= 2 rows with non-empty text labels in row 0.
    let header_rows: usize = if visible_rows.len() >= 2
      && (matches!(link.kind, AnchorKind::Table { .. }) || grid[0].iter().any(|(text, _)| !text.trim().is_empty()))
    {
      1
    } else {
      0
    };

    let sheet_name = self.sheets.get(sheet_index).map(|s| s.name.as_str()).unwrap_or("Sheet");
    let selection_name = match &link.kind {
      AnchorKind::Name { name, .. } | AnchorKind::Table { name, .. } => Some(name.as_str()),
      AnchorKind::Rectangle => None,
    };

    let bands: Vec<(usize, usize)> = (0..visible_cols.len())
      .step_by(BAND_MAX_COLS)
      .map(|start| (start, (start + BAND_MAX_COLS).min(visible_cols.len())))
      .collect();
    let band_count = bands.len();
    let mut blocks = Vec::with_capacity(band_count);

    for (band_idx, (col_start, col_end)) in bands.into_iter().enumerate() {
      let band_cols = &visible_cols[col_start..col_end];
      let mut rows_map = serde_json::Map::new();
      for r_idx in 0..visible_rows.len() {
        let rid = format!("r{r_idx:04}");
        let mut entry = serde_json::Map::new();
        entry.insert("rowId".into(), serde_json::json!(rid));
        entry.insert("order".into(), serde_json::json!(format!("{r_idx:04}")));
        rows_map.insert(rid, serde_json::Value::Object(entry));
      }

      let mut cols_map = serde_json::Map::new();
      for (local_c, &sheet_col) in band_cols.iter().enumerate() {
        let cid = format!("c{local_c:04}");
        let mut entry = serde_json::Map::new();
        entry.insert("columnId".into(), serde_json::json!(cid));
        entry.insert("order".into(), serde_json::json!(format!("{local_c:04}")));
        let width = f64::from(sheet.col_width(sheet_col).clamp(40., 420.));
        entry.insert("width".into(), serde_json::json!(width));

        // Infer dominant data-cell alignment for this column.
        let mut right_votes = 0usize;
        let mut center_votes = 0usize;
        let mut left_votes = 0usize;
        for row in grid.iter().skip(header_rows) {
          let (ref text, align) = row[col_start + local_c];
          if text.is_empty() {
            continue;
          }
          match align {
            Some("right") => right_votes += 1,
            Some("center") => center_votes += 1,
            _ => left_votes += 1,
          }
        }
        let col_align = if right_votes > left_votes && right_votes >= center_votes {
          "right"
        } else if center_votes > left_votes && center_votes > right_votes {
          "center"
        } else {
          "left"
        };
        entry.insert("textAlign".into(), serde_json::json!(col_align));
        cols_map.insert(cid, serde_json::Value::Object(entry));
      }

      let mut cells_map = serde_json::Map::new();
      for (r_idx, grid_row) in grid.iter().enumerate().take(visible_rows.len()) {
        for local_c in 0..band_cols.len() {
          let (ref text, _) = grid_row[col_start + local_c];
          let cell_key = format!("r{r_idx:04}:c{local_c:04}");
          let mut cell_obj = serde_json::Map::new();
          cell_obj.insert(
            "text".into(),
            serde_json::json!({
              "$virgultum:internal:text$": true,
              "delta": if text.is_empty() {
                serde_json::json!([])
              } else {
                serde_json::json!([{ "insert": text }])
              }
            }),
          );
          cells_map.insert(cell_key, serde_json::Value::Object(cell_obj));
        }
      }

      // Preserve intra-band merges only when every row and column of the merge
      // is visible and strictly contained within this band.
      let band_first_row = visible_rows[0];
      let band_last_row = *visible_rows.last().unwrap();
      let band_first_col = band_cols[0];
      let band_last_col = *band_cols.last().unwrap();
      for merge in &sheet.merges {
        if merge.start.row < band_first_row
          || merge.end.row > band_last_row
          || merge.start.col < band_first_col
          || merge.end.col > band_last_col
        {
          continue;
        }
        let (Ok(r_start), Ok(r_end), Ok(c_start), Ok(c_end)) = (
          visible_rows.binary_search(&merge.start.row),
          visible_rows.binary_search(&merge.end.row),
          band_cols.binary_search(&merge.start.col),
          band_cols.binary_search(&merge.end.col),
        ) else {
          continue;
        };
        let row_span = r_end - r_start + 1;
        let col_span = c_end - c_start + 1;
        if row_span <= 1 && col_span <= 1 {
          continue;
        }
        let key = format!("r{r_start:04}:c{c_start:04}");
        if let Some(serde_json::Value::Object(cell_obj)) = cells_map.get_mut(&key) {
          if col_span > 1 {
            cell_obj.insert("colspan".into(), serde_json::json!(col_span));
          }
          if row_span > 1 {
            cell_obj.insert("rowspan".into(), serde_json::json!(row_span));
          }
        }
      }

      let range_label = format!(
        "{sheet_name}!{}:{}",
        CellRef::new(band_first_row, band_first_col),
        CellRef::new(band_last_row, band_last_col),
      );
      let base_caption = match selection_name {
        Some(name) => format!("{name} · {range_label}"),
        None => range_label,
      };
      let caption = if band_count > 1 {
        format!("{base_caption} ({}/{band_count})", band_idx + 1)
      } else {
        base_caption
      };

      let mut props = serde_json::Map::new();
      props.insert("rows".into(), serde_json::Value::Object(rows_map));
      props.insert("columns".into(), serde_json::Value::Object(cols_map));
      props.insert("cells".into(), serde_json::Value::Object(cells_map));
      props.insert("headerRows".into(), serde_json::json!(header_rows));
      props.insert("appearance".into(), serde_json::json!("grid"));
      props.insert(
        "density".into(),
        serde_json::json!(if band_count > 1 || band_cols.len() > 5 {
          "compact"
        } else {
          "normal"
        }),
      );
      props.insert("caption".into(), serde_json::json!(caption));

      blocks.push(yjs::PortableSnapshotBlock {
        id: format!("band{band_idx}"),
        flavour: "myoxus:table".into(),
        version: Some(1),
        props,
        children: Vec::new(),
      });
    }

    Ok(blocks)
  }
}
