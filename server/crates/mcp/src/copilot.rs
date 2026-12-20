// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
//! Copilot's authenticated user adapter for reads registered by the existing MCP owner.

use crate::{
  tool_registry,
  tools::{McpToolState, call_user_read_tool},
};
use async_trait::async_trait;
use myoxus_application::copilot::provider::{LlmToolDefinition, LlmToolExecutor};
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;

pub struct CopilotReadTools {
  state: Arc<McpToolState>,
  user_id: Uuid,
  workspace_id: Uuid,
}

impl CopilotReadTools {
  pub fn new(state: Arc<McpToolState>, user_id: Uuid, workspace_id: Uuid) -> Self {
    Self {
      state,
      user_id,
      workspace_id,
    }
  }

  /// Schemas, descriptions and service visibility have one owner in MCP.
  pub fn definitions(&self) -> Vec<LlmToolDefinition> {
    tool_registry::tools()
      .iter()
      .filter(|tool| tool.native_read.is_some() && tool.services_available(self.state.tool_availability()))
      .map(|tool| {
        let mut input_schema = tool.input_schema.clone();
        if input_schema["properties"].get("workspace_id").is_none() {
          input_schema["properties"]["workspace_id"] = json!({ "type": "string", "format": "uuid" });
        }
        input_schema["properties"]["workspace_id"]["const"] = json!(self.workspace_id);
        input_schema["properties"]["workspace_id"]["default"] = json!(self.workspace_id);
        LlmToolDefinition {
          name: tool.name.clone(),
          description: Some(tool.description.clone()),
          input_schema,
        }
      })
      .collect()
  }
}

/// Normalize benign LLM tool-argument quirks (e.g. stringified booleans or
/// integers, or `outline: false`) at the Copilot adapter boundary while keeping
/// the strict MCP JSON-RPC contract intact for external clients.
fn normalize_copilot_tool_arguments(tool_name: &str, arguments: &mut serde_json::Map<String, Value>) {
  fn normalize_bool_key(map: &mut serde_json::Map<String, Value>, key: &str, remove_when_false: bool) {
    let Some(value) = map.get(key) else {
      return;
    };
    let parsed = match value {
      Value::Null => {
        map.remove(key);
        return;
      }
      Value::Bool(flag) => Some(*flag),
      Value::String(raw) => match raw.trim().to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
      },
      _ => None,
    };
    if let Some(flag) = parsed {
      if !flag && remove_when_false {
        map.remove(key);
      } else {
        map.insert(key.into(), Value::Bool(flag));
      }
    }
  }

  fn normalize_u64_key(map: &mut serde_json::Map<String, Value>, key: &str) {
    match map.get(key) {
      Some(Value::Null) => {
        map.remove(key);
      }
      Some(Value::String(raw)) => {
        if let Ok(number) = raw.trim().parse::<u64>() {
          map.insert(key.into(), json!(number));
        }
      }
      _ => {}
    }
  }

  fn remove_empty_optional_string(map: &mut serde_json::Map<String, Value>, key: &str) {
    let should_remove = match map.get(key) {
      Some(Value::Null) => true,
      Some(Value::String(raw)) => raw.trim().is_empty(),
      _ => false,
    };
    if should_remove {
      map.remove(key);
    }
  }

  match tool_name {
    "read_doc" => {
      normalize_bool_key(arguments, "outline", true);
      normalize_bool_key(arguments, "include_okf_frontmatter", true);
      normalize_u64_key(arguments, "limit");
      normalize_u64_key(arguments, "neighbor_context");
      for key in ["block_id", "heading_block_id", "cursor", "format"] {
        remove_empty_optional_string(arguments, key);
      }
    }
    "search_docs" => {
      normalize_u64_key(arguments, "limit");
      for key in ["language", "cursor"] {
        remove_empty_optional_string(arguments, key);
      }
    }
    "presentation_get" => {
      normalize_u64_key(arguments, "limit");
      remove_empty_optional_string(arguments, "cursor");
    }
    "presentation_slide_get" => {
      normalize_bool_key(arguments, "include_chrome", false);
    }
    "workbook_read_range" => {
      for key in ["row", "column", "rows", "columns", "history_id"] {
        normalize_u64_key(arguments, key);
      }
      for key in ["include_formulas", "include_styles"] {
        normalize_bool_key(arguments, key, false);
      }
      for key in ["sheet", "range", "format", "locale"] {
        remove_empty_optional_string(arguments, key);
      }
    }
    "workbook_find" => {
      for key in ["match_case", "whole_cell", "search_formulas"] {
        normalize_bool_key(arguments, key, false);
      }
      for key in ["limit", "history_id"] {
        normalize_u64_key(arguments, key);
      }
      for key in ["sheet", "locale"] {
        remove_empty_optional_string(arguments, key);
      }
    }
    "database_list" | "database_query" => {
      for key in ["limit", "offset"] {
        normalize_u64_key(arguments, key);
      }
    }
    _ => {}
  }
}

#[async_trait]
impl LlmToolExecutor for CopilotReadTools {
  #[tracing::instrument(skip_all, fields(tool = tool_name, user_id = %self.user_id))]
  async fn execute(&self, tool_name: &str, arguments: &Value) -> Result<Value, String> {
    let mut arguments = arguments
      .as_object()
      .cloned()
      .ok_or("Tool arguments must be an object")?;
    let workspace = json!(self.workspace_id);
    if arguments.get("workspace_id").is_some_and(|target| target != &workspace) {
      return Err("Tool target must match the chat workspace".into());
    }
    arguments.insert("workspace_id".into(), workspace);
    normalize_copilot_tool_arguments(tool_name, &mut arguments);
    call_user_read_tool(tool_name, &Value::Object(arguments), self.user_id, &self.state)
      .await
      .map_err(|(_, message)| message)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn normalizes_stringified_read_doc_outline_and_false_flags() {
    let mut args = json!({
      "workspace_id": "137573cc-4989-5b59-a402-a07ce3f66441",
      "external_id": "5459cd46-4446-5614-b5db-a797358f498a",
      "representation": "structured",
      "outline": "true",
      "limit": "25"
    })
    .as_object()
    .unwrap()
    .clone();
    normalize_copilot_tool_arguments("read_doc", &mut args);
    assert_eq!(args.get("outline"), Some(&Value::Bool(true)));
    assert_eq!(args.get("limit"), Some(&json!(25)));

    let mut false_args = json!({
      "outline": false,
      "include_okf_frontmatter": "false",
      "block_id": ""
    })
    .as_object()
    .unwrap()
    .clone();
    normalize_copilot_tool_arguments("read_doc", &mut false_args);
    assert!(!false_args.contains_key("outline"));
    assert!(!false_args.contains_key("include_okf_frontmatter"));
    assert!(!false_args.contains_key("block_id"));
  }
}
