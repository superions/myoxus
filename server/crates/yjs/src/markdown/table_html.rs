// SPDX-License-Identifier: AGPL-3.0-or-later
//! Bounded semantic HTML tables carried by Markdown, not general HTML import.

use super::{MarkdownDiagnostic, MarkdownDiagnosticCode, MarkdownLinkResolution, MarkdownLinkTarget};
use crate::YjsTextSegment;
use crate::table_spans::TableCellSpan;
use scraper::{ElementRef, Html, Node};
use std::collections::HashSet;

// Matches the default document export envelope; callers retain their own limits.
const MAX_TABLE_HTML_BYTES: usize = 8 * 1024 * 1024;
const MAX_HTML_TABLE_COLS: usize = 100;
const MAX_HTML_TABLE_CELLS: usize = 50_000;
const INVALID: &str = "unsupported raw HTML in Markdown";

pub(super) struct HtmlTable {
  pub rows: Vec<Vec<Vec<YjsTextSegment>>>,
  pub alignments: Vec<Option<String>>,
  pub header_rows: usize,
  pub spans: Vec<TableCellSpan>,
  pub diagnostics: Vec<MarkdownDiagnostic>,
}

pub(super) fn escape(value: &str) -> String {
  value
    .replace('&', "&amp;")
    .replace('<', "&lt;")
    .replace('>', "&gt;")
    .replace('"', "&quot;")
    .replace('\'', "&#39;")
}

pub(super) fn safe_link(value: &str) -> bool {
  let value = value.trim();
  if value.is_empty() || value.chars().any(char::is_control) || value.contains('\\') {
    return false;
  }
  let first = value.split(['/', '?', '#']).next().unwrap_or_default();
  match first.split_once(':') {
    Some((scheme, _)) => matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https" | "mailto"),
    None => true,
  }
}

fn elements(element: ElementRef<'_>) -> Result<Vec<ElementRef<'_>>, String> {
  let mut result = Vec::new();
  for child in element.children() {
    if let Some(element) = ElementRef::wrap(child) {
      result.push(element);
    } else if !matches!(child.value(), Node::Text(text) if text.trim().is_empty()) {
      return Err(INVALID.into());
    }
  }
  Ok(result)
}

fn parse_span_attr(raw: &str, max_allowed: usize) -> Result<usize, String> {
  if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
    return Err(INVALID.into());
  }
  let parsed = raw.parse::<usize>().map_err(|_| INVALID.to_string())?;
  if parsed == 0 || parsed > max_allowed {
    return Err(INVALID.into());
  }
  Ok(parsed)
}

struct CellAttrs {
  alignment: Option<String>,
  colspan: usize,
  rowspan: usize,
}

fn cell_attrs(cell: ElementRef<'_>, max_rowspan: usize) -> Result<CellAttrs, String> {
  let mut alignment = None;
  let mut colspan: Option<usize> = None;
  let mut rowspan: Option<usize> = None;
  for (key, value) in cell.value().attrs() {
    match key {
      "style" => {
        for declaration in value.split(';').filter(|value| !value.trim().is_empty()) {
          let Some((property, value)) = declaration.split_once(':') else {
            return Err(INVALID.into());
          };
          let value = value.trim().to_ascii_lowercase();
          if !property.trim().eq_ignore_ascii_case("text-align")
            || !matches!(value.as_str(), "left" | "center" | "right")
            || alignment.is_some()
          {
            return Err(INVALID.into());
          }
          alignment = Some(value);
        }
      }
      "colspan" => {
        if colspan.is_some() {
          return Err(INVALID.into());
        }
        colspan = Some(parse_span_attr(value, MAX_HTML_TABLE_COLS)?);
      }
      "rowspan" => {
        if rowspan.is_some() {
          return Err(INVALID.into());
        }
        rowspan = Some(parse_span_attr(value, max_rowspan)?);
      }
      _ => return Err(INVALID.into()),
    }
  }
  Ok(CellAttrs {
    alignment,
    colspan: colspan.unwrap_or(1),
    rowspan: rowspan.unwrap_or(1),
  })
}

