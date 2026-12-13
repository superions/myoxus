// SPDX-License-Identifier: AGPL-3.0-or-later
//! Lex incomplete drafts without executing them. Keep offsets in UTF-16 at
//! the UI boundary and use GridCraft's byte spans internally.
use super::*;
use crate::xlsx::Language;
use gridcraft_engine::formula::lexer::{Tok, Token, tokenize_locale};

impl Decoded {
  pub(in crate::xlsx) fn assist(
    &self,
    language: Language,
    target: CellRange,
    text: String,
    caret: u32,
  ) -> AuthResult<Assistance> {
    let (index, sheet, _) = self.sheet(target.sheet_id)?;
    let mut help = Assistance::default();
    let syntax = language.syntax();
    let draft = if target.rows > 0 {
      let start = CellRef::new(target.row, target.column);
      let dest = CellRef::new(target.row + target.rows, target.column);
      let area = RangeRef::new(start, dest);
      let name = syntax.function_name("SUM");
      if sheet.col_width(start.col) <= 0.
        || sheet.row_height(dest.row) <= 0.
        || sheet.spill.contains_key(&dest)
        || sheet
          .cell(dest)
          .is_some_and(|c| c.py.is_some() || c.formula.is_some() || !matches!(c.value, Value::Empty))
        || sheet.merges.iter().any(|m| m.intersects(&area))
        || self.book.name(name, index).is_some()
        || !is_known_function("SUM")
        || !(start.row..dest.row).all(|row| {
          sheet.row_height(row) > 0.
            && matches!(sheet.value(CellRef::new(row,start.col)).scalar(),Value::Number(n) if n.is_finite())
        })
      {
        return Ok(help);
      }
      let end = CellRef::new(dest.row - 1, dest.col);
      let formula = format!("={name}({start}:{end})");
      help.proposal = Some(formula.clone());
      formula
    } else {
      text
    };
    let Some(body) = draft.strip_prefix('=') else {
      return Ok(help);
    };
    let Ok(tokens) = tokenize_locale(body, syntax) else {
      return Ok(help);
    };
    self.references(index, body, &tokens, &mut help);
    let Some(units) = caret.checked_sub(1) else {
      return Ok(help);
    };
    let Ok(prefix) = String::from_utf16(&body.encode_utf16().take(units as usize).collect::<Vec<_>>()) else {
      return Ok(help);
    };
    let Ok(before) = tokenize_locale(&prefix, syntax) else {
      return Ok(help);
    };
    let mut stack = Vec::new();
    let mut last = None;
    for token in &before {
      match &token.tok {
        Tok::Func(name) => stack.push((Some(syntax.canonical_name(name)), 0)),
        Tok::LParen | Tok::LBrace => stack.push((None, 0)),
        Tok::RParen | Tok::RBrace => {
          stack.pop();
        }
        Tok::Comma => {
          if let Some((_, n)) = stack.last_mut() {
            *n += 1;
          }
        }
        Tok::Space | Tok::Eof => continue,
        _ => {}
      }
      last = Some(token);
    }
    if let Some((Some(name), n)) = stack.iter().rev().find(|(name, _)| name.is_some()) {
      help.function = Some(name.to_ascii_uppercase());
      help.argument = *n;
    }
    match last.map(|t| &t.tok) {
      None | Some(Tok::Func(_) | Tok::LParen | Tok::Comma | Tok::Colon) => help.can_pick = true,
      Some(Tok::Op(op)) => help.can_pick = !matches!(*op, "#" | "%"),
      Some(Tok::Word(word)) if !prefix.ends_with(char::is_whitespace) && CellRef::parse(word).is_none() => {
        help.prefix = Some(word.to_owned());
      }
      _ => {}
    }
    Ok(help)
  }

  fn references(&self, index: usize, body: &str, tokens: &[Token], help: &mut Assistance) {
    let mut i = 0;
    while i < tokens.len() && help.references.len() < 16 {
      let first = &tokens[i];
      let sheet = match &first.tok {
        Tok::Sheet(name, last) => {
          i += 1;
          last.is_none().then(|| self.book.sheet_index(name)).flatten()
        }
        _ => Some(index),
      };
      let Some(start) = tokens.get(i) else { break };
      i += 1;
      if !matches!(start.tok, Tok::Word(_) | Tok::Number(_)) {
        continue;
      }
      if matches!(tokens.get(i).map(|t| &t.tok), Some(Tok::Colon))
        && matches!(tokens.get(i + 1).map(|t| &t.tok), Some(Tok::Word(_) | Tok::Number(_)))
      {
        i += 2;
      }
      let end = tokens[i - 1].end;
      let Some(sheet_id) = sheet.and_then(|n| self.sheets.get(n)).map(|s| s.id) else {
        continue;
      };
      let Some(range) = RangeRef::parse(&body[start.start..end]) else {
        continue;
      };
      help.references.push(FormulaReference {
        label: body[first.start..end].to_owned(),
        area: CellRange {
          sheet_id,
          row: range.start.row,
          column: range.start.col,
          rows: range.height(),
          columns: range.width(),
        },
      });
    }
  }
}
