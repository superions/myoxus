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
    self.finish_parts(changes, &[], &[])
  }

  fn finish_sheet(
    self,
    changes: HashMap<String, Vec<u8>>,
    added: Option<&str>,
    deleted: Option<&str>,
  ) -> Result<Vec<u8>, WorkbookError> {
    let added: Vec<String> = added.into_iter().map(str::to_owned).collect();
    let deleted: Vec<String> = deleted.into_iter().map(str::to_owned).collect();
    self.finish_parts(changes, &added, &deleted)
  }

  /// Finalize a revision with arbitrary added, modified, and deleted XML parts,
  /// performing one ZIP merge and one cold-reopen equality verification.
  fn finish_parts(
    mut self,
    changes: HashMap<String, Vec<u8>>,
    added: &[String],
    deleted: &[String],
  ) -> Result<Vec<u8>, WorkbookError> {
    let added_set: BTreeSet<&str> = added.iter().map(String::as_str).collect();
    for &path in &added_set {
      if self.parts.contains_key(path) || !changes.contains_key(path) {
        return Err(InvalidOutput);
      }
    }
    if changes.is_empty() && deleted.is_empty() {
      return Err(InvalidOutput);
    }
    for (name, data) in &changes {
      if data.len() as u64 > gridcraft_xlsx::MAX_PART {
        return Err(LimitExceeded);
      }
      if !self.parts.contains_key(name) && name != metadata::PATH && !added_set.contains(name.as_str()) {
        return Err(InvalidOutput);
      }
      self.parts.insert(name.clone(), Sha256::digest(data).into());
    }
    let mut removed: Vec<&str> = Vec::new();
    if let Some((_, path)) = &self.opened.inspection.chain
      && !deleted.iter().any(|d| d == path)
    {
      removed.push(path.as_str());
    }
    for path in deleted {
      removed.push(path.as_str());
    }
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

/// In-memory part store over the source ZIP archive. Single-command callers use
/// an empty overlay; `prepare_batch` commits each sub-command's XML changes into
/// the overlay so subsequent commands read the exact mutated parts without re-zipping.
pub(super) struct PackageArchive<'a> {
  archive: craft_zip::Archive<'a>,
  overlay: HashMap<String, Vec<u8>>,
  deleted: BTreeSet<String>,
}

impl<'a> PackageArchive<'a> {
  fn open(source: &'a [u8]) -> Result<Self, WorkbookError> {
    let archive = craft_zip::Archive::open(
      source,
      craft_zip::Limits {
        max_entries: gridcraft_xlsx::MAX_ENTRIES as u64,
        max_total_bytes: gridcraft_xlsx::MAX_TOTAL,
      },
    )
    .map_err(|_| InvalidPackage)?;
    Ok(Self {
      archive,
      overlay: HashMap::new(),
      deleted: BTreeSet::new(),
    })
  }

  fn read_part(&mut self, name: &str) -> Result<Vec<u8>, WorkbookError> {
    if self.deleted.contains(name) {
      return Err(InvalidPackage);
    }
    if let Some(bytes) = self.overlay.get(name) {
      return Ok(bytes.clone());
    }
    self
      .archive
      .read(name, gridcraft_xlsx::MAX_PART)
      .map_err(|_| InvalidPackage)?
      .ok_or(InvalidPackage)
  }

