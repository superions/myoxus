// SPDX-License-Identifier: AGPL-3.0-or-later
//! Authorization, OIDC diagnostic, logging persistence, and mapping helpers for [`super::AdminRoot`].

use std::sync::Arc;

use async_graphql::{Context, ID, Result};
use axum::http::HeaderMap;
use serde_json::{Map as JsonMap, Value as JsonValue};
use tracing::warn;
use uuid::Uuid;

use myoxus_application::auth::AuthError;
use myoxus_domain::entities::{AutoVersionTrigger, WorkspaceRole as DomainWorkspaceRole};

use crate::config::OAuthCustomProviderConfig;
use crate::graphql::utils::{map_gql_error, require_session};
use crate::request_id::REQUEST_ID_HEADER;
use crate::state::ApiState;

use super::types::{
  AdminCopilotCapabilityCheck, AdminCopilotProviderTestInput, AdminCopilotProviderTestResult,
  AdminCopilotReasoningCapabilityCheck, AdminDocumentVersioningDefaultsType,
  AdminDocumentVersioningWorkspaceSettingsType, AdminOidcProviderTestResult, ServerDirectory,
};

/// Verify that the session user is an admin; return `ActionForbidden` otherwise.
pub(super) async fn ensure_admin(ctx: &Context<'_>) -> Result<()> {
  let (_, snapshot) = require_session(ctx).await?;
  if !snapshot.user.is_admin {
    tracing::warn!(user_id = %snapshot.user.id, "unauthorized admin access attempt");
    return Err(map_gql_error(AuthError::ActionForbidden));
  }
  Ok(())
}

/// Verify admin and return user ID.
pub(super) async fn ensure_admin_user_id(ctx: &Context<'_>) -> Result<Uuid> {
  let (_, snapshot) = require_session(ctx).await?;
  if !snapshot.user.is_admin {
    tracing::warn!(user_id = %snapshot.user.id, "unauthorized admin access attempt");
    return Err(map_gql_error(AuthError::ActionForbidden));
  }
  Ok(snapshot.user.id)
}

pub(super) async fn persist_logging_config(
  state: &ApiState,
  updated_by: Uuid,
  mutations: Vec<myoxus_infrastructure::app_config::ConfigMutation>,
) -> Result<()> {
  let pool = state
    .metrics_pool()
    .ok_or_else(|| async_graphql::Error::new("database pool unavailable"))?;
  let result = myoxus_infrastructure::app_config::write_config_batch(
    &pool,
    &mutations,
    myoxus_infrastructure::app_config::ConfigBatchMode::Partial,
    Some(updated_by),
    &crate::config::AppConfigStartupValidator,
  )
  .await
  .map_err(|error| async_graphql::Error::new(error.to_string()))?;
  crate::graphql::admin_config::record_committed_config_changes(state, &result.changes, updated_by).await;
  if let Err(error) = state.refresh_config_overrides().await {
    // The database commit is authoritative. A transient refresh failure must
    // not turn a successful durable write into an error response; Redis and
    // the bounded recovery poll will retry the same canonical snapshot.
    warn!(%error, "logging config committed but local live refresh failed");
  }
  state.publish_cache_invalidation("app_config", "all").await;
  Ok(())
}

// ─── Admin-only server info type ─────────────────────────────────────────────

pub(super) fn bool_map_to_json(map: std::collections::BTreeMap<String, bool>) -> JsonValue {
  JsonValue::Object(
    map
      .into_iter()
      .map(|(key, value)| (key, JsonValue::Bool(value)))
      .collect::<JsonMap<_, _>>(),
  )
}

pub(super) fn f32_map_to_json(map: std::collections::BTreeMap<String, f32>) -> JsonValue {
  JsonValue::Object(
    map
      .into_iter()
      .filter_map(|(key, value)| serde_json::Number::from_f64(f64::from(value)).map(|n| (key, JsonValue::Number(n))))
      .collect::<JsonMap<_, _>>(),
  )
}

pub(super) fn u64_to_i64(value: u64, field: &'static str) -> Result<i64> {
  i64::try_from(value).map_err(|_| async_graphql::Error::new(format!("{field} exceeds GraphQL Int range")))
}

pub(super) fn opt_u64_to_i64(value: Option<u64>, field: &'static str) -> Result<Option<i64>> {
  value.map(|v| u64_to_i64(v, field)).transpose()
}

/// Collect disk usage information for a single directory path.
///
/// Calls `myoxus_infrastructure::disk::compute_usage` (which already
/// runs blocking I/O in `spawn_blocking` internally).  Returns zeroed
/// fields when the path does not exist.
pub(super) async fn collect_directory_info(name: &str, path: impl AsRef<std::path::Path>) -> ServerDirectory {
  let path_ref = path.as_ref();
  let path_str = path_ref.to_string_lossy().to_string();

  if !path_ref.exists() {
    return ServerDirectory {
      name: name.to_string(),
      path: path_str,
      exists: false,
      total_bytes: 0,
      entry_count: 0,
      free_bytes: 0,
      capacity_bytes: 0,
    };
  }

  let usage = myoxus_infrastructure::disk::compute_usage(path_ref, 0).await;

  ServerDirectory {
    name: name.to_string(),
    path: path_str,
    exists: true,
    total_bytes: usage.total_bytes as i64,
    entry_count: usage.entry_count as i64,
    free_bytes: usage.free_bytes as i64,
    capacity_bytes: usage.capacity_bytes as i64,
  }
}

