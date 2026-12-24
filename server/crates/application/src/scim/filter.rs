// SPDX-License-Identifier: AGPL-3.0-or-later
//! RFC 7644 §3.4.2.2 SCIM 2.0 filter parser and evaluator.
//!
//! Supports attribute expressions (`eq`, `ne`, `co`, `sw`, `ew`, `pr`),
//! logical combinators (`and`, `or`, `not`), grouping parentheses, and value-path
//! filters such as `emails[type eq "work"].value eq "alice@example.com"`.

use serde_json::Value;

/// Maximum filter length accepted to bound parser work against DoS inputs.
pub const MAX_SCIM_FILTER_BYTES: usize = 2048;

/// Maximum nesting depth for parenthesized / logical filter expressions.
const MAX_FILTER_DEPTH: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScimFilter {
  And(Box<ScimFilter>, Box<ScimFilter>),
  Or(Box<ScimFilter>, Box<ScimFilter>),
  Not(Box<ScimFilter>),
  Attr {
    path: String,
    op: CompareOp,
    value: Option<FilterLiteral>,
  },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareOp {
  Eq,
  Ne,
  Co,
  Sw,
  Ew,
  Pr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterLiteral {
  Str(String),
  Bool(bool),
  Null,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
  LParen,
  RParen,
  Word(String),
  Str(String),
}

/// Parse an RFC 7644 `filter` query parameter into an AST.
pub fn parse_filter(input: &str) -> Result<ScimFilter, String> {
  if input.len() > MAX_SCIM_FILTER_BYTES {
    return Err("SCIM filter exceeds maximum allowed length".to_string());
  }
  let tokens = tokenize(input)?;
  if tokens.is_empty() {
    return Err("SCIM filter must not be empty".to_string());
  }
  let mut parser = Parser {
    tokens: &tokens,
    pos: 0,
  };
  let expr = parser.parse_or(0)?;
  if parser.pos < parser.tokens.len() {
    return Err(format!(
      "unexpected trailing token in SCIM filter near position {}",
      parser.pos
    ));
  }
  Ok(expr)
}

fn tokenize(input: &str) -> Result<Vec<Token>, String> {
  let mut tokens = Vec::new();
  let chars: Vec<char> = input.chars().collect();
  let mut i = 0;
  while i < chars.len() {
    let ch = chars[i];
    if ch.is_whitespace() {
      i += 1;
      continue;
    }
    if ch == '(' {
      tokens.push(Token::LParen);
      i += 1;
      continue;
    }
    if ch == ')' {
      tokens.push(Token::RParen);
      i += 1;
      continue;
    }
    if ch == '"' {
      i += 1;
      let mut buf = String::new();
      let mut closed = false;
      while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
          i += 1;
          if i >= chars.len() {
            return Err("unterminated escape sequence in SCIM filter string".to_string());
          }
          buf.push(chars[i]);
          i += 1;
          continue;
        }
        if c == '"' {
          closed = true;
          i += 1;
          break;
        }
        buf.push(c);
        i += 1;
      }
      if !closed {
        return Err("unterminated quoted string in SCIM filter".to_string());
      }
      tokens.push(Token::Str(buf));
      continue;
    }
    // Attribute path (possibly containing value filter `[...]`) or operator/keyword.
    let mut word = String::new();
    let mut bracket_depth: usize = 0;
    let mut in_quotes = false;
    while i < chars.len() {
      let c = chars[i];
      if in_quotes {
        word.push(c);
        if c == '\\' && i + 1 < chars.len() {
          i += 1;
          word.push(chars[i]);
        } else if c == '"' {
          in_quotes = false;
        }
        i += 1;
        continue;
      }
      if c == '[' {
        bracket_depth += 1;
        word.push(c);
        i += 1;
        continue;
      }
      if c == ']' {
        if bracket_depth == 0 {
          return Err("unmatched ']' in SCIM filter".to_string());
        }
        bracket_depth -= 1;
        word.push(c);
        i += 1;
        continue;
      }
      if bracket_depth > 0 {
        if c == '"' {
          in_quotes = true;
        }
        word.push(c);
        i += 1;
        continue;
      }
      if c.is_whitespace() || c == '(' || c == ')' {
        break;
      }
      word.push(c);
      i += 1;
    }
    if bracket_depth > 0 || in_quotes {
      return Err("unterminated value-path filter '[...]' in SCIM filter".to_string());
    }
    tokens.push(Token::Word(word));
  }
  Ok(tokens)
}

struct Parser<'a> {
  tokens: &'a [Token],
  pos: usize,
}

