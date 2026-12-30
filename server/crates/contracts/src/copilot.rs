// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Maximum number of distinct reasoning levels allowed on a single model control.
pub const MAX_REASONING_LEVELS: usize = 16;

/// Maximum byte length of a single reasoning level token.
pub const MAX_REASONING_LEVEL_LEN: usize = 64;

/// Validate a literal wire-level reasoning token reported by a model or
/// approved by an administrator. Restricts to concise ASCII identifiers so
/// arbitrary model-specific names (`none`, `low`, `max`, `xhigh`, `fast`,
/// `balanced`, `deep`, `budget_1024`, `0`, …) work safely without whitespace
/// or control characters.
pub fn is_valid_reasoning_level(value: &str) -> bool {
  !value.is_empty()
    && value.len() <= MAX_REASONING_LEVEL_LEN
    && value == value.trim()
    && value
      .bytes()
      .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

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

/// Literal wire value for a `reasoning_effort` level, preserving the exact
/// spelling reported by the model and approved by the administrator.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ReasoningEffort(String);

impl ReasoningEffort {
  /// Fallback candidate list used when `/v1/models` does not advertise explicit
  /// reasoning levels during live Admin capability probing.
  pub const STANDARD_PROBE_CANDIDATES: [&'static str; 7] = ["none", "minimal", "low", "medium", "high", "max", "xhigh"];

  pub fn as_str(&self) -> &str {
    &self.0
  }

  pub fn parse(value: &str) -> Option<Self> {
    let trimmed = value.trim();
    is_valid_reasoning_level(trimmed).then(|| Self(trimmed.to_string()))
  }

  pub fn is_valid(&self) -> bool {
    is_valid_reasoning_level(&self.0)
  }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningMode {
  Enabled,
  Disabled,
  Effort(ReasoningEffort),
}

impl ReasoningMode {
  /// Parse an explicit wire-level reasoning selection (from `reasoningEffort`
  /// query param or user preference) without collapsing model-specific names.
  pub fn parse_level(value: &str) -> Option<Self> {
    ReasoningEffort::parse(value).map(Self::Effort)
  }

  /// Whether this reasoning mode represents explicitly disabling reasoning.
  pub fn is_disabled(&self) -> bool {
    match self {
      Self::Disabled => true,
      Self::Enabled => false,
      Self::Effort(level) => matches!(
        level.as_str().to_ascii_lowercase().as_str(),
        "none" | "off" | "disabled" | "false"
      ),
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

  /// Ordered, deduplicated effort levels approved on a `reasoning_effort`
  /// control, preserving the exact model/admin order.
  pub fn supported_efforts(&self) -> Vec<ReasoningEffort> {
    let Self::ReasoningEffort { on, off, levels } = self else {
      return Vec::new();
    };
    let mut ordered: Vec<ReasoningEffort> = Vec::new();
    let mut push_unique = |candidate: &ReasoningEffort| {
      if !ordered
        .iter()
        .any(|existing| existing.as_str().eq_ignore_ascii_case(candidate.as_str()))
      {
        ordered.push(candidate.clone());
      }
    };
    if levels.is_empty() {
      if let Some(level) = off {
        push_unique(level);
      }
      if let Some(level) = on {
        push_unique(level);
      }
    } else {
      if let Some(level) = off
        && !levels
          .iter()
          .any(|existing| existing.as_str().eq_ignore_ascii_case(level.as_str()))
      {
        push_unique(level);
      }
      for level in levels {
        push_unique(level);
      }
      if let Some(level) = on {
        push_unique(level);
      }
    }
    ordered
  }

  /// Wire-level selectable options exposed to chat clients in exact slider order.
  pub fn supported_levels(&self) -> Vec<String> {
    match self {
      Self::EnableThinking => vec!["off".to_string(), "on".to_string()],
      Self::ReasoningEffort { .. } => self.supported_efforts().into_iter().map(|effort| effort.0).collect(),
    }
  }

  /// Resolve a boolean or explicit string selection against an `enable_thinking` control.
  pub fn resolve_enable_thinking(&self, mode: &ReasoningMode) -> Option<bool> {
    let Self::EnableThinking = self else {
      return None;
    };
    match mode {
      ReasoningMode::Enabled => Some(true),
      ReasoningMode::Disabled => Some(false),
      ReasoningMode::Effort(level) => match level.as_str().to_ascii_lowercase().as_str() {
        "on" | "enabled" | "true" => Some(true),
        "off" | "disabled" | "false" => Some(false),
        _ => None,
      },
    }
  }

  /// Resolve a boolean or explicit effort selection against a `reasoning_effort` control.
  /// Returns the canonical approved spelling so the wire value matches the model.
  pub fn resolve_effort(&self, mode: &ReasoningMode) -> Option<ReasoningEffort> {
    let Self::ReasoningEffort { on, off, .. } = self else {
      return None;
    };
    let supported = self.supported_efforts();
    match mode {
      ReasoningMode::Effort(effort) => supported
        .iter()
        .find(|candidate| candidate.as_str() == effort.as_str())
        .or_else(|| {
          supported
            .iter()
            .find(|candidate| candidate.as_str().eq_ignore_ascii_case(effort.as_str()))
        })
        .cloned()
        .or_else(|| match effort.as_str().to_ascii_lowercase().as_str() {
          "on" | "enabled" | "true" => on.clone(),
          "off" | "disabled" | "false" => off.clone(),
          _ => None,
        }),
      ReasoningMode::Enabled => on.clone().or_else(|| supported.last().cloned()),
      ReasoningMode::Disabled => off.clone().or_else(|| supported.first().cloned()),
    }
  }

  pub fn validate(&self) -> Result<(), &'static str> {
    if let Self::ReasoningEffort { on, off, levels } = self {
      if levels.iter().any(|level| !level.is_valid())
        || on.as_ref().is_some_and(|level| !level.is_valid())
        || off.as_ref().is_some_and(|level| !level.is_valid())
      {
        return Err("reasoning_effort levels must be non-empty ASCII level names without whitespace");
      }
      if let (Some(on), Some(off)) = (on, off)
        && on.as_str().eq_ignore_ascii_case(off.as_str())
      {
        return Err("reasoning_effort requires distinct supported on and off values");
      }
      if levels.is_empty() && on.is_some() != off.is_some() {
        return Err("reasoning_effort requires distinct supported on and off values");
      }
      let supported = self.supported_efforts();
      if supported.len() < 2 {
        return Err("reasoning_effort requires at least two distinct supported levels");
      }
      if supported.len() > MAX_REASONING_LEVELS {
        return Err("reasoning_effort supports at most 16 distinct levels");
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