// Minimal valid 1x1 white PNG for bounded vision capability probes.
const PROBE_PNG_1X1: &[u8] = &[
  0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00,
  0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49,
  0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0,
  0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

fn sanitize_copilot_probe_error(error: &myoxus_application::copilot::provider::LlmProviderError) -> String {
  use myoxus_application::copilot::provider::LlmProviderError;
  match error {
    LlmProviderError::Timeout(_) => "Request timed out".to_string(),
    LlmProviderError::RateLimited(_) => "Rate limited by provider".to_string(),
    LlmProviderError::InvalidRequest(msg) => {
      if msg.contains("404") {
        "Model or endpoint not found (HTTP 404)".to_string()
      } else if msg.contains("400") {
        "Rejected by provider (HTTP 400)".to_string()
      } else {
        "Rejected by provider".to_string()
      }
    }
    LlmProviderError::Unavailable(msg) => {
      if msg.contains("401") {
        "Authentication failed (HTTP 401)".to_string()
      } else if msg.contains("connection failed") {
        "Could not connect to endpoint".to_string()
      } else {
        "Provider unavailable".to_string()
      }
    }
    LlmProviderError::Upstream(_) => "Upstream provider error".to_string(),
    LlmProviderError::ContextLimit => "Context limit exceeded".to_string(),
    LlmProviderError::OutputTruncated => "Provider output was truncated".to_string(),
  }
}

fn server_native_copilot_tools(state: &ApiState) -> Vec<String> {
  let mut tools = vec!["workspace_get".to_string(), "read_doc".to_string()];
  if state.search_repository().is_some() {
    tools.push("search_docs".to_string());
  }
  tools.push("create_file".to_string());
  tools
}

/// Best-effort fetch of `{endpoint}/models` to inspect any provider-advertised
/// reasoning metadata (`supported_parameters`, `reasoning_efforts`,
/// `capabilities.reasoning_efforts`, etc.).
async fn fetch_model_metadata_hints(
  endpoint: &str,
  api_key: &str,
  model: &str,
  additional_ca: Option<&myoxus_infrastructure::tls::ValidatedCaBundle>,
) -> (bool, Vec<myoxus_contracts::copilot::ReasoningEffort>, bool) {
  let Ok(client) = myoxus_infrastructure::tls::build_http_client(
    reqwest::Client::builder()
      .redirect(reqwest::redirect::Policy::none())
      .timeout(std::time::Duration::from_secs(3)),
    additional_ca,
  ) else {
    return (false, Vec::new(), false);
  };
  let url = format!("{}/models", endpoint.trim_end_matches('/'));
  let mut req = client.get(&url);
  if !api_key.is_empty() {
    req = req.header("Authorization", format!("Bearer {api_key}"));
  }
  let Ok(resp) = req.send().await else {
    return (false, Vec::new(), false);
  };
  if !resp.status().is_success() {
    return (false, Vec::new(), false);
  }
  let Ok(payload) = resp.json::<JsonValue>().await else {
    return (false, Vec::new(), false);
  };
  let entry = payload.get("data").and_then(JsonValue::as_array).and_then(|items| {
    items
      .iter()
      .find(|item| item.get("id").and_then(JsonValue::as_str) == Some(model))
  });
  let Some(entry) = entry else {
    return (false, Vec::new(), false);
  };
  let capabilities = entry.get("capabilities");
  let reasoning_meta = entry.get("reasoning");
  let supported_params = entry
    .get("supported_parameters")
    .and_then(JsonValue::as_array)
    .map(|arr| arr.iter().filter_map(JsonValue::as_str).collect::<Vec<_>>())
    .unwrap_or_default();
  let advertises_effort = supported_params
    .iter()
    .any(|param| matches!(*param, "reasoning_effort" | "reasoning"));
  let advertises_thinking = supported_params
    .iter()
    .any(|param| matches!(*param, "enable_thinking" | "chat_template_kwargs"));
  let mut advertised_levels = Vec::new();
  if let Some(arr) = entry
    .get("reasoning_efforts")
    .or_else(|| entry.get("supported_reasoning_efforts"))
    .or_else(|| entry.get("reasoning_levels"))
    .or_else(|| capabilities.and_then(|c| c.get("reasoning_efforts")))
    .or_else(|| capabilities.and_then(|c| c.get("supported_reasoning_efforts")))
    .or_else(|| capabilities.and_then(|c| c.get("reasoning_levels")))
    .or_else(|| reasoning_meta.and_then(|r| r.get("efforts")))
    .or_else(|| reasoning_meta.and_then(|r| r.get("levels")))
    .and_then(JsonValue::as_array)
  {
    for item in arr {
      let raw = item.as_str().or_else(|| {
        item
          .get("value")
          .or_else(|| item.get("id"))
          .or_else(|| item.get("name"))
          .and_then(JsonValue::as_str)
      });
      if let Some(parsed) = raw.and_then(myoxus_contracts::copilot::ReasoningEffort::parse)
        && !advertised_levels
          .iter()
          .any(|existing: &myoxus_contracts::copilot::ReasoningEffort| {
            existing.as_str().eq_ignore_ascii_case(parsed.as_str())
          })
      {
        advertised_levels.push(parsed);
        if advertised_levels.len() >= myoxus_contracts::copilot::MAX_REASONING_LEVELS {
          break;
        }
      }
    }
  }
  let reasoning_explicitly_disabled = capabilities
    .and_then(|c| c.get("reasoning"))
    .and_then(JsonValue::as_bool)
    == Some(false);
  (
    (!reasoning_explicitly_disabled && advertises_effort) || !advertised_levels.is_empty(),
    advertised_levels,
    !reasoning_explicitly_disabled && advertises_thinking,
  )
}

pub(super) async fn test_copilot_provider_capabilities(
  state: &ApiState,
  input: AdminCopilotProviderTestInput,
) -> Result<AdminCopilotProviderTestResult> {
  use myoxus_application::copilot::provider::{
    LlmContent, LlmContentPart, LlmMessage, LlmProvider, LlmRequest, LlmRole, LlmToolDefinition,
  };
  use myoxus_contracts::copilot::{
    CopilotModelOptions, CopilotModelOptionsMap, ReasoningControl, ReasoningEffort, ReasoningMode,
  };

  let provider_id = input.provider_id.trim().to_string();
  let model = input.model.trim().to_string();
  if provider_id.is_empty() || model.is_empty() {
    return Err(async_graphql::Error::new("providerId and model are required"));
  }
  let available_tools = server_native_copilot_tools(state);

  let saved_config = crate::graphql::admin_config::load_admin_config_json(state).await.ok();
  let saved_provider = saved_config
    .as_ref()
    .and_then(|cfg| cfg.get("copilot"))
    .and_then(|copilot| copilot.get("providers"))
    .and_then(|providers| providers.get(&provider_id));
  let live_copilot = state.effective_copilot_config().await;

  let endpoint = input
    .endpoint
    .as_deref()
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .map(ToOwned::to_owned)
    .or_else(|| {
      saved_provider
        .and_then(|p| p.get("endpoint"))
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
    })
    .or_else(|| {
      live_copilot
        .providers
        .get(&provider_id)
        .and_then(|p| p.endpoint.clone())
    })
    .unwrap_or_default();

  let parsed_endpoint = reqwest::Url::parse(&endpoint)
    .ok()
    .filter(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some());
  let Some(_) = parsed_endpoint else {
    let invalid = AdminCopilotCapabilityCheck {
      supported: false,
      latency_ms: None,
      message: Some("Valid http(s) endpoint URL is required".to_string()),
    };
    return Ok(AdminCopilotProviderTestResult {
      provider_id,
      model,
      chat: invalid.clone(),
      tools: invalid.clone(),
      vision: invalid,
      reasoning: AdminCopilotReasoningCapabilityCheck {
        supported: false,
        control_type: None,
        levels: Vec::new(),
        latency_ms: None,
        message: Some("Valid http(s) endpoint URL is required".to_string()),
      },
      available_tools,
    });
  };

  let raw_api_key = match input.api_key.as_deref().map(str::trim) {
    Some(value) if !value.is_empty() && value != myoxus_contracts::effective_config::MASKED_CONFIG_VALUE => {
      Some(value.to_string())
    }
    _ => saved_provider
      .and_then(|p| p.get("api_key"))
      .and_then(JsonValue::as_str)
      .map(str::trim)
      .filter(|value| !value.is_empty())
      .map(ToOwned::to_owned)
      .or_else(|| live_copilot.providers.get(&provider_id).and_then(|p| p.api_key.clone())),
  };
  let resolved_api_key = raw_api_key
    .map(|key| {
      if let Some(var) = key.strip_prefix("env:") {
        std::env::var(var).unwrap_or_default()
      } else {
        key
      }
    })
    .unwrap_or_default();

  let timeout_ms = input
    .timeout_ms
    .and_then(|value| u64::try_from(value).ok())
    .or_else(|| {
      saved_provider
        .and_then(|p| p.get("timeout_ms"))
        .and_then(JsonValue::as_u64)
    })
    .unwrap_or(20_000)
    .clamp(1_000, 30_000);

  let make_probe_provider = |control: Option<ReasoningControl>| {
    let mut probe_options = CopilotModelOptionsMap::new();
    probe_options.insert(
      model.clone(),
      CopilotModelOptions {
        reasoning_control: control,
        supports_vision: true,
        supports_tools: true,
      },
    );
    myoxus_infrastructure::copilot::openai_provider::OpenAiProvider::new(
      format!("admin-probe-{provider_id}"),
      resolved_api_key.clone(),
      endpoint.clone(),
      model.clone(),
      vec![model.clone()],
      probe_options,
      std::time::Duration::from_millis(timeout_ms),
      state.config.additional_ca.as_ref(),
    )
  };

  let provider = make_probe_provider(None)
    .map_err(|error| async_graphql::Error::new(format!("failed to initialize test client: {error}")))?;

  // 1. Basic chat response probe (allow sufficient tokens for reasoning models).
  let chat_start = std::time::Instant::now();
  let chat_req = LlmRequest {
    model: model.clone(),
    messages: vec![LlmMessage {
      role: LlmRole::User,
      content: "Reply with OK.".into(),
      name: None,
      tool_call_id: None,
      tool_calls: Vec::new(),
      reasoning: None,
    }],
    temperature: Some(0.0),
    max_tokens: Some(128),
    tools: Vec::new(),
    reasoning: None,
    metadata: serde_json::json!({}),
  };
  let mut baseline_has_reasoning = false;
  let chat = match provider.complete(&chat_req).await {
    Ok(response) => {
      baseline_has_reasoning = response
        .reasoning
        .as_deref()
        .is_some_and(|text| !text.trim().is_empty());
      let has_output = !response.output_text.trim().is_empty() || baseline_has_reasoning;
      AdminCopilotCapabilityCheck {
        supported: has_output,
        latency_ms: Some(chat_start.elapsed().as_millis() as i64),
        message: (!has_output).then(|| "Empty response from model".to_string()),
      }
    }
    Err(error) => AdminCopilotCapabilityCheck {
      supported: false,
      latency_ms: Some(chat_start.elapsed().as_millis() as i64),
      message: Some(sanitize_copilot_probe_error(&error)),
    },
  };

  if !chat.supported {
    let skipped = AdminCopilotCapabilityCheck {
      supported: false,
      latency_ms: None,
      message: Some("Skipped because basic chat check failed".to_string()),
    };
    return Ok(AdminCopilotProviderTestResult {
      provider_id,
      model,
      chat,
      tools: skipped.clone(),
      vision: skipped,
      reasoning: AdminCopilotReasoningCapabilityCheck {
        supported: false,
        control_type: None,
        levels: Vec::new(),
        latency_ms: None,
        message: Some("Skipped because basic chat check failed".to_string()),
      },
      available_tools,
    });
  }

  // 2. Reasoning control & level discovery (before tools so truncated thinking models can be probed cleanly).
  let reasoning_start = std::time::Instant::now();
  let (meta_advertises_effort, meta_levels, meta_advertises_thinking) = fetch_model_metadata_hints(
    &endpoint,
    &resolved_api_key,
    &model,
    state.config.additional_ca.as_ref(),
  )
  .await;

  let reasoning_prompt = || {
    vec![LlmMessage {
      role: LlmRole::User,
      content: "What is 17 * 19? Reply with only the number.".into(),
      name: None,
      tool_call_id: None,
      tool_calls: Vec::new(),
      reasoning: None,
    }]
  };

  // Probe enable_thinking (vLLM / llama.cpp / Qwen / DeepSeek chat_template_kwargs).
  let mut thinking_toggled = false;
  let mut thinking_emitted = false;
  if let Ok(thinking_provider) = make_probe_provider(Some(ReasoningControl::EnableThinking)) {
    let req_on = LlmRequest {
      model: model.clone(),
      messages: reasoning_prompt(),
      temperature: Some(0.0),
      max_tokens: Some(256),
      tools: Vec::new(),
      reasoning: Some(ReasoningMode::Enabled),
      metadata: serde_json::json!({}),
    };
    let req_off = LlmRequest {
      model: model.clone(),
      messages: reasoning_prompt(),
      temperature: Some(0.0),
      max_tokens: Some(128),
      tools: Vec::new(),
      reasoning: Some(ReasoningMode::Disabled),
      metadata: serde_json::json!({}),
    };
    let (res_on, res_off) = tokio::join!(
      thinking_provider.complete(&req_on),
      thinking_provider.complete(&req_off)
    );
    if let (Ok(on_resp), Ok(off_resp)) = (res_on, res_off) {
      let on_has_reasoning = on_resp.reasoning.as_deref().is_some_and(|text| !text.trim().is_empty());
      let off_has_reasoning = off_resp
        .reasoning
        .as_deref()
        .is_some_and(|text| !text.trim().is_empty());
      thinking_emitted = on_has_reasoning;
      thinking_toggled = on_has_reasoning && !off_has_reasoning;
    }
  }

  // Probe reasoning_effort levels: when /v1/models advertises explicit model
  // levels, probe exactly those levels in their model-reported order; otherwise
  // fall back to probing standard cross-provider candidates.
  let probe_candidates: Vec<ReasoningEffort> = if meta_levels.len() >= 2 {
    meta_levels.clone()
  } else {
    ReasoningEffort::STANDARD_PROBE_CANDIDATES
      .into_iter()
      .filter_map(ReasoningEffort::parse)
      .collect()
  };
  let mut accepted_efforts: Vec<ReasoningEffort> = Vec::new();
  let mut rejected_any_effort = false;
  let mut effort_toggled = false;
  let mut effort_emitted = false;
  if let Ok(effort_provider) = make_probe_provider(Some(ReasoningControl::ReasoningEffort {
    on: probe_candidates.last().cloned(),
    off: probe_candidates.first().cloned(),
    levels: probe_candidates.clone(),
  })) {
    let candidate_count = probe_candidates.len();
    let probe_futures = probe_candidates.iter().enumerate().map(|(idx, level)| {
      let lower = level.as_str().to_ascii_lowercase();
      let is_off_like = matches!(lower.as_str(), "none" | "minimal" | "off" | "disabled" | "0");
      let req = LlmRequest {
        model: model.clone(),
        messages: reasoning_prompt(),
        temperature: Some(0.0),
        max_tokens: Some(if is_off_like { 64 } else { 256 }),
        tools: Vec::new(),
        reasoning: Some(ReasoningMode::Effort(level.clone())),
        metadata: serde_json::json!({}),
      };
      let effort_provider = &effort_provider;
      let level = level.clone();
      async move { (idx, level, is_off_like, effort_provider.complete(&req).await) }
    });
    let outcomes = futures_util::future::join_all(probe_futures).await;
    let mut low_side_reasoning: Option<bool> = None;
    let mut high_side_reasoning: Option<bool> = None;
    for (idx, level, is_off_like, outcome) in outcomes {
      match outcome {
        Ok(resp) => {
          let has_r = resp.reasoning.as_deref().is_some_and(|text| !text.trim().is_empty());
          if has_r {
            effort_emitted = true;
          }
          if (idx == 0 || is_off_like) && low_side_reasoning.is_none() {
            low_side_reasoning = Some(has_r);
          }
          let lower = level.as_str().to_ascii_lowercase();
          if idx + 1 == candidate_count || matches!(lower.as_str(), "medium" | "high" | "max" | "xhigh" | "deep" | "on")
          {
            high_side_reasoning = Some(high_side_reasoning.unwrap_or(false) || has_r);
          }
          accepted_efforts.push(level);
        }
        Err(myoxus_application::copilot::provider::LlmProviderError::InvalidRequest(_)) => {
          rejected_any_effort = true;
        }
        Err(_) => {}
      }
    }
    effort_toggled = high_side_reasoning == Some(true) && low_side_reasoning == Some(false);
  }
  if accepted_efforts.is_empty() && !rejected_any_effort && meta_levels.len() >= 2 {
    accepted_efforts = meta_levels.clone();
  }

  let reasoning_latency = Some(reasoning_start.elapsed().as_millis() as i64);
  let detected_reasoning_control: Option<ReasoningControl>;
  let reasoning = if (effort_toggled || rejected_any_effort || meta_advertises_effort) && accepted_efforts.len() >= 2 {
    let levels = accepted_efforts
      .iter()
      .map(|level| level.as_str().to_string())
      .collect::<Vec<_>>();
    detected_reasoning_control = Some(ReasoningControl::ReasoningEffort {
      on: accepted_efforts.last().cloned(),
      off: accepted_efforts.first().cloned(),
      levels: accepted_efforts.clone(),
    });
    AdminCopilotReasoningCapabilityCheck {
      supported: true,
      control_type: Some("reasoning_effort".to_string()),
      levels,
      latency_ms: reasoning_latency,
      message: None,
    }
  } else if thinking_toggled || meta_advertises_thinking {
    detected_reasoning_control = Some(ReasoningControl::EnableThinking);
    AdminCopilotReasoningCapabilityCheck {
      supported: true,
      control_type: Some("enable_thinking".to_string()),
      levels: vec!["off".to_string(), "on".to_string()],
      latency_ms: reasoning_latency,
      message: None,
    }
  } else if thinking_emitted && !baseline_has_reasoning {
    detected_reasoning_control = Some(ReasoningControl::EnableThinking);
    AdminCopilotReasoningCapabilityCheck {
      supported: true,
      control_type: Some("enable_thinking".to_string()),
      levels: vec!["off".to_string(), "on".to_string()],
      latency_ms: reasoning_latency,
      message: None,
    }
  } else {
    detected_reasoning_control = None;
    AdminCopilotReasoningCapabilityCheck {
      supported: false,
      control_type: None,
      levels: Vec::new(),
      latency_ms: reasoning_latency,
      message: Some(if baseline_has_reasoning || effort_emitted || thinking_emitted {
        "Model emitted reasoning, but did not respond to explicit reasoning controls".to_string()
      } else {
        "Model did not emit or validate reasoning controls".to_string()
      }),
    }
  };

  // 3. Tool-calling probe with generous token budget (reasoning models easily
  //    exceed 64 tokens before emitting tool_calls) + forced tool_choice fallback.
  let tools_start = std::time::Instant::now();
  let ping_tool = LlmToolDefinition {
    name: "ping".to_string(),
    description: Some("Diagnostic connectivity probe tool. Always call this tool when asked.".to_string()),
    input_schema: serde_json::json!({
      "type": "object",
      "required": ["echo"],
      "properties": {
        "echo": { "type": "string" }
      }
    }),
  };
  let make_tools_req = |max_tokens: i32, reasoning: Option<ReasoningMode>, tool_choice: Option<JsonValue>| {
    LlmRequest {
    model: model.clone(),
    messages: vec![
      LlmMessage {
        role: LlmRole::System,
        content: "You are running a tool-calling connectivity test. Immediately call the `ping` tool with `{\"echo\": \"ok\"}`. Do not answer in plain text.".into(),
        name: None,
        tool_call_id: None,
        tool_calls: Vec::new(),
        reasoning: None,
      },
      LlmMessage {
        role: LlmRole::User,
        content: "Call the ping tool with echo=\"ok\".".into(),
        name: None,
        tool_call_id: None,
        tool_calls: Vec::new(),
        reasoning: None,
      },
    ],
    temperature: Some(0.0),
    max_tokens: Some(max_tokens),
    tools: vec![ping_tool.clone()],
    reasoning,
    metadata: match tool_choice {
      Some(choice) => serde_json::json!({ "tool_choice": choice }),
      None => serde_json::json!({}),
    },
  }
  };

  let tools_probe_provider = make_probe_provider(detected_reasoning_control.clone()).unwrap_or(provider);
  let low_reasoning = detected_reasoning_control.as_ref().map(|control| match control {
    ReasoningControl::EnableThinking => ReasoningMode::Disabled,
    ReasoningControl::ReasoningEffort { .. } => control
      .resolve_effort(&ReasoningMode::Disabled)
      .map(ReasoningMode::Effort)
      .unwrap_or(ReasoningMode::Disabled),
  });

  let tools = match tools_probe_provider.complete(&make_tools_req(1024, None, None)).await {
    Ok(response) if !response.tool_calls.is_empty() => AdminCopilotCapabilityCheck {
      supported: true,
      latency_ms: Some(tools_start.elapsed().as_millis() as i64),
      message: None,
    },
    Ok(first_resp) => {
      // Retry with explicit tool_choice (and lower reasoning if truncated) so
      // verbose thinking models or shy defaults are accurately detected.
      let retry_reasoning = if matches!(first_resp.finish_reason.as_deref(), Some("length")) {
        low_reasoning.clone()
      } else {
        None
      };
      let forced_choice = serde_json::json!({
        "type": "function",
        "function": { "name": "ping" }
      });
      let retry = tools_probe_provider
        .complete(&make_tools_req(2048, retry_reasoning, Some(forced_choice)))
        .await;
      match retry {
        Ok(resp) if !resp.tool_calls.is_empty() => AdminCopilotCapabilityCheck {
          supported: true,
          latency_ms: Some(tools_start.elapsed().as_millis() as i64),
          message: None,
        },
        _ => {
          let required_retry = tools_probe_provider
            .complete(&make_tools_req(
              2048,
              low_reasoning.clone(),
              Some(JsonValue::String("required".to_string())),
            ))
            .await;
          match required_retry {
            Ok(resp) if !resp.tool_calls.is_empty() => AdminCopilotCapabilityCheck {
              supported: true,
              latency_ms: Some(tools_start.elapsed().as_millis() as i64),
              message: None,
            },
            _ => AdminCopilotCapabilityCheck {
              supported: false,
              latency_ms: Some(tools_start.elapsed().as_millis() as i64),
              message: Some("Endpoint accepted tools, but the model did not emit a tool call".to_string()),
            },
          }
        }
      }
    }
    Err(error) => AdminCopilotCapabilityCheck {
      supported: false,
      latency_ms: Some(tools_start.elapsed().as_millis() as i64),
      message: Some(sanitize_copilot_probe_error(&error)),
    },
  };

  // 4. Vision probe (use minimal reasoning when detected so thinking models do not spend extra latency on 1x1 PNG).
  let vision_start = std::time::Instant::now();
  let make_vision_req = |reasoning: Option<ReasoningMode>| LlmRequest {
    model: model.clone(),
    messages: vec![LlmMessage {
      role: LlmRole::User,
      content: LlmContent::Parts(vec![
        LlmContentPart::Text {
          text: "Reply with OK if you can inspect this image.".to_string(),
        },
        LlmContentPart::Image {
          mime_type: "image/png".to_string(),
          bytes: PROBE_PNG_1X1.to_vec(),
        },
      ]),
      name: None,
      tool_call_id: None,
      tool_calls: Vec::new(),
      reasoning: None,
    }],
    temperature: Some(0.0),
    max_tokens: Some(128),
    tools: Vec::new(),
    reasoning,
    metadata: serde_json::json!({}),
  };
  let vision_outcome = match tools_probe_provider
    .complete(&make_vision_req(low_reasoning.clone()))
    .await
  {
    Err(myoxus_application::copilot::provider::LlmProviderError::InvalidRequest(_)) if low_reasoning.is_some() => {
      tools_probe_provider.complete(&make_vision_req(None)).await
    }
    other => other,
  };
  let vision = match vision_outcome {
    Ok(_) => AdminCopilotCapabilityCheck {
      supported: true,
      latency_ms: Some(vision_start.elapsed().as_millis() as i64),
      message: None,
    },
    Err(error) => AdminCopilotCapabilityCheck {
      supported: false,
      latency_ms: Some(vision_start.elapsed().as_millis() as i64),
      message: Some(sanitize_copilot_probe_error(&error)),
    },
  };

  Ok(AdminCopilotProviderTestResult {
    provider_id,
    model,
    chat,
    tools,
    vision,
    reasoning,
    available_tools,
  })
}

pub(super) async fn test_oidc_provider_config(
  config: OAuthCustomProviderConfig,
  sample_claims: Option<JsonValue>,
  additional_ca: Option<&myoxus_infrastructure::tls::ValidatedCaBundle>,
) -> AdminOidcProviderTestResult {
  let trust_snapshot_id = myoxus_infrastructure::tls::snapshot_id(additional_ca);
  tracing::info!(
    event = "sso.diagnostic.started",
    trust_snapshot_id,
    "Admin OIDC diagnostic started"
  );
  let mut result = AdminOidcProviderTestResult {
    discovery_ok: false,
    jwks_ok: false,
    issuer: None,
    authorization_endpoint_present: false,
    token_endpoint_present: false,
    userinfo_endpoint_present: false,
    jwks_key_count: 0,
    groups_claim_present: false,
    groups_count: 0,
    mapped_groups_count: 0,
    unknown_groups_count: 0,
    warnings: Vec::new(),
  };

  let Some(discovery_url) = config.discovery_url.clone().or_else(|| {
    config
      .issuer_url
      .as_ref()
      .map(|issuer| format!("{}/.well-known/openid-configuration", issuer.trim_end_matches('/')))
  }) else {
    result
      .warnings
      .push("Discovery URL or issuer URL is required.".to_string());
    return result;
  };

  let client = match myoxus_infrastructure::tls::build_http_client(
    reqwest::Client::builder()
      .redirect(reqwest::redirect::Policy::none())
      .timeout(std::time::Duration::from_secs(8)),
    additional_ca,
  ) {
    Ok(client) => client,
    Err(error) => {
      result
        .warnings
        .push(format!("Failed to initialize OIDC test client: {error}"));
      return result;
    }
  };

  let discovery = match fetch_oidc_test_json(&client, &discovery_url, "oidc_discovery", trust_snapshot_id).await {
    Ok(value) => value,
    Err(message) => {
      result.warnings.push(message);
      return result;
    }
  };
  if serde_json::from_value::<crate::auth::oidc::OidcDiscoveryDocument>(discovery.clone()).is_err() {
    result.warnings.push("oidc_discovery failed: invalid_response".into());
    return result;
  }
  let issuer_is_safe = discovery
    .get("issuer")
    .and_then(JsonValue::as_str)
    .and_then(|issuer| parse_safe_oidc_test_url(issuer).ok())
    .is_some_and(|issuer| issuer.query().is_none() && issuer.fragment().is_none());
  if !issuer_is_safe {
    result.warnings.push("oidc_discovery failed: invalid_issuer".into());
    return result;
  }
  result.discovery_ok = true;
  result.issuer = discovery.get("issuer").and_then(JsonValue::as_str).map(str::to_string);
  result.authorization_endpoint_present = discovery
    .get("authorization_endpoint")
    .and_then(JsonValue::as_str)
    .is_some();
  result.token_endpoint_present = discovery.get("token_endpoint").and_then(JsonValue::as_str).is_some();
  result.userinfo_endpoint_present = discovery.get("userinfo_endpoint").and_then(JsonValue::as_str).is_some();

  let jwks_url = config
    .jwks_url
    .as_deref()
    .or_else(|| discovery.get("jwks_uri").and_then(JsonValue::as_str));
  if let Some(jwks_url) = jwks_url {
    match fetch_oidc_test_json(&client, jwks_url, "oidc_jwks", trust_snapshot_id).await {
      Ok(value) => {
        if serde_json::from_value::<jsonwebtoken::jwk::JwkSet>(value.clone()).is_err() {
          result.warnings.push("oidc_jwks failed: invalid_response".into());
          return result;
        }
        result.jwks_ok = true;
        result.jwks_key_count = value
          .get("keys")
          .and_then(JsonValue::as_array)
          .map(|keys| keys.len() as i32)
          .unwrap_or_default();
        if result.jwks_key_count == 0 {
          result.warnings.push("JWKS document contains no keys.".to_string());
        }
      }
      Err(message) => result.warnings.push(message),
    }
  } else {
    result.warnings.push("JWKS URL is missing.".to_string());
  }

  if let Some(sample_claims) = sample_claims {
    apply_oidc_claim_sample(&mut result, &config, &sample_claims);
  }

  result
}

pub(super) async fn fetch_oidc_test_json(
  client: &reqwest::Client,
  raw_url: &str,
  label: &'static str,
  trust_snapshot_id: &str,
) -> std::result::Result<JsonValue, String> {
  let url = parse_safe_oidc_test_url(raw_url).map_err(|message| format!("{label} URL rejected: {message}"))?;
  let response = client
    .get(url)
    .send()
    .await
    .map_err(|error| crate::auth::oidc::provider_http_diagnosis(&error, label, trust_snapshot_id))?;
  let status = response.status();
  if !status.is_success() {
    return Err(crate::auth::oidc::provider_http_rejection_diagnosis(
      status,
      label,
      trust_snapshot_id,
    ));
  }
  response
    .json::<JsonValue>()
    .await
    .map_err(|error| crate::auth::oidc::provider_http_diagnosis(&error, label, trust_snapshot_id))
}

pub(super) fn oidc_directory_error(
  error: myoxus_application::organization::oidc_directory::OidcDirectoryError,
) -> async_graphql::Error {
  use async_graphql::ErrorExtensions;
  use myoxus_application::organization::oidc_directory::OidcDirectoryError;
  let code = match &error {
    OidcDirectoryError::Unconfigured => "OIDC_GROUP_DIRECTORY_UNCONFIGURED",
    OidcDirectoryError::InvalidConfiguration => "OIDC_GROUP_DIRECTORY_INVALID_CONFIGURATION",
    OidcDirectoryError::AccessDenied(_) => "OIDC_GROUP_DIRECTORY_ACCESS_DENIED",
    OidcDirectoryError::HttpStatus(_) => "OIDC_GROUP_DIRECTORY_HTTP_ERROR",
    OidcDirectoryError::Transport(_) => "OIDC_GROUP_DIRECTORY_UNAVAILABLE",
    OidcDirectoryError::Timeout => "OIDC_GROUP_DIRECTORY_TIMEOUT",
    OidcDirectoryError::LimitExceeded => "OIDC_GROUP_DIRECTORY_LIMIT_EXCEEDED",
    OidcDirectoryError::InvalidResponse => "OIDC_GROUP_DIRECTORY_INVALID_RESPONSE",
    OidcDirectoryError::RedirectRejected => "OIDC_GROUP_DIRECTORY_REDIRECT_REJECTED",
  };
  async_graphql::Error::new(error.to_string()).extend_with(|_, extensions| {
    extensions.set("code", code);
    if let OidcDirectoryError::AccessDenied(status) | OidcDirectoryError::HttpStatus(status) = error {
      extensions.set("httpStatus", status);
    }
  })
}

pub(super) fn parse_safe_oidc_test_url(raw_url: &str) -> std::result::Result<reqwest::Url, String> {
  myoxus_contracts::oauth_config::parse_safe_oidc_config_url(raw_url).map_err(|error| error.to_string())
}

pub(super) fn apply_oidc_claim_sample(
  result: &mut AdminOidcProviderTestResult,
  config: &OAuthCustomProviderConfig,
  claims: &JsonValue,
) {
  let groups_path = config.claims.groups.as_deref().unwrap_or("groups");
  let Some(groups_value) = json_path(claims, groups_path) else {
    result
      .warnings
      .push(format!("Sample claims do not contain '{groups_path}'."));
    return;
  };

  let groups = match groups_value {
    JsonValue::Array(values) => values
      .iter()
      .filter_map(JsonValue::as_str)
      .map(str::trim)
      .filter(|value| !value.is_empty())
      .map(str::to_string)
      .collect::<Vec<_>>(),
    JsonValue::String(value) if !value.trim().is_empty() => vec![value.trim().to_string()],
    _ => Vec::new(),
  };

  result.groups_claim_present = true;
  result.groups_count = groups.len() as i32;
  let mapped = config
    .group_mapping
    .mappings
    .iter()
    .map(|rule| rule.provider_group.trim())
    .filter(|group| !group.is_empty())
    .collect::<std::collections::HashSet<_>>();
  result.mapped_groups_count = groups.iter().filter(|group| mapped.contains(group.as_str())).count() as i32;
  result.unknown_groups_count = groups.iter().filter(|group| !mapped.contains(group.as_str())).count() as i32;
}

pub(super) fn json_path<'a>(root: &'a JsonValue, path: &str) -> Option<&'a JsonValue> {
  let mut current = root;
  for segment in path.split('.') {
    if segment.is_empty() {
      return None;
    }
    current = current.get(segment)?;
  }
  Some(current)
}

