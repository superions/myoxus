// SPDX-License-Identifier: AGPL-3.0-or-later

//! Read the immutable GridCraft model without executing formulas or external links.
mod help;
mod links;
use std::{
  collections::{BTreeMap, BTreeSet},
  sync::OnceLock,
};

use gridcraft_engine::{
  calc::is_known_function,
  core::{CellRef, DateSystem, RangeRef, Value},
  display::value_text,
  formula::Expr,
  model::{
    Anchor, BorderStyle, Formula, HAlign, LineIndex, PatternType, Sheet, ShowObjects, StyleId, Underline, VAlign,
    Visibility, Workbook,
  },
};
use myoxus_domain::workbook::{CalculationState, CellRange, FormulaState, SheetIdentity};
use uuid::Uuid;

use crate::{
  auth::{AuthError, AuthResult},
  xlsx::{SheetVisibility, WorkbookError, WorkbookRevision, view::*},
};

// Prefix sums belong to the immutable revision. Build them only for visited
// sheets so a scroll never rebuilds an index over every customized line.
struct Layout {
  unsupported: bool,
  findings: OnceLock<Vec<SheetFinding>>,
  lines: OnceLock<(LineIndex, LineIndex)>,
}

pub(in crate::xlsx) struct Decoded {
  layouts: Vec<Layout>,
  book: Workbook,
  sheets: Vec<SheetIdentity>,
  signed: bool,
  calculation: CalculationState,
  unsupported: bool,
}

fn view_limit() -> AuthError {
  AuthError::InvalidInput("MIX_WORKBOOK_VIEW_LIMIT".into())
}

impl Decoded {
  pub(in crate::xlsx) fn open(revision: WorkbookRevision) -> Result<Self, WorkbookError> {
    let super::Opened {
      book,
      inspection,
      report,
    } = super::read(&revision.package)?;
    if book.sheets.len() != revision.sheets.len()
      || book
        .sheets
        .iter()
        .zip(&revision.sheets)
        .any(|(s, id)| s.name != id.name || s.file_id != id.file_id)
      || revision.signed != inspection.signed
    {
      return Err(WorkbookError::InvalidPackage);
    }
    let layouts = book
      .sheets
      .iter()
      .map(|sheet| Layout {
        // The reader does not distinguish an explicitly visible row from an
        // unspecified row under zeroHeight. Do not expose default-hidden values.
        unsupported: inspection.omit_previews.contains(&sheet.name),
        findings: OnceLock::new(),
        lines: OnceLock::new(),
      })
      .collect();
    Ok(Self {
      layouts,
      book,
      sheets: revision.sheets,
      signed: revision.signed,
      calculation: revision.calculation,
      unsupported: inspection.unsupported
        || inspection.embedded
        || inspection.external != 0
        || !report.warnings.is_empty()
        || !inspection.omit_previews.is_empty(),
    })
  }

