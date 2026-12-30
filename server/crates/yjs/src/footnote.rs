// SPDX-License-Identifier: AGPL-3.0-or-later

use serde::{Deserialize, Serialize};
use yrs::{Any, Map, MapRef, ReadTxn};

/// Native definition placement, independent of its technical Markdown label.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FootnotePlacement {
  #[default]
  Footnote,
  Endnote,
}

/// Display numbering style for endnotes (`decimal` → `[E1]`, `lower-roman` → `[i]`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EndnoteNumberStyle {
  #[default]
  Decimal,
  LowerRoman,
}

/// Existing snapshots without the property mean footnote. Invalid values must
/// remain a diagnosed error rather than silently selecting an output kind.
pub fn read_placement<T: ReadTxn>(block: &MapRef, txn: &T) -> Result<FootnotePlacement, &'static str> {
  match block.get(txn, "prop:placement").or_else(|| block.get(txn, "placement")) {
    None => Ok(FootnotePlacement::Footnote),
    Some(yrs::Out::Any(Any::String(value))) if value.as_ref() == "footnote" => Ok(FootnotePlacement::Footnote),
    Some(yrs::Out::Any(Any::String(value))) if value.as_ref() == "endnote" => Ok(FootnotePlacement::Endnote),
    _ => Err("Invalid native footnote placement"),
  }
}

/// Absence defaults to decimal (`[E1]`). Only `"lower-roman"` selects Roman endnotes (`[i]`).
pub fn read_number_style<T: ReadTxn>(block: &MapRef, txn: &T) -> EndnoteNumberStyle {
  match block
    .get(txn, "prop:numberStyle")
    .or_else(|| block.get(txn, "numberStyle"))
  {
    Some(yrs::Out::Any(Any::String(value))) if value.as_ref() == "lower-roman" => EndnoteNumberStyle::LowerRoman,
    _ => EndnoteNumberStyle::Decimal,
  }
}

/// Format a positive integer as standard lowercase Roman numerals (`i`, `ii`, `iii`, `iv`, ...).
pub fn format_lower_roman(value: u32) -> String {
  if value == 0 || value > 3999 {
    return value.to_string();
  }
  const TABLE: &[(u32, &str)] = &[
    (1000, "m"),
    (900, "cm"),
    (500, "d"),
    (400, "cd"),
    (100, "c"),
    (90, "xc"),
    (50, "l"),
    (40, "xl"),
    (10, "x"),
    (9, "ix"),
    (5, "v"),
    (4, "iv"),
    (1, "i"),
  ];
  let mut n = value;
  let mut out = String::new();
  for &(unit, glyph) in TABLE {
    while n >= unit {
      out.push_str(glyph);
      n -= unit;
    }
  }
  out
}

/// Human-readable number for headings (`1` for footnotes/decimal endnotes, `i` for Roman endnotes).
pub fn format_note_number(placement: FootnotePlacement, number: u32, style: EndnoteNumberStyle) -> String {
  if placement == FootnotePlacement::Endnote && style == EndnoteNumberStyle::LowerRoman {
    format_lower_roman(number)
  } else {
    number.to_string()
  }
}

/// Compact inline marker label (`1` for footnotes, `E1` for decimal endnotes, `i` for Roman endnotes).
pub fn format_inline_marker(placement: FootnotePlacement, number: u32, style: EndnoteNumberStyle) -> String {
  match placement {
    FootnotePlacement::Footnote => number.to_string(),
    FootnotePlacement::Endnote => match style {
      EndnoteNumberStyle::Decimal => format!("E{number}"),
      EndnoteNumberStyle::LowerRoman => format_lower_roman(number),
    },
  }
}