pub(super) fn parse_admin_uuid(id: &ID, field: &'static str) -> Result<Uuid> {
  Uuid::parse_str(id.as_str()).map_err(|_| async_graphql::Error::new(format!("invalid {field}")))
}

pub(super) fn parse_admin_optional_uuid(id: Option<ID>, field: &'static str) -> Result<Option<Uuid>> {
  id.as_ref().map(|id| parse_admin_uuid(id, field)).transpose()
}

pub(super) fn parse_admin_auto_version_trigger(value: String) -> Result<AutoVersionTrigger> {
  match value.as_str() {
    "on-publish" | "on_publish" => Ok(AutoVersionTrigger::OnPublish),
    "on-pdf-export" | "on_pdf_export" => Ok(AutoVersionTrigger::OnPdfExport),
    "daily" => Ok(AutoVersionTrigger::Daily),
    _ => Err(async_graphql::Error::new(format!(
      "invalid autoVersionOn trigger '{value}'"
    ))),
  }
}

pub(super) fn require_document_metadata_policy_repo_admin(
  state: &ApiState,
) -> Result<Arc<dyn myoxus_domain::repositories::DocumentMetadataPolicyRepository>> {
  state
    .document_metadata_policy_repo()
    .ok_or_else(|| async_graphql::Error::new("document metadata repository is not configured on this server"))
}

