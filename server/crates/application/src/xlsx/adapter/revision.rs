// SPDX-License-Identifier: AGPL-3.0-or-later

//! A revision starts from exactly one admitted package. GridCraft supplies the intended
//! model. Only explicit XML deltas may cross the boundary into the output package.
mod calculation;
mod cells;
mod dependencies;
pub(super) mod format;
mod metadata;
mod sheet;
pub(super) mod sheet_ops;
pub(super) mod structure;
use crate::xlsx::WorkbookEdit;
use craft_xml::{Event, Local};
use gridcraft_engine::{core::CellRef, model::Workbook};
use myoxus_domain::workbook::FormulaResults;
use sha2::{Digest, Sha256};
use std::{
  collections::{BTreeMap, BTreeSet, HashMap},
  io::{Cursor, Write},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

use super::{
  Opened, WorkbookError, decode,
  package::{self, xml_options},
};
use WorkbookError::{InvalidOutput, InvalidPackage, LimitExceeded};

type Parts = HashMap<String, [u8; 32]>;

#[derive(Debug, thiserror::Error, PartialEq)]
pub(in crate::xlsx) enum EditError {
  #[error("structural change requires confirmation")]
  Confirm(Box<crate::xlsx::StructureImpact>),
  #[error("invalid workbook command")]
  Invalid,
  #[error(transparent)]
  Package(#[from] WorkbookError),
  #[error("{sheet}!{cell}: {reason}")]
  Blocked {
    sheet: String,
    cell: CellRef,
    reason: Block,
  },
}

use crate::xlsx::Block;

struct Revision<'a> {
  source: &'a [u8],
  opened: Opened,
  parts: Parts,
}

impl<'a> Revision<'a> {
  fn open(source: &'a [u8]) -> Result<Self, WorkbookError> {
    let mut parts = Parts::new();
    let inspection = package::inspect_parts(source, Some(&mut parts))?;
    if inspection.signed {
      return Err(WorkbookError::SignedReadOnly);
    }
    Ok(Self {
      source,
      opened: decode(source, inspection)?,
      parts,
    })
  }

  /// Copy unmodified entries directly, including opaque objects. Verify both the
  /// exact part set after inflation and the meaning of the candidate after a new read.
  fn finish(self, changes: HashMap<String, Vec<u8>>) -> Result<Vec<u8>, WorkbookError> {
    self.finish_sheet(changes, None, None)
  }

  fn finish_sheet(
    mut self,
    changes: HashMap<String, Vec<u8>>,
    added: Option<&str>,
    deleted: Option<&str>,
  ) -> Result<Vec<u8>, WorkbookError> {
    if let Some(path) = added
      && (self.parts.contains_key(path) || !changes.contains_key(path))
    {
      return Err(InvalidOutput);
    }
    if changes.is_empty() {
      return Err(InvalidOutput);
    }
    for (name, data) in &changes {
      if data.len() as u64 > gridcraft_xlsx::MAX_PART {
        return Err(LimitExceeded);
      }
      if !self.parts.contains_key(name) && name != metadata::PATH && added != Some(name.as_str()) {
        return Err(InvalidOutput);
      }
      self.parts.insert(name.clone(), Sha256::digest(data).into());
    }
    let chain = self.opened.inspection.chain.as_ref().map(|(_, path)| path.as_str());
    let removed = [chain, deleted].into_iter().flatten().collect::<Vec<_>>();
    for &path in &removed {
      if changes.contains_key(path) {
        return Err(InvalidOutput);
      }
      self.parts.remove(path).ok_or(InvalidPackage)?;
    }
    let bytes = merge(self.source, &changes, &removed)?;
    let saved = Revision::open(&bytes).map_err(|e| if e == LimitExceeded { e } else { InvalidOutput })?;
    if self.parts != saved.parts || self.opened.book != saved.opened.book {
      return Err(InvalidOutput);
    }
    Ok(bytes)
  }
}

fn merge(source: &[u8], changes: &HashMap<String, Vec<u8>>, removed: &[&str]) -> Result<Vec<u8>, WorkbookError> {
  let mut input = ZipArchive::new(Cursor::new(source)).map_err(|_| InvalidPackage)?;
  let mut output = ZipWriter::new(Cursor::new(Vec::new()));
  output
    .set_raw_comment(input.comment().into())
    .map_err(|_| InvalidOutput)?;
  let mut budget = craft_zip::Budget::new("edited package", gridcraft_xlsx::MAX_TOTAL);
  for i in 0..input.len() {
    let part = input.by_index(i).map_err(|_| InvalidPackage)?;
    let name = part.name().map_err(|_| InvalidPackage)?;
    if removed.contains(&name.as_ref()) {
      continue;
    }
    if let Some(data) = changes.get(name.as_ref()) {
      budget.charge(data.len() as u64).map_err(|_| LimitExceeded)?;
      output
        .start_file(name, SimpleFileOptions::default())
        .map_err(|_| InvalidOutput)?;
      output.write_all(data).map_err(|_| InvalidOutput)?;
    } else {
      budget.charge(part.size()).map_err(|_| LimitExceeded)?;
      output.raw_copy_file(part).map_err(|_| InvalidOutput)?;
    }
  }
  for (path, data) in changes {
    if input.index_for_name(path).is_some() {
      continue;
    }
    budget.charge(data.len() as u64).map_err(|_| LimitExceeded)?;
    output
      .start_file(path.as_str(), SimpleFileOptions::default())
      .map_err(|_| InvalidOutput)?;
    output.write_all(data).map_err(|_| InvalidOutput)?;
  }
  Ok(output.finish().map_err(|_| InvalidOutput)?.into_inner())
}

fn part(archive: &mut craft_zip::Archive<'_>, name: &str) -> Result<Vec<u8>, WorkbookError> {
  archive
    .read(name, gridcraft_xlsx::MAX_PART)
    .map_err(|_| InvalidPackage)?
    .ok_or(InvalidPackage)
}

/// Keep the rich string and all indices intact. Both totals are optional. Omit
/// them together when the number of references changes.
fn detach_string(mut xml: Vec<u8>) -> Result<Option<Vec<u8>>, WorkbookError> {
  let mut events = xml_options().events(&xml);
  while let Some(event) = events.next().map_err(|_| InvalidPackage)? {
    if matches!(event, Event::Start { .. }) {
      let start = events.span();
      let mut header = xml_options()
        .first_start(&xml[start.clone()], Local("sst"))
        .ok_or(InvalidPackage)?;
      if !header.has_attr("count") && !header.has_attr("uniqueCount") {
        return Ok(None);
      }
      header.remove_attr("count");
      header.remove_attr("uniqueCount");
      xml.splice(start, opening(&header)?);
      return Ok(Some(xml));
    }
  }
  Err(InvalidPackage)
}

fn opening(el: &craft_xml::El) -> Result<Vec<u8>, WorkbookError> {
  let text = el.to_xml();
  let start = text.strip_suffix("/>").ok_or(InvalidOutput)?;
  let result = format!("{start}>");
  if xml_options().first_start(result.as_bytes(), el.name.as_str()).as_ref() != Some(el) {
    return Err(InvalidOutput);
  }
  Ok(result.into_bytes())
}

fn worksheet(
  archive: &mut craft_zip::Archive<'_>,
  inspection: &package::Inspection,
  index: usize,
) -> Result<sheet::Worksheet, EditError> {
  let path = inspection.worksheets.get(index).ok_or(EditError::Invalid)?;
  sheet::Worksheet::scan(part(archive, path)?)
}

pub(in crate::xlsx) struct Candidate {
  pub package: Vec<u8>,
  pub results: FormulaResults,
  /// A nonzero count requires explicit acknowledgment before publication.
  pub warnings: usize,
}

fn archive(source: &[u8]) -> Result<craft_zip::Archive<'_>, WorkbookError> {
  craft_zip::Archive::open(
    source,
    craft_zip::Limits {
      max_entries: gridcraft_xlsx::MAX_ENTRIES as u64,
      max_total_bytes: gridcraft_xlsx::MAX_TOTAL,
    },
  )
  .map_err(|_| InvalidPackage)
}