  fn commit_changes(
    &mut self,
    changes: HashMap<String, Vec<u8>>,
    added: Option<&str>,
    deleted: Option<&str>,
    original_parts: &Parts,
    net_added: &mut BTreeSet<String>,
  ) {
    for (name, data) in changes {
      if !self.deleted.remove(&name) && !original_parts.contains_key(&name) {
        net_added.insert(name.clone());
      }
      self.overlay.insert(name, data);
    }
    if let Some(path) = added {
      self.deleted.remove(path);
      if !original_parts.contains_key(path) {
        net_added.insert(path.to_owned());
      }
    }
    if let Some(path) = deleted {
      self.overlay.remove(path);
      if !net_added.remove(path) && original_parts.contains_key(path) {
        self.deleted.insert(path.to_owned());
      }
    }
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

fn part(archive: &mut PackageArchive<'_>, name: &str) -> Result<Vec<u8>, WorkbookError> {
  archive.read_part(name)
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
  archive: &mut PackageArchive<'_>,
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

fn archive(source: &[u8]) -> Result<PackageArchive<'_>, WorkbookError> {
  PackageArchive::open(source)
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
  archive: PackageArchive<'_>,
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

#[allow(clippy::too_many_arguments)]
fn encode_model_delta(
  before: &Workbook,
  model: &mut Workbook,
  revision: &Revision<'_>,
  archive: &mut PackageArchive<'_>,
  metadata: &mut metadata::Metadata,
  mut target: Option<(usize, sheet::Worksheet)>,
  changes: &mut HashMap<String, Vec<u8>>,
  detached: &mut bool,
) -> Result<(), EditError> {
  super::check_candidate(model)?;
  let mut date_xf = None;
  for i in 0..model.sheets.len() {
    let positions = delta(before, model, i)?;
    if positions.is_empty() {
      continue;
    }
    let xml = if target.as_ref().is_some_and(|(index, _)| *index == i) {
      target.take().ok_or(InvalidPackage)?.1
    } else {
      worksheet(archive, &revision.opened.inspection, i)?
    };
    let mut patches = BTreeMap::new();
    let mut candidate_rows = BTreeSet::new();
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
            let id = format::date_xf(archive, changes, path)?;
            date_xf = Some(id);
            id
          }
        };
        node.set_attr("s", xf);
      }
      *detached |= node.attr("t") == Some("s");
      let formula = cells::formula_patch(before, model, i, at, || {
        metadata.ensure_dynamic(revision, archive, changes)
      })?;
      let bytes = cells::encode(node, formula, metadata.dynamic, &model.sheets[i], at)?;
      patches.insert(at, bytes);
      let style = model.styles.get(model.sheets[i].style_id(at));
      let multiline = matches!(
        model.sheets[i].value(at).scalar(),
        gridcraft_engine::core::Value::Text(ref t) if t.contains('\n')
      );
      if style.align.wrap || style.font.size >= 13.0 || multiline {
        candidate_rows.insert(at.row);
      }
    }
    let row_heights = auto_row_heights(model, i, &candidate_rows)?;
    let path = revision.opened.inspection.worksheets[i].clone();
    changes.insert(path, xml.apply_with_row_heights(patches, row_heights)?);
  }
  Ok(())
}

