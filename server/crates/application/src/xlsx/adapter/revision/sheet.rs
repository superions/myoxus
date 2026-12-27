// SPDX-License-Identifier: AGPL-3.0-or-later

//! Index the original byte positions once. Rows and cells are sparse, so even an
//! insertion at XFD1048576 never enumerates the intervening grid.
use super::{Block, EditError, InvalidOutput, InvalidPackage, LimitExceeded, opening, package, xml_options};
use craft_xml::{Canonical, El, Event, Local, Names};
use gridcraft_engine::core::{CellRef, MAX_COLS, MAX_ROWS, RangeRef};
use std::{
  collections::{BTreeMap, BTreeSet},
  ops::Range,
};

type Result<T> = std::result::Result<T, EditError>;

#[derive(Default)]
struct Span {
  open: Range<usize>,
  close: Range<usize>,
}
impl Span {
  fn all(&self) -> Range<usize> {
    self.open.start..self.close.end
  }
  fn empty(&self) -> bool {
    self.open == self.close
  }
}

/// The prefix is retained when adding descendants to a prefixed worksheet.
pub(super) struct Worksheet {
  xml: Vec<u8>,
  data: Span,
  dimension: Option<Span>,
  rows: BTreeMap<u32, Span>,
  cells: BTreeMap<CellRef, Span>,
  column_styles: BTreeMap<u32, (u32, u32)>,
  restricted: Vec<(RangeRef, Block)>,
}

struct Patch(Range<usize>, Vec<u8>);

