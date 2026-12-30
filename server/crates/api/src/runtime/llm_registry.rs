// SPDX-License-Identifier: AGPL-3.0-or-later
//! LLM and embedding provider assembly from effective [`CopilotConfig`].

use std::sync::Arc;

use myoxus_application::copilot::provider::{LlmProvider, LlmProviderRegistry};
use myoxus_infrastructure::copilot::openai_provider::OpenAiProvider;

use crate::config::{AppConfig, CopilotConfig, CopilotProviderKind};

fn resolve_env_secret(raw: &str) -> String {
  if let Some(env_var) = raw.strip_prefix("env:") {
    std::env::var(env_var).unwrap_or_default()
  } else {
    raw.to_string()
  }
}

/// Build the LLM provider registry from an effective [`CopilotConfig`] and TLS trust bundle.
pub fn build_llm_provider_registry_from_copilot(
  copilot: &CopilotConfig,
  additional_ca: Option<&myoxus_infrastructure::tls::ValidatedCaBundle>,
) -> (LlmProviderRegistry, Option<String>) {
  let mut registry = LlmProviderRegistry::new();
  let mut default_model: Option<String> = None;

  for (id, provider_config) in &copilot.providers {
    if !provider_config.enabled {
      tracing::debug!(provider = %id, "copilot provider disabled, skipping");
      continue;
    }

    let Some(ref endpoint) = provider_config.endpoint else {
      tracing::warn!(provider = %id, "copilot provider enabled but no endpoint configured, skipping");
      continue;
    };
    if endpoint.trim().is_empty() {
      tracing::warn!(provider = %id, "copilot provider enabled but endpoint is empty, skipping");
      continue;
    }

    let api_key = provider_config
      .api_key
      .as_deref()
      .map(resolve_env_secret)
      .unwrap_or_default();
    let model = provider_config
      .models
      .first()
      .cloned()
      .unwrap_or_else(|| "gpt-4.1".to_string());
    let timeout = std::time::Duration::from_millis(provider_config.timeout_ms.max(1));

    if id == &copilot.default_provider {
      default_model = Some(model.clone());
    }

    match provider_config.kind {
      CopilotProviderKind::OpenAi | CopilotProviderKind::Local | CopilotProviderKind::Custom => {
        match OpenAiProvider::new(
          id.clone(),
          api_key,
          endpoint.clone(),
          model,
          provider_config.models.clone(),
          provider_config.model_options.clone(),
          timeout,
          additional_ca,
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
      default = %copilot.default_provider,
      default_model = ?default_model,
      "copilot LLM provider registry ready"
    );
  }

  (registry, default_model)
}

/// Build the LLM provider registry from a full startup [`AppConfig`].
pub fn build_llm_provider_registry(config: &AppConfig) -> (LlmProviderRegistry, Option<String>) {
  build_llm_provider_registry_from_copilot(&config.copilot, config.additional_ca.as_ref())
}

/// Build the embedding provider transport from an effective [`CopilotConfig`].
pub fn build_copilot_embedding_provider(
  copilot: &CopilotConfig,
  additional_ca: Option<&myoxus_infrastructure::tls::ValidatedCaBundle>,
) -> Option<Arc<dyn LlmProvider>> {
  let cfg = &copilot.embedding;
  let endpoint = cfg.endpoint.as_deref().map(str::trim).filter(|v| !v.is_empty())?;
  let key = cfg.api_key.as_deref().map(resolve_env_secret).unwrap_or_default();
  OpenAiProvider::new(
    "copilot-embedding".into(),
    key,
    endpoint.to_string(),
    cfg.model.clone(),
    vec![cfg.model.clone()],
    Default::default(),
    std::time::Duration::from_millis(copilot.request_timeout_ms.max(1)),
    additional_ca,
  )
  .ok()
  .map(|provider| {
    Arc::new(
      provider
        .with_embedding_dimensions(cfg.dimensions)
        .with_embedding_task_type(cfg.send_task_type),
    ) as Arc<dyn LlmProvider>
  })
}