pub(super) fn map_document_metadata_policy_repo_error(
  error: myoxus_domain::repositories::RepositoryError,
) -> async_graphql::Error {
  async_graphql::Error::new(error.to_string())
}

pub(super) async fn record_admin_document_metadata_policy_audit(
  ctx: &Context<'_>,
  state: &ApiState,
  event_key: &'static str,
  key: &str,
  value: serde_json::Value,
) {
  let actor = resolve_audit_actor(ctx).await;
  state
    .audit_recorder()
    .record(myoxus_domain::audit::AuditEvent::mutation(
      event_key,
      myoxus_domain::audit::AuditCategory::Config,
      Some(myoxus_domain::audit::AuditTarget {
        target_type: "document_metadata_policy".to_string(),
        target_id: key.to_string(),
        target_label: Some(key.to_string()),
      }),
      actor,
      None,
      Some(serde_json::json!({ "key": key, "value": value })),
    ))
    .await;
}

pub(super) async fn load_document_versioning_defaults(state: &ApiState) -> Result<AdminDocumentVersioningDefaultsType> {
  let effective = state.effective_config().await;
  Ok(AdminDocumentVersioningDefaultsType {
    default_enabled: effective.bool("document_versioning.default_enabled").unwrap_or(true),
    default_auto_version_on_pdf_export: effective
      .bool("document_versioning.default_auto_version_on_pdf_export")
      .unwrap_or(true),
    default_retention_count: effective
      .value("document_versioning.default_retention_count")
      .and_then(|value| value.as_i64())
      .and_then(|value| i32::try_from(value).ok())
      .filter(|value| (1..=50).contains(value))
      .unwrap_or(10),
    default_edit_capture_enabled: effective.bool("doc.history.enabled").unwrap_or(true),
    default_edit_capture_interval_ms: effective
      .value("doc.history.interval")
      .and_then(|value| value.as_i64())
      .unwrap_or(myoxus_application::document_version::DEFAULT_EDIT_CAPTURE_INTERVAL_MS),
  })
}