  pub(in crate::xlsx) fn info(&self, pointer: WorkbookPointer) -> WorkbookInfo {
    let sheets = self
      .book
      .sheets
      .iter()
      .zip(&self.sheets)
      .enumerate()
      .map(|(index, (sheet, id))| {
        let extent = sheet
          .merges
          .iter()
          .fold(sheet.used_range(), |r, m| Some(r.map_or(*m, |prior| prior.union(m))));
        let (frozen_rows, frozen_columns) = sheet.freeze.unwrap_or_default();
        let layout = &self.layouts[index];
        SheetInfo {
          findings: if layout.unsupported || sheet.visibility != Visibility::Visible {
            Vec::new()
          } else {
            layout
              .findings
              .get_or_init(|| findings(&self.book, sheet, &self.calculation, index))
              .clone()
          },
          id: id.id,
          name: id.name.clone(),
          visibility: match sheet.visibility {
            Visibility::Visible => SheetVisibility::Visible,
            Visibility::Hidden => SheetVisibility::Hidden,
            Visibility::VeryHidden => SheetVisibility::VeryHidden,
          },
          active: index == self.book.active_sheet(),
          row_count: extent.map_or(0, |r| r.end.row + 1),
          column_count: extent.map_or(0, |r| r.end.col + 1),
          default_row_height: sheet.default_row_height,
          default_column_width: sheet.default_col_width,
          frozen_rows,
          frozen_columns,
          gridlines: sheet.show_gridlines,
          protected: sheet.is_protected(),
          format_cells: sheet.protection.as_ref().is_none_or(|p| p.format_cells),
          resize_rows: sheet.protection.as_ref().is_none_or(|p| p.format_rows),
          resize_columns: sheet.protection.as_ref().is_none_or(|p| p.format_columns),
          object_count: sheet.charts.len()
            + sheet.images.len()
            + sheet.controls.len()
            + sheet.shapes.len()
            + sheet.slicers.len()
            + sheet.cell_pictures.len(),
          auto_filter: if layout.unsupported || sheet.visibility != Visibility::Visible {
            None
          } else {
            sheet.autofilter.as_ref().map(|af| AutoFilterInfo {
              range: CellRange {
                sheet_id: id.id,
                row: af.range.start.row,
                column: af.range.start.col,
                rows: af.range.height(),
                columns: af.range.width(),
              },
              filtered_columns: af
                .criteria
                .iter()
                .map(|(offset, _)| af.range.start.col.saturating_add(*offset))
                .collect(),
            })
          },
          conditional_format_count: if layout.unsupported || sheet.visibility != Visibility::Visible {
            0
          } else {
            sheet.cond_formats.len()
          },
        }
      })
      .collect();
    WorkbookInfo {
      pointer,
      sheets,
      signed: self.signed,
      structure_protected: self.book.protected_structure,
      uses_1904_dates: self.book.date_system == DateSystem::D1904,
      calculation: match &self.calculation {
        CalculationState::Imported => CalculationSummary::Imported,
        CalculationState::Calculated { results } if results.has(FormulaState::RequiresExcel) => {
          CalculationSummary::RequiresExcel
        }
        CalculationState::Calculated { results } if results.has(FormulaState::Pending) => CalculationSummary::Pending,
        CalculationState::Calculated { .. } => CalculationSummary::Updated,
      },
      actions: vec![
        WorkbookAction::Inspect,
        WorkbookAction::Download,
        WorkbookAction::InspectFormula,
      ],
      unsupported_features: self.unsupported,
    }
  }

  fn sheet(&self, id: Uuid) -> AuthResult<(usize, &Sheet, &Layout)> {
    let missing = || AuthError::NotFound("worksheet".into());
    let index = self.sheets.iter().position(|s| s.id == id).ok_or_else(missing)?;
    let sheet = self
      .book
      .sheet(index)
      .filter(|s| s.visibility == Visibility::Visible)
      .ok_or_else(missing)?;
    let layout = &self.layouts[index];
    if layout.unsupported {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_SHEET_LAYOUT_UNSUPPORTED".into()));
    }
    Ok((index, sheet, layout))
  }

