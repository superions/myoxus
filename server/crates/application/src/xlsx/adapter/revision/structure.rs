// SPDX-License-Identifier: AGPL-3.0-or-later

//! A structural command has two verification boundaries. First relocate
//! existing records and compare a cold read to GridCraft's structural model.
//! Only then may the ordinary budgeted calculation pass update cached values.
mod dimensions;
mod lines;
pub(in crate::xlsx::adapter) use dimensions::resize;
pub(super) use dimensions::resize_in_place;
mod package_edit;
mod sheets;
use super::{
  Candidate, EditError, InvalidOutput, InvalidPackage, LimitExceeded, PackageArchive, Revision, archive,
  calculate_and_save, calculation, metadata, validate_sheets,
};
use crate::xlsx::{Block, SheetCommand, StructureCommand, StructureImpact, WorkbookError};
use gridcraft_engine::{
  DocState, Session,
  calc::Key,
  core::{CellError, CellRef, RangeRef},
  formula::{
    self, Expr, SheetSel,
    adjust::{Axis, Edit},
  },
  model::{Visibility, Workbook},
};
use myoxus_domain::workbook::{FormulaResults, LineAction, LineAxis, LineEdit, SheetIdentity};
use sha2::{Digest, Sha256};
use uuid::Uuid;
type Result<T> = std::result::Result<T, EditError>;

struct Shift {
  index: usize,
  lines: LineEdit,
  edit: Edit,
}

impl Shift {
  fn new(lines: LineEdit, sheets: &[SheetIdentity]) -> Result<Self> {
    if !lines.is_valid() || lines.count > 16_384 {
      return Err(EditError::Invalid);
    }
    let index = sheets
      .iter()
      .position(|s| s.id == lines.sheet_id)
      .ok_or(EditError::Invalid)?;
    let LineEdit { at, count, .. } = lines;
    let axis = match lines.axis {
      LineAxis::Rows => Axis::Rows,
      LineAxis::Columns => Axis::Cols,
    };
    let edit = match lines.action {
      LineAction::Insert => Edit::Insert { axis, at, count },
      LineAction::Delete => Edit::Delete { axis, at, count },
    };
    Ok(Self { index, lines, edit })
  }
  fn line(&self, pos: CellRef) -> u32 {
    match self.lines.axis {
      LineAxis::Rows => pos.row,
      LineAxis::Columns => pos.col,
    }
  }
  fn interval(&self, a: u32, b: u32) -> Result<Option<(u32, u32)>> {
    self.lines.interval(a, b).map_err(|_| LimitExceeded.into())
  }
  fn cell(&self, mut pos: CellRef) -> Result<Option<CellRef>> {
    let line = self.line(pos);
    let Some((new, _)) = self.interval(line, line + 1)? else {
      return Ok(None);
    };
    match self.lines.axis {
      LineAxis::Rows => pos.row = new,
      LineAxis::Columns => pos.col = new,
    }
    Ok(Some(pos))
  }
  fn area(&self, mut r: RangeRef) -> Result<Option<RangeRef>> {
    let Some((a, b)) = self.interval(self.line(r.start), self.line(r.end) + 1)? else {
      return Ok(None);
    };
    match self.lines.axis {
      LineAxis::Rows => {
        r.start.row = a;
        r.end.row = b - 1
      }
      LineAxis::Columns => {
        r.start.col = a;
        r.end.col = b - 1
      }
    }
    Ok(Some(r))
  }
  /// A moved reference can still read precisely the same inputs. Do not
  /// invalidate preserved Excel results for a pure address translation.
  fn changes_membership(&self, range: RangeRef) -> bool {
    let a = self.line(range.start);
    let b = self.line(range.end);
    let LineEdit { at, count, action, .. } = self.lines;
    match action {
      LineAction::Insert => a < at && at <= b,
      LineAction::Delete => at <= b && at + count > a,
    }
  }