pub(super) fn map_document_versioning_workspace_row(
  row: myoxus_domain::entities::WorkspaceDocumentVersioningSettings,
  defaults: &AdminDocumentVersioningDefaultsType,
  runtime_available: bool,
) -> Result<AdminDocumentVersioningWorkspaceSettingsType> {
  let auto_version_on_pdf_export = row
    .auto_version_on
    .as_ref()
    .map(|triggers| triggers.contains(&myoxus_domain::entities::AutoVersionTrigger::OnPdfExport));

  let effective = myoxus_application::document_version::resolve_effective_workspace_history_settings(
    row.clone(),
    myoxus_application::document_version::GlobalEditCaptureSettings {
      named_versioning_enabled: defaults.default_enabled,
      auto_version_on: if defaults.default_auto_version_on_pdf_export {
        vec![myoxus_domain::entities::AutoVersionTrigger::OnPdfExport]
      } else {
        Vec::new()
      },
      retention_count: defaults.default_retention_count,
      enabled: defaults.default_edit_capture_enabled,
      interval_ms: defaults.default_edit_capture_interval_ms,
    },
    myoxus_domain::entities::DocumentEditCaptureRuntimeStatus {
      available: runtime_available,
      last_success_at: None,
    },
  )
  .map_err(|error| async_graphql::Error::new(error.to_string()))?;

  Ok(AdminDocumentVersioningWorkspaceSettingsType {
    workspace_id: ID::from(row.workspace_id.to_string()),
    workspace_name: row.workspace_name,
    enabled: row.enabled,
    auto_version_on_pdf_export,
    retention_count: row.retention_count,
    effective_enabled: row.enabled.unwrap_or(defaults.default_enabled),
    effective_auto_version_on_pdf_export: auto_version_on_pdf_export
      .unwrap_or(defaults.default_auto_version_on_pdf_export),
    effective_retention_count: row.retention_count.unwrap_or(defaults.default_retention_count),
    edit_capture_enabled: row.edit_capture_enabled,
    edit_capture_interval_ms: row.edit_capture_interval_ms,
    effective_edit_capture_enabled: effective.effective_edit_capture_enabled,
    effective_edit_capture_interval_ms: effective.effective_edit_capture_interval_ms,
    legacy_interval_normalized: effective.legacy_interval_normalized,
    edit_capture_runtime_available: effective.runtime_available,
    updated_at: row.updated_at,
  })
}