  pub(in crate::xlsx) fn tile(
    &self,
    revision_id: Uuid,
    target: CellRange,
    language: super::Language,
  ) -> AuthResult<Tile> {
    let sheet_id = target.sheet_id;
    let (index, sheet, layout) = self.sheet(sheet_id)?;
    let range = RangeRef::new(
      CellRef::new(target.row, target.column),
      CellRef::new(target.row + target.rows - 1, target.column + target.columns - 1),
    );
    let (rows, columns) = layout.lines.get_or_init(|| {
      (
        LineIndex::new(&sheet.rows, sheet.default_row_height, CellRange::MAX_ROWS),
        LineIndex::new(&sheet.cols, sheet.default_col_width, CellRange::MAX_COLUMNS),
      )
    });
    let mut tile = Tile {
      revision_id,
      sheet_id,
      rows: (target.row..target.row + target.rows)
        .map(|index| Line {
          index,
          offset: rows.start(index),
          size: sheet.row_height(index).max(0.),
        })
        .collect(),
      columns: (target.column..target.column + target.columns)
        .map(|index| Line {
          index,
          offset: columns.start(index),
          size: sheet.col_width(index).max(0.),
        })
        .collect(),
      cells: Vec::new(),
      styles: Vec::new(),
      merges: Vec::new(),
      objects: Vec::new(),
    };
    // Sparse cells without an explicit value still inherit the workbook's Normal xf.
    let normal = style(&self.book, StyleId::DEFAULT);
    let mut text_bytes = normal.format.len() + normal.font.as_ref().map_or(0, String::len);
    tile.styles.push(normal);
    let mut ids = BTreeSet::from([StyleId::DEFAULT.0]);
    let mut cf_cache = (!sheet.cond_formats.is_empty()).then(gridcraft_engine::cf::CfCache::new);
    for pos in range.iter() {
      if sheet.row_height(pos.row) <= 0. || sheet.col_width(pos.col) <= 0. {
        continue;
      }
      let style_id = sheet.style_id(pos);
      let cf_look = cf_cache.as_mut().and_then(|cache| cache.look(&self.book, index, pos));
      if style_id.0 == 0 && sheet.cell(pos).is_none() && !sheet.spill.contains_key(&pos) && cf_look.is_none() {
        continue;
      }
      if ids.insert(style_id.0) {
        let style = style(&self.book, style_id);
        text_bytes += style.format.len() + style.font.as_ref().map_or(0, String::len);
        tile.styles.push(style);
      }
      let mut cell = cell(&self.book, sheet, pos, &self.calculation, index, language)?;
      cell.conditional = cf_look.and_then(|look| project_cf(&self.book, &look));
      text_bytes += cell.display.len()
        + cell.entry.as_ref().map_or(0, String::len)
        + match &cell.value {
          CellValue::Text(t) => t.len(),
          _ => 0,
        };
      if text_bytes > 1 << 20 {
        return Err(view_limit());
      }
      tile.cells.push(cell);
    }
    // Intersect geometries rather than expanding potentially sheet-sized merges.
    for m in sheet.merges.iter().filter(|m| m.intersects(&range)) {
      if tile.merges.len() >= 4096 {
        return Err(view_limit());
      }
      tile.merges.push(CellRange {
        sheet_id,
        row: m.start.row,
        column: m.start.col,
        rows: m.height(),
        columns: m.width(),
      });
    }
    if self.book.show_objects != ShowObjects::None {
      let mut add = |anchor: &Anchor, kind| -> AuthResult<()> {
        if range.contains(anchor.cell) {
          if tile.objects.len() >= 256 {
            return Err(view_limit());
          }
          tile.objects.push(Drawing {
            kind,
            row: anchor.cell.row,
            column: anchor.cell.col,
            dx: anchor.dx,
            dy: anchor.dy,
            width: anchor.width,
            height: anchor.height,
          });
        }
        Ok(())
      };
      for c in &sheet.charts {
        add(&c.anchor, DrawingKind::Chart)?;
      }
      for c in &sheet.shapes {
        add(&c.anchor, DrawingKind::Shape)?;
      }
      for c in &sheet.controls {
        add(&c.anchor, DrawingKind::Control)?;
      }
      for c in &sheet.slicers {
        add(&c.anchor, DrawingKind::Slicer)?;
      }
      for c in &sheet.images {
        add(&c.anchor, DrawingKind::Image)?;
      }
    }
    Ok(tile)
  }

  /// Copy one immutable rectangle. Hidden lines must never be smuggled
  /// into the system clipboard by a selection spanning visible endpoints.
  pub(in crate::xlsx) fn clipboard(
    &self,
    target: CellRange,
    language: super::Language,
  ) -> AuthResult<Vec<ClipboardCell>> {
    let (index, sheet, _) = self.sheet(target.sheet_id)?;
    let mut budget = craft_zip::Budget::new("clipboard", 1 << 20);
    let mut result = Vec::new();
    let mut date_styles = BTreeMap::new();
    for row in target.row..target.row + target.rows {
      for col in target.column..target.column + target.columns {
        if sheet.row_height(row) <= 0. || sheet.col_width(col) <= 0. {
          return Err(invalid_range());
        }
        let at = CellRef::new(row, col);
        if sheet.cell_pictures.contains_key(&at) || sheet.cell(at).is_some_and(|cell| cell.py.is_some()) {
          return Err(invalid_range());
        }
        let mut c = cell(&self.book, sheet, at, &self.calculation, index, language)?;
        let style = self.book.styles.get(sheet.style_id(at));
        let date = matches!(c.value, CellValue::Number(_))
          && *date_styles
            .entry(c.style_id)
            .or_insert_with(|| gridcraft_engine::numfmt::NumberFormat::parse(style.num_fmt.as_str()).is_date());
        if date
          && let CellValue::Number(n) = c.value
          && n.fract() == 0.
          && let Some(day) = gridcraft_engine::core::date::datetime_from_serial(self.book.date_system, n)
          && day.day != 0
        {
          c.entry = Some(format!("{:04}-{:02}-{:02}", day.year, day.month, day.day));
        }
        let formula = sheet
          .cell(at)
          .and_then(|cell| cell.formula.as_deref())
          .filter(|f| {
            !(sheet.is_protected() && style.protection.hidden) && !c.preserved_only && !f.dynamic && f.array.is_none()
          })
          .map(|f| f.text.clone());
        let bytes = c.display.len()
          + formula.as_ref().map_or(0, String::len)
          + match &c.value {
            CellValue::Text(t) => t.len(),
            _ => 0,
          };
        budget.charge(bytes as u64).map_err(|_| view_limit())?;
        result.push(ClipboardCell { cell: c, formula, date });
      }
    }
    Ok(result)
  }