fn inline(
  element: ElementRef<'_>,
  marks: &YjsTextSegment,
  depth: usize,
  output: &mut Vec<YjsTextSegment>,
) -> Result<(), String> {
  if depth > super::MAX_BLOCK_DEPTH {
    return Err(INVALID.into());
  }
  for child in element.children() {
    if let Node::Text(text) = child.value() {
      if !text.is_empty() {
        let mut segment = marks.clone();
        segment.text = text.to_string();
        output.push(segment);
      }
      continue;
    }
    let Some(child) = ElementRef::wrap(child) else {
      return Err(INVALID.into());
    };
    let mut marks = marks.clone();
    let tag = child.value().name();
    if tag != "a" && child.value().attrs().next().is_some() {
      return Err(INVALID.into());
    }
    match tag {
      "strong" | "b" => marks.bold = true,
      "em" | "i" => marks.italic = true,
      "del" | "s" => marks.strike = true,
      "code" => marks.code = true,
      "br" => {
        if child.children().next().is_some() {
          return Err(INVALID.into());
        }
        marks.text = "\n".into();
        output.push(marks);
        continue;
      }
      "a" => {
        if marks.link.is_some() || child.value().attrs().any(|(key, _)| key != "href") {
          return Err(INVALID.into());
        }
        let href = child.value().attr("href").ok_or(INVALID)?;
        if !safe_link(href) {
          return Err(INVALID.into());
        }
        marks.link = Some(href.to_string());
      }
      _ => return Err(INVALID.into()),
    }
    inline(child, &marks, depth + 1, output)?;
  }
  Ok(())
}

