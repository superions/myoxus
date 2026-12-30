// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared canonical table cell merge (`colspan`/`rowspan`) contract across
//! Yjs builders, Markdown/Git Sync, MCP fragments/mutations, Office and HTML.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use yrs::{Any, Map, ReadTxn};

/// A single merged anchor cell inside a rectangular table grid.
/// Only spans where `colspan > 1 || rowspan > 1` are persisted or emitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableCellSpan {
  pub row: usize,
  pub column: usize,
  pub colspan: usize,
  pub rowspan: usize,
}

fn read_span_num(value: yrs::Out) -> Option<usize> {
  let yrs::Out::Any(Any::Number(num)) = value else {
    return None;
  };
  let f = num.as_f64()?;
  if f.is_finite() && f >= 2.0 && f.fract() == 0.0 && f <= 10_000.0 {
    Some(f as usize)
  } else {
    None
  }
}

/// Normalize arbitrary raw spans into a non-overlapping, in-bounds rectangular
/// layout in row-major order, matching `computeTableSpanLayout` in Virgultum.
pub fn normalize_table_spans(
  row_count: usize,
  col_count: usize,
  raw: impl IntoIterator<Item = TableCellSpan>,
) -> Vec<TableCellSpan> {
  if row_count == 0 || col_count == 0 {
    return Vec::new();
  }
  let mut by_anchor: BTreeMap<(usize, usize), (usize, usize)> = BTreeMap::new();
  for span in raw {
    if span.row >= row_count || span.column >= col_count {
      continue;
    }
    let cs = span.colspan.max(1);
    let rs = span.rowspan.max(1);
    if cs > 1 || rs > 1 {
      by_anchor.insert((span.row, span.column), (cs, rs));
    }
  }
  if by_anchor.is_empty() {
    return Vec::new();
  }
  let mut covered: HashSet<(usize, usize)> = HashSet::new();
  let mut out = Vec::new();
  for ((r, c), (raw_cs, raw_rs)) in by_anchor {
    if covered.contains(&(r, c)) {
      continue;
    }
    let max_cs = raw_cs.min(col_count - c);
    let mut valid_cs = 1;
    while valid_cs < max_cs && !covered.contains(&(r, c + valid_cs)) {
      valid_cs += 1;
    }
    let max_rs = raw_rs.min(row_count - r);
    let mut valid_rs = 1;
    'rows: while valid_rs < max_rs {
      for dc in 0..valid_cs {
        if covered.contains(&(r + valid_rs, c + dc)) {
          break 'rows;
        }
      }
      valid_rs += 1;
    }
    for dr in 0..valid_rs {
      for dc in 0..valid_cs {
        if dr != 0 || dc != 0 {
          covered.insert((r + dr, c + dc));
        }
      }
    }
    if valid_cs > 1 || valid_rs > 1 {
      out.push(TableCellSpan {
        row: r,
        column: c,
        colspan: valid_cs,
        rowspan: valid_rs,
      });
    }
  }
  out
}

/// Fail-closed validation for explicit caller-supplied table spans (MCP fragments).
/// Rejects overlaps, out-of-bounds spans, trivial 1x1 entries, duplicate anchors,
/// and spans crossing a declared `header_rows` boundary.
pub fn validate_table_spans(
  row_count: usize,
  col_count: usize,
  spans: &[TableCellSpan],
  header_rows: Option<usize>,
) -> Result<Vec<TableCellSpan>, &'static str> {
  if spans.is_empty() {
    return Ok(Vec::new());
  }
  if row_count == 0 || col_count == 0 {
    return Err("table spans require non-empty rows and columns");
  }
  let mut occupied: HashSet<(usize, usize)> = HashSet::new();
  let mut out = Vec::with_capacity(spans.len());
  let header = header_rows.unwrap_or(0);
  for &span in spans {
    if span.colspan == 0 || span.rowspan == 0 || (span.colspan == 1 && span.rowspan == 1) {
      return Err("table span must have colspan >= 1, rowspan >= 1, and cover at least two cells");
    }
    if span.row >= row_count
      || span.column >= col_count
      || span.row.checked_add(span.rowspan).is_none_or(|end| end > row_count)
      || span.column.checked_add(span.colspan).is_none_or(|end| end > col_count)
    {
      return Err("table span exceeds table dimensions");
    }
    if header > 0 && span.row < header && span.row + span.rowspan > header {
      return Err("table span cannot cross the headerRows boundary");
    }
    for dr in 0..span.rowspan {
      for dc in 0..span.colspan {
        if !occupied.insert((span.row + dr, span.column + dc)) {
          return Err("table spans must not overlap");
        }
      }
    }
    out.push(span);
  }
  out.sort_by_key(|s| (s.row, s.column));
  Ok(out)
}

/// Return all non-anchor `(row, column)` coordinates covered by `spans`.
pub fn covered_table_cells(spans: &[TableCellSpan]) -> HashSet<(usize, usize)> {
  let mut covered = HashSet::new();
  for span in spans {
    for dr in 0..span.rowspan {
      for dc in 0..span.colspan {
        if dr != 0 || dc != 0 {
          covered.insert((span.row + dr, span.column + dc));
        }
      }
    }
  }
  covered
}

/// Read and normalize all cell spans from a Yjs `myoxus:table` block given its
/// sorted row and column IDs.
pub fn read_yjs_table_spans(
  block: &yrs::MapRef,
  txn: &impl ReadTxn,
  row_ids: &[String],
  col_ids: &[String],
) -> Vec<TableCellSpan> {
  if row_ids.is_empty() || col_ids.is_empty() {
    return Vec::new();
  }
  let mut raw = Vec::new();
  for (r, row_id) in row_ids.iter().enumerate() {
    for (c, col_id) in col_ids.iter().enumerate() {
      let cs = block
        .get(txn, &format!("prop:cells.{row_id}:{col_id}.colspan"))
        .and_then(read_span_num)
        .unwrap_or(1);
      let rs = block
        .get(txn, &format!("prop:cells.{row_id}:{col_id}.rowspan"))
        .and_then(read_span_num)
        .unwrap_or(1);
      if cs > 1 || rs > 1 {
        raw.push(TableCellSpan {
          row: r,
          column: c,
          colspan: cs,
          rowspan: rs,
        });
      }
    }
  }
  normalize_table_spans(row_ids.len(), col_ids.len(), raw)
}

/// Write normalized cell spans onto a freshly created builder/fragment table
/// whose axes use canonical `row-{r:04}` / `col-{c:04}` IDs.
pub(crate) fn write_yjs_table_spans_by_index(
  block: &yrs::MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  row_count: usize,
  col_count: usize,
  spans: &[TableCellSpan],
) {
  let normalized = normalize_table_spans(row_count, col_count, spans.iter().copied());
  for span in normalized {
    let prefix = format!("prop:cells.row-{:04}:col-{:04}", span.row, span.column);
    if span.colspan > 1 {
      block.insert(txn, format!("{prefix}.colspan").as_str(), span.colspan as f64);
    }
    if span.rowspan > 1 {
      block.insert(txn, format!("{prefix}.rowspan").as_str(), span.rowspan as f64);
    }
  }
}