  pub(in crate::xlsx) fn formula(
    &self,
    revision_id: Uuid,
    sheet_id: Uuid,
    row: u32,
    column: u32,
    language: super::Language,
  ) -> AuthResult<FormulaDetail> {
    let (index, sheet, _) = self.sheet(sheet_id)?;
    let pos = CellRef::new(row, column);
    if sheet.row_height(row) <= 0. || sheet.col_width(column) <= 0. {
      return Err(invalid_range());
    }
    let anchor = sheet.spill_anchor(pos);
    let at = anchor.unwrap_or(pos);
    let hidden = sheet.row_height(at.row) <= 0.
      || sheet.col_width(at.col) <= 0.
      || (sheet.is_protected() && self.book.styles.get(sheet.style_id(at)).protection.hidden);
    let formula = if hidden {
      None
    } else {
      sheet
        .cell(at)
        .and_then(|c| c.formula.as_ref())
        .map(|f| language.print(f, &self.book, index))
    };
    Ok(FormulaDetail {
      revision_id,
      sheet_id,
      cell: cell(&self.book, sheet, pos, &self.calculation, index, language)?,
      formula,
      hidden,
      anchor: anchor.map(|c| c.a1()),
    })
  }

  pub(in crate::xlsx) fn find(&self, query: &FindQuery, language: super::Language) -> AuthResult<FindResult> {
    let limit = query.limit.clamp(1, 500);
    let targets: Vec<usize> = if let Some(id) = query.sheet_id {
      let (index, _, _) = self.sheet(id)?;
      vec![index]
    } else {
      self
        .book
        .sheets
        .iter()
        .enumerate()
        .filter(|(i, s)| s.visibility == Visibility::Visible && !self.layouts[*i].unsupported)
        .map(|(i, _)| i)
        .collect()
    };
    let mut matches = Vec::new();
    let mut total_count = 0usize;
    for index in targets {
      let sheet = &self.book.sheets[index];
      let sheet_id = self.sheets[index].id;
      for (pos, raw) in sheet.cells.iter() {
        if sheet.row_height(pos.row) <= 0. || sheet.col_width(pos.col) <= 0. {
          continue;
        }
        let formula_hidden = sheet.is_protected() && self.book.styles.get(sheet.style_id(pos)).protection.hidden;
        let display = if !sheet.show_zeros && matches!(sheet.value(pos).scalar(), Value::Number(0.)) {
          String::new()
        } else {
          value_text(&self.book, sheet, pos)
        };
        let haystack = if query.look_in_formulas
          && !formula_hidden
          && let Some(formula) = raw.formula.as_ref()
        {
          format!("={}", language.print(formula, &self.book, index))
        } else {
          display.clone()
        };
        if !text_matches(&haystack, &query.query, query.match_case, query.whole_cell) {
          continue;
        }
        total_count += 1;
        if matches.len() < limit {
          matches.push(FindMatch {
            sheet_id,
            sheet_name: sheet.name.clone(),
            row: pos.row,
            column: pos.col,
            address: pos.a1(),
            display,
            preview: haystack.chars().take(120).collect(),
          });
        }
      }
    }
    Ok(FindResult { total_count, matches })
  }

