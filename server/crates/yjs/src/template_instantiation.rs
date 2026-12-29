// SPDX-License-Identifier: AGPL-3.0-or-later
//! Native document template inspection and bounded variable instantiation.

use std::collections::{BTreeSet, HashMap};

use tracing::{instrument, warn};
use uuid::Uuid;
use yrs::types::text::YChange;
use yrs::types::{AsPrelim, Attrs};
use yrs::updates::decoder::Decode;
use yrs::{Any, Array, Doc, GetString, Map, ReadTxn, StateVector, Text, Transact, Update};

use super::document_mutation::DocumentTextRangeUnit;
use super::legacy_database::block_string;
use super::native_template_references::inspect_native_template_references;
use super::references::resolve_flavour;
use super::{document_field, native_template_references, native_template_repeat, native_text_protection};

/// Declarative namespace of optional template context variables that resolve to
/// empty string `""` when instantiated outside an explicit assistant context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OptionalTemplateVariableNamespace {
  pub namespace: &'static str,
  pub variables: &'static [&'static str],
}

/// Canonical table-driven optional context variable registry shared by Yjs
/// inspection/instantiation and `DocumentTemplateService`. Future assistant
/// namespaces (`decision.*`, `review.*`, etc.) only append an entry here.
pub const OPTIONAL_TEMPLATE_VARIABLE_NAMESPACES: &[OptionalTemplateVariableNamespace] = &[
  OptionalTemplateVariableNamespace {
    namespace: "project",
    variables: &[
      "project.title",
      "project.goal",
      "project.scope",
      "project.start_date",
      "project.end_date",
      "project.people",
    ],
  },
  OptionalTemplateVariableNamespace {
    namespace: "preparation",
    variables: &[
      "preparation.title",
      "preparation.date",
      "preparation.people",
      "preparation.notes",
    ],
  },
  OptionalTemplateVariableNamespace {
    namespace: "meeting",
    variables: &[
      "meeting.title",
      "meeting.date",
      "meeting.date_long",
      "meeting.weekday",
      "meeting.start_time",
      "meeting.end_time",
      "meeting.time_range",
      "meeting.duration",
      "meeting.location",
      "meeting.organizer.name",
      "meeting.organizer.email",
      "meeting.participants",
      "meeting.notes",
    ],
  },
];

/// Iterate over every declared optional context variable name in table order.
pub fn optional_template_variable_names() -> impl Iterator<Item = &'static str> {
  OPTIONAL_TEMPLATE_VARIABLE_NAMESPACES
    .iter()
    .flat_map(|entry| entry.variables.iter().copied())
}

/// Return `true` when `name` is a declared optional assistant context variable.
pub fn is_optional_template_variable(name: &str) -> bool {
  OPTIONAL_TEMPLATE_VARIABLE_NAMESPACES
    .iter()
    .any(|entry| entry.variables.contains(&name))
}

/// Format a `meeting.participants` record collection as a readable scalar
/// summary (`"Name 1, Name 2"`) when referenced as `{{meeting.participants}}`.
pub(crate) fn format_records_scalar_summary(records: &[HashMap<String, String>]) -> String {
  records
    .iter()
    .filter_map(|record| {
      record
        .get("name")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .or_else(|| record.get("email").map(|s| s.trim()).filter(|s| !s.is_empty()))
    })
    .collect::<Vec<_>>()
    .join(", ")
}

/// One bounded value supplied while instantiating a native document template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeTemplateVariable {
  String(String),
  StringList(Vec<String>),
  Records(Vec<HashMap<String, String>>),
}

/// Result of replacing template variables directly in canonical Yjs content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeTemplateInstantiation {
  pub snapshot: Vec<u8>,
  pub unresolved_variables: Vec<String>,
}

/// One occurrence in native source content. Offsets use editor/YText UTF-16 units.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeTemplateDiagnostic {
  pub block_id: String,
  pub kind: String,
  pub row_id: Option<String>,
  pub column_id: Option<String>,
  pub start: usize,
  pub length: usize,
  pub name: Option<String>,
  /// `variable`, `invalid-syntax`, or `repeat-invalid`; capabilities belong to the caller.
  pub reason: String,
}

/// Coordinates belong to the native text owner, not formatted display output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeTemplateFieldInspection {
  pub block_id: String,
  pub property: String,
  pub start: u32,
  pub length: u32,
  pub range_unit: DocumentTextRangeUnit,
  pub field: document_field::DocumentField,
  pub captured: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeTemplateInspection {
  /// Inventory only; diagnostics retain the actual occurrence and syntax evidence.
  pub required_variables: Vec<String>,
  pub diagnostics: Vec<NativeTemplateDiagnostic>,
  /// Structural field data, separate from legacy caller-supplied answers.
  /// Application owns calendar/option validation; no metadata is resolved here.
  pub native_fields: Vec<NativeTemplateFieldInspection>,
}

