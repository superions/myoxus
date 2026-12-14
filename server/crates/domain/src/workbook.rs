// SPDX-License-Identifier: AGPL-3.0-or-later

//! A sheet keeps its identity across changes of name, position or package-local ID.
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SheetIdentity {
  pub id: Uuid,
  pub file_id: u32,
  /// Rectangles live in the same immutable revision as their sheet. A
  /// deletion keeps a tombstone so a later occupant cannot inherit a link.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub anchors: Vec<RangeAnchor>,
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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

  pub fn contains(self, inner: Self) -> bool {
    self.is_valid()
      && inner.is_valid()
      && inner.sheet_id == self.sheet_id
      && inner.row >= self.row
      && inner.column >= self.column
      && inner.row + inner.rows <= self.row + self.rows
      && inner.column + inner.columns <= self.column + self.columns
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RangeAnchor {
  #[serde(default)]
  pub kind: AnchorKind,
  pub id: Uuid,
  pub area: Option<CellRange>,
}

/// Names are unique within their original scope, not across the workbook.
/// The owning sheet UUID and the allocated anchor UUID are always required.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnchorKind {
  #[default]
  Rectangle,
  Name {
    scope: Option<Uuid>,
    name: String,
  },
  Table {
    file_id: u32,
    name: String,
  },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum LineAxis {
  Rows,
  Columns,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum LineAction {
  Insert,
  Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LineEdit {
  pub sheet_id: Uuid,
  pub axis: LineAxis,
  pub action: LineAction,
  /// Zero-based first line. An insertion takes place before it.
  pub at: u32,
  pub count: u32,
}

impl LineEdit {
  pub fn limit(self) -> u32 {
    match self.axis {
      LineAxis::Rows => CellRange::MAX_ROWS,
      LineAxis::Columns => CellRange::MAX_COLUMNS,
    }
  }

  pub fn is_valid(self) -> bool {
    self.count > 0 && self.at.checked_add(self.count).is_some_and(|end| end <= self.limit())
  }

  /// Map a half-open interval. Only full deletion returns Ok(None).
  /// Never clamp an overflow onto an unrelated cell at the grid edge.
  pub fn interval(self, start: u32, end: u32) -> Result<Option<(u32, u32)>, InvalidSpan> {
    if !self.is_valid() || start >= end || end > self.limit() {
      return Err(InvalidSpan);
    }
    let (a, b) = match self.action {
      LineAction::Insert => (
        if start >= self.at { start + self.count } else { start },
        if end > self.at { end + self.count } else { end },
      ),
      LineAction::Delete => {
        let map = |v: u32| v - v.saturating_sub(self.at).min(self.count);
        (map(start), map(end))
      }
    };
    if b > self.limit() {
      return Err(InvalidSpan);
    }
    Ok((a < b).then_some((a, b)))
  }

  pub fn map(self, mut area: CellRange) -> Result<Option<CellRange>, InvalidSpan> {
    if !area.is_valid() || area.sheet_id != self.sheet_id {
      return Err(InvalidSpan);
    }
    let (first, size) = match self.axis {
      LineAxis::Rows => (&mut area.row, &mut area.rows),
      LineAxis::Columns => (&mut area.column, &mut area.columns),
    };
    let Some((a, b)) = self.interval(*first, *first + *size)? else {
      return Ok(None);
    };
    *first = a;
    *size = b - a;
    Ok(Some(area))
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidSpan;