  pub(in crate::xlsx) fn filter_choices(&self, sheet_id: Uuid, column: u32) -> AuthResult<FilterChoicesResult> {
    let (_, sheet, _) = self.sheet(sheet_id)?;
    let Some(af) = &sheet.autofilter else {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_RANGE_INVALID".into()));
    };
    if column < af.range.start.col || column > af.range.end.col {
      return Err(invalid_range());
    }
    let offset = column - af.range.start.col;
    let criterion = af.criteria.iter().find(|(col, _)| *col == offset).map(|(_, c)| c);
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut has_blanks = false;
    let data_start = af.range.start.row.saturating_add(1);
    let mut truncated = false;
    let max_scan = af.range.end.row.min(data_start.saturating_add(50_000));
    if max_scan < af.range.end.row {
      truncated = true;
    }
    for row in data_start..=max_scan {
      let pos = CellRef::new(row, column);
      let text = value_text(&self.book, sheet, pos);
      if text.trim().is_empty() {
        has_blanks = true;
      } else {
        if !counts.contains_key(&text) && counts.len() >= 500 {
          truncated = true;
          continue;
        }
        *counts.entry(text).or_insert(0) += 1;
      }
    }
    let (active, blanks_checked, items) = match criterion {
      None => (
        false,
        true,
        counts
          .into_iter()
          .map(|(value, count)| FilterChoiceItem {
            value,
            count,
            checked: true,
          })
          .collect(),
      ),
      Some(gridcraft_engine::model::FilterCriterion::Values { values, blanks, .. }) => {
        let lower_set: BTreeSet<String> = values.iter().map(|v| v.to_lowercase()).collect();
        let items = counts
          .into_iter()
          .map(|(value, count)| {
            let checked = lower_set.contains(&value.to_lowercase());
            FilterChoiceItem { value, count, checked }
          })
          .collect();
        (true, *blanks, items)
      }
      Some(_) => (
        true,
        true,
        counts
          .into_iter()
          .map(|(value, count)| FilterChoiceItem {
            value,
            count,
            checked: true,
          })
          .collect(),
      ),
    };
    Ok(FilterChoicesResult {
      column,
      active,
      has_blanks,
      blanks_checked,
      truncated,
      items,
    })
  }

  /// Extract bounded plain text for search indexing from visible worksheets only.
  ///
  /// Excludes hidden/very-hidden sheets, unsupported default-hidden sheets,
  /// hidden rows/columns, and raw formula expressions — only formatted visible
  /// display values and visible sheet names are emitted.
  pub(in crate::xlsx) fn search_plain_text(&self) -> String {
    const MAX_SHEETS: usize = 32;
    const MAX_CELLS_PER_SHEET: usize = 2_000;
    const MAX_TOTAL_CHARS: usize = 65_536;

    let mut out = String::new();
    let mut total_chars = 0usize;
    let mut emitted_sheets = 0usize;

    let push_chunk = |out: &mut String, total: &mut usize, sep: &str, text: &str| -> bool {
      let trimmed = text.trim();
      if trimmed.is_empty() {
        return true;
      }
      let extra_sep = if out.is_empty() { 0 } else { sep.chars().count() };
      let needed = trimmed.chars().count();
      if *total + extra_sep + needed > MAX_TOTAL_CHARS {
        let remaining = MAX_TOTAL_CHARS.saturating_sub(*total + extra_sep);
        if remaining > 0 {
          if !out.is_empty() {
            out.push_str(sep);
          }
          for ch in trimmed.chars().take(remaining) {
            out.push(ch);
          }
          *total = MAX_TOTAL_CHARS;
        }
        return false;
      }
      if !out.is_empty() {
        out.push_str(sep);
      }
      out.push_str(trimmed);
      *total += extra_sep + needed;
      true
    };

    for (index, sheet) in self.book.sheets.iter().enumerate() {
      if emitted_sheets >= MAX_SHEETS || total_chars >= MAX_TOTAL_CHARS {
        break;
      }
      if sheet.visibility != Visibility::Visible || self.layouts[index].unsupported {
        continue;
      }
      emitted_sheets += 1;
      if !push_chunk(&mut out, &mut total_chars, "\n", &sheet.name) {
        break;
      }

      let mut positions: Vec<CellRef> = sheet
        .cells
        .iter()
        .map(|(pos, _)| pos)
        .chain(sheet.spill.keys().copied())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
      positions.sort_by_key(|pos| (pos.row, pos.col));

      let mut sheet_cells = 0usize;
      let mut last_row: Option<u32> = None;
      for pos in positions {
        if sheet_cells >= MAX_CELLS_PER_SHEET || total_chars >= MAX_TOTAL_CHARS {
          break;
        }
        if sheet.row_height(pos.row) <= 0. || sheet.col_width(pos.col) <= 0. {
          continue;
        }
        let display = if !sheet.show_zeros && matches!(sheet.value(pos).scalar(), Value::Number(0.)) {
          String::new()
        } else {
          value_text(&self.book, sheet, pos)
        };
        if display.trim().is_empty() {
          continue;
        }
        let sep = if last_row == Some(pos.row) { "\t" } else { "\n" };
        last_row = Some(pos.row);
        sheet_cells += 1;
        if !push_chunk(&mut out, &mut total_chars, sep, &display) {
          break;
        }
      }
    }

    out
  }
}

