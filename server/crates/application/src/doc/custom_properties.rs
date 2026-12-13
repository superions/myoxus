// SPDX-License-Identifier: AGPL-3.0-or-later
//! Authoritative per-document custom properties and search/wikilink aliases.
//!
//! Stored inside `docs.meta` JSONB cleanly separate from enterprise governance
//! metadata (`document_metadata_*`). Existing Obsidian vault import metadata
//! under `docs.meta.obsidian.{aliases, properties}` is transparently projected
//! on read and preserved on write so imported vaults work seamlessly without
//! separate migrations.

use std::collections::HashSet;

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::auth::{AuthError, AuthResult};

pub const MAX_CUSTOM_PROPERTIES: usize = 64;
pub const MAX_CUSTOM_PROPERTY_KEY_CHARS: usize = 64;
pub const MAX_CUSTOM_PROPERTY_TEXT_CHARS: usize = 512;
pub const MAX_CUSTOM_PROPERTY_LIST_ITEMS: usize = 32;
pub const MAX_CUSTOM_PROPERTY_LIST_ITEM_CHARS: usize = 128;
pub const MAX_DOCUMENT_ALIASES: usize = 32;
pub const MAX_DOCUMENT_ALIAS_CHARS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentCustomPropertyValueType {
  Text,
  Number,
  Checkbox,
  Date,
  List,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentCustomProperty {
  pub key: String,
  pub value_type: DocumentCustomPropertyValueType,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub text_value: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub number_value: Option<f64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub bool_value: Option<bool>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub date_value: Option<String>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub list_values: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentCustomPropertiesRecord {
  pub doc_id: Uuid,
  pub external_id: String,
  pub aliases: Vec<String>,
  pub properties: Vec<DocumentCustomProperty>,
  pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceDocumentAliasesEntry {
  pub doc_id: Uuid,
  pub external_id: String,
  pub title: String,
  pub aliases: Vec<String>,
}

fn contains_control_chars(value: &str) -> bool {
  value.chars().any(|ch| ch.is_control())
}

fn normalize_aliases(raw: &[String]) -> AuthResult<Vec<String>> {
  let mut seen = HashSet::<String>::new();
  let mut result = Vec::new();
  for entry in raw {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
      continue;
    }
    if trimmed.chars().count() > MAX_DOCUMENT_ALIAS_CHARS {
      return Err(AuthError::InvalidInput(format!(
        "document alias exceeds maximum length of {MAX_DOCUMENT_ALIAS_CHARS} characters"
      )));
    }
    if contains_control_chars(trimmed) {
      return Err(AuthError::InvalidInput(
        "document alias must not contain control characters".to_string(),
      ));
    }
    let lowered = trimmed.to_lowercase();
    if seen.insert(lowered) {
      result.push(trimmed.to_string());
      if result.len() > MAX_DOCUMENT_ALIASES {
        return Err(AuthError::InvalidInput(format!(
          "document cannot have more than {MAX_DOCUMENT_ALIASES} aliases"
        )));
      }
    }
  }
  Ok(result)
}

fn normalize_properties(raw: &[DocumentCustomProperty]) -> AuthResult<Vec<DocumentCustomProperty>> {
  if raw.len() > MAX_CUSTOM_PROPERTIES {
    return Err(AuthError::InvalidInput(format!(
      "document cannot have more than {MAX_CUSTOM_PROPERTIES} custom properties"
    )));
  }
  let mut seen_keys = HashSet::<String>::new();
  let mut result = Vec::with_capacity(raw.len());
  for prop in raw {
    let key = prop.key.trim();
    if key.is_empty() || key.chars().count() > MAX_CUSTOM_PROPERTY_KEY_CHARS {
      return Err(AuthError::InvalidInput(format!(
        "custom property key must be 1..={MAX_CUSTOM_PROPERTY_KEY_CHARS} characters"
      )));
    }
    if contains_control_chars(key) {
      return Err(AuthError::InvalidInput(
        "custom property key must not contain control characters".to_string(),
      ));
    }
    if !seen_keys.insert(key.to_lowercase()) {
      return Err(AuthError::InvalidInput(format!("duplicate custom property key: {key}")));
    }

    let normalized = match prop.value_type {
      DocumentCustomPropertyValueType::Text => {
        let value = prop.text_value.as_deref().unwrap_or("").trim();
        if value.chars().count() > MAX_CUSTOM_PROPERTY_TEXT_CHARS {
          return Err(AuthError::InvalidInput(format!(
            "text property '{key}' exceeds {MAX_CUSTOM_PROPERTY_TEXT_CHARS} characters"
          )));
        }
        if contains_control_chars(value) {
          return Err(AuthError::InvalidInput(format!(
            "text property '{key}' must not contain control characters"
          )));
        }
        DocumentCustomProperty {
          key: key.to_string(),
          value_type: DocumentCustomPropertyValueType::Text,
          text_value: Some(value.to_string()),
          number_value: None,
          bool_value: None,
          date_value: None,
          list_values: Vec::new(),
        }
      }
      DocumentCustomPropertyValueType::Number => {
        let number = prop.number_value;
        if let Some(n) = number
          && !n.is_finite()
        {
          return Err(AuthError::InvalidInput(format!(
            "number property '{key}' must be finite"
          )));
        }
        DocumentCustomProperty {
          key: key.to_string(),
          value_type: DocumentCustomPropertyValueType::Number,
          text_value: None,
          number_value: number,
          bool_value: None,
          date_value: None,
          list_values: Vec::new(),
        }
      }
      DocumentCustomPropertyValueType::Checkbox => DocumentCustomProperty {
        key: key.to_string(),
        value_type: DocumentCustomPropertyValueType::Checkbox,
        text_value: None,
        number_value: None,
        bool_value: Some(prop.bool_value.unwrap_or(false)),
        date_value: None,
        list_values: Vec::new(),
      },
      DocumentCustomPropertyValueType::Date => {
        let date_str = prop.date_value.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if let Some(raw_date) = date_str {
          NaiveDate::parse_from_str(raw_date, "%Y-%m-%d")
            .map_err(|_| AuthError::InvalidInput(format!("date property '{key}' must use ISO YYYY-MM-DD format")))?;
        }
        DocumentCustomProperty {
          key: key.to_string(),
          value_type: DocumentCustomPropertyValueType::Date,
          text_value: None,
          number_value: None,
          bool_value: None,
          date_value: date_str.map(str::to_string),
          list_values: Vec::new(),
        }
      }
      DocumentCustomPropertyValueType::List => {
        let mut items = Vec::new();
        let mut seen_items = HashSet::<String>::new();
        for item in &prop.list_values {
          let trimmed = item.trim();
          if trimmed.is_empty() {
            continue;
          }
          if trimmed.chars().count() > MAX_CUSTOM_PROPERTY_LIST_ITEM_CHARS {
            return Err(AuthError::InvalidInput(format!(
              "list item in '{key}' exceeds {MAX_CUSTOM_PROPERTY_LIST_ITEM_CHARS} characters"
            )));
          }
          if contains_control_chars(trimmed) {
            return Err(AuthError::InvalidInput(format!(
              "list item in '{key}' must not contain control characters"
            )));
          }
          if seen_items.insert(trimmed.to_lowercase()) {
            items.push(trimmed.to_string());
            if items.len() > MAX_CUSTOM_PROPERTY_LIST_ITEMS {
              return Err(AuthError::InvalidInput(format!(
                "list property '{key}' exceeds {MAX_CUSTOM_PROPERTY_LIST_ITEMS} items"
              )));
            }
          }
        }
        DocumentCustomProperty {
          key: key.to_string(),
          value_type: DocumentCustomPropertyValueType::List,
          text_value: None,
          number_value: None,
          bool_value: None,
          date_value: None,
          list_values: items,
        }
      }
    };
    result.push(normalized);
  }
  Ok(result)
}

/// Validate and normalize aliases and typed custom properties before persistence.
pub fn validate_and_normalize_custom_properties(
  aliases: &[String],
  properties: &[DocumentCustomProperty],
) -> AuthResult<(Vec<String>, Vec<DocumentCustomProperty>)> {
  Ok((normalize_aliases(aliases)?, normalize_properties(properties)?))
}

fn project_obsidian_property(key: &str, value: &Value) -> Option<DocumentCustomProperty> {
  let trimmed_key = key.trim();
  if trimmed_key.is_empty() || trimmed_key.chars().count() > MAX_CUSTOM_PROPERTY_KEY_CHARS {
    return None;
  }
  match value {
    Value::Bool(flag) => Some(DocumentCustomProperty {
      key: trimmed_key.to_string(),
      value_type: DocumentCustomPropertyValueType::Checkbox,
      text_value: None,
      number_value: None,
      bool_value: Some(*flag),
      date_value: None,
      list_values: Vec::new(),
    }),
    Value::Number(num) => num.as_f64().filter(|n| n.is_finite()).map(|n| DocumentCustomProperty {
      key: trimmed_key.to_string(),
      value_type: DocumentCustomPropertyValueType::Number,
      text_value: None,
      number_value: Some(n),
      bool_value: None,
      date_value: None,
      list_values: Vec::new(),
    }),
    Value::String(text) => {
      let trimmed = text.trim();
      if NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").is_ok() {
        Some(DocumentCustomProperty {
          key: trimmed_key.to_string(),
          value_type: DocumentCustomPropertyValueType::Date,
          text_value: None,
          number_value: None,
          bool_value: None,
          date_value: Some(trimmed.to_string()),
          list_values: Vec::new(),
        })
      } else {
        Some(DocumentCustomProperty {
          key: trimmed_key.to_string(),
          value_type: DocumentCustomPropertyValueType::Text,
          text_value: Some(trimmed.chars().take(MAX_CUSTOM_PROPERTY_TEXT_CHARS).collect()),
          number_value: None,
          bool_value: None,
          date_value: None,
          list_values: Vec::new(),
        })
      }
    }
    Value::Array(items) => {
      let values = items
        .iter()
        .filter_map(|item| match item {
          Value::String(s) => Some(s.trim().to_string()),
          Value::Number(n) => Some(n.to_string()),
          Value::Bool(b) => Some(b.to_string()),
          _ => None,
        })
        .filter(|s| !s.is_empty())
        .take(MAX_CUSTOM_PROPERTY_LIST_ITEMS)
        .collect::<Vec<_>>();
      Some(DocumentCustomProperty {
        key: trimmed_key.to_string(),
        value_type: DocumentCustomPropertyValueType::List,
        text_value: None,
        number_value: None,
        bool_value: None,
        date_value: None,
        list_values: values,
      })
    }
    _ => None,
  }
}

/// Extract canonical aliases from `docs.meta`, falling back to `docs.meta.obsidian.aliases`.
pub fn extract_aliases_from_meta(meta: &Value) -> Vec<String> {
  let raw = meta
    .get("aliases")
    .and_then(Value::as_array)
    .or_else(|| meta.pointer("/obsidian/aliases").and_then(Value::as_array));
  let Some(items) = raw else {
    return Vec::new();
  };
  let mut seen = HashSet::<String>::new();
  let mut out = Vec::new();
  for item in items {
    if let Some(text) = item.as_str() {
      let trimmed = text.trim();
      if !trimmed.is_empty() && seen.insert(trimmed.to_lowercase()) {
        out.push(trimmed.to_string());
        if out.len() >= MAX_DOCUMENT_ALIASES {
          break;
        }
      }
    }
  }
  out
}

/// Extract canonical aliases and typed custom properties from `docs.meta`,
/// falling back cleanly to Obsidian import frontmatter when present.
pub fn extract_custom_properties_from_meta(meta: &Value) -> (Vec<String>, Vec<DocumentCustomProperty>) {
  let aliases = extract_aliases_from_meta(meta);
  if let Some(raw_props) = meta.get("customProperties")
    && let Ok(parsed) = serde_json::from_value::<Vec<DocumentCustomProperty>>(raw_props.clone())
  {
    return (aliases, parsed);
  }
  if let Some(obsidian_props) = meta.pointer("/obsidian/properties").and_then(Value::as_object) {
    let mut keys: Vec<&String> = obsidian_props.keys().collect();
    keys.sort();
    let projected = keys
      .into_iter()
      .filter_map(|key| project_obsidian_property(key, &obsidian_props[key]))
      .take(MAX_CUSTOM_PROPERTIES)
      .collect::<Vec<_>>();
    return (aliases, projected);
  }
  (aliases, Vec::new())
}

/// Read structured imported OKF frontmatter declarations from `docs.meta`.
///
/// Prefers the dedicated `docs.meta.okf` namespace (strictly isolated from flat
/// `docs.meta.customProperties`) and falls back to legacy
/// `docs.meta.obsidian.properties` when `docs.meta.okf` is absent.
pub fn read_imported_okf_declarations(meta: &Value) -> Map<String, Value> {
  meta
    .get("okf")
    .and_then(Value::as_object)
    .or_else(|| meta.pointer("/obsidian/properties").and_then(Value::as_object))
    .cloned()
    .unwrap_or_default()
}

/// Convert one typed custom property into its flat JSON representation for
/// Obsidian frontmatter projection.
pub fn custom_property_to_json_value(prop: &DocumentCustomProperty) -> Value {
  match prop.value_type {
    DocumentCustomPropertyValueType::Text => Value::String(prop.text_value.clone().unwrap_or_default()),
    DocumentCustomPropertyValueType::Number => prop
      .number_value
      .and_then(serde_json::Number::from_f64)
      .map(Value::Number)
      .unwrap_or(Value::Null),
    DocumentCustomPropertyValueType::Checkbox => Value::Bool(prop.bool_value.unwrap_or(false)),
    DocumentCustomPropertyValueType::Date => prop.date_value.clone().map(Value::String).unwrap_or(Value::Null),
    DocumentCustomPropertyValueType::List => {
      Value::Array(prop.list_values.iter().cloned().map(Value::String).collect())
    }
  }
}

/// Merge validated aliases and custom properties into `docs.meta` without
/// clobbering unrelated keys such as `headerImage`, `okf`, or
/// `obsidian.properties`.
///
/// Structured OKF declarations live strictly under `docs.meta.okf` (or legacy
/// `docs.meta.obsidian.properties`); flat custom-property edits must never
/// overwrite or flatten them.
pub fn apply_custom_properties_to_meta(
  existing_meta: &Value,
  aliases: &[String],
  properties: &[DocumentCustomProperty],
) -> Value {
  let mut root = existing_meta.as_object().cloned().unwrap_or_default();
  root.insert(
    "aliases".to_string(),
    Value::Array(aliases.iter().cloned().map(Value::String).collect()),
  );
  root.insert(
    "customProperties".to_string(),
    serde_json::to_value(properties).unwrap_or_else(|_| Value::Array(Vec::new())),
  );
  Value::Object(root)
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn projects_obsidian_imported_frontmatter_into_typed_properties() {
    let meta = json!({
      "headerImage": "blob-1",
      "obsidian": {
        "sourcePath": "Notes/Alpha.md",
        "aliases": ["Alpha Spec", "alpha spec", "Projekt A"],
        "properties": {
          "priority": 2,
          "reviewed": true,
          "due": "2026-12-31",
          "owner": "Daniel",
          "areas": ["ops", "pkm"]
        }
      }
    });

    let (aliases, props) = extract_custom_properties_from_meta(&meta);
    assert_eq!(aliases, vec!["Alpha Spec", "Projekt A"]);
    assert_eq!(props.len(), 5);
    assert_eq!(props[0].key, "areas");
    assert_eq!(props[0].value_type, DocumentCustomPropertyValueType::List);
    assert_eq!(props[0].list_values, vec!["ops", "pkm"]);
    assert_eq!(props[1].key, "due");
    assert_eq!(props[1].value_type, DocumentCustomPropertyValueType::Date);
    assert_eq!(props[1].date_value.as_deref(), Some("2026-12-31"));
    assert_eq!(props[2].key, "owner");
    assert_eq!(props[2].value_type, DocumentCustomPropertyValueType::Text);
    assert_eq!(props[3].key, "priority");
    assert_eq!(props[3].value_type, DocumentCustomPropertyValueType::Number);
    assert_eq!(props[3].number_value, Some(2.0));
    assert_eq!(props[4].key, "reviewed");
    assert_eq!(props[4].value_type, DocumentCustomPropertyValueType::Checkbox);
    assert_eq!(props[4].bool_value, Some(true));
  }

  #[test]
  fn validates_and_persists_without_clobbering_unrelated_meta_keys() {
    let existing = json!({
      "headerImage": "blob-header",
      "obsidian": { "sourcePath": "Notes/Alpha.md" }
    });
    let raw_props = vec![
      DocumentCustomProperty {
        key: "  Project  ".into(),
        value_type: DocumentCustomPropertyValueType::Text,
        text_value: Some("  Myoxus  ".into()),
        number_value: None,
        bool_value: None,
        date_value: None,
        list_values: vec![],
      },
      DocumentCustomProperty {
        key: "Due".into(),
        value_type: DocumentCustomPropertyValueType::Date,
        text_value: None,
        number_value: None,
        bool_value: None,
        date_value: Some("2026-12-20".into()),
        list_values: vec![],
      },
    ];
    let (aliases, props) =
      validate_and_normalize_custom_properties(&["  PKM  ".into(), "pkm".into(), "Vault".into()], &raw_props)
        .expect("valid properties");
    assert_eq!(aliases, vec!["PKM", "Vault"]);
    assert_eq!(props[0].key, "Project");
    assert_eq!(props[0].text_value.as_deref(), Some("Myoxus"));

    let updated = apply_custom_properties_to_meta(&existing, &aliases, &props);
    assert_eq!(updated.get("headerImage").and_then(Value::as_str), Some("blob-header"));
    assert_eq!(
      updated.pointer("/obsidian/sourcePath").and_then(Value::as_str),
      Some("Notes/Alpha.md")
    );
    let (re_aliases, re_props) = extract_custom_properties_from_meta(&updated);
    assert_eq!(re_aliases, aliases);
    assert_eq!(re_props, props);
  }

  #[test]
  fn rejects_duplicate_keys_and_invalid_dates() {
    let dup = vec![
      DocumentCustomProperty {
        key: "Author".into(),
        value_type: DocumentCustomPropertyValueType::Text,
        text_value: Some("A".into()),
        number_value: None,
        bool_value: None,
        date_value: None,
        list_values: vec![],
      },
      DocumentCustomProperty {
        key: "author".into(),
        value_type: DocumentCustomPropertyValueType::Text,
        text_value: Some("B".into()),
        number_value: None,
        bool_value: None,
        date_value: None,
        list_values: vec![],
      },
    ];
    assert!(validate_and_normalize_custom_properties(&[], &dup).is_err());

    let bad_date = vec![DocumentCustomProperty {
      key: "Target".into(),
      value_type: DocumentCustomPropertyValueType::Date,
      text_value: None,
      number_value: None,
      bool_value: None,
      date_value: Some("not-a-date".into()),
      list_values: vec![],
    }];
    assert!(validate_and_normalize_custom_properties(&[], &bad_date).is_err());
  }

  #[test]
  fn saving_custom_properties_preserves_structured_okf_and_obsidian_declarations() {
    let existing = json!({
      "okf": {
        "type": "Architecture",
        "stale_after": "2026-06-30",
        "generated": { "by": "system:myoxus", "at": "2026-06-01T10:00:00Z" },
        "sources": [{ "id": "s1", "resource": "guides/deploy.md" }]
      },
      "obsidian": {
        "sourcePath": "Notes/Alpha.md",
        "properties": {
          "nested": { "keep": true },
          "priority": 1
        }
      }
    });
    let props = vec![DocumentCustomProperty {
      key: "owner".into(),
      value_type: DocumentCustomPropertyValueType::Text,
      text_value: Some("Alice".into()),
      number_value: None,
      bool_value: None,
      date_value: None,
      list_values: vec![],
    }];

    let updated = apply_custom_properties_to_meta(&existing, &["Alpha".into()], &props);
    assert_eq!(updated["okf"], existing["okf"], "meta.okf must stay intact");
    assert_eq!(
      updated["obsidian"], existing["obsidian"],
      "meta.obsidian.properties must not be overwritten with flat primitives"
    );

    let okf_decl = read_imported_okf_declarations(&updated);
    assert_eq!(okf_decl["type"], "Architecture");
    assert_eq!(okf_decl["sources"][0]["id"], "s1");

    // Without meta.okf, reader falls back cleanly to meta.obsidian.properties.
    let legacy_only = json!({
      "obsidian": { "properties": { "type": "Runbook", "nested": { "keep": true } } }
    });
    let fallback = read_imported_okf_declarations(&legacy_only);
    assert_eq!(fallback["type"], "Runbook");
    assert_eq!(fallback["nested"]["keep"], true);
  }
}
