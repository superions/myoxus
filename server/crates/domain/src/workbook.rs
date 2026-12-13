// SPDX-License-Identifier: AGPL-3.0-or-later

//! A sheet keeps its identity across changes of name, position or package-local ID.
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SheetIdentity {
  pub id: Uuid,
  pub file_id: u32,
  pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "origin", rename_all = "snake_case")]
pub enum CalculationState {
  /// The results originate in the uploaded package and have not been verified by Myoxus.
  Imported,
  /// Only records updated by a verified command differ from import provenance.
  Calculated { results: FormulaResults },
}

/// Zero-based rectangle in one XLSX sheet. Validate before allocating,
/// resolving package bytes or enumerating any part of a client selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct CellRange {
  pub sheet_id: Uuid,
  pub row: u32,
  pub column: u32,
  pub rows: u32,
  pub columns: u32,
}

impl CellRange {
  pub const MAX_ROWS: u32 = 1_048_576;
  pub const MAX_COLUMNS: u32 = 16_384;
  pub fn is_valid(self) -> bool {
    self.rows > 0
      && self.columns > 0
      && self.row.checked_add(self.rows).is_some_and(|end| end <= Self::MAX_ROWS)
      && self
        .column
        .checked_add(self.columns)
        .is_some_and(|end| end <= Self::MAX_COLUMNS)
  }

  pub fn fits_viewport(self) -> bool {
    self.is_valid() && self.rows <= 256 && self.columns <= 128 && self.rows * self.columns <= 4096
  }
}

/// Only exceptions to the imported result provenance are stored. A revision
/// pins its own sheet order, so keys remain stable across a cold reopen.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FormulaState {
  Current,
  Pending,
  RequiresExcel,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FormulaResults(std::collections::BTreeMap<u64, FormulaState>);

// JSON object keys become strings when Serde buffers a tagged enum. Pairs
// keep numeric cell addresses intact through JSONB and a cold reopen.
impl Serialize for FormulaResults {
  fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(self.0.iter())
  }
}

impl<'de> Deserialize<'de> for FormulaResults {
  fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
    let entries = Vec::<(u64, FormulaState)>::deserialize(deserializer)?;
    Ok(Self(entries.into_iter().collect()))
  }
}

impl FormulaResults {
  fn key(sheet: usize, row: u32, column: u32) -> u64 {
    ((sheet as u64 * u64::from(CellRange::MAX_ROWS)) + u64::from(row)) * u64::from(CellRange::MAX_COLUMNS)
      + u64::from(column)
  }
  pub fn get(&self, sheet: usize, row: u32, column: u32) -> Option<FormulaState> {
    self.0.get(&Self::key(sheet, row, column)).copied()
  }
  pub fn set(&mut self, sheet: usize, row: u32, column: u32, state: Option<FormulaState>) {
    let key = Self::key(sheet, row, column);
    if let Some(state) = state {
      self.0.insert(key, state);
    } else {
      self.0.remove(&key);
    }
  }
  pub fn has(&self, state: FormulaState) -> bool {
    self.0.values().any(|v| *v == state)
  }
}
