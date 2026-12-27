// SPDX-License-Identifier: AGPL-3.0-or-later

//! One transient graph for a single command. An imported cache is never
//! evidence that this session has calculated its formula.
use super::super::view::unsupported_call;
use super::{Block, EditError, InvalidOutput, LimitExceeded, cells::blocked, dependencies};
use gridcraft_engine::{
  calc::{Calc, Key, recalc::Budget},
  core::{CellError, Value},
  formula::Expr,
  model::{CalcMode, Formula, Workbook},
};
use myoxus_domain::workbook::{FormulaResults, FormulaState};
use std::{
  collections::BTreeSet,
  time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, EditError>;

/// A named LAMBDA is resolved by the evaluator. A local LET binding
/// should not be classified as an unknown Excel add-in.
fn uncertain(book: &Workbook, si: usize, f: &Formula) -> bool {
  let Some(expr) = f.expr.as_ref() else { return true };
  let mut local = Vec::new();
  let mut external = false;
  expr.walk(&mut |node| {
    if let Expr::Call(name, args) = node
      && name == "LET"
    {
      for pair in args.as_chunks::<2>().0 {
        if let [Expr::Name(n), Expr::Call(lambda, _)] = pair
          && lambda == "LAMBDA"
        {
          local.push(n);
        }
      }
    }
    external |= matches!(node,Expr::Ref(r) if r.sheet_name().is_some_and(|s|s.contains('[')));
  });
  external
    || unsupported_call(f, |name| {
      book.name(name, si).is_some() || local.iter().any(|n| n.eq_ignore_ascii_case(name))
    })
}

fn formulas(book: &Workbook) -> impl Iterator<Item = (Key, &Formula)> {
  book.sheets.iter().enumerate().flat_map(|(si, s)| {
    s.cells
      .iter()
      .filter_map(move |(at, c)| Some(((si, at), c.formula.as_deref()?)))
  })
}

/// Include dependents of spill followers even when an edited origin has
/// just been replaced with a constant and is no longer a graph node.
fn descendants(calc: &Calc, book: &Workbook, seeds: &[Key]) -> BTreeSet<Key> {
  if seeds.is_empty() {
    return BTreeSet::new();
  }
  let areas: Vec<_> = seeds
    .iter()
    .filter_map(|(si, at)| book.sheets[*si].spill_ranges.get(at).map(|r| (*si, *r)))
    .collect();
  calc
    .dirty_closure(book, seeds, &areas)
    .into_iter()
    .chain(seeds.iter().copied())
    .collect()
}

pub(super) enum Change<'a> {
  Explicit,
  Cells(&'a [Key]),
  Structure(&'a [Key], &'a mut crate::xlsx::StructureImpact),
}

pub(super) fn calculate(
  model: &mut Workbook,
  change: Change<'_>,
  previous: &FormulaResults,
  deadline: Instant,
) -> Result<(FormulaResults, usize)> {
  let explicit = matches!(change, Change::Explicit);
  let changed = match &change {
    Change::Explicit => &[] as &[Key],
    Change::Cells(cells) | Change::Structure(cells, _) => *cells,
  };
  let manual = !explicit && model.calc.mode == CalcMode::Manual;
  let mut calc = Calc::new();
  calc.fixed_now = Some(gridcraft_engine::calc::now_serial());
  calc.seed(rand::random());
  calc.budget = Some(Budget::new(deadline, 16_000_000, 250_000));
  super::super::check_candidate(model)?;
  // A 3D reference can add one graph edge per worksheet. Charge that
  // fan-out before constructing the graph, including formula copies.
  let mut nodes = 2_000_000usize;
  for (_, formula) in formulas(model) {
    if let Some(expr) = &formula.expr {
      expr.walk(&mut |node| {
        let cost = match node {
          Expr::Ref(r) if matches!(r.sheet, gridcraft_engine::formula::SheetSel::Span(..)) => model.sheets.len(),
          _ => 1,
        };
        nodes = nodes.saturating_sub(cost);
      });
    }
    if nodes == 0 || Instant::now() >= deadline {
      return Err(LimitExceeded.into());
    }
  }
  calc.rebuild(model);
  let mut unsupported: Vec<_> = dependencies::bind(&mut calc, model, deadline)?.into_iter().collect();
  let mut unknown_dependencies = Vec::new();
  let mut all = Vec::new();
  for (key, f) in formulas(model) {
    all.push(key);
    if uncertain(model, key.0, f) || f.array.is_some() {
      unsupported.push(key);
      if f.expr.is_none() {
        unknown_dependencies.push(key);
      }
    }
  }
  let mut dirty = if explicit {
    all.iter().copied().collect()
  } else {
    descendants(&calc, model, changed)
  };
  dirty.extend(descendants(&calc, model, &unknown_dependencies));
  let mut unverified = descendants(&calc, model, &unsupported);
  for &(si, at) in &unsupported {
    let sh = &model.sheets[si];
    if dirty.contains(&(si, at))
      && sh
        .cell(at)
        .and_then(|c| c.formula.as_ref())
        .is_some_and(|f| f.array.is_some() || f.dynamic)
    {
      return Err(blocked(sh, at, Block::Array));
    }
  }
  if Instant::now() >= deadline {
    return Err(LimitExceeded.into());
  }
  match change {
    Change::Explicit => calc.recalculate(model, all.into_iter().filter(|k| !unverified.contains(k)).collect()),
    Change::Cells(keys) => calc.cells_changed(model, keys),
    // A structural dependency is not a newly entered formula. Manual
    // mode leaves the whole affected closure pending until requested.
    Change::Structure(_, impact) => {
      impact.include_dependents(model, &dirty);
      if !manual {
        calc.recalculate(model, dirty.difference(&unverified).copied().collect());
      }
    }
  }
  let budget = calc.budget.take().ok_or(InvalidOutput)?;
  if budget.exhausted() {
    return Err(LimitExceeded.into());
  }
  dirty.extend(budget.evaluated.iter().copied());
  if !calc.circular.is_empty() && calc.circular.iter().any(|k| dirty.contains(k)) {
    return Err(EditError::Invalid);
  }
  // Excel errors such as #DIV/0!, #N/A and #SPILL! are values. Never
  // confuse a failed engine evaluation with a verified Excel error.
  let mut failed: Vec<_> = budget.unverified.iter().copied().collect();
  for &(si, at) in &budget.evaluated {
    let sh = &model.sheets[si];
    if matches!(
      sh.value(at),
      Value::Error(
        CellError::Name
          | CellError::Calc
          | CellError::GettingData
          | CellError::Busy
          | CellError::Blocked
          | CellError::Python
          | CellError::Timeout
      )
    ) {
      failed.push((si, at));
    }
  }
  let _ = dependencies::bind(&mut calc, model, deadline)?;
  let mut deferred = Vec::new();
  for (key, _) in formulas(model) {
    if !budget.evaluated.contains(&key) && !(manual && dirty.contains(&key)) {
      match previous.get(key.0, key.1.row, key.1.col) {
        Some(FormulaState::RequiresExcel) => failed.push(key),
        Some(FormulaState::Pending) => deferred.push(key),
        // A missing precedent is not the numeric zero. A new total
        // cannot be certified by reading an empty cache as a blank cell.
        None if model.sheets[key.0].value(key.1).is_empty() => failed.push(key),
        _ => (),
      }
    }
    if manual && dirty.contains(&key) && !budget.evaluated.contains(&key) {
      deferred.push(key);
    }
  }
  unverified.extend(descendants(&calc, model, &failed));
  let pending = descendants(&calc, model, &deferred);
  let mut results = previous.clone();
  let mut warnings = 0;
  for (si, at) in dirty {
    let key = (si, at);
    let sh = &model.sheets[si];
    let Some(f) = sh.cell(at).and_then(|c| c.formula.as_deref()) else {
      results.set(si, at.row, at.col, None);
      continue;
    };
    let state = if unverified.contains(&key) {
      warnings += 1;
      FormulaState::RequiresExcel
    } else if pending.contains(&key) || !budget.evaluated.contains(&key) {
      if !manual {
        return Err(InvalidOutput.into());
      }
      FormulaState::Pending
    } else {
      FormulaState::Current
    };
    if state != FormulaState::Current {
      if f.array.is_some() || sh.spill_ranges.contains_key(&at) {
        return Err(blocked(sh, at, Block::Array));
      }
      model
        .sheet_mut(si)
        .and_then(|s| s.cells.get_mut(at))
        .ok_or(InvalidOutput)?
        .value = Value::Empty;
    }
    results.set(si, at.row, at.col, Some(state));
  }
  Ok((results, warnings))
}

pub(super) fn deadline() -> Instant {
  Instant::now() + Duration::from_secs(8)
}
