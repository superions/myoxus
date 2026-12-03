// SPDX-License-Identifier: AGPL-3.0-or-later
//! Startup LLM provider registry assembly from [`AppConfig`].

use std::sync::Arc;

use myoxus_application::copilot::provider::LlmProviderRegistry;
use myoxus_infrastructure::copilot::openai_provider::OpenAiProvider;

use crate::config::AppConfig;

/// Build the LLM provider registry from the copilot config section.
///
/// Iterates over all configured providers and instantiates the appropriate
/// `LlmProvider` implementation for each enabled entry.  Providers that fail
/// to initialise are logged at `warn` level and skipped -- the server still
/// starts but without that provider in the registry.
pub fn build_llm_provider_registry(config: &AppConfig) -> (LlmProviderRegistry, Option<String>) {
  use crate::config::CopilotProviderKind;

  let mut registry = LlmProviderRegistry::new();
  let mut default_model: Option<String> = None;

  for (id, provider_config) in &config.copilot.providers {
    if !provider_config.enabled {
      tracing::debug!(provider = %id, "copilot provider disabled, skipping");
      continue;
    }

    let Some(ref endpoint) = provider_config.endpoint else {
      tracing::warn!(provider = %id, "copilot provider enabled but no endpoint configured, skipping");
      continue;
    };

    // Resolve api_key: if prefixed with "env:", read from the environment.
    let api_key = provider_config
      .api_key
      .as_ref()
      .and_then(|key| {
        if let Some(env_var) = key.strip_prefix("env:") {
          std::env::var(env_var).ok()
        } else {
          Some(key.clone())
        }
      })
      .unwrap_or_default();
    let model = provider_config
      .models
      .first()
      .cloned()
      .unwrap_or_else(|| "gpt-4.1".to_string());
    let timeout = std::time::Duration::from_millis(provider_config.timeout_ms);

    if id == &config.copilot.default_provider {
      default_model = Some(model.clone());
    }

    match provider_config.kind {
      CopilotProviderKind::OpenAi | CopilotProviderKind::Local | CopilotProviderKind::Custom => {
        // All three kinds use the OpenAI-compatible chat completions protocol.
        match OpenAiProvider::new(
          id.clone(),
          api_key,
          endpoint.clone(),
          model,
          provider_config.models.clone(),
          provider_config.model_options.clone(),
          timeout,
          config.additional_ca.as_ref(),
        ) {
          Ok(provider) => {
            tracing::info!(
              provider = %id,
              kind = ?provider_config.kind,
              endpoint = %endpoint,
              model_count = provider_config.models.len(),
              "registered copilot LLM provider"
            );
            registry.register(Arc::new(provider));
          }
          Err(e) => {
            tracing::warn!(
              provider = %id,
              error = %e,
              "failed to initialise copilot LLM provider, skipping"
            );
          }
        }
      }
    }
  }

  let ids = registry.provider_ids();
  if ids.is_empty() {
    tracing::info!("no copilot LLM providers registered (copilot AI features will be unavailable)");
  } else {
    tracing::info!(
      providers = ?ids,
      default = %config.copilot.default_provider,
      default_model = ?default_model,
      "copilot LLM provider registry ready"
    );
  }

  (registry, default_model)
}
