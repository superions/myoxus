// SPDX-License-Identifier: AGPL-3.0-or-later
//! Interface syntax is a property of the request, never of the cached workbook.
//! Keep file formulas and explicitly typed API values in canonical notation.
use gridcraft_engine::{
  calc::is_known_function,
  formula::{self, FormulaLocale},
  model::{Formula, Workbook},
};

use super::view::unsupported_call;
use crate::xlsx::{
  CellInput,
  view::{Cell, CellValue},
};

#[derive(Clone, Copy, Debug, Default, serde::Serialize, PartialEq, Eq)]
pub enum Language {
  #[default]
  En,
  De,
  Fr,
  Es,
}

pub struct Function {
  pub canonical: &'static str,
  pub name: &'static str,
  pub arguments: &'static str,
}

const DE: &[(&str, &str)] = &[
  ("SUM", "SUMME"),
  ("AVERAGE", "MITTELWERT"),
  ("COUNT", "ANZAHL"),
  ("IF", "WENN"),
  ("ROUND", "RUNDEN"),
  ("SUMIF", "SUMMEWENN"),
  ("SUMIFS", "SUMMEWENNS"),
  ("COUNTIF", "ZÄHLENWENN"),
  ("IFERROR", "WENNFEHLER"),
  ("AND", "UND"),
  ("OR", "ODER"),
  ("TODAY", "HEUTE"),
  ("DATE", "DATUM"),
  ("DAY", "TAG"),
  ("MONTH", "MONAT"),
  ("YEAR", "JAHR"),
  ("VLOOKUP", "SVERWEIS"),
  ("PMT", "RMZ"),
  ("TRUE", "WAHR"),
  ("FALSE", "FALSCH"),
];
const FR: &[(&str, &str)] = &[
  ("SUM", "SOMME"),
  ("AVERAGE", "MOYENNE"),
  ("COUNT", "NB"),
  ("IF", "SI"),
  ("ROUND", "ARRONDI"),
  ("SUMIF", "SOMME.SI"),
  ("SUMIFS", "SOMME.SI.ENS"),
  ("COUNTIF", "NB.SI"),
  ("IFERROR", "SIERREUR"),
  ("AND", "ET"),
  ("OR", "OU"),
  ("TODAY", "AUJOURDHUI"),
  ("DATE", "DATE"),
  ("DAY", "JOUR"),
  ("MONTH", "MOIS"),
  ("YEAR", "ANNEE"),
  ("VLOOKUP", "RECHERCHEV"),
  ("PMT", "VPM"),
  ("TRUE", "VRAI"),
  ("FALSE", "FAUX"),
];
const ES: &[(&str, &str)] = &[
  ("SUM", "SUMA"),
  ("AVERAGE", "PROMEDIO"),
  ("COUNT", "CONTAR"),
  ("IF", "SI"),
  ("ROUND", "REDONDEAR"),
  ("SUMIF", "SUMAR.SI"),
  ("SUMIFS", "SUMAR.SI.CONJUNTO"),
  ("COUNTIF", "CONTAR.SI"),
  ("IFERROR", "SI.ERROR"),
  ("AND", "Y"),
  ("OR", "O"),
  ("TODAY", "HOY"),
  ("DATE", "FECHA"),
  ("DAY", "DIA"),
  ("MONTH", "MES"),
  ("YEAR", "AÑO"),
  ("VLOOKUP", "BUSCARV"),
  ("PMT", "PAGO"),
  ("TRUE", "VERDADERO"),
  ("FALSE", "FALSO"),
];

