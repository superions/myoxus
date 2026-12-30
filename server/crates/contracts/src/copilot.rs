// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Literal model IDs are object keys, never configuration paths. Absence keeps
/// the provider default; declaring a control promises both explicit states.
pub type CopilotModelOptionsMap = BTreeMap<String, CopilotModelOptions>;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopilotModelOptions {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub reasoning_control: Option<ReasoningControl>,
  /// Explicit operator declaration; never inferred from a model ID.
  #[serde(default, skip_serializing_if = "is_false")]
  pub supports_vision: bool,
  #[serde(default, skip_serializing_if = "is_false")]
  pub supports_tools: bool,
}

fn is_false(value: &bool) -> bool {
  !*value
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReasoningControl {
  EnableThinking,
  ReasoningEffort {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    on: Option<ReasoningEffort>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    off: Option<ReasoningEffort>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    levels: Vec<ReasoningEffort>,
  },
}

/// Only standard wire values; the operator or live capability probe chooses
/// the levels supported by its specific endpoint/model. Never inferred from names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningEffort {
  None,
  Minimal,
  Low,
  Medium,
  High,
  Xhigh,
}

impl ReasoningEffort {
  pub const ALL: [Self; 6] = [
    Self::None,
    Self::Minimal,
    Self::Low,
    Self::Medium,
    Self::High,
    Self::Xhigh,
  ];

  pub const fn as_str(self) -> &'static str {
    match self {
      Self::None => "none",
      Self::Minimal => "minimal",
      Self::Low => "low",
      Self::Medium => "medium",
      Self::High => "high",
      Self::Xhigh => "xhigh",
    }
  }

  pub fn parse(value: &str) -> Option<Self> {
    match value.trim().to_ascii_lowercase().as_str() {
      "none" => Some(Self::None),
      "minimal" => Some(Self::Minimal),
      "low" => Some(Self::Low),
      "medium" => Some(Self::Medium),
      "high" => Some(Self::High),
      "xhigh" => Some(Self::Xhigh),
      _ => None,
    }
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningMode {
  Enabled,
  Disabled,
  Effort(ReasoningEffort),
}

impl ReasoningMode {
  pub fn parse_level(value: &str) -> Option<Self> {
    match value.trim().to_ascii_lowercase().as_str() {
      "on" | "enabled" | "true" => Some(Self::Enabled),
      "off" | "disabled" | "false" => Some(Self::Disabled),
      other => ReasoningEffort::parse(other).map(Self::Effort),
    }
  }
}

impl From<bool> for ReasoningMode {
  fn from(enabled: bool) -> Self {
    if enabled { Self::Enabled } else { Self::Disabled }
  }
}

impl ReasoningControl {
  pub const fn control_type(&self) -> &'static str {
    match self {
      Self::EnableThinking => "enable_thinking",
      Self::ReasoningEffort { .. } => "reasoning_effort",
    }
  }

  /// Canonical ordered effort levels supported by a `reasoning_effort` control.
  pub fn supported_efforts(&self) -> Vec<ReasoningEffort> {
    let Self::ReasoningEffort { on, off, levels } = self else {
      return Vec::new();
    };
    let mut set = std::collections::BTreeSet::new();
    for level in levels {
      set.insert(*level);
    }
    if let Some(level) = off {
      set.insert(*level);
    }
    if let Some(level) = on {
      set.insert(*level);
    }
    set.into_iter().collect()
  }

  /// Wire-level selectable options exposed to chat clients.
  pub fn supported_levels(&self) -> Vec<String> {
    match self {
      Self::EnableThinking => vec!["off".to_string(), "on".to_string()],
      Self::ReasoningEffort { .. } => self
        .supported_efforts()
        .into_iter()
        .map(|effort| effort.as_str().to_string())
        .collect(),
    }
  }

  /// Resolve a boolean or explicit effort mode against this control.
  pub fn resolve_effort(&self, mode: ReasoningMode) -> Option<ReasoningEffort> {
    let Self::ReasoningEffort { on, off, .. } = self else {
      return None;
    };
    let supported = self.supported_efforts();
    match mode {
      ReasoningMode::Effort(effort) => supported.contains(&effort).then_some(effort),
      ReasoningMode::Enabled => (*on).or_else(|| supported.last().copied()),
      ReasoningMode::Disabled => (*off).or_else(|| supported.first().copied()),
    }
  }

  pub fn validate(&self) -> Result<(), &'static str> {
    if let Self::ReasoningEffort { on, off, levels } = self {
      if let (Some(on), Some(off)) = (on, off)
        && on == off
      {
        return Err("reasoning_effort requires distinct supported on and off values");
      }
      if levels.is_empty() && on.is_some() != off.is_some() {
        return Err("reasoning_effort requires distinct supported on and off values");
      }
      if self.supported_efforts().len() < 2 {
        return Err("reasoning_effort requires at least two distinct supported levels");
      }
    }
    Ok(())
  }
}

/// Shared by the complete startup snapshot and Admin's candidate write. Do not
/// deserialize a parallel provider model here or include provider secrets in errors.
pub fn validate_model_options(providers: &serde_json::Value) -> Result<(), String> {
  let providers = providers.as_object().ok_or("copilot.providers must be an object")?;
  for provider in providers.values() {
    let Some(options) = provider.get("model_options") else {
      continue;
    };
    let options: CopilotModelOptionsMap = serde_json::from_value(options.clone())
      .map_err(|_| "copilot.providers model_options has an invalid reasoning control or value")?;
    for (model, options) in options {
      if !provider
        .get("models")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|models| models.iter().any(|value| value.as_str() == Some(model.as_str())))
      {
        return Err("copilot.providers model_options keys must match configured literal model IDs".into());
      }
      if let Some(control) = options.reasoning_control {
        control.validate().map_err(str::to_string)?;
      }
    }
  }
  Ok(())
}