fn validate_sheets(before: &Workbook, sheets: &[myoxus_domain::workbook::SheetIdentity]) -> Result<(), EditError> {
  if before.sheets.len() != sheets.len()
    || before
      .sheets
      .iter()
      .zip(sheets)
      .any(|(s, id)| s.name != id.name || s.file_id != id.file_id)
  {
    return Err(InvalidPackage.into());
  }
  Ok(())
}

/// An explicit recalculation starts from a cold model like any other change.
/// No session state survives a failure or a rejected warning.
pub(in crate::xlsx) fn prepare_change(
  source: &[u8],
  previous: &FormulaResults,
  sheets: &[myoxus_domain::workbook::SheetIdentity],
  edit: Option<(usize, &WorkbookEdit)>,
) -> Result<Option<Candidate>, EditError> {
  let deadline = calculation::deadline();
  let revision = Revision::open(source)?;
  let mut archive = archive(source)?;
  let metadata = metadata::Metadata::load(&revision, &mut archive)?;
  let before = &revision.opened.book;
  validate_sheets(before, sheets)?;
  let mut model = before.clone();
  let mut changed = Vec::new();
  let target = if let Some((index, edit)) = edit {
    let sheet = before.sheet(index).ok_or(EditError::Invalid)?;
    if sheet.visibility != gridcraft_engine::model::Visibility::Visible
      || revision.opened.inspection.omit_previews.contains(&sheet.name)
    {
      return Err(cells::blocked(
        sheet,
        CellRef::new(edit.target.row, edit.target.column),
        Block::Unsupported,
      ));
    }
    let target = worksheet(&mut archive, &revision.opened.inspection, index)?;
    let styles = revision.opened.inspection.styles.as_ref().map(|_| &mut model.styles);
    let plan = cells::plan(before, index, &target, edit, metadata.dynamic, styles)?;
    if plan.is_empty() {
      return Ok(None);
    }
    let dest = model.sheet_mut(index).ok_or(InvalidPackage)?;
    for (pos, next) in plan {
      changed.push((index, pos));
      dest.set_cell(pos, next);
    }
    Some((index, target))
  } else {
    None
  };
  let change = if edit.is_some() {
    calculation::Change::Cells(&changed)
  } else {
    calculation::Change::Explicit
  };
  calculate_and_save(
    revision,
    archive,
    metadata,
    target,
    model,
    Evaluation {
      change,
      previous,
      deadline,
    },
  )
}

