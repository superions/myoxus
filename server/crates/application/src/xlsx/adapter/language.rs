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

  /// Display localization applies only to General scalars. Authored custom
  /// formats, strings, references and cached package bytes remain untouched.
  pub(super) fn present(self, cell: &mut Cell, general: bool) {
    match &cell.value {
      CellValue::Number(n) => {
        if self != Self::En {
          cell.entry = Some(n.to_string().replace('.', ","));
          if general {
            cell.display = cell.display.replace('.', ",");
          }
        }
      }
      CellValue::Boolean(value) => {
        let word = self.syntax().function_name(if *value { "TRUE" } else { "FALSE" });
        cell.entry = Some(word.to_owned());
        if general {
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
