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
}

/// Zero-based rectangle in one XLSX sheet. Validate before allocating,
/// resolving package bytes or enumerating any part of a client selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
