// SPDX-License-Identifier: AGPL-3.0-or-later
//! Copilot provider, embedding, search integration, and transcription configuration.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

pub(super) fn default_copilot_request_timeout_ms() -> u64 {
  30_000
}

pub(super) fn default_copilot_embedding_model() -> String {
  "text-embedding-3-small".to_string()
}

pub(super) fn default_copilot_storage_prefix() -> String {
  "copilot/".to_string()
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CopilotProviderKind {
  #[serde(alias = "open-ai", alias = "openai")]
  OpenAi,
  Local,
  Custom,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct CopilotProviderConfig {
  #[serde(default)]
  pub enabled: bool,
  pub kind: CopilotProviderKind,
  pub endpoint: Option<String>,
  pub api_key: Option<String>,
  #[serde(default)]
  pub models: Vec<String>,
  /// Per-model controls; old models-only configurations retain provider defaults.
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub model_options: myoxus_contracts::copilot::CopilotModelOptionsMap,
  #[serde(default = "default_copilot_request_timeout_ms")]
  pub timeout_ms: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default, PartialEq, Eq)]
pub struct CopilotUnsplashConfig {
  pub key: Option<String>,
}

/// Configuration for the Exa web-search and crawl tools (P100-SRV-H-10a).
///
/// Configuring an executor does not by itself enable native chat tool execution.
#[derive(Debug, Clone, Deserialize, Serialize, Default, PartialEq, Eq)]
pub struct CopilotExaConfig {
  /// Exa API key for execution consumers; native chat also needs a continuation owner.
  pub key: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct CopilotEmbeddingConfig {
  /// OpenAI-compatible embedding API endpoint (e.g. `https://api.openai.com/v1`).
  /// When absent, retrieval is explicitly unavailable; selected context still works.
  pub endpoint: Option<String>,
  /// API key for the embedding endpoint.
  pub api_key: Option<String>,
  /// Embedding model name (default: "text-embedding-3-small").
  #[serde(default = "default_embedding_model")]
  pub model: String,
  /// Expected vector dimension; queries/readiness exclude other dimensions.
  #[serde(default = "default_embedding_dimensions")]
  pub dimensions: u32,
  /// Send task_type=document for indexing and task_type=query for search.
  /// Disabled for standard OpenAI endpoints that do not accept this extension.
  #[serde(default)]
  pub send_task_type: bool,
  /// Number of text chunks to embed in a single API request.
  ///
  /// Larger batches reduce round-trips but increase the risk of hitting
  /// token-limit or payload-size limits (413). Default: 20.
  #[serde(default = "default_embedding_batch_size")]
  pub batch_size: usize,
}

impl Default for CopilotEmbeddingConfig {
  fn default() -> Self {
    Self {
      endpoint: None,
      api_key: None,
      model: default_embedding_model(),
      dimensions: default_embedding_dimensions(),
      send_task_type: false,
      batch_size: default_embedding_batch_size(),
    }
  }
}

pub(super) fn default_embedding_model() -> String {
  "text-embedding-3-small".to_string()
}

pub(super) fn default_embedding_dimensions() -> u32 {
  1536
}

pub(super) fn default_embedding_batch_size() -> usize {
  20
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct CopilotConfig {
  /// Global operator switch. Provider readiness remains an independent guard.
  #[serde(default)]
  pub enabled: bool,
  pub default_provider: String,
  #[serde(default)]
  pub fallback_providers: Vec<String>,
  #[serde(default = "default_copilot_request_timeout_ms")]
  pub request_timeout_ms: u64,
  /// Default embedding model used by provider-based embedding calls.
  #[serde(default = "default_copilot_embedding_model")]
  pub embedding_model: String,
  #[serde(default)]
  pub providers: HashMap<String, CopilotProviderConfig>,
  #[serde(default)]
  pub unsplash: CopilotUnsplashConfig,
  /// Exa web-search/crawl integration config (P100-SRV-H-10a).
  #[serde(default)]
  pub exa: CopilotExaConfig,
  #[serde(default)]
  pub embedding: CopilotEmbeddingConfig,
  /// Path prefix for Copilot-generated blobs within the blob storage backend
  /// (P100-SRV-H-09a). All Copilot-produced assets (images, audio transcripts,
  /// etc.) are stored under this prefix so they can be identified and cleaned up
  /// independently of regular user blobs.
  #[serde(default = "default_copilot_storage_prefix")]
  pub storage_prefix: String,
}

impl CopilotConfig {
  /// Preserve literal model IDs and configured precedence. Enabled providers
  /// outside the default chain remain selectable, but never invent a model.
  pub fn chat_providers(&self) -> Vec<(&str, &CopilotProviderConfig)> {
    if !self.enabled {
      return Vec::new();
    }
    let mut remaining = self.providers.keys().map(String::as_str).collect::<Vec<_>>();
    remaining.sort_unstable();
    let mut seen = std::collections::HashSet::new();
    std::iter::once(self.default_provider.as_str())
      .chain(self.fallback_providers.iter().map(String::as_str))
      .chain(remaining)
      .filter(|id| seen.insert(*id))
      .filter_map(|id| {
        self
          .providers
          .get(id)
          .filter(|provider| provider.enabled)
          .map(|provider| (id, provider))
      })
      .collect()
  }

  pub fn chat_models(&self) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    self
      .chat_providers()
      .into_iter()
      .flat_map(|(_, provider)| provider.models.iter())
      .filter(|id| !id.is_empty() && seen.insert((*id).clone()))
      .cloned()
      .collect()
  }

  /// True when at least one enabled provider can serve requests (local
  /// endpoints do not require an API key; cloud/custom endpoints check key or endpoint).
  pub fn has_usable_chat_provider(&self) -> bool {
    self.providers.values().any(|provider| {
      provider.enabled
        && (provider.kind == CopilotProviderKind::Local
          || provider.api_key.as_deref().is_some_and(|key| !key.trim().is_empty()))
    })
  }
}

impl Default for CopilotConfig {
  fn default() -> Self {
    let mut providers = HashMap::new();
    providers.insert(
      "openai".to_string(),
      CopilotProviderConfig {
        enabled: false,
        kind: CopilotProviderKind::OpenAi,
        endpoint: Some("https://api.openai.com/v1".to_string()),
        api_key: None,
        models: vec![
          "gpt-4.1".to_string(),
          "gpt-4o-mini".to_string(),
          "gpt-4.1-mini".to_string(),
        ],
        model_options: BTreeMap::new(),
        timeout_ms: default_copilot_request_timeout_ms(),
      },
    );
    providers.insert(
      "local".to_string(),
      CopilotProviderConfig {
        enabled: false,
        kind: CopilotProviderKind::Local,
        endpoint: Some("http://localhost:11434/v1".to_string()),
        api_key: None,
        models: vec!["llama3.1".to_string()],
        model_options: BTreeMap::new(),
        timeout_ms: default_copilot_request_timeout_ms(),
      },
    );
    Self {
      enabled: false,
      default_provider: "openai".to_string(),
      fallback_providers: vec!["local".to_string()],
      request_timeout_ms: default_copilot_request_timeout_ms(),
      embedding_model: default_copilot_embedding_model(),
      providers,
      unsplash: CopilotUnsplashConfig::default(),
      exa: CopilotExaConfig::default(),
      embedding: CopilotEmbeddingConfig::default(),
      storage_prefix: default_copilot_storage_prefix(),
    }
  }
}

/// Live server-owned speech configuration. Credentials never enter job snapshots.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct TranscriptionConfig {
  pub enabled: bool,
  pub endpoint: String,
  pub model: String,
  pub api_key: Option<String>,
  pub language: Option<String>,
  pub request_timeout_ms: u64,
  pub max_input_bytes: u64,
  pub max_response_bytes: usize,
  pub max_duration_seconds: u64,
  pub max_concurrency: usize,
}

impl Default for TranscriptionConfig {
  fn default() -> Self {
    Self {
      enabled: false,
      endpoint: String::new(),
      model: String::new(),
      api_key: None,
      language: None,
      request_timeout_ms: 120_000,
      max_input_bytes: 104_857_600,
      max_response_bytes: 16_777_216,
      max_duration_seconds: 7200,
      max_concurrency: 2,
    }
  }
}

impl std::fmt::Debug for TranscriptionConfig {
  fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    formatter
      .debug_struct("TranscriptionConfig")
      .field("enabled", &self.enabled)
      .field("endpoint", &self.endpoint)
      .field("model", &self.model)
      .field("api_key", &self.api_key.as_ref().map(|_| "***REDACTED***"))
      .field("language", &self.language)
      .finish_non_exhaustive()
  }
}

impl TranscriptionConfig {
  pub fn configured(&self) -> bool {
    !self.endpoint.trim().is_empty() && !self.model.trim().is_empty()
  }
  /// Non-secret admission values stored in the existing durable job payload.
  pub fn execution_snapshot(&self) -> myoxus_application::transcription::TranscriptionExecutionConfig {
    myoxus_application::transcription::TranscriptionExecutionConfig {
      source: self.endpoint.trim_end_matches('/').to_string(),
      model: self.model.clone(),
      language: self.language.clone(),
      request_timeout_ms: self.request_timeout_ms,
      max_input_bytes: self.max_input_bytes,
      max_response_bytes: self.max_response_bytes,
      max_duration_seconds: self.max_duration_seconds,
      max_concurrency: self.max_concurrency,
    }
  }
}