/// Inspect the captured source without substitution, expansion or persistence.
#[instrument(skip_all)]
pub fn inspect_native_template(document_update: &[u8]) -> Result<NativeTemplateInspection, String> {
  native_template_references::inspect_native_template_references(document_update)?;
  let mut native_fields: Vec<NativeTemplateFieldInspection> = Vec::new();
  for occurrence in document_field::content::inspect(document_update).map_err(str::to_owned)? {
    if let Some(previous) = native_fields.last_mut()
      && previous.captured
      && occurrence.run.captured
      && previous.block_id == occurrence.block_id
      && previous.property == occurrence.property
      && previous.field == occurrence.run.descriptor
      && previous.start + previous.length == occurrence.start
    {
      previous.length += occurrence.length;
      continue;
    }
    native_fields.push(NativeTemplateFieldInspection {
      block_id: occurrence.block_id,
      property: occurrence.property,
      start: occurrence.start,
      length: occurrence.length,
      range_unit: DocumentTextRangeUnit::Utf8Bytes,
      field: occurrence.run.descriptor,
      captured: occurrence.run.captured,
    });
  }
  let doc = Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    txn
      .apply_update(Update::decode_v1(document_update).map_err(|_| "invalid native template snapshot")?)
      .map_err(|_| "invalid native template snapshot")?;
  }
  let mut required = BTreeSet::new();
  let (scoped, mut diagnostics) = native_template_repeat::inspect(&doc, &blocks, &mut required);
  let txn = doc.transact();
  for (block_id, value) in blocks.iter(&txn) {
    let yrs::Out::YMap(block) = value else {
      continue;
    };
    for (property, value) in block.iter(&txn) {
      let yrs::Out::YText(text) = value else {
        continue;
      };
      let cell = property
        .strip_prefix("prop:cells.")
        .and_then(|key| key.strip_suffix(".text"))
        .and_then(|key| key.split_once(':'));
      let kind = if matches!(property, "prop:title" | "title") {
        "title"
      } else if cell.is_some() {
        "cell"
      } else if matches!(property, "prop:text" | "text") {
        "text"
      } else {
        continue;
      };
      let chunks = text
        .diff(&txn, YChange::identity)
        .into_iter()
        .filter_map(|chunk| {
          let yrs::Out::Any(Any::String(value)) = chunk.insert else {
            return None;
          };
          Some((
            value.to_string(),
            chunk.attributes.map(|attrs| *attrs).unwrap_or_default(),
          ))
        })
        .collect::<Vec<_>>();
      let discoverable = native_template_discovery_text(&chunks);
      let text = text.get_string(&txn);
      for (start, end, name, valid) in native_template_tokens(&discoverable) {
        // Keep the deployed caller-variable inventory separate from authoring
        // diagnostics. Unsupported native blocks retain literal text.
        let flavour = block_string(&block, &txn, "flavour")
          .map(|v| resolve_flavour(&v).to_owned())
          .unwrap_or_default();
        let substituted = matches!(
          (flavour.as_str(), kind),
          ("myoxus:page" | "myoxus:callout", "title")
            | ("myoxus:paragraph" | "myoxus:list" | "myoxus:callout", "text")
            | ("myoxus:table", "cell")
        );
        if valid && substituted && !native_template_repeat::is_any_repeat_alias_token(name) {
          required.insert(name.to_string());
        }
        let valid = valid
          && name
            .split('.')
            .all(|part| part.chars().next().is_some_and(|c| c.is_ascii_alphabetic()))
          && !text[..start].ends_with('{')
          && !text[end..].starts_with('}');
        let scoped_key = if property == "text" { "prop:text" } else { property };
        let unit_spec = scoped.get(&(block_id.to_string(), scoped_key.to_string())).copied();
        let repeat_invalid = native_template_repeat::token_violates_repeat_scope(name, unit_spec);
        diagnostics.push(NativeTemplateDiagnostic {
          block_id: block_id.to_string(),
          kind: kind.into(),
          row_id: cell.map(|(row, _)| row.to_string()),
          column_id: cell.map(|(_, column)| column.to_string()),
          start: text[..start].encode_utf16().count(),
          length: text[start..end].encode_utf16().count(),
          name: valid.then(|| name.to_string()),
          reason: if !valid {
            "invalid-syntax"
          } else if repeat_invalid {
            "repeat-invalid"
          } else {
            "variable"
          }
          .into(),
        });
      }
    }
  }
  diagnostics.sort_by(|a, b| {
    (&a.block_id, &a.kind, &a.row_id, &a.column_id, a.start, &a.reason).cmp(&(
      &b.block_id,
      &b.kind,
      &b.row_id,
      &b.column_id,
      b.start,
      &b.reason,
    ))
  });
  Ok(NativeTemplateInspection {
    native_fields,
    required_variables: required.into_iter().collect(),
    diagnostics,
  })
}