impl Language {
  pub fn from_tag(tag: Option<&str>) -> Self {
    match tag
      .unwrap_or_default()
      .split(['-', '_'])
      .next()
      .unwrap_or_default()
      .to_ascii_lowercase()
      .as_str()
    {
      "de" => Self::De,
      "fr" => Self::Fr,
      "es" => Self::Es,
      _ => Self::En,
    }
  }
  pub(super) fn syntax(self) -> FormulaLocale {
    match self {
      Self::En => FormulaLocale::En,
      Self::De => FormulaLocale::Localized(DE),
      Self::Fr => FormulaLocale::Localized(FR),
      Self::Es => FormulaLocale::Localized(ES),
    }
  }
  fn label(self, choices: [&'static str; 4]) -> &'static str {
    choices[self as usize]
  }
  pub fn separator(self) -> char {
    self.syntax().list_separator()
  }
  /// Deliberately lead with the everyday functions qualified for entry. The
  /// execution registry has the final say, including special forms such as IF.
  pub fn functions(self) -> Vec<Function> {
    let numbers = self.label([
      "number1, [number2], …",
      "Zahl1; [Zahl2]; …",
      "nombre1; [nombre2]; …",
      "número1; [número2]; …",
    ]);
    let date = self.label(["date", "Datum", "date", "fecha"]);
    [
      ("SUM", numbers),
      ("AVERAGE", numbers),
      ("COUNT", numbers),
      ("MIN", numbers),
      ("MAX", numbers),
      (
        "IF",
        self.label([
          "condition, true value, [false value]",
          "Prüfung; Dann-Wert; [Sonst-Wert]",
          "test; valeur si vrai; [valeur si faux]",
          "condición; valor si verdadero; [valor si falso]",
        ]),
      ),
      (
        "ROUND",
        self.label([
          "number, digits",
          "Zahl; Stellen",
          "nombre; décimales",
          "número; decimales",
        ]),
      ),
      (
        "SUMIF",
        self.label([
          "range, criterion, [sum range]",
          "Bereich; Kriterium; [Summe_Bereich]",
          "plage; critère; [somme_plage]",
          "rango; criterio; [rango_suma]",
        ]),
      ),
      (
        "SUMIFS",
        self.label([
          "sum range, range1, criterion1, …",
          "Summe_Bereich; Bereich1; Kriterium1; …",
          "somme_plage; plage1; critère1; …",
          "rango_suma; rango1; criterio1; …",
        ]),
      ),
      (
        "COUNTIF",
        self.label([
          "range, criterion",
          "Bereich; Kriterium",
          "plage; critère",
          "rango; criterio",
        ]),
      ),
      (
        "IFERROR",
        self.label([
          "value, fallback",
          "Wert; Wert bei Fehler",
          "valeur; valeur si erreur",
          "valor; valor si error",
        ]),
      ),
      ("TODAY", ""),
      (
        "DATE",
        self.label([
          "year, month, day",
          "Jahr; Monat; Tag",
          "année; mois; jour",
          "año; mes; día",
        ]),
      ),
      ("DAY", date),
      ("MONTH", date),
      ("YEAR", date),
      ("ABS", self.label(["number", "Zahl", "nombre", "número"])),
    ]
    .into_iter()
    .filter(|(name, _)| is_known_function(name))
    .map(|(canonical, arguments)| Function {
      canonical,
      name: self.syntax().function_name(canonical),
      arguments,
    })
    .collect()
  }
  pub(super) fn print(self, f: &Formula, book: &Workbook, sheet: usize) -> String {
    let known = |n: &str| book.name(n, sheet).is_some();
    if self != Self::En
      && !unsupported_call(f, known)
      && let Some(expr) = f.expr.as_deref()
      && let Ok(text) = formula::print_input(expr, self.syntax(), known)
      && formula::parse_input(&text, self.syntax(), known).as_ref().ok() == Some(expr)
    {
      return text;
    }
    f.text.clone()
  }

  /// Display localization applies to General scalars and GridCraft's standard
  /// numeric/date presets (including decimal-stepped variants) without mutating
  /// canonical OOXML format codes stored in `xl/styles.xml`. Arbitrary user
  /// custom formats, strings, references and cached package bytes remain untouched.
  pub(super) fn present(self, cell: &mut Cell, num_fmt: Option<&str>) {
    let class = classify_num_fmt(num_fmt);
    match &cell.value {
      CellValue::Number(n) => {
        if self != Self::En {
          cell.entry = Some(n.to_string().replace('.', ","));
          match class {
            NumFmtClass::General => {
              cell.display = cell.display.replace('.', ",");
            }
            NumFmtClass::StandardNumeric => {
              let thousands = match self {
                Self::Fr => '\u{202F}',
                Self::De | Self::Es => '.',
                Self::En => ',',
              };
              cell.display = localize_standard_numeric(&cell.display, thousands);
            }
            NumFmtClass::StandardDate => {
              if let Some(formatted) = localize_standard_date(&cell.display, self) {
                cell.display = formatted;
              }
            }
            NumFmtClass::Custom => {}
          }
        }
      }
      CellValue::Boolean(value) => {
        let word = self.syntax().function_name(if *value { "TRUE" } else { "FALSE" });
        cell.entry = Some(word.to_owned());
        if class == NumFmtClass::General {
          cell.display = word.to_owned();
        }
      }
      CellValue::Text(text)
        if text.starts_with(['=', '\'']) || !matches!(self.entry(text.clone()), CellInput::Text(_)) =>
      {
        cell.entry = Some(format!("'{text}"));
      }
      _ => {}
    }
  }

  pub fn entry(self, text: String) -> CellInput {
    if let Some(literal) = text.strip_prefix('\'') {
      return CellInput::Text(literal.to_string());
    }
    if text.starts_with('=') {
      return if self == Self::En {
        CellInput::Formula(text)
      } else {
        CellInput::LocalizedFormula(text, self)
      };
    }
    if text.len() == 10
      && text.bytes().enumerate().all(|(i, b)| match i {
        4 | 7 => b == b'-',
        _ => b.is_ascii_digit(),
      })
    {
      return CellInput::Calendar(text);
    }
    let canonical = self.syntax().canonical_name(&text);
    if canonical.eq_ignore_ascii_case("true") {
      return CellInput::Boolean(true);
    }
    if canonical.eq_ignore_ascii_case("false") {
      return CellInput::Boolean(false);
    }
    if self != Self::En && text.contains(',') && !text.contains('.') {
      if let n @ CellInput::Number(_) = CellInput::scalar(text.replace(',', ".")) {
        return n;
      }
      return CellInput::Text(text);
    }
    CellInput::scalar(text)
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NumFmtClass {
  General,
  StandardNumeric,
  StandardDate,
  Custom,
}

fn classify_num_fmt(num_fmt: Option<&str>) -> NumFmtClass {
  let Some(code) = num_fmt else {
    return NumFmtClass::General;
  };
  if code.eq_ignore_ascii_case("General") {
    return NumFmtClass::General;
  }
  if code == "m/d/yyyy" {
    return NumFmtClass::StandardDate;
  }
  if is_standard_numeric_code(code) {
    return NumFmtClass::StandardNumeric;
  }
  NumFmtClass::Custom
}

fn is_decimal_tail(tail: &str) -> bool {
  tail.is_empty()
    || tail
      .strip_prefix('.')
      .is_some_and(|zeros| (1..=6).contains(&zeros.len()) && zeros.bytes().all(|b| b == b'0'))
}

fn is_standard_numeric_code(code: &str) -> bool {
  code.strip_prefix("#,##0").is_some_and(is_decimal_tail)
    || code.strip_prefix('0').is_some_and(is_decimal_tail)
    || code
      .strip_prefix('0')
      .and_then(|rest| rest.strip_suffix('%'))
      .is_some_and(is_decimal_tail)
    || code
      .strip_prefix("#,##0")
      .and_then(|rest| rest.strip_suffix(r#"" €""#))
      .is_some_and(is_decimal_tail)
    || code.strip_prefix(r##""$"#,##0"##).is_some_and(is_decimal_tail)
    || code.strip_prefix(r##""£"#,##0"##).is_some_and(is_decimal_tail)
}

/// Swap canonical OOXML grouping (`,`) and decimal (`.`) separators in one
/// pass so thousands separators never collide with decimal commas.
fn localize_standard_numeric(display: &str, thousands: char) -> String {
  let mut out = String::with_capacity(display.len() + 4);
  for ch in display.chars() {
    match ch {
      ',' => out.push(thousands),
      '.' => out.push(','),
      other => out.push(other),
    }
  }
  out
}

/// Convert GridCraft's canonical `m/d/yyyy` date display to locale order while
/// preserving overflow markers (`########`) and non-matching text untouched.
fn localize_standard_date(display: &str, language: Language) -> Option<String> {
  if display.starts_with('#') {
    return None;
  }
  let mut parts = display.split('/');
  let month_str = parts.next()?;
  let day_str = parts.next()?;
  let year_str = parts.next()?;
  if parts.next().is_some() {
    return None;
  }
  if !(1..=2).contains(&month_str.len())
    || !(1..=2).contains(&day_str.len())
    || year_str.len() != 4
    || !month_str.bytes().all(|b| b.is_ascii_digit())
    || !day_str.bytes().all(|b| b.is_ascii_digit())
    || !year_str.bytes().all(|b| b.is_ascii_digit())
  {
    return None;
  }
  let month: u8 = month_str.parse().ok()?;
  let day: u8 = day_str.parse().ok()?;
  if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
    return None;
  }
  match language {
    Language::En => None,
    Language::De => Some(format!("{day:02}.{month:02}.{year_str}")),
    Language::Fr | Language::Es => Some(format!("{day:02}/{month:02}/{year_str}")),
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::xlsx::view::ResultOrigin;

  fn numeric_cell(value: f64, display: &str) -> Cell {
    Cell {
      entry: None,
      row: 0,
      column: 0,
      value: CellValue::Number(value),
      display: display.to_owned(),
      style_id: 0,
      has_formula: false,
      result: ResultOrigin::Literal,
      preserved_only: false,
      spill: false,
      conditional: None,
    }
  }

  #[test]
  fn present_localizes_standard_presets_and_decimal_variants_across_locales() {
    let cases = [
      (
        Language::De,
        Some(r##"#,##0.00" €""##),
        1840.0,
        "1,840.00 €",
        "1.840,00 €",
      ),
      (Language::De, Some(r##"#,##0.0" €""##), 1840.0, "1,840.0 €", "1.840,0 €"),
      (Language::De, Some(r##"#,##0" €""##), 1840.0, "1,840 €", "1.840 €"),
      (
        Language::De,
        Some(r##"#,##0.00" €""##),
        -1840.0,
        "-1,840.00 €",
        "-1.840,00 €",
      ),
      (Language::De, Some("0.00%"), 0.85, "85.00%", "85,00%"),
      (Language::De, Some("0%"), 0.85, "85%", "85%"),
      (Language::De, Some("0.0%"), 0.85, "85.0%", "85,0%"),
      (Language::De, Some("0.00"), 12.5, "12.50", "12,50"),
      (Language::De, Some("#,##0.00"), 12345.67, "12,345.67", "12.345,67"),
      (Language::De, Some(r##""$"#,##0.00"##), 1234.5, "$1,234.50", "$1.234,50"),
      (Language::De, Some(r##""£"#,##0.0"##), 1234.5, "£1,234.5", "£1.234,5"),
      (Language::De, Some("General"), 0.7175, "0.7175", "0,7175"),
      (Language::De, None, 0.7175, "0.7175", "0,7175"),
      (
        Language::Fr,
        Some(r##"#,##0.00" €""##),
        1840.0,
        "1,840.00 €",
        "1\u{202F}840,00 €",
      ),
      (
        Language::Fr,
        Some("#,##0.000"),
        12345.678,
        "12,345.678",
        "12\u{202F}345,678",
      ),
      (Language::Es, Some("#,##0.00"), 12345.67, "12,345.67", "12.345,67"),
      (
        Language::En,
        Some(r##"#,##0.00" €""##),
        1840.0,
        "1,840.00 €",
        "1,840.00 €",
      ),
      (Language::En, Some("General"), 0.7175, "0.7175", "0.7175"),
    ];
    for (lang, fmt, val, raw, expected) in cases {
      let mut cell = numeric_cell(val, raw);
      lang.present(&mut cell, fmt);
      assert_eq!(cell.display, expected, "lang={lang:?} fmt={fmt:?} raw={raw}");
    }
  }

  #[test]
  fn present_localizes_standard_date_and_guards_overflow_and_custom_formats() {
    let mut de_date = numeric_cell(46302.0, "10/7/2026");
    Language::De.present(&mut de_date, Some("m/d/yyyy"));
    assert_eq!(de_date.display, "07.10.2026");

    let mut fr_date = numeric_cell(46302.0, "10/7/2026");
    Language::Fr.present(&mut fr_date, Some("m/d/yyyy"));
    assert_eq!(fr_date.display, "07/10/2026");

    let mut es_date = numeric_cell(46302.0, "10/7/2026");
    Language::Es.present(&mut es_date, Some("m/d/yyyy"));
    assert_eq!(es_date.display, "07/10/2026");

    let mut en_date = numeric_cell(46302.0, "10/7/2026");
    Language::En.present(&mut en_date, Some("m/d/yyyy"));
    assert_eq!(en_date.display, "10/7/2026");

    let mut overflow = numeric_cell(-1.0, "########");
    Language::De.present(&mut overflow, Some("m/d/yyyy"));
    assert_eq!(overflow.display, "########");

    for invalid in ["13/7/2026", "1/0/1900", "10/7/26"] {
      let mut bad_date = numeric_cell(0.0, invalid);
      Language::De.present(&mut bad_date, Some("m/d/yyyy"));
      assert_eq!(bad_date.display, invalid);
    }

    let mut custom_num = numeric_cell(1234.5, "1,234.50 kg");
    Language::De.present(&mut custom_num, Some(r##"#,##0.00" kg""##));
    assert_eq!(custom_num.display, "1,234.50 kg");

    let mut custom_multi = numeric_cell(1234.5, "1,234.50");
    Language::De.present(&mut custom_multi, Some("#,##0.00;(#,##0.00)"));
    assert_eq!(custom_multi.display, "1,234.50");

    let mut custom_too_many_decimals = numeric_cell(1.5, "1.5000000");
    Language::De.present(&mut custom_too_many_decimals, Some("0.0000000"));
    assert_eq!(custom_too_many_decimals.display, "1.5000000");
  }
}