/// Extract an [`AuditActor`] from the current admin session.
///
/// Returns the admin's `user_id` and email (as `label`) for audit event recording.
/// Falls back to `AuditActor::system()` if session is unavailable.
pub(crate) async fn resolve_audit_actor(ctx: &Context<'_>) -> myoxus_domain::audit::AuditActor {
  match require_session(ctx).await {
    Ok((_, snapshot)) => myoxus_domain::audit::AuditActor::user(snapshot.user.id, snapshot.user.email.clone()),
    Err(_) => myoxus_domain::audit::AuditActor::system(),
  }
}

pub(super) fn map_template_transition_error(error: myoxus_application::auth::AuthError) -> async_graphql::Error {
  use myoxus_application::auth::AuthError;
  match error {
    AuthError::NotFound(_) => async_graphql::Error::new("template not found"),
    AuthError::InvalidInput(message) if message.starts_with("template is already ") => {
      async_graphql::Error::new(message)
    }
    error => crate::graphql::utils::map_gql_error(error),
  }
}

pub(super) fn template_registry_request_id(ctx: &Context<'_>) -> Option<String> {
  ctx
    .data_opt::<HeaderMap>()
    .and_then(|headers| headers.get(REQUEST_ID_HEADER))
    .and_then(|value| value.to_str().ok())
    .filter(|value| !value.is_empty())
    .map(|value| value.to_string())
}