/// Validate the complete structure before creating any native table. HTML5
/// recovery must not hide an active sibling, nested table, overlap, out-of-bounds
/// span or arbitrary CSS.
pub(super) fn decode(
  source: &str,
  resolve_link: &dyn Fn(MarkdownLinkTarget<'_>) -> MarkdownLinkResolution,
) -> Result<HtmlTable, String> {
  if source.len() > MAX_TABLE_HTML_BYTES {
    return Err(INVALID.into());
  }
  let trimmed = source.trim().to_ascii_lowercase();
  if !trimmed.starts_with("<table") || !trimmed.ends_with("</table>") {
    return Err(INVALID.into());
  }
  let parsed = Html::parse_fragment(source);
  if !parsed.errors.is_empty() {
    return Err(INVALID.into());
  }
  let roots = elements(parsed.root_element())?;
  if roots.len() != 1 || roots[0].value().name() != "table" || roots[0].value().attrs().next().is_some() {
    return Err(INVALID.into());
  }
  let sections = elements(roots[0])?;
  let has_head = sections.iter().any(|section| section.value().name() == "thead");
  // Track section end row index per row so `<thead>` cells cannot span into `<tbody>`.
  let mut raw_rows: Vec<(ElementRef<'_>, usize)> = Vec::new();
  let mut header_rows = 0;
  let mut body_seen = false;
  for section in sections {
    if section.value().attrs().next().is_some() {
      return Err(INVALID.into());
    }
    let tag = section.value().name();
    match tag {
      "thead" => {
        if body_seen {
          return Err(INVALID.into());
        }
        let rows = elements(section)?;
        let section_end = raw_rows.len() + rows.len();
        header_rows += rows.len();
        for row in rows {
          raw_rows.push((row, section_end));
        }
      }
      "tbody" => {
        body_seen = true;
        let rows = elements(section)?;
        let section_end = raw_rows.len() + rows.len();
        for row in rows {
          raw_rows.push((row, section_end));
        }
      }
      "tr" => {
        body_seen = true;
        raw_rows.push((section, 0)); // patched below to total rows
      }
      _ => return Err(INVALID.into()),
    }
  }
  let total_rows = raw_rows.len();
  if total_rows == 0 {
    return Err(INVALID.into());
  }
  for (_, section_end) in &mut raw_rows {
    if *section_end == 0 {
      *section_end = total_rows;
    }
  }

  let mut occupied: HashSet<(usize, usize)> = HashSet::new();
  let mut rows: Vec<Vec<Vec<YjsTextSegment>>> = Vec::with_capacity(total_rows);
  let mut alignments: Vec<Option<String>> = Vec::new();
  let mut span_alignments: Vec<Option<String>> = Vec::new();
  let mut spans: Vec<TableCellSpan> = Vec::new();
  let mut expected_cols: Option<usize> = None;
  let mut body_cells_seen = false;

  for (row_index, (row, section_end)) in raw_rows.into_iter().enumerate() {
    if row.value().name() != "tr" || row.value().attrs().next().is_some() {
      return Err(INVALID.into());
    }
    let cells = elements(row)?;
    let row_has_preoccupied = expected_cols.is_some_and(|w| (0..w).any(|c| occupied.contains(&(row_index, c))));
    if cells.is_empty() && !row_has_preoccupied {
      return Err(INVALID.into());
    }
    let all_headers = if cells.is_empty() {
      row_has_preoccupied
    } else {
      cells.iter().all(|cell| cell.value().name() == "th")
    };
    if !has_head && !body_cells_seen && all_headers {
      header_rows += 1;
    } else if !all_headers {
      body_cells_seen = true;
    }

    let max_rowspan = section_end.saturating_sub(row_index).max(1);
    let mut values: Vec<Vec<YjsTextSegment>> = Vec::new();
    let mut col = 0usize;

    for cell in cells {
      if !matches!(cell.value().name(), "td" | "th") {
        return Err(INVALID.into());
      }
      while occupied.contains(&(row_index, col)) {
        values.push(Vec::new());
        col += 1;
        if col > MAX_HTML_TABLE_COLS {
          return Err(INVALID.into());
        }
      }
      let attrs = cell_attrs(cell, max_rowspan)?;
      if col
        .checked_add(attrs.colspan)
        .is_none_or(|end| end > MAX_HTML_TABLE_COLS)
      {
        return Err(INVALID.into());
      }
      if row_index + attrs.rowspan > section_end {
        return Err(INVALID.into());
      }
      for dr in 0..attrs.rowspan {
        for dc in 0..attrs.colspan {
          if !occupied.insert((row_index + dr, col + dc)) {
            return Err(INVALID.into());
          }
        }
      }
      let required_cols = col + attrs.colspan;
      if alignments.len() < required_cols {
        alignments.resize(required_cols, None);
        span_alignments.resize(required_cols, None);
      }
      if let Some(value) = attrs.alignment {
        if attrs.colspan == 1 {
          if alignments[col].as_ref().is_some_and(|previous| previous != &value) {
            return Err(INVALID.into());
          }
          alignments[col] = Some(value);
        } else {
          for slot in &mut span_alignments[col..required_cols] {
            if slot.is_none() {
              *slot = Some(value.clone());
            }
          }
        }
      }
      let mut segments = Vec::new();
      inline(cell, &YjsTextSegment::default(), 0, &mut segments)?;
      values.push(segments);
      for _ in 1..attrs.colspan {
        values.push(Vec::new());
      }
      if attrs.colspan > 1 || attrs.rowspan > 1 {
        spans.push(TableCellSpan {
          row: row_index,
          column: col,
          colspan: attrs.colspan,
          rowspan: attrs.rowspan,
        });
      }
      col += attrs.colspan;
    }

    // Account for trailing columns occupied by rowspans from earlier rows.
    while occupied.contains(&(row_index, col)) {
      values.push(Vec::new());
      col += 1;
      if col > MAX_HTML_TABLE_COLS {
        return Err(INVALID.into());
      }
    }

    if col == 0 || total_rows.saturating_mul(col) > MAX_HTML_TABLE_CELLS {
      return Err(INVALID.into());
    }
    match expected_cols {
      None => expected_cols = Some(col),
      Some(width) if width != col => return Err(INVALID.into()),
      Some(_) => {}
    }
    rows.push(values);
  }

  // Use the caller's existing authorization/normalization result only after
  // the entire table was admitted; no HTML-specific reference authority exists.
  let mut diagnostics = Vec::new();
  for segment in rows.iter_mut().flatten().flatten() {
    if let Some(href) = segment.link.clone() {
      match resolve_link(MarkdownLinkTarget::Url(&href)) {
        MarkdownLinkResolution::Reference(reference) => {
          segment.link = None;
          segment.reference = Some(reference);
        }
        MarkdownLinkResolution::Ordinary => {}
        MarkdownLinkResolution::Unresolved => diagnostics.push(MarkdownDiagnostic {
          code: MarkdownDiagnosticCode::UnresolvedDocumentReference,
        }),
        MarkdownLinkResolution::Unsupported => diagnostics.push(MarkdownDiagnostic {
          code: MarkdownDiagnosticCode::UnsupportedDocumentReference,
        }),
      }
    }
  }
  if header_rows > 0
    && header_rows < rows.len()
    && spans
      .iter()
      .any(|span| span.row < header_rows && span.row + span.rowspan > header_rows)
  {
    return Err(INVALID.into());
  }
  let alignments = alignments
    .into_iter()
    .zip(span_alignments)
    .map(|(exact, fallback)| exact.or(fallback))
    .collect();
  Ok(HtmlTable {
    rows,
    alignments,
    header_rows,
    spans,
    diagnostics,
  })
}