/// Replace bounded template variables in the native page title, paragraph
/// text, list text, callout title/body text and native flat-table cells without
/// converting through Markdown.
///
/// Rewriting the complete YText value is intentional: every unchanged chunk
/// is reinserted with its original attributes, which preserves inline document
/// references and formatting. String-list values are accepted only for a list
/// block whose complete text is the corresponding placeholder and expand into
/// sibling native list blocks in the existing parent collection.
#[instrument(skip(document_update, variables))]
pub fn instantiate_native_template(
  document_update: &[u8],
  variables: &HashMap<String, NativeTemplateVariable>,
) -> Result<NativeTemplateInstantiation, String> {
  inspect_native_template_references(document_update)?;
  let initialized = document_field::content::map(document_update, |run| {
    if run.captured {
      Ok(run.clone())
    } else {
      run.with_descriptor(run.descriptor.initialize_for_template())
    }
  })
  .map_err(str::to_owned)?;
  let document_update = initialized.state.as_slice();
  let doc = Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    let update =
      Update::decode_v1(document_update).map_err(|error| format!("native template decode failed: {error}"))?;
    txn
      .apply_update(update)
      .map_err(|error| format!("native template apply failed: {error}"))?;
  }

  native_text_protection::freeze(&doc, &blocks)?;
  let mut unresolved = BTreeSet::new();
  let handled = native_template_repeat::expand(&doc, &blocks, variables, &mut unresolved)?;
  let block_maps = {
    let txn = doc.transact();
    blocks
      .iter(&txn)
      .filter_map(|(block_id, value)| match value {
        yrs::Out::YMap(block) => Some((block_id.to_string(), block)),
        _ => None,
      })
      .collect::<Vec<_>>()
  };
  let parents = {
    let txn = doc.transact();
    let mut parents = HashMap::new();
    for (_, block) in &block_maps {
      let Some(yrs::Out::YArray(children)) = block.get(&txn, "sys:children") else {
        continue;
      };
      for (index, child) in children.iter(&txn).enumerate() {
        if let yrs::Out::Any(Any::String(child_id)) = child {
          parents.insert(child_id.to_string(), (children.clone(), index as u32));
        }
      }
    }
    parents
  };
  let mut txn = doc.transact_mut();
  let mut rewrites = Vec::new();
  let mut list_expansions = Vec::new();
  for (block_id, block) in block_maps {
    let flavour = block_string(&block, &txn, "flavour")
      .map(|value| resolve_flavour(&value).to_string())
      .unwrap_or_default();
    let texts = if flavour == "myoxus:table" {
      // Active native cells are flattened YText properties. Reuse the same
      // marked-text substitution as paragraphs; do not rebuild table geometry.
      block
        .iter(&txn)
        .filter_map(|(key, value)| {
          if key.starts_with("prop:cells.")
            && key.ends_with(".text")
            && let yrs::Out::YText(text) = value
          {
            return Some((key.to_string(), text));
          }
          None
        })
        .collect::<Vec<_>>()
    } else {
      let properties: &[(&str, &str)] = match flavour.as_str() {
        "myoxus:page" => &[("prop:title", "title")],
        "myoxus:paragraph" | "myoxus:list" => &[("prop:text", "text")],
        "myoxus:callout" => &[("prop:text", "text"), ("prop:title", "title")],
        _ => continue,
      };
      let found = properties
        .iter()
        .filter_map(|(primary, fallback)| {
          let text = match block.get(&txn, primary) {
            Some(yrs::Out::YText(text)) => Some(text),
            _ => match block.get(&txn, fallback) {
              Some(yrs::Out::YText(text)) => Some(text),
              _ => None,
            },
          }?;
          // Always return the canonical `prop:*` key so `handled` lookup matches
          // `native_template_repeat` for legacy unprefixed `text` blocks too.
          Some(((*primary).to_string(), text))
        })
        .collect::<Vec<_>>();
      if found.is_empty() {
        continue;
      }
      found
    };
    for (property, text) in texts {
      if handled.contains(&(block_id.clone(), property)) {
        continue;
      }
      let chunks = text
        .diff(&txn, YChange::identity)
        .into_iter()
        .map(|chunk| {
          let yrs::Out::Any(Any::String(value)) = chunk.insert else {
            return Err("native template text contains an unsupported embedded value".to_string());
          };
          Ok((
            value.to_string(),
            chunk.attributes.map(|attrs| *attrs).unwrap_or_default(),
          ))
        })
        .collect::<Result<Vec<_>, String>>()?;
      if flavour == "myoxus:list"
        && let Some(values) = exact_native_template_list_values(&chunks, variables)
        && values.len() > 1
      {
        let has_children = block
          .get(&txn, "sys:children")
          .and_then(|value| match value {
            yrs::Out::YArray(children) => Some(children.len(&txn) > 0),
            _ => None,
          })
          .unwrap_or(false);
        if has_children {
          return Err("string-list variables cannot expand a list item with nested children".to_string());
        }
        let (parent, _) = parents
          .get(&block_id)
          .cloned()
          .ok_or_else(|| "string-list variable list parent is missing".to_string())?;
        list_expansions.push((block_id.clone(), block.clone(), parent, values));
      }
      let rewritten = rewrite_native_template_chunks(&chunks, &flavour, variables, &mut unresolved, None)?;
      if rewritten != chunks {
        rewrites.push((text, rewritten));
      }
    }
  }

  for (text, chunks) in rewrites {
    let length = text.len(&txn);
    if length > 0 {
      text.remove_range(&mut txn, 0, length);
    }
    for (value, attrs) in chunks {
      if value.is_empty() {
        continue;
      }
      let offset = text.len(&txn);
      text.insert_with_attributes(&mut txn, offset, &value, attrs);
    }
  }
  for (source_id, source_block, parent_children, values) in list_expansions {
    // Earlier sibling expansions change indices, not identities. Resolve the
    // prototype's current position before inserting this independent list.
    let source_index = parent_children
      .iter(&txn)
      .position(|value| matches!(value, yrs::Out::Any(Any::String(id)) if id.as_ref() == source_id))
      .ok_or_else(|| "template list parent is missing".to_string())? as u32;
    for (offset, value) in values.into_iter().skip(1).enumerate() {
      let prelim = source_block.as_prelim(&txn);
      let new_id = Uuid::new_v4().to_string();
      let clone = blocks.insert(&mut txn, new_id.as_str(), prelim);
      clone.insert(&mut txn, "sys:id", new_id.as_str());
      let Some(yrs::Out::YText(text)) = clone.get(&txn, "prop:text").or_else(|| clone.get(&txn, "text")) else {
        return Err("expanded list block lost its native text".to_string());
      };
      let length = text.len(&txn);
      if length > 0 {
        text.remove_range(&mut txn, 0, length);
      }
      text.insert(&mut txn, 0, &value);
      parent_children.insert(&mut txn, source_index + offset as u32 + 1, new_id.as_str());
    }
  }
  Ok(NativeTemplateInstantiation {
    snapshot: txn.encode_state_as_update_v1(&StateVector::default()),
    unresolved_variables: unresolved.into_iter().collect(),
  })
}