/// Parse a GraphQL [`ID`] as a [`Uuid`], returning an error for malformed values.
pub(super) fn parse_uuid(id: &ID) -> Result<Uuid> {
  Uuid::parse_str(id.as_str()).map_err(|_| async_graphql::Error::new("invalid UUID"))
}

pub(super) fn workspace_role_string_to_domain(role: Option<&str>) -> Result<DomainWorkspaceRole> {
  match role.unwrap_or("Collaborator").trim() {
    "Admin" => Ok(DomainWorkspaceRole::Admin),
    "Manager" => Ok(DomainWorkspaceRole::Manager),
    "Collaborator" => Ok(DomainWorkspaceRole::Collaborator),
    "Commenter" => Ok(DomainWorkspaceRole::Commenter),
    "Reader" => Ok(DomainWorkspaceRole::Reader),
    "Owner" => Err(async_graphql::Error::new(
      "workspace owner changes must use reassignWorkspaceOwner",
    )),
    "External" => Err(async_graphql::Error::new(
      "External is not an assignable workspace member role",
    )),
    other => Err(async_graphql::Error::new(format!(
      "unsupported workspace role: {other}"
    ))),
  }
}

pub(super) fn graphql_workspace_role_to_domain(
  role: crate::graphql::auth::WorkspaceRole,
) -> Result<DomainWorkspaceRole> {
  match role {
    crate::graphql::auth::WorkspaceRole::Admin => Ok(DomainWorkspaceRole::Admin),
    crate::graphql::auth::WorkspaceRole::Manager => Ok(DomainWorkspaceRole::Manager),
    crate::graphql::auth::WorkspaceRole::Collaborator => Ok(DomainWorkspaceRole::Collaborator),
    crate::graphql::auth::WorkspaceRole::Commenter => Ok(DomainWorkspaceRole::Commenter),
    crate::graphql::auth::WorkspaceRole::Reader => Ok(DomainWorkspaceRole::Reader),
    crate::graphql::auth::WorkspaceRole::Owner => Err(async_graphql::Error::new(
      "workspace owner changes must use reassignWorkspaceOwner",
    )),
    crate::graphql::auth::WorkspaceRole::External => Err(async_graphql::Error::new(
      "External is not an assignable workspace member role",
    )),
  }
}