/// Emit only differences from the opened revision. Reuse an indexed sheet
/// from command validation to avoid reading the same part twice.
fn save(
  mut revision: Revision<'_>,
  mut archive: PackageArchive<'_>,
  mut metadata: metadata::Metadata,
  target: Option<(usize, sheet::Worksheet)>,
  mut model: Workbook,
) -> Result<Option<Vec<u8>>, EditError> {
  let before = revision.opened.book.clone();
  let mut changes = HashMap::new();
  let mut detached = false;
  encode_model_delta(
    &before,
    &mut model,
    &revision,
    &mut archive,
    &mut metadata,
    target,
    &mut changes,
    &mut detached,
  )?;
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

/// Execute 1..=64 ordered workbook mutations inside ONE worker decode (`Revision::open`),
/// sequential in-memory model + XML part updates, ONE budgeted incremental recalculation
/// (flushed earlier only when a subsequent sort or value-filter needs calculated values),
/// and ONE cold-reopen equality check (`self.parts == saved.parts && self.opened.book == saved.opened.book`).
/// Short-circuits cleanly on `Blocked`, `Confirm`, or `Invalid` with zero mutation of `sheets`.
pub(in crate::xlsx) fn prepare_batch(
  source: &[u8],
  previous: &FormulaResults,
  sheets: &mut Vec<myoxus_domain::workbook::SheetIdentity>,
  revision_id: uuid::Uuid,
  commands: Vec<crate::xlsx::WorkbookMutation>,
) -> Result<Option<Candidate>, EditError> {
  use crate::xlsx::{AutoFilterCommand, SheetCommand, StructureCommand, WorkbookMutation};

  if commands.is_empty() || commands.len() > crate::xlsx::MAX_BATCH_COMMANDS {
    return Err(EditError::Invalid);
  }
  if commands
    .iter()
    .any(|cmd| matches!(cmd, WorkbookMutation::Undo | WorkbookMutation::Redo))
  {
    return Err(EditError::Invalid);
  }

  let deadline = calculation::deadline();
  let mut revision = Revision::open(source)?;
  let mut zip = PackageArchive::open(source)?;
  let mut metadata = metadata::Metadata::load(&revision, &mut zip)?;
  validate_sheets(&revision.opened.book, sheets)?;

  let original_parts = revision.parts.clone();
  let mut working_sheets = sheets.clone();
  let mut net_added: BTreeSet<String> = BTreeSet::new();
  let mut dirty: Vec<(usize, CellRef)> = Vec::new();
  let mut force_recalc = false;
  let mut detached_strings = false;
  let mut invalidate_chain = false;
  let mut results = previous.clone();
  let mut warnings = 0usize;

  fn commit_step(
    zip: &mut PackageArchive<'_>,
    revision: &mut Revision<'_>,
    changes: HashMap<String, Vec<u8>>,
    added: Option<&str>,
    deleted: Option<&str>,
    original_parts: &Parts,
    net_added: &mut BTreeSet<String>,
  ) {
    if changes.contains_key(metadata::PATH) && revision.opened.inspection.metadata.is_none() {
      revision.opened.inspection.metadata = Some(metadata::PATH.to_owned());
    }
    zip.commit_changes(changes, added, deleted, original_parts, net_added);
  }

  let flush_calc = |revision: &mut Revision<'_>,
                    zip: &mut PackageArchive<'_>,
                    metadata: &mut metadata::Metadata,
                    dirty: &mut Vec<(usize, CellRef)>,
                    force_recalc: &mut bool,
                    detached_strings: &mut bool,
                    invalidate_chain: &mut bool,
                    results: &mut FormulaResults,
                    warnings: &mut usize,
                    net_added: &mut BTreeSet<String>|
   -> Result<(), EditError> {
    if dirty.is_empty() && !*force_recalc {
      return Ok(());
    }
    let pre_calc = revision.opened.book.clone();
    let mut model = pre_calc.clone();
    let change = if *force_recalc {
      calculation::Change::Explicit
    } else {
      calculation::Change::Cells(dirty)
    };
    let (next_results, next_warnings) = calculation::calculate(&mut model, change, results, deadline)?;
    *results = next_results;
    *warnings = next_warnings;
    let mut changes = HashMap::new();
    encode_model_delta(
      &pre_calc,
      &mut model,
      revision,
      zip,
      metadata,
      None,
      &mut changes,
      detached_strings,
    )?;
    if changes.contains_key(metadata::PATH) && revision.opened.inspection.metadata.is_none() {
      revision.opened.inspection.metadata = Some(metadata::PATH.to_owned());
    }
    if !changes.is_empty() {
      zip.commit_changes(changes, None, None, &original_parts, net_added);
    }
    revision.opened.book = model;
    dirty.clear();
    *force_recalc = false;
    *invalidate_chain = true;
    Ok(())
  };

  for command in commands {
    if std::time::Instant::now() >= deadline {
      return Err(WorkbookError::TimedOut.into());
    }
    match command {
      WorkbookMutation::Edit(edit) => {
        let index = working_sheets
          .iter()
          .position(|s| s.id == edit.target.sheet_id)
          .ok_or(EditError::Invalid)?;
        let before = revision.opened.book.clone();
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
        let target_xml = worksheet(&mut zip, &revision.opened.inspection, index)?;
        let mut model = before.clone();
        let styles = revision.opened.inspection.styles.as_ref().map(|_| &mut model.styles);
        let plan = cells::plan(&before, index, &target_xml, &edit, metadata.dynamic, styles)?;
        if plan.is_empty() {
          continue;
        }
        let dest = model.sheet_mut(index).ok_or(InvalidPackage)?;
        for (pos, next) in plan {
          dirty.push((index, pos));
          dest.set_cell(pos, next);
        }
        let mut changes = HashMap::new();
        encode_model_delta(
          &before,
          &mut model,
          &revision,
          &mut zip,
          &mut metadata,
          Some((index, target_xml)),
          &mut changes,
          &mut detached_strings,
        )?;
        commit_step(
          &mut zip,
          &mut revision,
          changes,
          None,
          None,
          &original_parts,
          &mut net_added,
        );
        revision.opened.book = model;
        invalidate_chain = true;
      }
      WorkbookMutation::Recalculate => {
        force_recalc = true;
        invalidate_chain = true;
      }
      WorkbookMutation::Format { target, change } => {
        if let Some((changes, added)) =
          format::apply_in_place(&mut revision, &mut zip, &working_sheets, target, change)?
        {
          commit_step(
            &mut zip,
            &mut revision,
            changes,
            added,
            None,
            &original_parts,
            &mut net_added,
          );
        }
      }
      WorkbookMutation::PaintFormat { source, target } => {
        if let Some(changes) = format::paint_format_in_place(&mut revision, &mut zip, &working_sheets, source, target)?
        {
          commit_step(
            &mut zip,
            &mut revision,
            changes,
            None,
            None,
            &original_parts,
            &mut net_added,
          );
        }
      }
      WorkbookMutation::Resize {
        sheet_id,
        axis,
        at,
        pixels,
      } => {
        if let Some(changes) =
          structure::resize_in_place(&mut revision, &mut zip, &working_sheets, sheet_id, axis, at, pixels)?
        {
          commit_step(
            &mut zip,
            &mut revision,
            changes,
            None,
            None,
            &original_parts,
            &mut net_added,
          );
        }
      }
      WorkbookMutation::Freeze {
        sheet_id,
        rows,
        columns,
      } => {
        if let Some(changes) =
          sheet_ops::freeze_in_place(&mut revision, &mut zip, &working_sheets, sheet_id, rows, columns)?
        {
          commit_step(
            &mut zip,
            &mut revision,
            changes,
            None,
            None,
            &original_parts,
            &mut net_added,
          );
        }
      }
      WorkbookMutation::Merge { target, mode } => {
        let before_dirty = dirty.len();
        if let Some((changes, added)) = sheet_ops::merge_in_place(
          &mut revision,
          &mut zip,
          &mut metadata,
          &working_sheets,
          target,
          mode,
          &mut dirty,
          &mut detached_strings,
        )? {
          commit_step(
            &mut zip,
            &mut revision,
            changes,
            added,
            None,
            &original_parts,
            &mut net_added,
          );
          if dirty.len() > before_dirty {
            invalidate_chain = true;
          }
        }
      }
      WorkbookMutation::Sort {
        target,
        keys,
        has_header,
        match_case,
        auto_expand,
      } => {
        flush_calc(
          &mut revision,
          &mut zip,
          &mut metadata,
          &mut dirty,
          &mut force_recalc,
          &mut detached_strings,
          &mut invalidate_chain,
          &mut results,
          &mut warnings,
          &mut net_added,
        )?;
        if let Some(changes) = sheet_ops::sort_in_place(
          &mut revision,
          &mut zip,
          &mut metadata,
          &working_sheets,
          target,
          &keys,
          has_header,
          match_case,
          auto_expand,
          &mut dirty,
          &mut detached_strings,
        )? {
          commit_step(
            &mut zip,
            &mut revision,
            changes,
            None,
            None,
            &original_parts,
            &mut net_added,
          );
          invalidate_chain = true;
        }
      }
      WorkbookMutation::AutoFilter(cmd) => {
        if matches!(cmd, AutoFilterCommand::FilterValues { .. }) {
          flush_calc(
            &mut revision,
            &mut zip,
            &mut metadata,
            &mut dirty,
            &mut force_recalc,
            &mut detached_strings,
            &mut invalidate_chain,
            &mut results,
            &mut warnings,
            &mut net_added,
          )?;
        }
        let before_force = force_recalc;
        if let Some(changes) = sheet_ops::autofilter_in_place(
          &mut revision,
          &mut zip,
          &mut metadata,
          &working_sheets,
          cmd,
          &mut force_recalc,
          &mut detached_strings,
        )? {
          commit_step(
            &mut zip,
            &mut revision,
            changes,
            None,
            None,
            &original_parts,
            &mut net_added,
          );
          if force_recalc && !before_force {
            invalidate_chain = true;
          }
        }
      }
      WorkbookMutation::ConditionalFormat(cmd) => {
        if let Some((changes, added)) =
          sheet_ops::conditional_format_in_place(&mut revision, &mut zip, &working_sheets, cmd)?
        {
          commit_step(
            &mut zip,
            &mut revision,
            changes,
            added,
            None,
            &original_parts,
            &mut net_added,
          );
        }
      }
      WorkbookMutation::Replace(cmd) => {
        if let Some(changes) = sheet_ops::replace_in_place(
          &mut revision,
          &mut zip,
          &mut metadata,
          &working_sheets,
          &cmd,
          &mut dirty,
          &mut detached_strings,
        )? {
          commit_step(
            &mut zip,
            &mut revision,
            changes,
            None,
            None,
            &original_parts,
            &mut net_added,
          );
          invalidate_chain = true;
        }
      }
      WorkbookMutation::Structure { change, confirmation } => {
        let had_dirty = !dirty.is_empty();
        if let Some(applied) = structure::apply_in_place(
          &mut revision,
          &mut zip,
          &results,
          &mut working_sheets,
          revision_id,
          change,
          None,
          confirmation.as_deref(),
          deadline,
        )? {
          results = applied.results;
          commit_step(
            &mut zip,
            &mut revision,
            applied.changes,
            applied.added.as_deref(),
            applied.deleted.as_deref(),
            &original_parts,
            &mut net_added,
          );
          if let Some(chain_path) = applied.removed_chain {
            zip.commit_changes(HashMap::new(), None, Some(&chain_path), &original_parts, &mut net_added);
          }
          if had_dirty {
            // Prior dirty indices may have shifted across rows/columns/sheets;
            // force a clean full evaluation on the single final calculation pass.
            dirty.clear();
            force_recalc = true;
          } else {
            dirty.extend(applied.dirty);
          }
          invalidate_chain = true;
        }
      }
      WorkbookMutation::AddSheetWithId { after, id, name } => {
        let had_dirty = !dirty.is_empty();
        if let Some(applied) = structure::apply_in_place(
          &mut revision,
          &mut zip,
          &results,
          &mut working_sheets,
          revision_id,
          StructureCommand::Sheet(SheetCommand::Add { after, name }),
          Some(id),
          None,
          deadline,
        )? {
          results = applied.results;
          commit_step(
            &mut zip,
            &mut revision,
            applied.changes,
            applied.added.as_deref(),
            applied.deleted.as_deref(),
            &original_parts,
            &mut net_added,
          );
          if let Some(chain_path) = applied.removed_chain {
            zip.commit_changes(HashMap::new(), None, Some(&chain_path), &original_parts, &mut net_added);
          }
          if had_dirty {
            dirty.clear();
            force_recalc = true;
          } else {
            dirty.extend(applied.dirty);
          }
          invalidate_chain = true;
        }
      }
      WorkbookMutation::Undo | WorkbookMutation::Redo => return Err(EditError::Invalid),
    }
  }

  flush_calc(
    &mut revision,
    &mut zip,
    &mut metadata,
    &mut dirty,
    &mut force_recalc,
    &mut detached_strings,
    &mut invalidate_chain,
    &mut results,
    &mut warnings,
    &mut net_added,
  )?;

  if detached_strings {
    let strings = revision.opened.inspection.strings.as_ref().ok_or(InvalidPackage)?;
    if let Some(sst) = detach_string(part(&mut zip, strings)?)? {
      let mut sst_changes = HashMap::new();
      sst_changes.insert(strings.clone(), sst);
      zip.commit_changes(sst_changes, None, None, &original_parts, &mut net_added);
    }
  }

  if zip.overlay.is_empty() && zip.deleted.is_empty() && working_sheets == *sheets {
    if results != *previous {
      return Ok(Some(Candidate {
        package: source.to_vec(),
        results,
        warnings,
      }));
    }
    return Ok(None);
  }

  if invalidate_chain {
    if let Some((id, path)) = revision.opened.inspection.chain.take() {
      let mut chain_changes = HashMap::new();
      metadata::remove_relationship(&mut zip, &mut chain_changes, &id, &path)?;
      zip.commit_changes(chain_changes, None, Some(&path), &original_parts, &mut net_added);
    }
  } else {
    revision.opened.inspection.chain = None;
  }

  super::check_candidate(&revision.opened.book)?;
  let added_vec: Vec<String> = net_added.into_iter().collect();
  let deleted_vec: Vec<String> = zip.deleted.into_iter().collect();
  let package = revision.finish_parts(zip.overlay, &added_vec, &deleted_vec)?;
  if std::time::Instant::now() >= deadline {
    return Err(WorkbookError::TimedOut.into());
  }
  *sheets = working_sheets;
  Ok(Some(Candidate {
    package,
    results,
    warnings,
  }))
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

/// Estimate wrapped line count for a string within `chars_per_line` characters.
fn estimate_wrapped_lines(text: &str, chars_per_line: usize) -> usize {
  let limit = chars_per_line.max(1);
  let mut lines = 0usize;
  for para in text.split('\n') {
    if para.is_empty() {
      lines += 1;
      continue;
    }
    let mut para_lines = 1usize;
    let mut line_len = 0usize;
    for word in para.split_whitespace() {
      let word_len = word.chars().count();
      if line_len == 0 {
        if word_len > limit {
          para_lines += (word_len - 1) / limit;
          line_len = ((word_len - 1) % limit) + 1;
        } else {
          line_len = word_len;
        }
      } else if line_len + 1 + word_len <= limit {
        line_len += 1 + word_len;
      } else {
        para_lines += 1;
        if word_len > limit {
          para_lines += (word_len - 1) / limit;
          line_len = ((word_len - 1) % limit) + 1;
        } else {
          line_len = word_len;
        }
      }
    }
    lines += para_lines;
  }
  lines.max(1)
}

/// Row height in typographic points to model px, matching `gridcraft_xlsx::tables::pt_to_px`.
fn pt_to_px(pt: f64) -> f32 {
  if !pt.is_finite() || pt <= 0.0 {
    0.0
  } else {
    (pt.min(409.5) * 4.0 / 3.0) as f32
  }
}

/// Grow auto-sized rows (`!custom && !hidden`) when wrapped text, explicit
/// newlines, or larger fonts (`>= 13pt`) exceed the row's current height.
/// Mirrors `pt_to_px(px_to_pt(px))` onto `model.sheets[sheet_idx].rows` so
/// `Revision::finish_parts` cold-read `f32` equality holds bit-for-bit.
pub(super) fn auto_row_heights(
  model: &mut Workbook,
  sheet_idx: usize,
  rows: &BTreeSet<u32>,
) -> Result<BTreeMap<u32, f64>, EditError> {
  if rows.is_empty() {
    return Ok(BTreeMap::new());
  }
  let mut updates: BTreeMap<u32, (f64, f32)> = BTreeMap::new();
  {
    let sheet = &model.sheets[sheet_idx];
    if sheet.protection.as_ref().is_some_and(|p| !p.format_rows) {
      return Ok(BTreeMap::new());
    }
    // Pre-index merges touching candidate rows once to avoid O(rows * cols * merges).
    let mut merges_by_row: HashMap<u32, Vec<gridcraft_engine::core::RangeRef>> = HashMap::new();
    for m in &sheet.merges {
      for &r in rows.range(m.start.row..=m.end.row) {
        merges_by_row.entry(r).or_default().push(*m);
      }
    }
    for &r in rows {
      if sheet.rows.get(&r).is_some_and(|info| info.custom || info.hidden) {
        continue;
      }
      let current_px = sheet.row_height(r);
      if current_px <= 0.0 {
        continue;
      }
      let row_merges = merges_by_row.get(&r).map(Vec::as_slice).unwrap_or(&[]);
      let mut cols: BTreeSet<u32> = sheet
        .cells
        .row(r, 0, gridcraft_engine::core::MAX_COLS - 1)
        .map(|(col, _)| col)
        .collect();
      for (pos, _) in sheet
        .spill
        .range(CellRef::new(r, 0)..=CellRef::new(r, gridcraft_engine::core::MAX_COLS - 1))
      {
        cols.insert(pos.col);
      }
      let mut needed_px = current_px;
      for col in cols {
        let pos = CellRef::new(r, col);
        let merge = row_merges.iter().find(|m| m.contains(pos));
        if let Some(m) = merge
          && (m.start != pos || m.height() > 1)
        {
          continue;
        }
        let style = model.styles.get(sheet.style_id(pos));
        let font_pt = style.font.size.max(8.0);
        let font_px = font_pt * 96.0 / 72.0;
        let line_height_px = font_px * 1.25;
        let display = gridcraft_engine::display::value_text(model, sheet, pos);
        let lines = if display.is_empty() {
          1
        } else if style.align.wrap {
          let cell_width_px: f32 = if let Some(m) = merge {
            (m.start.col..=m.end.col).map(|c| sheet.col_width(c)).sum()
          } else {
            sheet.col_width(col)
          };
          if cell_width_px <= 0.0 {
            continue;
          }
          let avail_px = (cell_width_px - 10.0 - sheet.filter_button_space(pos)).max(16.0);
          let char_w = (font_px * if style.font.bold { 0.60 } else { 0.55 }).max(4.0);
          let chars_per_line = (avail_px / char_w).floor().max(1.0) as usize;
          estimate_wrapped_lines(&display, chars_per_line)
        } else {
          display.split('\n').count().max(1)
        };
        if lines <= 1 && font_pt < 13.0 {
          continue;
        }
        let cell_px = (lines as f32 * line_height_px + 5.0).ceil().min(546.0);
        if cell_px > needed_px {
          needed_px = cell_px;
        }
      }
      if needed_px > current_px {
        let ht_pt = gridcraft_xlsx::px_to_pt(needed_px);
        let actual_px = pt_to_px(ht_pt);
        if actual_px > current_px && (actual_px - sheet.default_row_height).abs() > 0.5 {
          updates.insert(r, (ht_pt, actual_px));
        }
      }
    }
  }
  let mut xml_heights = BTreeMap::new();
  if !updates.is_empty() {
    let dest = model.sheet_mut(sheet_idx).ok_or(InvalidPackage)?;
    for (r, (ht_pt, actual_px)) in updates {
      dest.rows.entry(r).or_default().size = Some(actual_px);
      xml_heights.insert(r, ht_pt);
    }
  }
  Ok(xml_heights)
}