/// Byte ranges for rewriting; inspection projects them to native UTF-16 offsets.
pub(crate) fn native_template_tokens(text: &str) -> Vec<(usize, usize, &str, bool)> {
  let mut tokens = Vec::new();
  let mut cursor = 0;
  loop {
    let opening = text[cursor..].find("{{");
    let closing = text[cursor..].find("}}");
    if closing.is_some_and(|close| opening.is_none_or(|open| close < open)) {
      let start = cursor + closing.unwrap();
      tokens.push((start, start + 2, "", false));
      cursor = start + 2;
      continue;
    }
    let Some(relative) = opening else {
      break;
    };
    let start = cursor + relative;
    let Some(close) = text[start + 2..].find("}}") else {
      tokens.push((start, text.len(), "", false));
      break;
    };
    let end = start + 2 + close + 2;
    let key = text[start + 2..end - 2].trim();
    let valid = native_template_variable_name_is_valid(key);
    tokens.push((start, end, key, valid));
    cursor = end;
  }
  tokens
}

pub(crate) fn rewrite_native_template_chunks(
  chunks: &[(String, Attrs)],
  flavour: &str,
  variables: &HashMap<String, NativeTemplateVariable>,
  unresolved: &mut BTreeSet<String>,
  scoped: Option<&'static native_template_repeat::RepeatSourceSpec>,
) -> Result<Vec<(String, Attrs)>, String> {
  let text = chunks.iter().map(|(value, _)| value.as_str()).collect::<String>();
  let mut ranges = Vec::with_capacity(chunks.len());
  let mut cursor = 0usize;
  for (value, attrs) in chunks {
    let end = cursor + value.len();
    ranges.push((cursor, end, attrs));
    cursor = end;
  }
  let mut output = Vec::new();
  let mut consumed = 0usize;
  let discoverable = native_template_discovery_text(chunks);
  for (start, placeholder_end, key, valid) in native_template_tokens(&discoverable) {
    append_template_literal(&text, consumed, start, &ranges, &mut output);
    if native_template_repeat::token_violates_repeat_scope(key, scoped) {
      return Err("invalid native template repeat scope".into());
    }
    if !valid {
      append_template_literal(&text, start, placeholder_end, &ranges, &mut output);
    } else if let Some(value) = variables.get(key) {
      let replacement = match value {
        NativeTemplateVariable::String(value) => value.clone(),
        NativeTemplateVariable::StringList(values) => {
          if values.is_empty() && native_template_repeat::allows_scalar_summary(key) {
            String::new()
          } else if flavour != "myoxus:list" || text.get(start..placeholder_end) != Some(text.trim()) {
            return Err(format!(
              "string-list variable '{key}' requires an exact list placeholder"
            ));
          } else {
            values.first().cloned().unwrap_or_default()
          }
        }
        NativeTemplateVariable::Records(records) => {
          if native_template_repeat::allows_scalar_summary(key) {
            native_template_repeat::validate_record_entries(records)?;
            format_records_scalar_summary(records)
          } else {
            return Err("record collection requires a native repeat binding".into());
          }
        }
      };
      let attrs = ranges
        .iter()
        .find(|(range_start, range_end, _)| *range_start <= start && start < *range_end)
        .map(|(_, _, attrs)| (*attrs).clone())
        .unwrap_or_default();
      output.push((replacement, attrs));
    } else {
      unresolved.insert(key.to_string());
      append_template_literal(&text, start, placeholder_end, &ranges, &mut output);
    }
    consumed = placeholder_end;
  }
  append_template_literal(&text, consumed, text.len(), &ranges, &mut output);
  Ok(output)
}

