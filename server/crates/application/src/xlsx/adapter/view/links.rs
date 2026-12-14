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
}
