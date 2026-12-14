// SPDX-License-Identifier: AGPL-3.0-or-later

use myoxus_domain::workbook::CellRange;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum MergeMode {
  MergeCenter,
  Merge,
  Unmerge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct SortKey {
  pub column: u32,
  pub descending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum AutoFilterCommand {
  Toggle {
    target: CellRange,
  },
  FilterValues {
    sheet_id: Uuid,
    column: u32,
    values: Vec<String>,
    include_blanks: bool,
  },
  ClearColumn {
    sheet_id: Uuid,
    column: u32,
  },
  ClearAll {
    sheet_id: Uuid,
  },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum CfHighlightOp {
  Greater,
  Less,
  Equal,
  NotEqual,
  Between,
  ContainsText,
  Duplicate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum CfHighlightPreset {
  Red,
  Yellow,
  Green,
  Blue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum CfColorScalePreset {
  GreenYellowRed,
  RedYellowGreen,
  BlueWhiteRed,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum ConditionalFormatCommand {
  Highlight {
    target: CellRange,
    op: CfHighlightOp,
    value_a: Option<String>,
    value_b: Option<String>,
    preset: CfHighlightPreset,
  },
  ColorScale {
    target: CellRange,
    preset: CfColorScalePreset,
  },
  DataBar {
    target: CellRange,
    color: u32,
  },
  ClearRange {
    target: CellRange,
  },
  ClearSheet {
    sheet_id: Uuid,
  },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReplaceCommand {
  pub sheet_id: Option<Uuid>,
  pub target: Option<CellRange>,
  pub find: String,
  pub replace: String,
  pub match_case: bool,
  pub whole_cell: bool,
  pub replace_all: bool,
  pub language: super::Language,
}

/// Only the requested style property changes. Existing file-specific
/// number formats remain opaque unless the user chooses a new preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum NumberPreset {
  General,
  Number,
  Comma,
  Date,
  Percentage,
  Euro,
  Dollar,
  Pound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum DecimalStep {
  Increase,
  Decrease,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum BorderPreset {
  None,
  All,
  Outside,
  Top,
  Bottom,
  BottomDouble,
  TopAndBottomDouble,
  Left,
  Right,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum StyleChange {
  Number(NumberPreset),
  Decimals(DecimalStep),
  Horizontal(view::Horizontal),
  Vertical(view::Vertical),
  Wrap(bool),
  Bold(bool),
  Italic(bool),
  Underline(bool),
  Strike(bool),
  /// Explicit font family name (`None` restores the workbook default font).
  FontFamily(Option<String>),
  /// Font size in points (`6..=72`).
  FontSize(u16),
  /// Explicit RGB text color `0xRRGGBB` (`None` restores automatic ink).
  Foreground(Option<u32>),
  /// Explicit solid RGB cell fill `0xRRGGBB` (`None` clears fill).
  Background(Option<u32>),
  Border(BorderPreset),
}

use super::view;

/// Explicit kinds keep text beginning with '=' and numbers stored as text literal.
/// Dates are Excel serials in the workbook's own date system.
#[derive(Debug, Clone, serde::Serialize)]
pub enum CellInput {
  Clear,
  Number(f64),
  /// An unambiguous date is resolved only after opening the target calendar.
  Calendar(String),
  Boolean(bool),
  Text(String),
  Formula(String),
  LocalizedFormula(String, super::Language),
}

impl CellInput {
  /// Keep leading zeroes, significant whitespace and long identifiers literal.
  pub(super) fn scalar(text: String) -> Self {
    if text.is_empty() {
      return Self::Clear;
    }
    let digits = text.trim_start_matches(['+', '-']);
    let leading_zero = digits.starts_with('0') && digits.as_bytes().get(1).is_some_and(u8::is_ascii_digit);
    if !leading_zero
      && digits.bytes().filter(u8::is_ascii_digit).count() <= 15
      && let Ok(n) = text.parse::<f64>()
      && n.is_finite()
    {
      return Self::Number(n);
    }
    Self::Text(text)
  }
}

#[derive(Debug, Clone, serde::Serialize)]
pub enum CellCommand {
  Set(CellInput),
  Clear,
  /// Row-major rectangular values. Only copied formulas have a source origin.
  Paste {
    cells: Vec<CellInput>,
    origin: Option<(u32, u32)>,
  },
  /// Repeat a committed source rectangle without reading any intermediate writes.
  Fill {
    source: CellRange,
  },
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct WorkbookEdit {
  pub target: CellRange,
  pub command: CellCommand,
}

#[derive(Debug, thiserror::Error, PartialEq, Clone, Copy)]
pub enum Block {
  #[error("a shared formula or data table spans the selection")]
  Shared,
  #[error("the selection intersects a merged cell")]
  Merged,
  #[error("a legacy or unsupported array occupies the selection")]
  Array,
  #[error("edit the dynamic array at its origin")]
  Spill,
  #[error("the input belongs to a protected region")]
  Protected,
  #[error("the cell contains a rich value")]
  RichValue,
  #[error("the cell has opaque metadata")]
  Metadata,
  #[error("the operation would replace a calculation")]
  Formula,
  #[error("the cell representation cannot be changed safely")]
  Unsupported,
}