  fn execute(&self, book: &Workbook) -> Result<Workbook> {
    let sh = &book.sheets[self.index];
    let span = match self.lines.axis {
      LineAxis::Rows => CellRef::new(self.lines.at, 0),
      LineAxis::Columns => CellRef::new(0, self.lines.at),
    };
    let reject = |block| super::cells::blocked(sh, span, block);
    if sh.is_protected() || sh.visibility != Visibility::Visible {
      return Err(reject(Block::Protected));
    }
    if sh.spill_ranges.values().any(|r| self.line(r.end) >= self.lines.at) {
      return Err(reject(Block::Spill));
    }
    if sh.merges.iter().any(|r| {
      self.cell(r.start).is_ok_and(|v| v.is_none()) || !self.area(*r).is_ok_and(|v| v.is_some_and(|r| !r.is_single()))
    }) {
      return Err(reject(Block::Merged));
    }
    for table in &sh.tables {
      let r = table.range;
      let next = self.area(r)?.ok_or_else(|| reject(Block::Unsupported))?;
      if next.width() != r.width()
        || next.height() <= u32::from(table.header_row) + u32::from(table.totals_row)
        || (table.header_row && self.cell(r.start)?.is_none())
        || (table.totals_row && self.cell(r.end)?.is_none())
      {
        return Err(reject(Block::Unsupported));
      }
    }
    let id = match (self.lines.axis, self.lines.action) {
      (LineAxis::Rows, LineAction::Insert) => "home.insertRows",
      (LineAxis::Rows, LineAction::Delete) => "home.deleteRows",
      (LineAxis::Columns, LineAction::Insert) => "home.insertColumns",
      (LineAxis::Columns, LineAction::Delete) => "home.deleteColumns",
    };
    super::super::check_candidate(book)?;
    let mut session = Session::new();
    session.add_document(DocState::for_structure(book.clone()));
    let params = serde_json::json!({"sheet":self.index,"range":span.a1(),"count":self.lines.count});
    session
      .execute_headless(id, params)
      .map_err(|_| reject(Block::Unsupported))?;
    let result = session.doc().map_err(|_| InvalidOutput)?.wb.as_ref().clone();
    super::super::check_candidate(&result)?;
    Ok(result)
  }
}

struct Plan<'a> {
  index: usize,
  action: Action,
  before: &'a Workbook,
  after: &'a Workbook,
  impact: StructureImpact,
  results: FormulaResults,
  dirty: Vec<Key>,
}
enum Action {
  Lines(Shift),
  Tabs(sheets::Tabs),
}

impl StructureImpact {
  fn note(&mut self, sheet: &str, reference: &str) {
    if !self.sheets.iter().any(|s| s == sheet) {
      self.sheets.push(sheet.to_owned());
    }
    if self.references.len() < 32 {
      let text = format!("{}!{reference}", gridcraft_engine::core::quote_sheet(sheet));
      if !self.references.contains(&text) {
        self.references.push(text);
      }
    }
  }
  pub(super) fn include_dependents(&mut self, book: &Workbook, dirty: &std::collections::BTreeSet<Key>) {
    self.affected_results = dirty.len();
    for &(si, at) in dirty {
      self.note(&book.sheets[si].name, &at.a1());
    }
  }
}

