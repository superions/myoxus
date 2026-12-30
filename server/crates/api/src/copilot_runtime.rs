// SPDX-License-Identifier: AGPL-3.0-or-later
//! Live hot-reload composition and caching for Copilot chat and embedding providers.

use std::sync::Arc;

use myoxus_application::copilot::provider::{LlmProvider, LlmProviderRegistry};
use tokio::sync::Mutex;

use crate::config::CopilotConfig;
use crate::runtime::llm_registry::{build_copilot_embedding_provider, build_llm_provider_registry_from_copilot};

struct CachedCopilotRuntime {
  config: CopilotConfig,
  registry: LlmProviderRegistry,
  embedding_provider: Option<Arc<dyn LlmProvider>>,
}

#[derive(Default)]
pub struct CopilotRuntime {
  current: Mutex<Option<CachedCopilotRuntime>>,
}

impl CopilotRuntime {
  /// Seed the runtime cache with an initial registry (startup build or test double).
  /// Subsequent requests reuse this registry while the effective `CopilotConfig`
  /// remains unchanged; any live configuration change rebuilds automatically.
  pub fn seed_sync(
    &self,
    config: CopilotConfig,
    registry: LlmProviderRegistry,
    additional_ca: Option<&myoxus_infrastructure::tls::ValidatedCaBundle>,
  ) {
    let embedding_provider = build_copilot_embedding_provider(&config, additional_ca);
    if let Ok(mut guard) = self.current.try_lock() {
      *guard = Some(CachedCopilotRuntime {
        config,
        registry,
        embedding_provider,
      });
    }
  }

  /// Clear the cached providers when any `copilot.*` live override changes.
  pub async fn invalidate(&self) {
    *self.current.lock().await = None;
  }

  /// Return the live LLM registry and embedding provider for `config`, rebuilding
  /// only when the effective `CopilotConfig` differs from the cached snapshot.
  pub async fn snapshot(
    &self,
    config: CopilotConfig,
    additional_ca: Option<&myoxus_infrastructure::tls::ValidatedCaBundle>,
  ) -> (LlmProviderRegistry, Option<Arc<dyn LlmProvider>>) {
    let mut guard = self.current.lock().await;
    if let Some(cached) = guard.as_ref()
      && cached.config == config
    {
      return (cached.registry.clone(), cached.embedding_provider.clone());
    }
    let (registry, _) = build_llm_provider_registry_from_copilot(&config, additional_ca);
    let embedding_provider = build_copilot_embedding_provider(&config, additional_ca);
    *guard = Some(CachedCopilotRuntime {
      config,
      registry: registry.clone(),
      embedding_provider: embedding_provider.clone(),
    });
    (registry, embedding_provider)
  }
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use crate::state::ApiState;

  fn fixture() -> crate::config::AppConfig {
    yaml_serde::from_str(include_str!("../../../config/default.yaml")).unwrap()
  }

  #[tokio::test]
  async fn copilot_runtime_hot_reloads_supports_tools_and_embeddings_without_restart() {
    let state = Arc::new(ApiState::new(fixture()));
    let (cfg_before, reg_before, emb_before) = state.copilot_snapshot().await;
    assert!(!cfg_before.enabled);
    assert!(reg_before.provider_ids().is_empty());
    assert!(emb_before.is_none());

    let mut next = state.config_overrides.read().await.clone();
    next.overrides.insert("copilot.enabled".into(), serde_json::json!(true));
    next
      .overrides
      .insert("copilot.default_provider".into(), serde_json::json!("local"));
    next.overrides.insert(
      "copilot.providers".into(),
      serde_json::json!({
        "local": {
          "enabled": true,
          "kind": "local",
          "endpoint": "http://127.0.0.1:11434/v1",
          "models": ["local"],
          "model_options": {
            "local": {
              "supports_tools": true,
              "supports_vision": true,
              "reasoning_control": {
                "type": "reasoning_effort",
                "levels": ["none", "low", "medium", "high"]
              }
            }
          },
          "timeout_ms": 30000
        }
      }),
    );
    next.overrides.insert(
      "copilot.embedding.endpoint".into(),
      serde_json::json!("http://127.0.0.1:11435/v1"),
    );
    next
      .overrides
      .insert("copilot.embedding.model".into(), serde_json::json!("embed-v1"));
    next
      .overrides
      .insert("copilot.embedding.dimensions".into(), serde_json::json!(768));

    crate::config_reload::publish_config_overrides(
      &state.config_overrides,
      next,
      Some(&state.transcription_runtime),
      Some(&state.copilot_runtime),
    )
    .await;

    let (cfg_after, reg_after, emb_after) = state.copilot_snapshot().await;
    assert!(cfg_after.enabled);
    assert_eq!(cfg_after.chat_models(), vec!["local".to_string()]);
    assert!(reg_after.supports_tools("local", "local"));
    assert!(reg_after.supports_vision("local", "local"));
    assert!(emb_after.is_some());
    assert_eq!(cfg_after.embedding.model, "embed-v1");
    assert_eq!(cfg_after.embedding.dimensions, 768);
  }
}