struct Evaluation<'a> {
  change: calculation::Change<'a>,
  previous: &'a FormulaResults,
  deadline: std::time::Instant,
}

fn calculate_and_save(
  revision: Revision<'_>,
  archive: craft_zip::Archive<'_>,
  metadata: metadata::Metadata,
  target: Option<(usize, sheet::Worksheet)>,
  mut model: Workbook,
  Evaluation {
    change,
    previous,
    deadline,
  }: Evaluation<'_>,
) -> Result<Option<Candidate>, EditError> {
  let source = revision.source;
  let (results, warnings) = calculation::calculate(&mut model, change, previous, deadline)?;
  let package = match save(revision, archive, metadata, target, model)? {
    Some(package) => package,
    None if results != *previous => source.to_vec(),
    None => return Ok(None),
  };
  if std::time::Instant::now() >= deadline {
    return Err(WorkbookError::TimedOut.into());
  }
  Ok(Some(Candidate {
    package,
    results,
    warnings,
  }))
}

/// Emit only differences from the opened revision. Reuse an indexed sheet
/// from command validation to avoid reading the same part twice.
fn save(
  mut revision: Revision<'_>,
  mut archive: craft_zip::Archive<'_>,
  mut metadata: metadata::Metadata,
  mut target: Option<(usize, sheet::Worksheet)>,
  mut model: Workbook,
) -> Result<Option<Vec<u8>>, EditError> {
  let before = &revision.opened.book;
  super::check_candidate(&model)?;
  let mut changes = HashMap::new();
  let mut detached = false;
  let mut date_xf = None;
  for i in 0..model.sheets.len() {
    let positions = delta(before, &model, i)?;
    if positions.is_empty() {
      continue;
    }
    let xml = if target.as_ref().is_some_and(|(index, _)| *index == i) {
      target.take().ok_or(InvalidPackage)?.1
    } else {
      worksheet(&mut archive, &revision.opened.inspection, i)?
    };
    let mut patches = BTreeMap::new();
    for at in positions {
      let mut node = match xml.cell(at)? {
        Some(n) => n,
        None => xml.new_cell(at)?,
      };
      if model.sheets[i].cell(at).is_some_and(|c| {
        c.style != before.sheets[i].cell(at).map(|p| p.style).unwrap_or_default()
          && model.styles.get(c.style).num_fmt.as_str() == "m/d/yyyy"
      }) {
        let xf = match date_xf {
          Some(id) => id,
          None => {
            let path = revision.opened.inspection.styles.as_ref().ok_or(InvalidOutput)?;
            let id = format::date_xf(&mut archive, &mut changes, path)?;
            date_xf = Some(id);
            id
          }
        };
        node.set_attr("s", xf);
      }
      detached |= node.attr("t") == Some("s");
      let formula = cells::formula_patch(before, &mut model, i, at, || {
        metadata.ensure_dynamic(&revision, &mut archive, &mut changes)
      })?;
      let bytes = cells::encode(node, formula, metadata.dynamic, &model.sheets[i], at)?;
      patches.insert(at, bytes);
    }
    let path = revision.opened.inspection.worksheets[i].clone();
    changes.insert(path, xml.apply(patches)?);
  }
  if detached {
    let strings = revision.opened.inspection.strings.as_ref().ok_or(InvalidPackage)?;
    if let Some(sst) = detach_string(part(&mut archive, strings)?)? {
      changes.insert(strings.clone(), sst);
    }
  }
  if changes.is_empty() {
    return Ok(None);
  }
  if let Some((id, path)) = &revision.opened.inspection.chain {
    metadata::remove_relationship(&mut archive, &mut changes, id, path)?;
  }
  revision.opened.book = model;
  Ok(Some(revision.finish(changes)?))
}

/// A spill can shrink or move without changing its anchor's scalar value.
/// Include the union of the old and new sparse followers, never their bounds.
fn delta(before: &Workbook, after: &Workbook, index: usize) -> Result<BTreeSet<CellRef>, EditError> {
  let a = &before.sheets[index];
  let b = &after.sheets[index];
  let mut positions = BTreeSet::new();
  if std::sync::Arc::ptr_eq(a, b) {
    return Ok(positions);
  }
  for at in a
    .cells
    .iter()
    .map(|(k, _)| k)
    .chain(b.cells.iter().map(|(k, _)| k))
    .chain(a.spill.keys().copied())
    .chain(b.spill.keys().copied())
  {
    if a.cell(at) != b.cell(at)
      || a.spill.get(&at) != b.spill.get(&at)
      || a.spill_ranges.get(&at) != b.spill_ranges.get(&at)
    {
      positions.insert(at);
      if positions.len() > 65536 {
        return Err(LimitExceeded.into());
      }
    }
  }
  Ok(positions)
}
