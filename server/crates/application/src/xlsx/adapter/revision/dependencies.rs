// SPDX-License-Identifier: AGPL-3.0-or-later

//! The interactive engine normally refreshes every volatile formula, name
//! and table on any edit. A file revision must preserve unrelated caches.
use gridcraft_engine::{
  calc::{Area, Bounded, Calc, Key, eval::precedents, evaluate_bounded},
  formula::{self, BinOp, Expr, adjust},
  model::Workbook,
};

use super::{EditError, LimitExceeded};
use std::{collections::BTreeSet, time::Instant};

struct Expansion {
  remaining: usize,
  deadline: Instant,
}

/// Only literal reference constructors are independent of future cell values.
/// GridCraft resolves the range operator itself, including the intervening
/// cells in e.g. INDIRECT("B2"):INDIRECT("B6").
fn fixed_reference(node: &Expr) -> bool {
  match node {
    Expr::Ref(_) => true,
    Expr::Call(name, args) if name == "INDIRECT" => matches!(args.as_slice(), [Expr::Text(_)]),
    Expr::Call(name, args) if name == "OFFSET" => {
      matches!(args.first(), Some(Expr::Ref(_))) && args.iter().skip(1).all(|arg| matches!(arg, Expr::Number(_)))
    }
    Expr::Binary(BinOp::Range, l, r) => {
      !matches!(**l, Expr::Binary(..)) && !matches!(**r, Expr::Binary(..)) && fixed_reference(l) && fixed_reference(r)
    }
    _ => false,
  }
}

/// Only bind a node for the lifetime of this command. Any later structural
/// change requires resolving names and table bounds against its own layout.
pub(super) fn bind(calc: &mut Calc, book: &Workbook, deadline: Instant) -> Result<BTreeSet<Key>, EditError> {
  let mut expansion = Expansion {
    remaining: 8 << 20,
    deadline,
  };
  let mut unresolved = BTreeSet::new();
  calc.graph.bind_dynamic(|key| {
    if expansion.remaining == 0 || Instant::now() >= deadline {
      return None;
    }
    let formula = book.sheet(key.0)?.cell(key.1)?.formula.as_ref()?;
    let mut areas = Vec::new();
    if collect(book, key, formula.expr.as_deref()?, &mut areas, &mut expansion, 0).is_none() {
      unresolved.insert(key);
      return None;
    }
    Some(areas)
  });
  if expansion.remaining == 0 || Instant::now() >= deadline {
    return Err(LimitExceeded.into());
  }
  Ok(unresolved)
}

fn collect(
  book: &Workbook,
  key: Key,
  expr: &Expr,
  areas: &mut Vec<Area>,
  expansion: &mut Expansion,
  depth: u8,
) -> Option<()> {
  if depth > 16 {
    return None;
  }
  let (sheet, at) = key;
  let mut result = Some(());
  expr.walk(&mut |node| {
    result = result.and_then(|_| {
      let name = match node {
        Expr::Name(name) => name,
        Expr::Call(name, _) if book.name(name, sheet).is_some() => name,
        Expr::Call(name, _) if matches!(name.as_str(), "INDIRECT" | "OFFSET") => {
          areas.extend(resolve(book, key, node)?);
          return Some(());
        }
        Expr::Binary(BinOp::Range, _, _) => {
          areas.extend(resolve(book, key, node)?);
          return Some(());
        }
        Expr::Call(name, _) if matches!(name.as_str(), "CELL" | "INFO" | "GETPIVOTDATA") => return None,
        Expr::Struct(reference) => {
          let (si, table) = if reference.table.is_empty() {
            (sheet, book.sheet(sheet)?.tables.iter().find(|t| t.range.contains(at))?)
          } else {
            let (si, ti) = book.table(&reference.table)?;
            (si, book.sheet(si)?.tables.get(ti)?)
          };
          areas.push(Area {
            sheet: si,
            range: table.range,
          });
          return Some(());
        }
        _ => return Some(()),
      };
      let (scope, bare) = match name.rsplit_once('!') {
        Some((s, n)) => (book.sheet_index(s)?, n),
        None => (sheet, name.as_str()),
      };
      if let Some(def) = book.name(bare, scope) {
        expansion.remaining = expansion.remaining.saturating_sub(def.formula.len() + 1);
        if expansion.remaining == 0 || Instant::now() >= expansion.deadline {
          return None;
        }
        let si = def.scope.unwrap_or(sheet);
        let mut expr = formula::parse_name(&def.formula).ok()?;
        if adjust::has_relative_refs(&expr) {
          expr = adjust::shift_relative_wrapping(expr, i64::from(at.row), i64::from(at.col));
        }
        let (refs, dynamic) = precedents(book, si, &expr);
        areas.extend(refs);
        if dynamic {
          collect(book, (si, at), &expr, areas, expansion, depth + 1)?;
        }
      } else if let Some((si, ti)) = book.table(bare) {
        areas.push(Area {
          sheet: si,
          range: book.sheet(si)?.tables.get(ti)?.range,
        });
      }
      Some(())
    })
  });
  result
}

fn resolve(book: &Workbook, (sheet, at): Key, node: &Expr) -> Option<Vec<Area>> {
  if !fixed_reference(node) {
    return None;
  }
  match evaluate_bounded(book, sheet, at, &formula::print(node), 128) {
    Bounded::Areas(resolved) => Some(resolved),
    _ => None,
  }
}
