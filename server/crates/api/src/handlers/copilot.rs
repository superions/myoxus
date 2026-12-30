//! Copilot SSE streaming, blob proxy, and Unsplash photo-search handlers.
//!
//! Implements the Copilot REST surface required for API-compatibility:
//! - `GET /api/copilot/chat/{session_id}/stream-object` — SSE chat stream
//! - `GET /api/copilot/chat/{session_id}/workflow` — SSE workflow stream (basic)
//! - `GET /api/copilot/chat/{session_id}/images` — image generation (not configured)
//! - `GET /api/copilot/blobs/{key}` — proxy blob download through Copilot endpoint
//! - `GET /api/unsplash/photos` — Unsplash photo search proxy

use axum::{
  extract::{Path, Query, State},
  http::StatusCode,
  response::{IntoResponse, Json, Sse, sse::Event as SseEvent},
};
use futures_util::StreamExt;
use myoxus_application::copilot::{
  context_prompt::WorkflowPromptKind,
  files::{CREATE_FILE_TOOL_NAME, create_file_tool_definition, create_file_tool_result},
  provider::{
    LlmFinishReason, LlmMessage, LlmProviderError, LlmRequest, LlmRole, LlmStreamEvent, LlmToolCallBuffer,
    LlmToolDefinition, LlmToolExecutionContext, LlmToolExecutor, execute_tool_call_with_context,
    map_provider_error_to_legacy,
  },
};
use myoxus_domain::entities::CopilotMessageRole;
use myoxus_infrastructure::copilot::embedding_store::build_context_window;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tracing::{debug, error, info, instrument, trace, warn};
use uuid::Uuid;
mod files;
pub(crate) use files::{descriptor as file_descriptor, download as download_generated_file, file_service};

use crate::state::ApiState;

/// Query parameters forwarded to the Unsplash search API.
#[derive(Debug, Deserialize)]
pub(crate) struct CopilotUnsplashQuery {
  /// Free-text search query.
  query: Option<String>,
  /// Page number (1-based).
  page: Option<u32>,
  /// Number of results per page.
  per_page: Option<u32>,
  /// Photo orientation filter (`"landscape"`, `"portrait"`, `"squarish"`).
  orientation: Option<String>,
  /// Sort order (`"relevant"` or `"latest"`).
  order_by: Option<String>,
  /// Color filter (e.g. `"black_and_white"`, `"red"`).
  color: Option<String>,
}

/// Fallback response returned when no Unsplash API key is configured.
#[derive(Debug, Serialize)]
pub(crate) struct UnsplashEmptyResponse {
  /// Total number of matching photos (always 0 for the stub).
  total: i32,
  /// Total number of result pages (always 0 for the stub).
  total_pages: i32,
  /// Empty results list.
  results: Vec<serde_json::Value>,
}

/// Query parameters for the copilot chat SSE endpoint.
///
/// The client may pass `message` (the new user prompt) and `modelId` as query
/// params.  When `message` is absent the session's existing history is replayed
/// without appending a new user turn.
#[derive(Debug, Deserialize)]
pub(crate) struct CopilotChatSseQuery {
  /// New user message to append before streaming.
  message: Option<String>,
  /// Model override (e.g. `"gpt-4o-mini"`).
  model: Option<String>,
  /// Native model ID; `model` is accepted only as the deployed ingress alias.
  #[serde(rename = "modelId")]
  model_id: Option<String>,
  reasoning: Option<bool>,
  /// Explicit model-specific reasoning level (`none`, `minimal`, `low`, `medium`, `high`, `xhigh`, `on`, `off`).
  #[serde(rename = "reasoningEffort")]
  reasoning_effort: Option<String>,
  #[serde(rename = "toolsConfig")]
  tools_config: Option<String>,
  #[serde(rename = "requestId")]
  request_id: Option<String>,
  #[serde(rename = "messageId")]
  message_id: Option<Uuid>,
  #[serde(rename = "responseId")]
  response_id: Option<Uuid>,
  #[serde(rename = "expectedStreamId")]
  expected_stream_id: Option<Uuid>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CopilotRetrievalOptions {
  search_workspace: Option<bool>,
}

/// Request-scoped chat tool dispatcher combining existing native MCP read tools
/// with the internal `create_file` executor over one [`LlmToolExecutor`] owner.
struct CopilotChatTools {
  read_tools: Option<myoxus_mcp::copilot::CopilotReadTools>,
  file_tools: Option<(std::sync::Arc<ApiState>, Uuid, String)>,
}

impl CopilotChatTools {
  fn definitions(&self, search_workspace: Option<bool>) -> Vec<LlmToolDefinition> {
    let mut tools = self
      .read_tools
      .as_ref()
      .map(|executor| executor.definitions())
      .unwrap_or_default();
    tools.retain(|tool| tool.name != "search_docs" || search_workspace != Some(false));
    if self.file_tools.is_some() {
      tools.push(create_file_tool_definition());
    }
    tools
  }
}

#[async_trait::async_trait]
impl LlmToolExecutor for CopilotChatTools {
  async fn execute(&self, tool_name: &str, arguments: &serde_json::Value) -> Result<serde_json::Value, String> {
    self.execute_with_context(tool_name, arguments, None).await
  }

