// SPDX-License-Identifier: AGPL-3.0-or-later

//! Relocate sparse cells without recreating their payloads. In particular
//! source style indices, shared strings and cached errors survive a move.
use super::{
  CellRef, InvalidOutput, InvalidPackage, LineAction, LineAxis, Plan, RangeRef, Result, Shift, package_edit::set_text,
};
use craft_xml::{El, Local, Node};
use gridcraft_engine::io::XLSX_FUNCTIONS;

fn number(el: &El, key: &str) -> Result<u32> {
  el.attr_u32(key)
    .and_then(|n| n.checked_sub(1))
    .ok_or_else(|| InvalidPackage.into())
}

impl Plan<'_> {
  pub(super) fn map_attr(&self, shift: &Shift, el: &mut El, key: &str, multiple: bool) -> Result<()> {
    let value = el.attr(key).ok_or(InvalidPackage)?;
    let mut list = Vec::new();
    let mut changed = false;
    for text in value.split_ascii_whitespace() {
      let area = RangeRef::parse(text).ok_or(InvalidPackage)?;
      let new = shift.area(area)?.ok_or_else(|| self.unsafe_part())?;
      changed |= area != new;
      list.push(new.a1());
    }
    if list.is_empty() || (!multiple && list.len() != 1) {
      return Err(InvalidPackage.into());
    }
    if changed {
      el.set_attr(key, list.join(" "));
    }
    Ok(())
  }

  pub(super) fn map_filter(&self, shift: &Shift, el: &mut El) -> Result<()> {
    let r = el.attr("ref").and_then(RangeRef::parse).ok_or(InvalidPackage)?;
    let area = shift.area(r)?.ok_or_else(|| self.unsafe_part())?;
    if shift.cell(r.start)?.is_none() || r.width() != area.width() || el.find(Local("sortState")).is_some() {
      return Err(self.unsafe_part());
    }
    self.map_attr(shift, el, "ref", false)
  }

  pub(super) fn worksheet(&self, si: usize, root: &mut El, detached: &mut bool) -> Result<()> {
    let target = self.shift(si);
    for el in root.elements_mut() {
      match el.local() {
        "sheetData" => self.rows(si, el, detached)?,
        "sheetPr" | "sheetViews" | "sheetFormatPr" | "pageMargins" | "pageSetup" | "headerFooter" | "printOptions"
        | "phoneticPr" | "tableParts" | "sheetProtection" => (),
        "dimension" => {
          if let Some(shift) = target {
            let r = el.attr("ref").and_then(RangeRef::parse).ok_or(InvalidPackage)?;
            let next = shift.area(r)?.unwrap_or_default();
            if next != r {
              el.set_attr("ref", next.a1());
            }
          }
        }
        "cols" => {
          if let Some(shift) = target
            && shift.lines.axis == LineAxis::Columns
          {
            self.cols(shift, el)?;
          }
        }
        "mergeCells" => {
          if let Some(shift) = target {
            for m in el.elements_mut() {
              self.map_attr(shift, m, "ref", false)?;
            }
          }
        }
        "autoFilter" => {
          if let Some(shift) = target {
            self.map_filter(shift, el)?;
          }
        }
        "conditionalFormatting" => self.rule(si, el)?,
        "dataValidations" => {
          for dv in el.elements_mut() {
            self.rule(si, dv)?;
          }
        }
        "hyperlinks" => {
          for link in el.elements_mut() {
            if link.has_attr("location") {
              return Err(self.unsafe_part());
            }
            if let Some(shift) = target {
              self.map_attr(shift, link, "ref", false)?;
            }
          }
        }
        "drawing" => (),
        _ => return Err(self.unsafe_part()),
      }
    }
    Ok(())
  }

  fn rule(&self, si: usize, el: &mut El) -> Result<()> {
    if let Some(shift) = self.shift(si) {
      self.map_attr(shift, el, "sqref", true)?;
    }
    // Unsupported rule extensions and formulas requiring rehosting must
    // either match a new cold engine read or block the whole operation.
    for node in el.descendants() {
      if node.local() == "extLst" || (node.local() == "cfvo" && node.attr("type") == Some("formula")) {
        return Err(self.unsafe_part());
      }
    }
    for child in el.elements_mut() {
      let rewrite = |f: &mut El| -> Result<()> {
        if matches!(f.local(), "formula" | "formula1" | "formula2")
          && !f.text().is_empty()
          && let Some((text, broken)) = self.reference(&f.text(), Some(si))?
        {
          if broken != 0 {
            return Err(self.unsafe_part());
          }
          set_text(f, text)?;
        }
        Ok(())
      };
      if child.local() == "cfRule" {
        for f in child.elements_mut() {
          rewrite(f)?;
        }
      } else {
        rewrite(child)?;
      }
    }
    Ok(())
  }

  fn cols(&self, shift: &Shift, cols: &mut El) -> Result<()> {
    let lines = shift.lines;
    let mut last = 0;
    for node in std::mem::take(&mut cols.children) {
      let Node::El(mut col) = node else {
        cols.push(node);
        continue;
      };
      let a = number(&col, "min")?;
      let b = number(&col, "max")? + 1;
      if a < last || col.local() != "col" {
        return Err(self.unsafe_part());
      }
      last = b;
      let Some((start, end)) = shift.interval(a, b)? else {
        continue;
      };
      col.set_attr("min", start + 1);
      col.set_attr("max", end);
      if lines.action == LineAction::Insert && lines.at == b {
        let mut extra = col.clone();
        extra.set_attr("min", b + 1);
        extra.set_attr("max", b + lines.count);
        for k in ["hidden", "outlineLevel", "collapsed"] {
          extra.remove_attr(k);
        }
        cols.push(col);
        cols.push(extra);
      } else {
        cols.push(col);
      }
    }
    Ok(())
  }

  fn rows(&self, si: usize, rows: &mut El, detached: &mut bool) -> Result<()> {
    let target = self.shift(si);
    let moving = target.filter(|s| s.lines.axis == LineAxis::Rows);
    let di = self.destination(si).ok_or(InvalidOutput)?;
    for node in std::mem::take(&mut rows.children) {
      let Node::El(mut row) = node else {
        rows.push(node);
        continue;
      };
      if row.local() != "row" {
        return Err(self.unsafe_part());
      }
      let old = number(&row, "r")?;
      let new = if let Some(shift) = moving {
        shift.interval(old, old + 1)?.map(|(r, _)| r)
      } else {
        Some(old)
      };
      if let Some(new) = new
        && new != old
      {
        row.set_attr("r", new + 1);
      }
      for item in std::mem::take(&mut row.children) {
        let Node::El(mut c) = item else {
          row.push(item);
          continue;
        };
        if c.local() != "c" {
          return Err(self.unsafe_part());
        }
        let at = c.attr("r").and_then(CellRef::parse).ok_or(InvalidPackage)?;
        if at.row != old || !at.is_valid() {
          return Err(InvalidPackage.into());
        }
        let dest = if let Some(shift) = target {
          shift.cell(at)?
        } else {
          Some(at)
        };
        let moved = dest != Some(at);
        if moved && target.is_some_and(|s| s.lines.axis == LineAxis::Columns) {
          row.remove_attr("spans");
        }
        let restricted = c
          .child(Local("f"))
          .is_some_and(|f| f.attr("t").is_some_and(|k| k != "normal") || f.has_attr("ref") || f.has_attr("si"))
          || c.child(Local("extLst")).is_some()
          || c.has_attr("vm")
          || c.has_attr("cm");
        if restricted
          && (moved
            || c.child(Local("f")).is_some_and(|f| {
              f.attr("ref")
                .and_then(RangeRef::parse)
                .is_some_and(|r| target.is_some_and(|s| s.line(r.end) >= s.lines.at))
            }))
        {
          return Err(self.unsafe_part());
        }
        let Some(next) = dest else {
          *detached |= c.attr("t") == Some("s");
          continue;
        };
        if next != at {
          c.set_attr("r", next.a1());
        }
        if let Some(el) = c.child_mut(Local("f")) {
          let prior = self.before.sheets[si]
            .cell(at)
            .and_then(|c| c.formula.as_ref())
            .ok_or(InvalidPackage)?;
          let f = self.after.sheets[di]
            .cell(next)
            .and_then(|c| c.formula.as_ref())
            .ok_or(InvalidOutput)?;
          if f != prior {
            let (text, array) = gridcraft_xlsx::cell_formula(self.after, di, next, f, XLSX_FUNCTIONS);
            if array || restricted {
              return Err(self.unsafe_part());
            }
            set_text(el, text)?;
          }
        }
        row.push(c);
      }
      if new.is_some() {
        if let Some(shift) = moving
          && shift.lines.action == LineAction::Insert
          && old + 1 == shift.lines.at
          && self.before.sheets[si].rows.contains_key(&old)
        {
          let lines = shift.lines;
          let mut extra = El::new(&row.name);
          for k in ["ht", "customHeight", "s", "customFormat", "thickTop", "thickBot"] {
            if let Some(v) = row.attr(k) {
              extra.set_attr(k, v);
            }
          }
          if (extra.to_xml().len() + 24) as u64 * u64::from(lines.count) > gridcraft_xlsx::MAX_PART {
            return Err(super::LimitExceeded.into());
          }
          rows.push(row);
          for i in lines.at..lines.at + lines.count {
            extra.set_attr("r", i + 1);
            rows.push(extra.clone());
          }
        } else {
          rows.push(row);
        }
      }
    }
    Ok(())
  }
}