impl Plan<'_> {
  fn shift(&self, si: usize) -> Option<&Shift> {
    match &self.action {
      Action::Lines(s) if self.index == si => Some(s),
      _ => None,
    }
  }

  fn destination(&self, si: usize) -> Option<usize> {
    match &self.action {
      Action::Lines(_) => Some(si),
      Action::Tabs(t) => t.dest[si],
    }
  }

  fn note(&mut self, si: usize, reference: &str) {
    self.impact.note(&self.before.sheets[si].name, reference);
  }

  fn unsafe_part(&self) -> EditError {
    super::cells::blocked(&self.before.sheets[self.index], CellRef::new(0, 0), Block::Unsupported)
  }
  fn affected(&mut self, si: usize) {
    let name = &self.before.sheets[si].name;
    if !self.impact.sheets.contains(name) {
      self.impact.sheets.push(name.clone());
    }
  }
  fn target(&self) -> &str {
    &self.before.sheets[self.index].name
  }
  // The engine adjusts sheet references using ASCII case folding.
  // Never leave an equivalent non-ASCII spelling pointing at the old cells.
  fn ambiguous(&self, name: &str) -> bool {
    name.contains('[') || (!name.eq_ignore_ascii_case(self.target()) && formula::same_name(name, self.target()))
  }

  fn project(&mut self, previous: &FormulaResults) -> Result<()> {
    self.affected(self.index);
    let tables_changed =
      self.shift(self.index).is_some() && self.before.sheets[self.index].tables != self.after.sheets[self.index].tables;
    let names_changed = match &self.action {
      Action::Lines(_) => self.before.names != self.after.names,
      Action::Tabs(t) => t.deleted.is_some() && self.before.names != self.after.names,
    };
    for (si, sh) in self.before.sheets.iter().enumerate() {
      let Some(di) = self.destination(si) else {
        self.impact.deleted_cells += sh.cells.len();
        continue;
      };
      for (at, c) in sh.cells.iter() {
        let dest = if let Some(shift) = self.shift(si) {
          shift.cell(at)?
        } else {
          Some(at)
        };
        let Some(next) = dest else {
          self.impact.deleted_cells += 1;
          continue;
        };
        let Some(f) = &c.formula else { continue };
        let expr = f.expr.as_ref().ok_or_else(|| self.unsafe_part())?;
        let new = self.after.sheets[di]
          .cell(next)
          .and_then(|c| c.formula.as_ref())
          .ok_or(InvalidOutput)?;
        let mut opaque = self.unresolved(expr);
        let mut dependent = false;
        expr.walk(&mut |node| match node {
          Expr::Ref(r) => {
            opaque |= matches!(r.sheet, SheetSel::Span(..)) || r.sheet_name().is_some_and(|n| self.ambiguous(n));
            if r
              .sheet_name()
              .map_or(si == self.index, |s| formula::same_name(s, self.target()))
            {
              dependent |= self.shift(self.index).is_some_and(|s| s.changes_membership(r.range()));
            }
          }
          Expr::Call(name, _) => {
            opaque |= name == "INDIRECT";
            dependent |= match self.action {
              Action::Lines(_) => matches!(name.as_str(), "ROW" | "COLUMN" | "CELL" | "OFFSET" | "FORMULATEXT"),
              Action::Tabs(_) => matches!(name.as_str(), "SHEET" | "SHEETS" | "CELL" | "FORMULATEXT"),
            } || (names_changed && self.before.name(name, si).is_some());
          }
          Expr::Name(_) => dependent |= names_changed || tables_changed,
          Expr::Struct(_) => dependent |= tables_changed,
          _ => (),
        });
        if opaque {
          return Err(self.unsafe_part());
        }
        if new != f {
          if super::super::view::preserved_only(f) || f.array.is_some() || f.dynamic {
            return Err(self.unsafe_part());
          }
          let new_expr = new.expr.as_ref().ok_or(InvalidOutput)?;
          self.impact.broken += broken(new_expr).saturating_sub(broken(expr));
          self.impact.formulas += 1;
          self.note(si, &at.a1());
          dependent |= broken(new_expr) > broken(expr);
        }
        if dependent {
          self.dirty.push((di, next))
        }
        self
          .results
          .set(di, next.row, next.col, previous.get(si, at.row, at.col));
      }
    }
    Ok(())
  }
}

fn broken(expr: &Expr) -> usize {
  let mut count = 0;
  expr.walk(&mut |n| count += usize::from(matches!(n, Expr::Error(CellError::Ref))));
  count
}