  #[instrument(skip_all, fields(tool = tool_name))]
  async fn execute_with_context(
    &self,
    tool_name: &str,
    arguments: &serde_json::Value,
    context: Option<LlmToolExecutionContext>,
  ) -> Result<serde_json::Value, String> {
    if tool_name == CREATE_FILE_TOOL_NAME {
      let Some((state, user_id, locale)) = &self.file_tools else {
        return Err("File creation is unavailable in this chat".into());
      };
      let Some(context) = context.filter(|ctx| ctx.user_id == *user_id) else {
        return Err("File creation requires an authenticated chat execution context".into());
      };
      let file = file_service(state.clone(), *user_id)
        .create_for_tool_call(context, arguments, locale.clone())
        .await
        .map_err(|error| match error {
          myoxus_application::auth::AuthError::InvalidInput(message) => message,
          myoxus_application::auth::AuthError::ActionForbidden => {
            "You do not have permission to create files in this chat".into()
          }
          _ => "The file could not be created".into(),
        })?;
      return create_file_tool_result(&file).map_err(|_| "File metadata unavailable".into());
    }
    let Some(read_tools) = &self.read_tools else {
      return Err("Tool is unavailable".into());
    };
    read_tools.execute(tool_name, arguments).await
  }
}

/// Omits generic workspace/file tools for structured slide-deck generation so
/// tool calls cannot hijack NDJSON presentation output.
fn resolve_copilot_request_tools(
  workflow_prompt: WorkflowPromptKind,
  provider_supports_tools: bool,
  available_definitions: impl FnOnce() -> Vec<LlmToolDefinition>,
) -> Vec<LlmToolDefinition> {
  if !provider_supports_tools || matches!(workflow_prompt, WorkflowPromptKind::Presentation) {
    return Vec::new();
  }
  available_definitions()
}

/// `GET /api/copilot/chat/{session_id}/{endpoint}` — Copilot SSE streaming.
///
/// Accepted `endpoint` values:
/// - `"stream-object"` / `"workflow"` — real SSE chat stream via LLM provider
/// - `"images"` — returns an SSE error (image generation not configured)
///
/// **Auth**: Session cookie (`affine_session`).
///
/// **SSE event protocol**:
/// - `event: message` / `data: {"type":"text-delta","textDelta":"..."}` — client stream object
/// - `event: done` / `data: {"type":"done"}` — stream completed
/// - `event: error` / `data: {"type":"error","code":"...","message":"..."}` — error
#[instrument(skip_all)]
pub(crate) async fn copilot_chat_sse_handler(
  State(state): State<ApiState>,
  Path((session_id_str, endpoint)): Path<(String, String)>,
  Query(params): Query<CopilotChatSseQuery>,
  native_tools: Option<axum::Extension<std::sync::Arc<myoxus_mcp::tools::McpToolState>>>,
  headers: axum::http::HeaderMap,
) -> Result<impl IntoResponse, StatusCode> {
  // ── Validate endpoint ──────────────────────────────────────────────────
  if endpoint != "stream-object" && endpoint != "workflow" && endpoint != "images" {
    return Err(StatusCode::NOT_FOUND);
  }

  let generation_started = tokio::time::Instant::now();
  let session_id = Uuid::parse_str(&session_id_str).map_err(|_| StatusCode::BAD_REQUEST)?;

  // ── Authenticate ───────────────────────────────────────────────────────
  let cookies = crate::graphql::utils::parse_cookies(&headers);
  let auth_session_id = crate::graphql::utils::parse_uuid_cookie(&cookies, crate::graphql::utils::SESSION_COOKIE_NAME);
  let snapshot = if let Some(sid) = auth_session_id {
    state.auth().get_session_snapshot(sid).await.ok().flatten()
  } else {
    None
  };

  let Some(snapshot) = snapshot else {
    return Ok(make_sse_error_response(
      "UNAUTHORIZED",
      "Authentication required for copilot stream",
    ));
  };
  let user_id = snapshot.user.id;
  trace!(%user_id, %session_id, %endpoint, "copilot SSE stream requested");

  // ── Images endpoint: not configured ────────────────────────────────────
  if endpoint == "images" {
    return Ok(make_sse_error_response(
      "IMAGE_GENERATION_NOT_CONFIGURED",
      "Image generation is not configured on this server",
    ));
  }

  // ── Load copilot session ───────────────────────────────────────────────
  let copilot = state.copilot();
  let session = match copilot.get_session(session_id).await {
    Ok(s) => s,
    Err(e) => {
      warn!(%session_id, error = %e, "copilot session not found for SSE stream");
      return Ok(make_sse_error_response(
        "COPILOT_SESSION_NOT_FOUND",
        &format!("Copilot session not found: {e}"),
      ));
    }
  };

  // Ownership alone is insufficient after deletion, a workspace policy change
  // or a revoked document grant. Deny before reading history or invoking a provider.
  if crate::graphql::auth::assert_copilot_session_access(&state, user_id, &session, "copilot.stream")
    .await
    .is_err()
  {
    warn!(%session_id, %user_id, "copilot stream access denied");
    return Ok(make_sse_error_response(
      "COPILOT_ACCESS_DENIED",
      "Copilot session is unavailable or access is denied",
    ));
  }

  if let (Some(model_id), Some(alias)) = (&params.model_id, &params.model)
    && model_id != alias
  {
    return Ok(make_sse_error_response(
      "COPILOT_SESSION_INVALID_INPUT",
      "Conflicting modelId and model selections",
    ));
  }
  let (copilot_cfg, live_registry, live_embedding_provider) = state.copilot_snapshot().await;
  let available_models = copilot_cfg.chat_models();
  let selected = params
    .model_id
    .as_deref()
    .or(params.model.as_deref())
    .or(session.model.as_deref());
  let model = match selected.or_else(|| available_models.first().map(String::as_str)) {
    Some(model) if available_models.iter().any(|id| id == model) => model.to_string(),
    Some(_) => {
      return Ok(make_sse_error_response(
        "COPILOT_SESSION_INVALID_INPUT",
        "The selected model is unavailable. Choose a configured model and try again.",
      ));
    }
    None => {
      return Ok(make_sse_error_response(
        "NO_COPILOT_PROVIDER_AVAILABLE",
        "No enabled chat model is configured",
      ));
    }
  };
  let requested_reasoning: Option<myoxus_contracts::copilot::ReasoningMode> = if let Some(raw_effort) = params
    .reasoning_effort
    .as_deref()
    .map(str::trim)
    .filter(|v| !v.is_empty())
  {
    let Some(parsed) = myoxus_contracts::copilot::ReasoningMode::parse_level(raw_effort) else {
      return Ok(make_sse_error_response(
        "COPILOT_SESSION_INVALID_INPUT",
        "Invalid reasoning level selection",
      ));
    };
    Some(parsed)
  } else {
    params.reasoning.map(Into::into)
  };
  let providers = copilot_cfg
    .chat_providers()
    .into_iter()
    .filter(|(_, provider)| provider.models.contains(&model))
    .filter(|(_, provider)| match requested_reasoning {
      None => true,
      Some(mode) => provider
        .model_options
        .get(&model)
        .and_then(|options| options.reasoning_control.as_ref())
        .is_some_and(|control| match control {
          myoxus_contracts::copilot::ReasoningControl::EnableThinking => matches!(
            mode,
            myoxus_contracts::copilot::ReasoningMode::Enabled | myoxus_contracts::copilot::ReasoningMode::Disabled
          ),
          myoxus_contracts::copilot::ReasoningControl::ReasoningEffort { .. } => control.resolve_effort(mode).is_some(),
        }),
    })
    .map(|(id, _)| id.to_string())
    .collect::<Vec<_>>();
  let Some(default_provider) = providers.first().cloned() else {
    return Ok(make_sse_error_response(
      "COPILOT_SESSION_INVALID_INPUT",
      "Reasoning override is not supported for the selected model",
    ));
  };
  let fallback_chain = providers[1..].to_vec();

  // ── Append the new user message (if provided) ─────────────────────────
  let retrieval = match params
    .tools_config
    .as_deref()
    .map(serde_json::from_str::<CopilotRetrievalOptions>)
    .transpose()
  {
    Ok(options) => options.unwrap_or_default(),
    Err(_) => {
      return Ok(make_sse_error_response(
        "COPILOT_SESSION_INVALID_INPUT",
        "Invalid workspace search options",
      ));
    }
  };
  if params.request_id.is_some() && params.message.is_some() {
    return Ok(make_sse_error_response(
      "COPILOT_SESSION_INVALID_INPUT",
      "A correlated request must submit its message before generation",
    ));
  }
  if let Some(user_message) = &params.message {
    let trimmed = user_message.trim();
    if !trimmed.is_empty() {
      if let Err(e) = copilot
        .append_message(
          session_id,
          CopilotMessageRole::User,
          json!({ "text": trimmed }),
          None,
          Vec::new(),
          Vec::new(),
        )
        .await
      {
        error!(%session_id, error = %e, "failed to append user message");
        return Ok(make_sse_error_response(
          "COPILOT_SESSION_INVALID_INPUT",
          &format!("Failed to append user message: {e}"),
        ));
      }
      state.metrics().record(
        myoxus_application::metrics::MetricsCategory::Ai,
        "chat_message",
        &[("endpoint", endpoint.as_str())],
      );
    }
  }

  // ── Load message history ───────────────────────────────────────────────
  let mut messages = match copilot.generation_messages(session_id).await {
    Ok(m) => m,
    Err(e) => {
      error!(%session_id, error = %e, "failed to load copilot message history");
      return Ok(make_sse_error_response(
        "COPILOT_PROVIDER_SIDE_ERROR",
        &format!("Failed to load message history: {e}"),
      ));
    }
  };

  let selected_context = match myoxus_application::copilot::context_prompt::CopilotSelectedContext::from_params(
    messages
      .iter()
      .rev()
      .find(|message| message.role == CopilotMessageRole::User)
      .and_then(|message| message.token_usage.as_ref()),
  ) {
    Ok(context) => context,
    Err(_) => {
      return Ok(make_sse_error_response(
        "COPILOT_SESSION_INVALID_INPUT",
        "Invalid selected context",
      ));
    }
  };
  // Validate explicit references before any embedding or generation request.
  // Ignore client docContent/title; resolve the open document as metadata only.
  let mut explicit_docs = Vec::new();
  let mut current_doc_id = None;
  {
    let refs = selected_context
      .docs
      .iter()
      .flatten()
      .map(|doc| doc.doc_id.as_str())
      .chain(selected_context.current_doc_id.as_deref());
    for doc_ref in refs {
      let Some(workspace_id) = session.workspace_id else {
        return Ok(make_sse_error_response(
          "COPILOT_ACCESS_DENIED",
          "Document context unavailable",
        ));
      };
      let id = match crate::graphql::utils::resolve_doc_id(&state, workspace_id, doc_ref).await {
        Ok(id) => id,
        Err(_) => {
          return Ok(make_sse_error_response(
            "COPILOT_ACCESS_DENIED",
            "Document context unavailable",
          ));
        }
      };
      if crate::graphql::auth::assert_copilot_doc_access(&state, user_id, workspace_id, id)
        .await
        .is_err()
      {
        return Ok(make_sse_error_response(
          "COPILOT_ACCESS_DENIED",
          "Document context unavailable",
        ));
      }
      if selected_context.docs.iter().flatten().any(|doc| doc.doc_id == doc_ref) && !explicit_docs.contains(&id) {
        explicit_docs.push(id);
      }
      if selected_context.current_doc_id.as_deref() == Some(doc_ref) {
        current_doc_id = Some(id);
      }
    }
  }

  let preparation_timeout_ms = if current_doc_id.is_none()
    && explicit_docs.is_empty()
    && !selected_context.has_selection()
    && selected_context.files.as_ref().is_none_or(|files| files.is_empty())
    && messages.iter().all(|message| message.attachment_refs.is_empty())
  {
    0
  } else {
    copilot_cfg.request_timeout_ms.max(1)
  };
  let mut claimed_guard = None;
  if let Some(request_id) = &params.request_id {
    let Some(user_message_id) = params.message_id else {
      return Ok(make_sse_error_response(
        "COPILOT_SESSION_INVALID_INPUT",
        "A correlated request requires its user message target",
      ));
    };
    let now = chrono::Utc::now();
    // Preparation and retrieval have independent bounds. Reserve them in
    // addition to every provider attempt, never instead of provider time.
    let claim_timeout_ms = providers
      .iter()
      .filter_map(|id| copilot_cfg.providers.get(id))
      .fold(3000u64.saturating_add(preparation_timeout_ms), |total, provider| {
        total.saturating_add(provider.timeout_ms)
      });
    let deadline = now
      .checked_add_signed(chrono::Duration::milliseconds(
        claim_timeout_ms.clamp(1, i64::MAX as u64) as i64,
      ))
      .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
    let request = myoxus_domain::copilot_turn::CopilotTurnRequest {
      user_id,
      session_id,
      workspace_id: session.workspace_id,
      doc_id: session.doc_id,
      request_id: request_id.clone(),
      user_message_id,
      assistant_message_id: params.response_id,
      expected_stream_id: params.expected_stream_id,
      model: model.clone(),
      reasoning: requested_reasoning.map(|mode| {
        !matches!(
          mode,
          myoxus_contracts::copilot::ReasoningMode::Disabled
            | myoxus_contracts::copilot::ReasoningMode::Effort(myoxus_contracts::copilot::ReasoningEffort::None)
        )
      }),
      stream_id: Uuid::new_v4(),
      response_id: Uuid::new_v4(),
      now,
      deadline,
    };
    match copilot.claim_message_stream(&request).await {
      Ok((claim, Some(handle))) => {
        messages = claim.history;
        claimed_guard = Some(myoxus_application::copilot::CopilotStreamGuard::new(
          copilot.as_ref().clone(),
          handle,
        ));
      }
      Ok((claim, None)) => return Ok(replay_copilot_response(copilot.clone(), claim.message)),
      Err(
        myoxus_application::auth::AuthError::InvalidInput(_) | myoxus_application::auth::AuthError::ActionForbidden,
      ) => {
        return Ok(make_sse_error_response(
          "COPILOT_SESSION_INVALID_INPUT",
          "The chat turn or generation changed; reload the conversation before retrying",
        ));
      }
      Err(error) => {
        warn!(%session_id,error=%error,"copilot turn claim failed");
        return Ok(make_sse_error_response(
          "COPILOT_PROVIDER_SIDE_ERROR",
          "The response claim could not be saved",
        ));
      }
    }
  } else if params.response_id.is_some() || params.expected_stream_id.is_some() {
    return Ok(make_sse_error_response(
      "COPILOT_SESSION_INVALID_INPUT",
      "A regeneration target requires request correlation",
    ));
  }

  let workflow_prompt = WorkflowPromptKind::resolve(&endpoint, &session.metadata);
  let tool_byte_limit = state.config.mcp.document_export_max_bytes;
  let user_locale = state
    .auth()
    .get_user_preferences(user_id)
    .await
    .ok()
    .and_then(|prefs| prefs.values.locale)
    .unwrap_or_else(|| state.config.i18n.default_locale.clone());
  let tool_executor = CopilotChatTools {
    read_tools: native_tools
      .zip(session.workspace_id)
      .map(|(axum::Extension(tools), workspace)| myoxus_mcp::copilot::CopilotReadTools::new(tools, user_id, workspace)),
    file_tools: session
      .workspace_id
      .map(|_| (std::sync::Arc::new(state.clone()), user_id, user_locale)),
  };
  let provider_supports_tools = providers.iter().any(|id| live_registry.supports_tools(id, &model));
  let tools = resolve_copilot_request_tools(workflow_prompt, provider_supports_tools, || {
    tool_executor.definitions(retrieval.search_workspace)
  });
  let offered_tool_names: Vec<String> = tools.iter().map(|tool| tool.name.clone()).collect();
  let prompt_capabilities = myoxus_application::copilot::context_prompt::CopilotPromptCapabilities {
    read_doc_available: tools.iter().any(|tool| tool.name == "read_doc"),
    search_docs_available: tools.iter().any(|tool| tool.name == "search_docs"),
  };

  let (selected_prompt, image_content) = if preparation_timeout_ms == 0 {
    (None, std::collections::HashMap::new())
  } else {
    // Replay returns above without reprojecting changed source content. Only
    // the acquiring caller prepares a bounded prompt before opening generation.
    let budget = std::time::Duration::from_millis(preparation_timeout_ms);
    let started = tokio::time::Instant::now();
    let prepared = tokio::time::timeout(budget, async {
      let prompt = selected_context
        .materialize_prompt(
          myoxus_application::copilot::context_prompt::SelectedContextSources {
            docs: state.doc(),
            metadata: state.document_metadata_service().as_ref(),
            current_doc_id,
            blobs: state.blob(),
            copilot: &copilot,
            permissions: &state.permission_service(),
            session: &session,
            capabilities: prompt_capabilities,
          },
          &explicit_docs,
          state.config.mcp.document_export_max_bytes,
        )
        .await?;
      let effective = state.effective_config().await;
      let fallback = myoxus_infrastructure::mime_policy_config::MimePolicyFallback {
        allowlist: &effective.base.git_sync.mime_allowlist_admin,
        blocklist: &effective.base.git_sync.mime_blocklist_admin,
        validation_mode: &effective.base.git_sync.mime_validation_mode,
      };
      let policy = myoxus_infrastructure::mime_policy_config::resolve_mime_policy_config(
        &effective.overrides.overrides,
        &fallback,
      );
      let images = myoxus_application::copilot::context_prompt::materialize_message_images(
        &messages,
        &session,
        state.blob(),
        &state.permission_service(),
        effective.base.storage.max_upload_bytes(),
        &policy,
      )
      .await?;
      Ok::<_, myoxus_application::auth::AuthError>((prompt, images))
    })
    .await;
    match prepared {
      Ok(Ok(prompt)) if started.elapsed() <= budget => prompt,
      outcome => {
        // Explicit preparation failure is not a user disconnect/Stop. Preserve
        // its failed outcome before returning a terminal error frame.
        if let Some(mut guard) = claimed_guard.take()
          && guard
            .finish(myoxus_application::copilot::CopilotStreamOutcome::Failed)
            .await
            .is_err()
        {
          warn!(%session_id, "could not save failed context preparation");
          return Ok(make_sse_error_response(
            "COPILOT_PROVIDER_SIDE_ERROR",
            "The failed response outcome could not be saved",
          ));
        }
        return Ok(if matches!(outcome, Ok(Err(_))) {
          make_sse_error_response(
            "COPILOT_SESSION_INVALID_INPUT",
            "Selected context is unavailable or exceeds the configured output limit",
          )
        } else {
          make_sse_error_response("COPILOT_PROVIDER_TIMEOUT", "Selected context preparation timed out")
        });
      }
    }
  };

  // A configured text-only route must fail before generation; the provider
  // registry independently enforces this for every fallback adapter.
  if !image_content.is_empty()
    && !providers.iter().any(|id| {
      copilot_cfg
        .providers
        .get(id)
        .and_then(|provider| provider.model_options.get(&model))
        .is_some_and(|options| options.supports_vision)
    })
  {
    if let Some(mut guard) = claimed_guard.take() {
      guard
        .finish(myoxus_application::copilot::CopilotStreamOutcome::Failed)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    }
    return Ok(make_sse_error_response(
      "COPILOT_SESSION_INVALID_INPUT",
      "The selected model does not support image input",
    ));
  }

  // ── P101-RAG-01: Retrieve relevant document chunks for workspace context ──
  // The independent embedding transport/index may be unavailable without
  // blocking text, explicit context, or native full-text search tools.
  // Expose semantic, native FTS, and tool capabilities separately as metadata.
  let mut emit_retrieval_status = false;
  let mut semantic_state: &'static str = if live_embedding_provider.is_some() {
    "unavailable"
  } else {
    "unconfigured"
  };
  let mut semantic_available = false;
  let rag_context_block: Option<String> = 'rag: {
    if retrieval.search_workspace == Some(false) {
      break 'rag None;
    }
    emit_retrieval_status = true;
    let Some(workspace_id) = session.workspace_id else {
      debug!(%session_id, "RAG skipped: session has no workspace context");
      break 'rag None;
    };
    if live_embedding_provider.is_none() {
      semantic_state = "unconfigured";
      debug!(%session_id, "RAG skipped: embedding provider unconfigured");
      break 'rag None;
    }
    let Some(embedding_repo) = state.copilot_embedding_repo() else {
      debug!(%session_id, "RAG skipped: no embedding repo available");
      break 'rag None;
    };
    match embedding_repo
      .workspace_index_status(
        workspace_id,
        &copilot_cfg.embedding.model,
        copilot_cfg.embedding.dimensions,
      )
      .await
    {
      Ok(index) if index.embedded > 0 => {}
      Ok(index) if index.processing => {
        semantic_state = "processing";
        break 'rag None;
      }
      _ => break 'rag None,
    }
    // Extract the last user message text as the query.
    let query_text = messages
      .iter()
      .rev()
      .find(|m| m.role == CopilotMessageRole::User)
      .and_then(|m| {
        m.content
          .get("text")
          .and_then(|v| v.as_str())
          .or_else(|| m.content.as_str())
          .map(|s| s.trim().to_string())
          .filter(|s| !s.is_empty())
      });
    let Some(query_text) = query_text else {
      // Image-only prompts have no text to embed, while the semantic index itself
      // is already verified present above — keep semantic_state accurate.
      semantic_available = true;
      semantic_state = "available";
      debug!(%session_id, "RAG skipped: no non-empty user message text to embed");
      break 'rag None;
    };
    // Embed the query with a 3-second timeout so a slow embedding API does not
    // delay the chat response.
    let embedding_model = copilot_cfg.embedding.model.clone();
    let embed_result = tokio::time::timeout(
      std::time::Duration::from_secs(3),
      state.embed_copilot_query(&query_text),
    )
    .await;
    let query_vector = match embed_result {
      Ok(Ok(vector)) => vector,
      Ok(Err(e)) => {
        debug!(%session_id, error = %e, "RAG skipped: embedding provider error");
        break 'rag None;
      }
      Err(_) => {
        debug!(%session_id, "RAG skipped: embedding call timed out");
        break 'rag None;
      }
    };
    // Retrieve similar chunks (top-5) and respect a 2000-token budget.
    let search_result = embedding_repo
      .similarity_search(workspace_id, &query_vector, 5, &embedding_model, &explicit_docs)
      .await;
    match search_result {
      Ok(matches) if !matches.is_empty() => {
        semantic_available = true;
        semantic_state = "available";
        let ignored = match copilot.get_workspace_state(workspace_id).await {
          Ok(state) => state.map(|state| state.ignored_doc_ids).unwrap_or_default(),
          Err(_) => {
            return Ok(make_sse_error_response(
              "COPILOT_PROVIDER_SIDE_ERROR",
              "Workspace search policy unavailable",
            ));
          }
        };
        let mut allowed = Vec::with_capacity(matches.len());
        for candidate in matches {
          if candidate.embedding.workspace_id != workspace_id
            || candidate.embedding.source_type != myoxus_domain::entities::CopilotEmbeddingSourceType::Doc
          {
            continue;
          }
          // Productive index sources carry internal document UUIDs, not client
          // keys. Resolving them as external keys drops documents whose IDs differ.
          let id = match Uuid::parse_str(&candidate.embedding.source_id) {
            Ok(id) => id,
            Err(_) => continue,
          };
          if ignored.contains(&id) || (!explicit_docs.is_empty() && !explicit_docs.contains(&id)) {
            continue;
          }
          match crate::graphql::auth::can_read_copilot_doc(&state, user_id, workspace_id, id).await {
            Ok(true) => allowed.push(candidate),
            Ok(false) => {}
            Err(_) => {
              return Ok(make_sse_error_response(
                "COPILOT_PROVIDER_SIDE_ERROR",
                "Workspace search authorization unavailable",
              ));
            }
          }
        }
        let window = build_context_window(&allowed, 2000);
        if window.is_empty() {
          break 'rag None;
        }
        debug!(
          %session_id,
          %workspace_id,
          retrieved = allowed.len(),
          in_window = window.len(),
          "RAG: context chunks retrieved"
        );
        let mut block = String::from("Relevant workspace context (use this to inform your response):\n\n");
        for m in &window {
          block.push_str(&m.embedding.chunk_text);
          block.push_str("\n\n---\n\n");
        }
        Some(block)
      }
      Ok(_) => {
        semantic_available = true;
        semantic_state = "available";
        debug!(%session_id, %workspace_id, "RAG: no matching chunks found");
        None
      }
      Err(e) => {
        debug!(%session_id, %workspace_id, error = %e, "RAG: similarity search failed, proceeding without context");
        None
      }
    }
  };

  // ── Build LlmRequest ──────────────────────────────────────────────────

  let llm_messages = myoxus_application::copilot::context_prompt::assemble_chat_messages(
    &messages,
    session.workspace_id,
    selected_prompt,
    rag_context_block.as_deref(),
    image_content,
    workflow_prompt,
    prompt_capabilities,
  );
  let retrieval_status_payload = emit_retrieval_status.then(|| {
    let native_search_available = prompt_capabilities.search_docs_available;
    json!({
      "available": native_search_available || semantic_available,
      "nativeSearchAvailable": native_search_available,
      "semanticAvailable": semantic_available,
      "semanticState": semantic_state,
      "toolsSupported": provider_supports_tools,
      "availableTools": offered_tool_names,
    })
  });
  let mut llm_request = LlmRequest {
    reasoning: requested_reasoning,
    model: model.clone(),
    messages: llm_messages,
    temperature: Some(0.7),
    max_tokens: None,
    tools,
    metadata: json!({}),
  };

  // ── Start a message stream handle for persistence ──────────────────────
  let stream_guard = if let Some(guard) = claimed_guard {
    guard
  } else {
    let stream_handle = match copilot.start_message_stream(session_id).await {
      Ok(h) => h,
      Err(e) => {
        error!(%session_id, error = %e, "failed to start copilot message stream");
        return Ok(make_sse_error_response(
          "COPILOT_PROVIDER_SIDE_ERROR",
          &format!("Failed to start message stream: {e}"),
        ));
      }
    };
    myoxus_application::copilot::CopilotStreamGuard::new(copilot.as_ref().clone(), stream_handle)
  };

  // ── Build SSE response stream ─────────────────────────────────────────
  let copilot_for_stream = copilot.clone();
  let stream_id = stream_guard.stream_id();
  let session_id_for_stream = session_id;
  // Construct outside the generator so an unpolled/dropped body also owns cleanup.
  let registry = live_registry;
  let request_timeout_ms = copilot_cfg.request_timeout_ms;

  let sse_stream = async_stream::stream! {
    let mut guard = stream_guard;
    // Flush headers/body before provider prefill. KeepAlive can now run while
    // opening the upstream stream; dropping this body cancels that wait too.
    yield Ok::<_, std::convert::Infallible>(SseEvent::default().comment("connected"));
    if let Some(status_payload) = retrieval_status_payload {
      yield Ok(SseEvent::default().event("retrieval-status").data(status_payload.to_string()));
    }
    // One absolute deadline covers prefill, all model rounds and all tool reads.
    let deadline = generation_started + std::time::Duration::from_millis(request_timeout_ms);
    let mut chunk_count: u64 = 0;
    let mut failure: Option<LlmProviderError>;
    let mut tool_rounds = 0;
    'generation: loop {
      let mut token_stream = match tokio::time::timeout_at(deadline,
        registry.stream_with_fallback(&llm_request, &default_provider, &fallback_chain)).await {
        Ok(Ok((provider_id, stream))) => {
          info!(%session_id, %provider_id, %model, tool_rounds, "copilot model round started"); stream
        },
        Ok(Err(error)) => { failure = Some(error); break; },
        Err(_) => { failure = Some(LlmProviderError::Timeout("generation deadline exceeded".into())); break; },
      };
      let mut calls = LlmToolCallBuffer::new(tool_byte_limit);
      let mut text = String::new();
      let mut reasoning = String::new();
      let finish = loop {
        match tokio::time::timeout_at(deadline, token_stream.next()).await {
          Ok(Some(Ok(LlmStreamEvent::Text(token)))) => {
            if copilot_for_stream.append_stream_chunk(stream_id, token.clone()).await.is_err() {
              failure = Some(LlmProviderError::Upstream("Failed to save generated output".into())); break 'generation;
            }
            chunk_count += 1;
            text.push_str(&token);
            yield Ok(SseEvent::default().event("message").data(json!({"type":"text-delta","textDelta":token}).to_string()));
          },
          Ok(Some(Ok(LlmStreamEvent::Reasoning(token)))) => {
            if copilot_for_stream.append_stream_reasoning(stream_id, token.clone()).await.is_err() {
              failure = Some(LlmProviderError::Upstream("Failed to save generated output".into())); break 'generation;
            }
            reasoning.push_str(&token);
            yield Ok(SseEvent::default().event("message").data(json!({"type":"reasoning","textDelta":token}).to_string()));
          },
          Ok(Some(Ok(LlmStreamEvent::ToolCall(delta)))) => {
            if let Err(error) = calls.push(delta) { failure = Some(error); break 'generation; }
          },
          Ok(Some(Ok(LlmStreamEvent::Finish(reason)))) => break reason,
          Ok(Some(Err(error))) => { failure = Some(error); break 'generation; },
          Ok(None) => { failure = Some(LlmProviderError::Upstream("provider stream ended without a completion event".into())); break 'generation; },
          Err(_) => { failure = Some(LlmProviderError::Timeout("generation deadline exceeded".into())); break 'generation; },
        }
      };
      let calls = match calls.finish() {
        Ok(calls) => calls,
        Err(error) => { failure = Some(error); break; }
      };
      if finish != LlmFinishReason::ToolCalls {
        failure = finish.require_complete().err();
        if !calls.is_empty() { failure = Some(LlmProviderError::Upstream("provider returned tool calls without a tool completion".into())); }
        break;
      }
      if llm_request.tools.is_empty() {
        failure = Some(LlmProviderError::Unavailable("provider requested unavailable chat tool execution".into())); break;
      }
      if calls.is_empty() || calls.iter().any(|call| !llm_request.tools.iter().any(|tool| tool.name == call.name)) {
        failure = Some(LlmProviderError::InvalidRequest("provider requested an unavailable tool".into())); break;
      }
      if tool_rounds >= 8 {
        failure = Some(LlmProviderError::InvalidRequest("Tool round limit reached".into())); break;
      }
      tool_rounds += 1;
      llm_request.messages.push(LlmMessage { role: LlmRole::Assistant, content: text.into(), name: None,
        tool_call_id: None, tool_calls: calls.clone(), reasoning: (!reasoning.is_empty()).then_some(reasoning) });
      for call in calls {
        let event = match copilot_for_stream.append_stream_tool_call(stream_id, &call).await {
          Ok(event) => event,
          Err(_) => { failure = Some(LlmProviderError::Upstream("Failed to save tool call".into())); break 'generation; }
        };
        let local_id = match event["toolCallId"].as_str().and_then(|id| Uuid::parse_str(id).ok()) {
          Some(id) => id,
          None => { failure = Some(LlmProviderError::Upstream("Invalid persisted tool identity".into())); break 'generation; }
        };
        yield Ok(SseEvent::default().event("message").data(event.to_string()));
        let exec_ctx = LlmToolExecutionContext {
          user_id,
          session_id: session_id_for_stream,
          message_id: guard.message_id(),
          stream_id,
          local_call_id: local_id,
        };
        let output = match tokio::time::timeout_at(
          deadline,
          execute_tool_call_with_context(&tool_executor, &call, Some(exec_ctx)),
        ).await {
          Ok(output) => output,
          Err(_) => { failure = Some(LlmProviderError::Timeout("generation deadline exceeded".into())); break 'generation; }
        };
        let value: serde_json::Value = match output.content.as_text().and_then(|text| serde_json::from_str(text).ok()) {
          Some(value) => value,
          None => { failure = Some(LlmProviderError::Upstream("Invalid tool result".into())); break 'generation; }
        };
        let result = if let Some(error) = value.get("error").and_then(|error| error.as_str()) { Err(error.to_owned()) } else { Ok(value) };
        let event = match copilot_for_stream.append_stream_tool_result(stream_id, local_id, result).await {
          Ok(event) => event,
          Err(_) => { failure = Some(LlmProviderError::Upstream("Failed to save tool result".into())); break 'generation; }
        };
        yield Ok(SseEvent::default().event("message").data(event.to_string()));
        llm_request.messages.push(output);
      }
    }

    // ── Finalize ───────────────────────────────────────────────────────
    let outcome = if failure.is_some() { myoxus_application::copilot::CopilotStreamOutcome::Failed }
      else { myoxus_application::copilot::CopilotStreamOutcome::Completed };
    if let Err(e) = guard.finish(outcome).await {
      warn!(
        %stream_id,
        error = %e,
        "failed to finalize copilot stream"
      );
      failure = Some(LlmProviderError::Upstream("Failed to save the response outcome".into()));
    }

    debug!(
      session_id = %session_id_for_stream,
      %stream_id,
      chunk_count,
      succeeded = failure.is_none(),
      "copilot SSE stream terminated"
    );

    if let Some(error) = failure {
      let legacy = map_provider_error_to_legacy(&error, request_timeout_ms);
      let event: Result<SseEvent, std::convert::Infallible> = Ok(SseEvent::default().event("error")
        .data(json!({"type":"error","code":legacy.code,"message":legacy.message}).to_string()));
      yield event;
      return;
    }
    let done_data = json!({ "type": "done" });
    let event: Result<SseEvent, std::convert::Infallible> = Ok(SseEvent::default()
      .event("done")
      .data(done_data.to_string()));
    yield event;
  };

  Ok(
    Sse::new(sse_stream)
      .keep_alive(
        axum::response::sse::KeepAlive::new()
          .interval(std::time::Duration::from_secs(15))
          .text("keepalive"),
      )
      .into_response(),
  )
}

/// Build an SSE error response as a one-shot body (no streaming needed).
///
/// Returns a complete `text/event-stream` response with a single `error` event.
fn replay_copilot_response(
  copilot: std::sync::Arc<myoxus_application::copilot::CopilotService>,
  mut message: myoxus_domain::entities::CopilotMessage,
) -> axum::response::Response {
  let stream_id = message
    .token_usage
    .as_ref()
    .and_then(|v| v["streamId"].as_str())
    .and_then(|v| Uuid::parse_str(v).ok());
  let deadline = message
    .token_usage
    .as_ref()
    .and_then(|v| v["requestDeadline"].as_str())
    .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok());
  let stream = async_stream::stream! {
    yield Ok::<_,std::convert::Infallible>(SseEvent::default().comment("connected"));
    // A replay owns only its readback, never another caller's generation guard.
    loop {
      let usage=message.token_usage.as_ref();
      if usage.and_then(|v|v["streamId"].as_str()).and_then(|v|Uuid::parse_str(v).ok())!=stream_id {
        yield Ok(SseEvent::default().event("error").data(json!({"code":"COPILOT_SESSION_INVALID_INPUT","message":"This generation was replaced; reload the conversation"}).to_string()));return;
      }
      if usage.is_none_or(|v|v["streamStatus"]!="running") {break;}
      if deadline.is_none_or(|deadline|deadline<=chrono::Utc::now()) {
        if let Some(stream_id)=stream_id {
          let handle=myoxus_application::copilot::CopilotStreamHandle {stream_id,message_id:message.id};
          if copilot.finalize_stream(&handle,myoxus_application::copilot::CopilotStreamOutcome::Failed).await.is_err() {
            warn!(%stream_id,"could not finalize expired copilot replay");
            yield Ok(SseEvent::default().event("error").data(json!({"code":"COPILOT_PROVIDER_SIDE_ERROR","message":"The expired response outcome could not be saved"}).to_string()));return;
          }
        }
        yield Ok(SseEvent::default().event("error").data(json!({"code":"COPILOT_PROVIDER_TIMEOUT","message":"The existing generation's request deadline expired"}).to_string()));return;
      }
      tokio::time::sleep(std::time::Duration::from_millis(250)).await;
      match copilot.get_message(message.id).await {
        Ok(current)=>message=current,
        Err(_)=>{yield Ok(SseEvent::default().event("error").data(json!({"code":"COPILOT_PROVIDER_SIDE_ERROR","message":"The existing response is unavailable"}).to_string()));return;}
      }
    }
    if let Some(objects)=message.content["streamObjects"].as_array() {
      for object in objects {yield Ok(SseEvent::default().event("message").data(object.to_string()));}
    }
    if message.token_usage.as_ref().is_some_and(|v|v["streamStatus"]=="done") {
      yield Ok(SseEvent::default().event("done").data(json!({"type":"done"}).to_string()));
    }else{
      yield Ok(SseEvent::default().event("error").data(json!({"code":"COPILOT_PROVIDER_SIDE_ERROR","message":"The existing generation did not complete; start an explicit retry"}).to_string()));
    }
  };
  Sse::new(stream)
    .keep_alive(axum::response::sse::KeepAlive::new().interval(std::time::Duration::from_secs(15)))
    .into_response()
}

fn make_sse_error_response(code: &str, message: &str) -> axum::response::Response {
  let payload = json!({
    "type": "error",
    "code": code,
    "message": message,
  });
  let body = format!("event: error\ndata: {}\n\n", payload);

  (
    [
      (axum::http::header::CONTENT_TYPE, "text/event-stream"),
      (axum::http::header::CACHE_CONTROL, "no-cache"),
      (axum::http::header::CONNECTION, "keep-alive"),
    ],
    body,
  )
    .into_response()
}

/// `GET /api/copilot/blob/{user_id}/{workspace_id}/{key}` — serve a private Copilot blob.
///
/// Constructs the storage key as `{user_id}/{workspace_id}/{key}` and reads
/// the blob from the configured object storage backend.
/// Only the current owner with workspace blob-read authority may download.
/// Private output is never retained in shared caches; public shares use their
/// separate delivery route.
#[instrument(skip_all)]
pub(crate) async fn copilot_blob_handler(
  State(state): State<ApiState>,
  Path((user_id, workspace_id, key)): Path<(String, String, String)>,
  headers: axum::http::HeaderMap,
) -> Result<impl IntoResponse, StatusCode> {
  let parsed_user = Uuid::parse_str(&user_id).map_err(|_| StatusCode::BAD_REQUEST)?;
  let parsed_workspace = Uuid::parse_str(&workspace_id).map_err(|_| StatusCode::BAD_REQUEST)?;
  let normalized_key = myoxus_application::ports::blob::BlobKey::parse(&key).map_err(|_| StatusCode::BAD_REQUEST)?;
  let cookies = crate::graphql::utils::parse_cookies(&headers);
  let session_id = crate::graphql::utils::parse_uuid_cookie(&cookies, crate::graphql::utils::SESSION_COOKIE_NAME)
    .ok_or(StatusCode::UNAUTHORIZED)?;
  let snapshot = state
    .auth()
    .get_session_snapshot(session_id)
    .await
    .map_err(|_| StatusCode::UNAUTHORIZED)?
    .ok_or(StatusCode::UNAUTHORIZED)?;
  if snapshot.user.id != parsed_user {
    return Err(StatusCode::FORBIDDEN);
  }
  use myoxus_application::permission::AccessController;
  state
    .permission_service()
    .assert(
      &myoxus_application::permission::WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: parsed_workspace,
      },
      myoxus_domain::permission::WorkspaceAction::BlobsRead,
    )
    .await
    .map_err(|_| StatusCode::FORBIDDEN)?;

  let storage_key = format!("{parsed_user}/{parsed_workspace}/{}", normalized_key.as_str());
  let blob = state
    .storage()
    .read_blob(&storage_key)
    .await
    .map_err(|_| StatusCode::NOT_FOUND)?;
  let content_type = blob
    .content_type
    .clone()
    .unwrap_or_else(|| "application/octet-stream".to_string());
  let mut response = blob.data.to_vec().into_response();
  response.headers_mut().insert(
    axum::http::header::CONTENT_TYPE,
    content_type.parse().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
  );
  let filename = normalized_key
    .as_str()
    .rsplit('/')
    .next()
    .unwrap_or("download")
    .replace(['"', '\r', '\n'], "_");
  crate::handlers::blob::secure_download_headers(response.headers_mut(), &content_type, &filename)?;
  response.headers_mut().insert(
    axum::http::header::CACHE_CONTROL,
    "private, no-store"
      .parse()
      .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
  );
  response
    .headers_mut()
    .insert(axum::http::header::VARY, axum::http::HeaderValue::from_static("Cookie"));
  Ok(response)
}

/// `GET /api/unsplash/photos` — proxy photo search to the Unsplash API.
///
/// Forwards the query parameters to `https://api.unsplash.com/search/photos`
/// using the configured Unsplash client ID.  Passes through `X-RateLimit-*`
/// headers so the frontend can display rate-limit state.
///
/// When no Unsplash API key is configured, returns an empty result set
/// immediately without making a network request.
#[instrument(skip_all)]
pub(crate) async fn copilot_unsplash_photos_handler(
  State(state): State<ApiState>,
  Query(params): Query<CopilotUnsplashQuery>,
) -> Result<axum::response::Response, StatusCode> {
  let copilot_cfg = state.effective_copilot_config().await;
  let Some(key) = copilot_cfg.unsplash.key.as_deref() else {
    return Ok(
      (
        StatusCode::OK,
        Json(UnsplashEmptyResponse {
          total: 0,
          total_pages: 0,
          results: Vec::new(),
        }),
      )
        .into_response(),
    );
  };

  let mut url =
    reqwest::Url::parse("https://api.unsplash.com/search/photos").map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
  {
    let mut q = url.query_pairs_mut();
    if let Some(value) = params.query.as_deref() {
      q.append_pair("query", value);
    }
    if let Some(value) = params.page {
      q.append_pair("page", &value.to_string());
    }
    if let Some(value) = params.per_page {
      q.append_pair("per_page", &value.to_string());
    }
    if let Some(value) = params.orientation.as_deref() {
      q.append_pair("orientation", value);
    }
    if let Some(value) = params.order_by.as_deref() {
      q.append_pair("order_by", value);
    }
    if let Some(value) = params.color.as_deref() {
      q.append_pair("color", value);
    }
  }

  // P84-D-01: Use the shared HTTP client from ApiState instead of creating
  // a new reqwest::Client per request.  The shared client's default timeout
  // is configured at startup; per-request timeout is set via the request.
  let timeout = std::time::Duration::from_secs(state.config.http.proxy_timeout_seconds);
  let response = state
    .http_client()
    .get(url)
    .timeout(timeout)
    .header(reqwest::header::AUTHORIZATION, format!("Client-ID {key}"))
    .send()
    .await
    .map_err(|_| StatusCode::BAD_GATEWAY)?;
  let status = StatusCode::from_u16(response.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
  let content_type = response
    .headers()
    .get(reqwest::header::CONTENT_TYPE)
    .and_then(|v| v.to_str().ok())
    .unwrap_or("application/json")
    .to_string();
  let limit = response
    .headers()
    .get("x-ratelimit-limit")
    .and_then(|v| v.to_str().ok())
    .map(|v| v.to_string());
  let remaining = response
    .headers()
    .get("x-ratelimit-remaining")
    .and_then(|v| v.to_str().ok())
    .map(|v| v.to_string());
  let body = response.bytes().await.map_err(|_| StatusCode::BAD_GATEWAY)?;

  let mut out = axum::response::Response::new(axum::body::Body::from(body.to_vec()));
  *out.status_mut() = status;
  out.headers_mut().insert(
    axum::http::header::CONTENT_TYPE,
    content_type.parse().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
  );
  if let Some(limit) = limit {
    out.headers_mut().insert(
      "x-ratelimit-limit",
      limit.parse().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
    );
  }
  if let Some(remaining) = remaining {
    out.headers_mut().insert(
      "x-ratelimit-remaining",
      remaining.parse().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
    );
  }
  Ok(out)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn presentation_workflow_omits_chat_tools_even_when_provider_supports_them() {
    let workflow_prompt = WorkflowPromptKind::resolve("workflow", &json!({ "promptName": "workflow:presentation" }));
    assert_eq!(workflow_prompt, WorkflowPromptKind::Presentation);

    let presentation_tools =
      resolve_copilot_request_tools(workflow_prompt, true, || vec![create_file_tool_definition()]);
    assert!(presentation_tools.is_empty());

    let chat_tools =
      resolve_copilot_request_tools(WorkflowPromptKind::Chat, true, || vec![create_file_tool_definition()]);
    assert_eq!(chat_tools.len(), 1);
    assert_eq!(chat_tools[0].name, CREATE_FILE_TOOL_NAME);

    let unsupported_tools =
      resolve_copilot_request_tools(WorkflowPromptKind::Chat, false, || vec![create_file_tool_definition()]);
    assert!(unsupported_tools.is_empty());
  }
}