impl Worksheet {
  pub fn scan(xml: Vec<u8>) -> Result<Self> {
    const NAMES: Canonical<'static> = Canonical::new(&[("s", package::NS), ("s", package::STRICT_NS)]);
    let options = craft_xml::Options {
      names: Names::Canonical(&NAMES),
      ..xml_options()
    };
    let mut events = options.events(&xml);
    let mut data = None;
    let mut dimension = None;
    let mut rows = BTreeMap::new();
    let mut cells = BTreeMap::new();
    let mut column_styles = BTreeMap::new();
    let mut restricted = Vec::new();
    let mut path = Vec::new();
    let mut starts = Vec::new();
    let mut row = None;
    let mut cell = None;
    while let Some(event) = events.next().map_err(|_| InvalidPackage)? {
      match event {
        Event::Start { name, attrs } => {
          starts.push(events.span());
          path.push(name);
          let attr = |k: &str| attrs.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str());
          if path == ["s:worksheet", "s:cols", "s:col"] {
            if let Some(style) = attr("style").and_then(|v| v.parse().ok()) {
              let number = |key| {
                attr(key)
                  .and_then(|v| v.parse::<u32>().ok())
                  .and_then(|n| n.checked_sub(1))
                  .ok_or(InvalidPackage)
              };
              column_styles.insert(number("min")?, (number("max")?, style));
            }
          } else if path == ["s:worksheet", "s:sheetData", "s:row"] {
            let n = match attr("r") {
              Some(s) => s
                .parse::<u32>()
                .ok()
                .and_then(|n| n.checked_sub(1))
                .ok_or(InvalidPackage)?,
              None => row.map_or(0, |i| i + 1),
            };
            if n >= MAX_ROWS || row.is_some_and(|last| last >= n) {
              return Err(InvalidPackage.into());
            }
            row = Some(n);
            cell = None;
          } else if path == ["s:worksheet", "s:sheetData", "s:row", "s:c"] {
            let r = row.ok_or(InvalidPackage)?;
            let pos = match attr("r") {
              Some(s) => CellRef::parse(s).ok_or(InvalidPackage)?,
              None => CellRef::new(r, cell.map_or(0, |last: CellRef| last.col + 1)),
            };
            if pos.row != r || pos.col >= MAX_COLS || cell.is_some_and(|last| last >= pos) {
              return Err(InvalidPackage.into());
            }
            cell = Some(pos);
          } else if path == ["s:worksheet", "s:sheetData", "s:row", "s:c", "s:f"] {
            let anchor = cell.ok_or(InvalidPackage)?;
            let area = attr("ref")
              .map_or(Some(RangeRef::cell(anchor)), RangeRef::parse)
              .ok_or(InvalidPackage)?;
            match attr("t") {
              Some("shared" | "dataTable") => restricted.push((area, Block::Shared)),
              Some("array") => restricted.push((area, Block::Array)),
              _ => (),
            }
          }
        }
        Event::End { .. } => {
          let span = Span {
            open: starts.pop().ok_or(InvalidPackage)?,
            close: events.span(),
          };
          if path == ["s:worksheet", "s:sheetData"] {
            if data.replace(span).is_some() {
              return Err(InvalidPackage.into());
            }
          } else if path == ["s:worksheet", "s:dimension"] {
            dimension = Some(span);
          } else if path == ["s:worksheet", "s:sheetData", "s:row"] {
            rows.insert(row.ok_or(InvalidPackage)?, span);
          } else if path == ["s:worksheet", "s:sheetData", "s:row", "s:c"] {
            cells.insert(cell.ok_or(InvalidPackage)?, span);
          }
          path.pop();
        }
        _ => (),
      }
    }
    Ok(Self {
      xml,
      data: data.ok_or(InvalidPackage)?,
      dimension,
      rows,
      cells,
      column_styles,
      restricted,
    })
  }

  pub fn restrictions(&self) -> impl Iterator<Item = (RangeRef, Block)> + '_ {
    self.restricted.iter().copied()
  }

  fn tag(&self, span: &Span, name: &str) -> Result<El> {
    Ok(
      xml_options()
        .first_start(&self.xml[span.open.clone()], Local(name))
        .ok_or(InvalidPackage)?,
    )
  }

  /// File xf indices are independent of interned model IDs. Inherit the
  /// original row or column xf when materializing a previously empty cell.
  pub fn style_index(&self, pos: CellRef, has_cell: bool) -> Result<u32> {
    if let Some(span) = self.cells.get(&pos) {
      let tag = self.tag(span, "c")?;
      if has_cell || tag.has_attr("s") {
        return Ok(tag.attr_u32("s").unwrap_or_default());
      }
    }
    if let Some(span) = self.rows.get(&pos.row)
      && let Some(s) = self.tag(span, "row")?.attr_u32("s")
    {
      return Ok(s);
    }
    Ok(
      self
        .column_styles
        .range(..=pos.col)
        .next_back()
        .filter(|(_, (end, _))| pos.col <= *end)
        .map_or(0, |(_, (_, s))| *s),
    )
  }

  /// Replace only the cell opening tag. Even unsupported formula syntax,
  /// rich text, caches and extensions stay byte-identical.
  pub fn styled(&self, pos: CellRef, xf: usize) -> Result<Vec<u8>> {
    if let Some(span) = self.cells.get(&pos) {
      let mut tag = self.tag(span, "c")?;
      tag.set_attr("s", xf);
      if span.empty() {
        return Ok(tag.to_xml().into_bytes());
      }
      let mut bytes = opening(&tag)?;
      bytes.extend_from_slice(&self.xml[span.open.end..span.close.end]);
      Ok(bytes)
    } else {
      Ok(self.new_cell(pos)?.with_attr("s", xf).to_xml().into_bytes())
    }
  }

  pub fn cell(&self, pos: CellRef) -> Result<Option<El>> {
    let Some(span) = self.cells.get(&pos) else {
      return Ok(None);
    };
    let opts = craft_xml::Options {
      comments: true,
      pis: true,
      cdata: true,
      ..xml_options()
    };
    let el = opts.parse(&self.xml[span.all()]).map_err(|_| InvalidPackage)?;
    Ok(Some(el))
  }

  /// Replace only enumerated cell spans. Expand self-closing containers when
  /// necessary, without rewriting unrelated cells, row properties or extensions.
  pub fn apply(&self, cells: BTreeMap<CellRef, Vec<u8>>) -> Result<Vec<u8>> {
    self.apply_with_row_heights(cells, BTreeMap::new())
  }

  /// Replace enumerated cell spans and optionally patch automatic `<row ht="...">`
  /// heights (without setting `customHeight="1"`, preserving existing attributes).
  pub fn apply_with_row_heights(
    &self,
    cells: BTreeMap<CellRef, Vec<u8>>,
    row_heights: BTreeMap<u32, f64>,
  ) -> Result<Vec<u8>> {
    let mut edits = Vec::new();
    let mut added = BTreeMap::<u32, Vec<u8>>::new();
    let mut expanded = BTreeSet::new();
    let mut bounds = None;
    let parent = self.tag(&self.data, "sheetData")?;
    let prefix = prefix(&parent.name);
    for (pos, xml) in cells {
      if let Some(span) = self.cells.get(&pos) {
        edits.push(Patch(span.all(), xml));
        continue;
      }
      if xml.is_empty() {
        continue;
      }
      bounds = Some(bounds.map_or(RangeRef::cell(pos), |r: RangeRef| r.union(&RangeRef::cell(pos))));
      if let Some(row) = self.rows.get(&pos.row)
        && !row.empty()
      {
        let offset = self
          .cells
          .range(pos..=CellRef::new(pos.row, MAX_COLS - 1))
          .next()
          .map_or_else(
            || {
              self
                .cells
                .range(CellRef::new(pos.row, 0)..pos)
                .next_back()
                .map_or(row.open.end, |(_, s)| s.close.end)
            },
            |(_, s)| s.open.start,
          );
        edits.push(Patch(offset..offset, xml));
        expanded.insert(pos.row);
      } else {
        added.entry(pos.row).or_default().extend(xml);
      }
    }
    let mut existing_header_rows = expanded.clone();
    for &row in row_heights.keys() {
      if let Some(span) = self.rows.get(&row)
        && !span.empty()
      {
        existing_header_rows.insert(row);
      } else {
        added.entry(row).or_default();
      }
    }
    for row in existing_header_rows {
      if added.contains_key(&row) {
        continue;
      }
      if let Some(span) = self.rows.get(&row) {
        let mut header = self.tag(span, "row")?;
        let mut changed = false;
        if expanded.contains(&row) && header.remove_attr("spans").is_some() {
          changed = true;
        }
        if let Some(&ht_pt) = row_heights.get(&row) {
          header.set_attr("ht", ht_pt);
          // Imported rows may carry `customHeight="1"` without `ht`; clear it
          // so cold-read agrees with auto-sized `info.custom == false`.
          header.remove_attr("customHeight");
          changed = true;
        }
        if changed {
          edits.push(Patch(span.open.clone(), opening(&header)?));
        }
      }
    }
    let mut first = Vec::new();
    for (row, inner) in added {
      let current = self.rows.get(&row);
      let mut el = match current {
        Some(span) => self.tag(span, "row")?,
        None => El::new(format!("{prefix}row")),
      };
      el.set_attr("r", row + 1);
      if !inner.is_empty() {
        el.remove_attr("spans");
      }
      if let Some(&ht_pt) = row_heights.get(&row) {
        el.set_attr("ht", ht_pt);
        el.remove_attr("customHeight");
      }
      let xml = if inner.is_empty() {
        el.to_xml().into_bytes()
      } else {
        let mut buf = opening(&el)?;
        buf.extend(inner);
        buf.extend(format!("</{}>", el.name).bytes());
        buf
      };
      if self.data.empty() {
        first.extend(xml);
        continue;
      }
      let at = self
        .rows
        .range(row..)
        .next()
        .map_or(self.data.close.start, |(_, span)| span.open.start);
      edits.push(Patch(current.map_or(at..at, Span::all), xml));
    }
    if !first.is_empty() {
      let mut xml = opening(&parent)?;
      xml.extend(first);
      xml.extend(format!("</{}>", parent.name).bytes());
      edits.push(Patch(self.data.all(), xml));
    }
    if let (Some(bounds), Some(span)) = (bounds, &self.dimension) {
      let mut el = self.tag(span, "dimension")?;
      let current = el.attr("ref").and_then(RangeRef::parse).ok_or(InvalidPackage)?;
      let new = current.union(&bounds);
      if current != new {
        el.set_attr("ref", new.a1());
        let patch = if span.empty() {
          el.to_xml().into_bytes()
        } else {
          opening(&el)?
        };
        edits.push(Patch(span.open.clone(), patch));
      }
    }
    edits.sort_by_key(|Patch(range, _)| (range.start, range.end));
    let mut output = Vec::new();
    let mut offset = 0;
    for Patch(range, replacement) in edits {
      output.extend(self.xml.get(offset..range.start).ok_or(InvalidOutput)?);
      output.extend(replacement);
      if output.len() as u64 > gridcraft_xlsx::MAX_PART {
        return Err(LimitExceeded.into());
      }
      offset = range.end;
    }
    output.extend(&self.xml[offset..]);
    Ok(output)
  }

  pub fn new_cell(&self, pos: CellRef) -> Result<El> {
    let p = match self.rows.get(&pos.row) {
      Some(row) => self.tag(row, "row")?,
      None => self.tag(&self.data, "sheetData")?,
    };
    Ok(El::new(format!("{}c", prefix(&p.name))).with_attr("r", pos.a1()))
  }
}

pub(super) fn prefix(qname: &str) -> &str {
  qname.rfind(':').map_or("", |i| &qname[..=i])
}