pub(in crate::xlsx::adapter) fn prepare(
  source: &[u8],
  previous: &FormulaResults,
  sheets: &mut Vec<SheetIdentity>,
  revision_id: Uuid,
  command: StructureCommand,
  confirmation: Option<&str>,
) -> Result<Option<Candidate>> {
  let deadline = calculation::deadline();
  let mut revision = Revision::open(source)?;
  let before = &revision.opened.book;
  validate_sheets(before, sheets)?;
  let mut identities = sheets.clone();
  let mut impact = StructureImpact::default();
  let (index, action, after, destructive) = match &command {
    StructureCommand::Lines(lines) => {
      let shift = Shift::new(*lines, sheets)?;
      if revision
        .opened
        .inspection
        .omit_previews
        .contains(&before.sheets[shift.index].name)
      {
        return Err(InvalidPackage.into());
      }
      let after = shift.execute(before)?;
      for anchor in &mut identities[shift.index].anchors {
        if let Some(area) = anchor.area {
          anchor.area = lines.map(area).map_err(|_| LimitExceeded)?;
          if anchor.area.is_none() {
            impact.deleted_anchors += 1;
          }
        }
      }
      (
        shift.index,
        Action::Lines(shift),
        after,
        lines.action == LineAction::Delete,
      )
    }
    StructureCommand::Sheet(cmd) => {
      let Some((index, tabs, after)) = sheets::execute(cmd, &revision, &mut identities, None)? else {
        return Ok(None);
      };
      let deleting = tabs.deleted.is_some();
      if deleting {
        impact.deleted_anchors = sheets[index].anchors.iter().filter(|a| a.area.is_some()).count();
      }
      (index, Action::Tabs(tabs), after, deleting)
    }
  };
  validate_sheets(&after, &identities)?;
  // Deleting a local scope can retire a name pointing at a different sheet.
  super::super::anchors::reconcile(&after, &mut identities, &mut impact);
  let mut plan = Plan {
    index,
    action,
    before,
    after: &after,
    impact,
    results: FormulaResults::default(),
    dirty: Vec::new(),
  };
  plan.project(previous)?;
  let mut zip = archive(revision.source)?;
  let (changes, _) = plan.rewrite(&revision, &mut zip)?;
  let Plan {
    mut impact,
    results,
    dirty,
    action,
    ..
  } = plan;
  if !destructive && impact.broken != 0 {
    return Err(LimitExceeded.into());
  }
  if changes.is_empty() && *sheets == identities {
    return Ok(None);
  }
  let bytes = if changes.is_empty() {
    source.to_vec()
  } else {
    revision.opened.book = after;
    match action {
      Action::Lines(_) => revision.finish(changes)?,
      Action::Tabs(t) => revision.finish_sheet(changes, t.added.as_deref(), t.deleted.as_deref())?,
    }
  };
  if std::time::Instant::now() >= deadline {
    return Err(WorkbookError::TimedOut.into());
  }
  let mut output = None;
  if !dirty.is_empty() {
    let shifted = Revision::open(&bytes)?;
    let mut zip = archive(&bytes)?;
    let metadata = metadata::Metadata::load(&shifted, &mut zip)?;
    let model = shifted.opened.book.clone();
    output = calculate_and_save(
      shifted,
      zip,
      metadata,
      None,
      model,
      super::Evaluation {
        change: calculation::Change::Structure(&dirty, &mut impact),
        previous: &results,
        deadline,
      },
    )?;
  }
  if destructive {
    let mut hash = Sha256::new();
    hash.update(revision_id.as_bytes());
    hash.update(serde_json::to_vec(sheets).map_err(|_| EditError::Invalid)?);
    hash.update(serde_json::to_vec(&command).map_err(|_| EditError::Invalid)?);
    impact.confirmation = hex::encode(hash.finalize());
    if confirmation != Some(impact.confirmation.as_str()) {
      return Err(EditError::Confirm(Box::new(impact)));
    }
  }
  *sheets = identities;
  Ok(Some(output.unwrap_or(Candidate {
    package: bytes,
    results,
    warnings: 0,
  })))
}

pub(super) struct StructureApplied {
  pub changes: package_edit::Changes,
  pub added: Option<String>,
  pub deleted: Option<String>,
  pub removed_chain: Option<String>,
  pub results: FormulaResults,
  pub dirty: Vec<(usize, CellRef)>,
}