pub(super) fn text_matches(haystack: &str, needle: &str, match_case: bool, whole_cell: bool) -> bool {
  if needle.is_empty() {
    return false;
  }
  if match_case {
    if whole_cell {
      haystack == needle
    } else {
      haystack.contains(needle)
    }
  } else {
    let h = haystack.to_lowercase();
    let n = needle.to_lowercase();
    if whole_cell { h == n } else { h.contains(&n) }
  }
}

fn rgb_hex([r, g, b]: [u8; 3]) -> String {
  format!("#{r:02X}{g:02X}{b:02X}")
}

fn project_cf(book: &Workbook, look: &gridcraft_engine::cf::CfLook) -> Option<ConditionalStyle> {
  let mut foreground = None;
  let mut background = look.scale_fill.map(rgb_hex);
  let mut bold = None;
  let mut italic = None;
  let mut underline = None;
  let mut strike = None;
  if let Some(s) = &look.style {
    if s.font.color != gridcraft_engine::model::Color::Auto {
      foreground = s.font.color.hex(&book.theme);
    }
    if s.fill.pattern != PatternType::None {
      background = s.fill.fg.hex(&book.theme).or(background);
    }
    if s.font.bold || s.dxf_stated.bold {
      bold = Some(s.font.bold);
    }
    if s.font.italic || s.dxf_stated.italic {
      italic = Some(s.font.italic);
    }
    if s.font.underline != Underline::None || s.dxf_stated.underline {
      underline = Some(s.font.underline != Underline::None);
    }
    if s.font.strike || s.dxf_stated.strike {
      strike = Some(s.font.strike);
    }
  }
  let (data_bar_fraction, data_bar_color) = match look.bar {
    Some((frac, rgb, _)) => (Some(frac.clamp(0.0, 1.0)), Some(rgb_hex(rgb))),
    None => (None, None),
  };
  if foreground.is_none()
    && background.is_none()
    && bold.is_none()
    && italic.is_none()
    && underline.is_none()
    && strike.is_none()
    && data_bar_fraction.is_none()
    && !look.hide_value
  {
    return None;
  }
  Some(ConditionalStyle {
    foreground,
    background,
    bold,
    italic,
    underline,
    strike,
    data_bar_fraction,
    data_bar_color,
    hide_value: look.hide_value,
  })
}

// Scan the sparse inputs once per decoded sheet. Never identify hidden or
// protected formulas in a summary, even by their addresses.
fn findings(book: &Workbook, sheet: &Sheet, calculation: &CalculationState, index: usize) -> Vec<SheetFinding> {
  use FindingKind::*;
  let mut groups = BTreeMap::<FindingKind, (usize, CellRef)>::new();
  let visible = |pos: CellRef| sheet.row_height(pos.row) > 0. && sheet.col_width(pos.col) > 0.;
  let mut add = |kind, pos: CellRef| {
    let (count, first) = groups.entry(kind).or_insert((0, pos));
    *count += 1;
    *first = (*first).min(pos);
  };
  for (pos, cell) in sheet.cells.iter() {
    let Some(formula) = &cell.formula else { continue };
    if !visible(pos) || (sheet.is_protected() && book.styles.get(sheet.style_id(pos)).protection.hidden) {
      continue;
    }
    if let CalculationState::Calculated { results } = calculation {
      match results.get(index, pos.row, pos.col) {
        Some(FormulaState::Current) => continue,
        Some(FormulaState::RequiresExcel) => {
          add(PreservedMissing, pos);
          continue;
        }
        _ => (),
      }
    }
    let missing = matches!(sheet.value(pos).scalar(), Value::Empty);
    add(
      match (preserved_only(formula), missing) {
        (true, true) => PreservedMissing,
        (false, true) => Missing,
        (true, false) => PreservedCached,
        (false, false) => Cached,
      },
      pos,
    );
  }
  if book.show_objects != ShowObjects::None {
    for pos in sheet
      .charts
      .iter()
      .map(|c| c.anchor.cell)
      .chain(sheet.shapes.iter().map(|c| c.anchor.cell))
      .chain(sheet.controls.iter().map(|c| c.anchor.cell))
      .chain(sheet.slicers.iter().map(|c| c.anchor.cell))
      .chain(sheet.images.iter().map(|c| c.anchor.cell))
      .chain(sheet.cell_pictures.keys().copied())
      .filter(|pos| visible(*pos))
    {
      add(Drawing, pos);
    }
  }
  groups
    .into_iter()
    .map(|(kind, (count, pos))| SheetFinding {
      kind,
      count,
      address: pos.a1(),
    })
    .collect()
}