impl<'a> Parser<'a> {
  fn peek(&self) -> Option<&'a Token> {
    self.tokens.get(self.pos)
  }

  fn next(&mut self) -> Option<&'a Token> {
    let tok = self.tokens.get(self.pos)?;
    self.pos += 1;
    Some(tok)
  }

  fn parse_or(&mut self, depth: usize) -> Result<ScimFilter, String> {
    if depth > MAX_FILTER_DEPTH {
      return Err("SCIM filter nesting exceeds maximum depth".to_string());
    }
    let mut left = self.parse_and(depth + 1)?;
    while matches!(self.peek(), Some(Token::Word(w)) if w.eq_ignore_ascii_case("or")) {
      self.next();
      let right = self.parse_and(depth + 1)?;
      left = ScimFilter::Or(Box::new(left), Box::new(right));
    }
    Ok(left)
  }

  fn parse_and(&mut self, depth: usize) -> Result<ScimFilter, String> {
    if depth > MAX_FILTER_DEPTH {
      return Err("SCIM filter nesting exceeds maximum depth".to_string());
    }
    let mut left = self.parse_unary(depth + 1)?;
    while matches!(self.peek(), Some(Token::Word(w)) if w.eq_ignore_ascii_case("and")) {
      self.next();
      let right = self.parse_unary(depth + 1)?;
      left = ScimFilter::And(Box::new(left), Box::new(right));
    }
    Ok(left)
  }

  fn parse_unary(&mut self, depth: usize) -> Result<ScimFilter, String> {
    if depth > MAX_FILTER_DEPTH {
      return Err("SCIM filter nesting exceeds maximum depth".to_string());
    }
    if matches!(self.peek(), Some(Token::Word(w)) if w.eq_ignore_ascii_case("not")) {
      self.next();
      let inner = self.parse_unary(depth + 1)?;
      return Ok(ScimFilter::Not(Box::new(inner)));
    }
    if matches!(self.peek(), Some(Token::LParen)) {
      self.next();
      let inner = self.parse_or(depth + 1)?;
      match self.next() {
        Some(Token::RParen) => Ok(inner),
        _ => Err("missing closing ')' in SCIM filter".to_string()),
      }
    } else {
      self.parse_attr_expr()
    }
  }

  fn parse_attr_expr(&mut self) -> Result<ScimFilter, String> {
    let path = match self.next() {
      Some(Token::Word(w)) => w.clone(),
      _ => return Err("expected attribute name in SCIM filter".to_string()),
    };
    let op_word = match self.next() {
      Some(Token::Word(w)) => w.to_ascii_lowercase(),
      _ => return Err(format!("expected comparison operator after '{path}'")),
    };
    let op = match op_word.as_str() {
      "eq" => CompareOp::Eq,
      "ne" => CompareOp::Ne,
      "co" => CompareOp::Co,
      "sw" => CompareOp::Sw,
      "ew" => CompareOp::Ew,
      "pr" => CompareOp::Pr,
      other => return Err(format!("unsupported SCIM filter operator '{other}'")),
    };
    if op == CompareOp::Pr {
      return Ok(ScimFilter::Attr { path, op, value: None });
    }
    let value = match self.next() {
      Some(Token::Str(s)) => FilterLiteral::Str(s.clone()),
      Some(Token::Word(w)) if w.eq_ignore_ascii_case("true") => FilterLiteral::Bool(true),
      Some(Token::Word(w)) if w.eq_ignore_ascii_case("false") => FilterLiteral::Bool(false),
      Some(Token::Word(w)) if w.eq_ignore_ascii_case("null") => FilterLiteral::Null,
      Some(Token::Word(w)) => FilterLiteral::Str(w.clone()),
      _ => return Err(format!("expected literal value for '{path} {op_word}'")),
    };
    Ok(ScimFilter::Attr {
      path,
      op,
      value: Some(value),
    })
  }
}

/// Evaluate a parsed RFC 7644 filter against a serialized SCIM JSON resource.
pub fn evaluate_filter(filter: &ScimFilter, resource: &Value) -> bool {
  match filter {
    ScimFilter::And(a, b) => evaluate_filter(a, resource) && evaluate_filter(b, resource),
    ScimFilter::Or(a, b) => evaluate_filter(a, resource) || evaluate_filter(b, resource),
    ScimFilter::Not(inner) => !evaluate_filter(inner, resource),
    ScimFilter::Attr { path, op, value } => {
      let candidates = resolve_attribute_values(resource, path);
      match op {
        CompareOp::Pr => candidates.iter().any(|v| match v {
          Value::Null => false,
          Value::String(s) => !s.is_empty(),
          Value::Array(arr) => !arr.is_empty(),
          _ => true,
        }),
        _ => {
          let Some(lit) = value else {
            return false;
          };
          candidates.iter().any(|candidate| compare_value(candidate, *op, lit))
        }
      }
    }
  }
}