/// Apply one structural command against an already-opened in-memory batch revision,
/// updating `revision.opened.book`, `revision.opened.inspection`, and `sheets` only
/// after all safety and destructive-confirmation checks pass.
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_in_place(
  revision: &mut Revision<'_>,
  zip: &mut PackageArchive<'_>,
  previous: &FormulaResults,
  sheets: &mut Vec<SheetIdentity>,
  revision_id: Uuid,
  command: StructureCommand,
  preassigned_id: Option<Uuid>,
  confirmation: Option<&str>,
  deadline: std::time::Instant,
) -> Result<Option<StructureApplied>> {
  let before = revision.opened.book.clone();
  validate_sheets(&before, sheets)?;
  let mut identities = sheets.clone();
  let mut impact = StructureImpact::default();
  let (index, action, after, destructive) = match &command {
    StructureCommand::Lines(lines) => {
      let shift = Shift::new(*lines, sheets)?;
      if revision
        .opened
        .inspection
        .omit_previews
        .contains(&before.sheets[shift.index].name)
      {
        return Err(InvalidPackage.into());
      }
      let after = shift.execute(&before)?;
      for anchor in &mut identities[shift.index].anchors {
        if let Some(area) = anchor.area {
          anchor.area = lines.map(area).map_err(|_| LimitExceeded)?;
          if anchor.area.is_none() {
            impact.deleted_anchors += 1;
          }
        }
      }
      (
        shift.index,
        Action::Lines(shift),
        after,
        lines.action == LineAction::Delete,
      )
    }
    StructureCommand::Sheet(cmd) => {
      let Some((index, tabs, after)) = sheets::execute(cmd, revision, &mut identities, preassigned_id)? else {
        return Ok(None);
      };
      let deleting = tabs.deleted.is_some();
      if deleting {
        impact.deleted_anchors = sheets[index].anchors.iter().filter(|a| a.area.is_some()).count();
      }
      (index, Action::Tabs(tabs), after, deleting)
    }
  };
  validate_sheets(&after, &identities)?;
  super::super::anchors::reconcile(&after, &mut identities, &mut impact);
  let mut plan = Plan {
    index,
    action,
    before: &before,
    after: &after,
    impact,
    results: FormulaResults::default(),
    dirty: Vec::new(),
  };
  plan.project(previous)?;
  let (changes, removed_chain) = plan.rewrite(revision, zip)?;
  let Plan {
    mut impact,
    results,
    dirty,
    action,
    ..
  } = plan;
  if !destructive && impact.broken != 0 {
    return Err(LimitExceeded.into());
  }
  if changes.is_empty() && *sheets == identities {
    return Ok(None);
  }
  if destructive {
    let mut hash = Sha256::new();
    hash.update(revision_id.as_bytes());
    hash.update(serde_json::to_vec(sheets).map_err(|_| EditError::Invalid)?);
    hash.update(serde_json::to_vec(&command).map_err(|_| EditError::Invalid)?);
    impact.confirmation = hex::encode(hash.finalize());
    if confirmation != Some(impact.confirmation.as_str()) {
      if !dirty.is_empty() {
        let mut probe = after.clone();
        let _ = calculation::calculate(
          &mut probe,
          calculation::Change::Structure(&dirty, &mut impact),
          &results,
          deadline,
        )?;
      }
      return Err(EditError::Confirm(Box::new(impact)));
    }
  }
  let (added, deleted) = match &action {
    Action::Lines(_) => (None, None),
    Action::Tabs(t) => {
      if let StructureCommand::Sheet(cmd) = &command {
        match cmd {
          SheetCommand::Add { name, .. } => {
            let added_path = t.added.clone().ok_or(InvalidOutput)?;
            revision.opened.inspection.sheets.insert(t.position, name.clone());
            revision
              .opened
              .inspection
              .worksheets
              .insert(t.position, added_path.clone());
            revision
              .opened
              .inspection
              .links
              .entry("xl/workbook.xml".to_owned())
              .or_default()
              .insert(
                t.relation.clone(),
                super::super::package::Link {
                  kind: "worksheet".to_owned(),
                  target: Some(added_path),
                },
              );
          }
          SheetCommand::Rename { name, .. } => {
            revision.opened.inspection.sheets[index] = name.clone();
          }
          SheetCommand::Move { .. } => {
            let name = revision.opened.inspection.sheets.remove(index);
            revision.opened.inspection.sheets.insert(t.position, name);
            let path = revision.opened.inspection.worksheets.remove(index);
            revision.opened.inspection.worksheets.insert(t.position, path);
          }
          SheetCommand::Delete { .. } => {
            revision.opened.inspection.sheets.remove(index);
            revision.opened.inspection.worksheets.remove(index);
            if let Some(wb_links) = revision.opened.inspection.links.get_mut("xl/workbook.xml") {
              wb_links.remove(&t.relation);
            }
          }
        }
      }
      (t.added.clone(), t.deleted.clone())
    }
  };
  if removed_chain.is_some() {
    revision.opened.inspection.chain = None;
  }
  revision.opened.book = after;
  *sheets = identities;
  Ok(Some(StructureApplied {
    changes,
    added,
    deleted,
    removed_chain,
    results,
    dirty,
  }))
}