pub(super) fn preserved_only(formula: &Formula) -> bool {
  unsupported_call(formula, |_| false)
}

pub(super) fn unsupported_call(formula: &Formula, named: impl Fn(&str) -> bool) -> bool {
  let Some(expr) = &formula.expr else { return true };
  let mut unsupported = false;
  expr.walk(&mut |node| {
    if let Expr::Call(name, _) = node {
      unsupported |= (!is_known_function(name) && !named(name))
        || matches!(
          name.to_ascii_uppercase().as_str(),
          "WEBSERVICE" | "IMAGE" | "RTD" | "STOCKHISTORY"
        );
    }
  });
  unsupported
}

fn cell(
  book: &Workbook,
  sheet: &Sheet,
  pos: CellRef,
  calculation: &CalculationState,
  index: usize,
  language: super::Language,
) -> AuthResult<Cell> {
  let formula = sheet.cell(pos).and_then(|c| c.formula.as_deref());
  let spill = sheet.spill.contains_key(&pos);
  let value = match sheet.value(pos).scalar() {
    Value::Empty => CellValue::Empty,
    Value::Number(n) if n.is_finite() => CellValue::Number(n),
    Value::Text(t) => CellValue::Text(t.to_string()),
    Value::Bool(b) => CellValue::Boolean(b),
    Value::Error(e) => CellValue::Error(e.as_str().into()),
    _ => return Err(view_limit()),
  };
  let origin = match calculation {
    CalculationState::Imported => None,
    CalculationState::Calculated { results } => {
      let at = if spill {
        sheet.spill_anchor(pos).unwrap_or(pos)
      } else {
        pos
      };
      results.get(index, at.row, at.col)
    }
  };
  let result = if formula.is_none() && !spill {
    ResultOrigin::Literal
  } else if let Some(state) = origin {
    match state {
      FormulaState::Current => ResultOrigin::Current,
      FormulaState::Pending => ResultOrigin::Pending,
      FormulaState::RequiresExcel => ResultOrigin::RequiresExcel,
    }
  } else if matches!(value, CellValue::Empty) {
    ResultOrigin::Missing
  } else {
    ResultOrigin::Imported
  };
  let display = if !sheet.show_zeros && matches!(value, CellValue::Number(0.)) {
    String::new()
  } else {
    value_text(book, sheet, pos)
  };
  let mut result = Cell {
    entry: None,
    row: pos.row,
    column: pos.col,
    value,
    display,
    style_id: sheet.style_id(pos).0,
    has_formula: formula.is_some(),
    result,
    preserved_only: formula.is_some_and(preserved_only),
    spill,
    conditional: None,
  };
  language.present(
    &mut result,
    book
      .styles
      .get(sheet.style_id(pos))
      .num_fmt
      .as_str()
      .eq_ignore_ascii_case("General"),
  );
  Ok(result)
}

fn style(book: &Workbook, id: StyleId) -> CellStyle {
  let s = book.styles.get(id);
  let base = book.styles.get(StyleId(0));
  let b = &s.borders;
  let borders = [
    ("top", &b.top),
    ("right", &b.right),
    ("bottom", &b.bottom),
    ("left", &b.left),
  ]
  .into_iter()
  .filter(|(_, l)| l.style != BorderStyle::None)
  .map(|(edge, line)| Border {
    edge,
    width: line.style.width() as u8,
    color: line.color.hex(&book.theme),
    pattern: match line.style {
      BorderStyle::Double => "double",
      BorderStyle::Dotted => "dotted",
      BorderStyle::Hair | BorderStyle::Thin | BorderStyle::Medium | BorderStyle::Thick => "solid",
      _ => "dashed",
    },
  })
  .collect();
  CellStyle {
    id: id.0,
    font: (s.font.name != base.font.name).then(|| s.font.name.clone()),
    font_size: (s.font.size != base.font.size).then_some(s.font.size),
    foreground: if s.font.color == base.font.color && s.fill.pattern == PatternType::None {
      None
    } else {
      s.font.color.hex(&book.theme)
    },
    background: if s.fill.pattern == PatternType::None {
      None
    } else {
      s.fill.fg.hex(&book.theme)
    },
    bold: s.font.bold,
    italic: s.font.italic,
    underline: s.font.underline != Underline::None,
    strike: s.font.strike,
    wrap: s.align.wrap,
    horizontal: match s.align.h {
      HAlign::General => Horizontal::General,
      HAlign::Left => Horizontal::Left,
      HAlign::Center => Horizontal::Center,
      HAlign::Right => Horizontal::Right,
      HAlign::Fill => Horizontal::Fill,
      HAlign::Justify => Horizontal::Justify,
      HAlign::CenterAcross => Horizontal::CenterAcross,
      HAlign::Distributed => Horizontal::Distributed,
    },
    vertical: match s.align.v {
      VAlign::Top => Vertical::Top,
      VAlign::Center => Vertical::Center,
      VAlign::Bottom => Vertical::Bottom,
      VAlign::Justify => Vertical::Justify,
      VAlign::Distributed => Vertical::Distributed,
    },
    format: s.num_fmt.as_str().into(),
    preset: super::revision::format::preset(s.num_fmt.as_str()),
    borders,
  }
}