/// Resolve dotted SCIM attribute paths (case-insensitive attribute matching,
/// supporting multi-valued arrays and optional `[subfilter]` selectors).
fn resolve_attribute_values<'a>(root: &'a Value, path: &str) -> Vec<&'a Value> {
  // Strip optional schema URN prefix (e.g. `urn:ietf:params:scim:schemas:core:2.0:User:userName`).
  let normalized = match path.rfind(':') {
    Some(idx) if path[..idx].contains("urn:") => &path[idx + 1..],
    _ => path,
  };
  let mut current = vec![root];
  for segment in split_path_segments(normalized) {
    let mut next = Vec::new();
    let (attr_name, sub_filter) = parse_segment_filter(segment);
    for node in current {
      let Some(obj) = node.as_object() else {
        continue;
      };
      let found = obj
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(attr_name))
        .map(|(_, v)| v);
      let Some(val) = found else {
        continue;
      };
      if let Some(arr) = val.as_array() {
        for elem in arr {
          if let Some(ref sf) = sub_filter {
            if evaluate_filter(sf, elem) {
              next.push(elem);
            }
          } else {
            next.push(elem);
          }
        }
      } else if let Some(ref sf) = sub_filter {
        if evaluate_filter(sf, val) {
          next.push(val);
        }
      } else {
        next.push(val);
      }
    }
    current = next;
  }
  current
}

fn split_path_segments(path: &str) -> Vec<&str> {
  let mut segments = Vec::new();
  let mut start = 0;
  let mut bracket_depth: usize = 0;
  let mut in_quotes = false;
  for (idx, ch) in path.char_indices() {
    if ch == '"' {
      in_quotes = !in_quotes;
    } else if !in_quotes {
      if ch == '[' {
        bracket_depth += 1;
      } else if ch == ']' {
        bracket_depth = bracket_depth.saturating_sub(1);
      } else if ch == '.' && bracket_depth == 0 {
        segments.push(&path[start..idx]);
        start = idx + 1;
      }
    }
  }
  if start <= path.len() {
    segments.push(&path[start..]);
  }
  segments
}

fn parse_segment_filter(segment: &str) -> (&str, Option<ScimFilter>) {
  let Some(open) = segment.find('[') else {
    return (segment, None);
  };
  let Some(close) = segment.rfind(']') else {
    return (segment, None);
  };
  let attr = &segment[..open];
  let expr = &segment[open + 1..close];
  (attr, parse_filter(expr).ok())
}

fn compare_value(candidate: &Value, op: CompareOp, literal: &FilterLiteral) -> bool {
  match (candidate, literal) {
    (Value::String(s), FilterLiteral::Str(target)) => {
      let lhs = s.to_lowercase();
      let rhs = target.to_lowercase();
      match op {
        CompareOp::Eq => lhs == rhs,
        CompareOp::Ne => lhs != rhs,
        CompareOp::Co => lhs.contains(&rhs),
        CompareOp::Sw => lhs.starts_with(&rhs),
        CompareOp::Ew => lhs.ends_with(&rhs),
        CompareOp::Pr => !s.is_empty(),
      }
    }
    (Value::Bool(b), FilterLiteral::Bool(target)) => match op {
      CompareOp::Eq => b == target,
      CompareOp::Ne => b != target,
      _ => false,
    },
    (Value::Null, FilterLiteral::Null) => matches!(op, CompareOp::Eq),
    (_, FilterLiteral::Null) => matches!(op, CompareOp::Ne),
    _ => false,
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn evaluates_rfc7644_filters_for_users_and_groups() {
    let user = json!({
      "id": "11111111-1111-1111-1111-111111111111",
      "userName": "Alice@Example.COM",
      "externalId": "ext-alice-1",
      "displayName": "Alice Example",
      "active": true,
      "emails": [
        { "value": "alice@example.com", "type": "work", "primary": true }
      ]
    });

    assert!(evaluate_filter(
      &parse_filter(r#"userName eq "alice@example.com""#).unwrap(),
      &user
    ));
    assert!(evaluate_filter(
      &parse_filter(r#"externalId sw "ext-""#).unwrap(),
      &user
    ));
    assert!(evaluate_filter(
      &parse_filter(r#"displayName co "Exam" and active eq true"#).unwrap(),
      &user
    ));
    assert!(!evaluate_filter(&parse_filter(r#"active eq false"#).unwrap(), &user));
    assert!(evaluate_filter(
      &parse_filter(r#"emails[type eq "work"].value eq "ALICE@example.com""#).unwrap(),
      &user
    ));
    assert!(evaluate_filter(&parse_filter(r#"externalId pr"#).unwrap(), &user));
    assert!(evaluate_filter(
      &parse_filter(r#"not (displayName eq "Bob") and (userName ew ".com")"#).unwrap(),
      &user
    ));
  }

  #[test]
  fn rejects_invalid_or_overlong_filters() {
    assert!(parse_filter("").is_err());
    assert!(parse_filter("userName invalidop \"a\"").is_err());
    assert!(parse_filter(&"a".repeat(MAX_SCIM_FILTER_BYTES + 1)).is_err());
  }
}
