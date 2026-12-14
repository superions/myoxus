// SPDX-License-Identifier: AGPL-3.0-or-later

use myoxus_domain::workbook::CellRange;

/// Only the requested style property changes. Existing file-specific
/// number formats remain opaque unless the user chooses a new preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum NumberPreset {
  General,
  Number,
  Date,
  Percentage,
  Euro,
  Dollar,
  Pound,
}

#[derive(Debug, Clone, Copy, serde::Serialize)]
pub enum StyleChange {
  Number(NumberPreset),
  Horizontal(view::Horizontal),
  Bold(bool),
  Italic(bool),
  Underline(bool),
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