#[cfg(test)]
mod search_text_tests {
  use super::*;
  use gridcraft_engine::model::{Cell as EngineCell, Sheet as EngineSheet};

  #[test]
  fn search_plain_text_indexes_visible_sheets_and_values_without_hidden_sheets_or_raw_formulas() {
    let mut book = Workbook::default();
    let mut visible = EngineSheet::new("Budget Q4");
    visible.set_cell(
      CellRef::new(0, 0),
      EngineCell::value(Value::Text("Operating Margin".into())),
    );
    visible.set_cell(CellRef::new(1, 0), EngineCell::value(Value::Number(10.0)));
    visible.set_cell(CellRef::new(1, 1), EngineCell::value(Value::Number(25.0)));
    let mut formula_cell = EngineCell::formula(Formula::new("SUM(A2:B2)"));
    formula_cell.value = Value::Number(35.0);
    visible.set_cell(CellRef::new(1, 2), formula_cell);
    visible.rows.insert(
      2,
      gridcraft_engine::model::LineInfo {
        hidden: true,
        ..Default::default()
      },
    );
    visible.set_cell(
      CellRef::new(2, 0),
      EngineCell::value(Value::Text("Hidden Row Secret".into())),
    );

    let mut hidden = EngineSheet::new("ConfidentialPayroll");
    hidden.visibility = Visibility::Hidden;
    hidden.set_cell(
      CellRef::new(0, 0),
      EngineCell::value(Value::Text("ExecutiveBonusSecret".into())),
    );

    let mut very_hidden = EngineSheet::new("InternalAuditSheet");
    very_hidden.visibility = Visibility::VeryHidden;
    very_hidden.set_cell(
      CellRef::new(0, 0),
      EngineCell::value(Value::Text("VeryHiddenSecret".into())),
    );

    book.sheets = vec![
      std::sync::Arc::new(visible),
      std::sync::Arc::new(hidden),
      std::sync::Arc::new(very_hidden),
    ];
    let sheets = book
      .sheets
      .iter()
      .enumerate()
      .map(|(i, s)| SheetIdentity {
        id: Uuid::new_v4(),
        file_id: (i + 1) as u32,
        name: s.name.clone(),
        anchors: Vec::new(),
      })
      .collect();
    let layouts = (0..book.sheets.len())
      .map(|_| Layout {
        unsupported: false,
        findings: OnceLock::new(),
        lines: OnceLock::new(),
      })
      .collect();
    let decoded = Decoded {
      layouts,
      book,
      sheets,
      signed: false,
      calculation: CalculationState::Imported,
      unsupported: false,
    };

    let text = decoded.search_plain_text();
    assert!(text.contains("Budget Q4"), "visible sheet name must be indexed: {text}");
    assert!(
      text.contains("Operating Margin"),
      "visible text cell must be indexed: {text}"
    );
    assert!(
      text.contains("35"),
      "evaluated formula display value must be indexed: {text}"
    );
    assert!(
      !text.contains("SUM(A2:B2)"),
      "raw formula text must never be indexed: {text}"
    );
    assert!(
      !text.contains("Hidden Row Secret"),
      "hidden rows must not be indexed: {text}"
    );
    assert!(
      !text.contains("ConfidentialPayroll"),
      "hidden sheet name must never be indexed: {text}"
    );
    assert!(
      !text.contains("ExecutiveBonusSecret"),
      "hidden sheet cells must never be indexed: {text}"
    );
    assert!(
      !text.contains("InternalAuditSheet"),
      "very-hidden sheet name must never be indexed: {text}"
    );
    assert!(
      !text.contains("VeryHiddenSecret"),
      "very-hidden sheet cells must never be indexed: {text}"
    );
  }
}