/// Native field values are owned data, including frozen literal brace text.
/// Mask their UTF-8 width only for token discovery; rewrite coordinates and all
/// unchanged chunks still refer to the original native text and marks.
pub(crate) fn native_template_discovery_text(chunks: &[(String, Attrs)]) -> String {
  chunks
    .iter()
    .map(|(value, attrs)| {
      if attrs.contains_key(document_field::FIELD_ATTRIBUTE) {
        " ".repeat(value.len())
      } else {
        value.clone()
      }
    })
    .collect()
}

pub(crate) fn exact_native_template_list_values(
  chunks: &[(String, Attrs)],
  variables: &HashMap<String, NativeTemplateVariable>,
) -> Option<Vec<String>> {
  if chunks
    .iter()
    .any(|(_, attrs)| attrs.contains_key(document_field::FIELD_ATTRIBUTE))
  {
    return None;
  }
  let text = chunks.iter().map(|(value, _)| value.as_str()).collect::<String>();
  let trimmed = text.trim();
  let key = trimmed.strip_prefix("{{")?.strip_suffix("}}")?.trim();
  if !native_template_variable_name_is_valid(key) {
    return None;
  }
  match variables.get(key)? {
    NativeTemplateVariable::StringList(values) => Some(values.clone()),
    NativeTemplateVariable::String(_) | NativeTemplateVariable::Records(_) => None,
  }
}

pub(crate) fn append_template_literal(
  text: &str,
  start: usize,
  end: usize,
  ranges: &[(usize, usize, &Attrs)],
  output: &mut Vec<(String, Attrs)>,
) {
  if start >= end {
    return;
  }
  for (range_start, range_end, attrs) in ranges {
    let slice_start = start.max(*range_start);
    let slice_end = end.min(*range_end);
    if slice_start < slice_end {
      output.push((text[slice_start..slice_end].to_string(), (*attrs).clone()));
    }
  }
}

pub(crate) fn native_template_variable_name_is_valid(value: &str) -> bool {
  if value.is_empty() || value.len() > 128 {
    return false;
  }
  let mut chars = value.chars();
  let Some(first) = chars.next() else {
    return false;
  };
  (first.is_ascii_alphabetic() || first == '_')
    && chars.all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.'))
}
