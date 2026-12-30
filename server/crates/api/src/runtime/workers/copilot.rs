// SPDX-License-Identifier: AGPL-3.0-or-later
//! Copilot AI background queue `JobHandler`.

use std::sync::Arc;

use myoxus_application::copilot::CopilotService;
use myoxus_application::doc::DocService;

use crate::state::ApiState;

/// Copilot queue handler.
///
/// Handles:
/// - `"copilot.generateTitle"` — generate a title for a copilot session
/// - `"copilot.cleanExpiredSessions"` — delete soft-deleted sessions older than 30 days
/// - `"copilot.generateEmbeddings"` — enqueue productive workspace source jobs
/// - `"copilot.session.deleteDoc"` — null out doc_id in sessions referencing a deleted doc
/// - `"copilot.session.cleanupEmptySessions"` — delete sessions with no messages older than 30 days
/// - `"copilot.session.generateMissingTitles"` — enqueue generateTitle for untitled sessions
/// - `"copilot.embedding.add"` — extract text from source, chunk, embed, store
/// - `"copilot.embedding.delete"` — delete embeddings for a source document
/// - `"copilot.embedding.refresh"` — delete + re-add embeddings for a source
/// - `"copilot.embedding.bulkIndex"` — enqueue embedding.add for all docs in a workspace
/// - `"copilot.embedding.cleanOrphans"` — remove embeddings for deleted sources
/// - `"copilot.transcript.generate"` — load audio blob, transcribe via the speech port, store result
/// - `"copilot.transcript.delete"` — delete canonical result content, retaining source audio
/// - `"copilot.transcript.refresh"` — replace the result only after successful recognition
/// - `"copilot.transcript.bulkProcess"` — enqueue generate for all audio blobs in a workspace
pub struct CopilotQueueHandler {
  pub copilot_service: Arc<CopilotService>,
  pub provider_registry: myoxus_application::copilot::provider::LlmProviderRegistry,
  pub transcription_state: ApiState,
  pub copilot_config: crate::config::CopilotConfig,
  pub default_model: Option<String>,
  pub queue: myoxus_worker::RedisQueue,
  pub embedding_repo: Arc<myoxus_infrastructure::copilot::embedding_store::SqlxCopilotEmbeddingRepository>,
  pub doc_service: Arc<DocService>,
  pub blob_service: Arc<myoxus_application::ports::blob_service::BlobService>,
}

#[async_trait::async_trait]
impl myoxus_worker::JobHandler for CopilotQueueHandler {
  fn queue_name(&self) -> &str {
    "copilot"
  }

  async fn recover(&self, max_attempts: u32, dispatch_seconds: u32) -> Result<(), String> {
    self
      .transcription_state
      .context_ingestion()
      .await
      .map_err(|_| "context recovery unavailable".to_string())?
      .recover()
      .await
      .map_err(|_| "context recovery failed".to_string())?;
    self
      .transcription_state
      .transcription_pipeline()
      .map_err(|error| error.to_string())?
      .recover(myoxus_application::transcription::pipeline::TranscriptionJobPolicy {
        max_attempts,
        dispatch_seconds,
      })
      .await
      .map_err(|error| error.to_string())
  }

  async fn process(&self, job: &myoxus_worker::Job) -> Result<Option<serde_json::Value>, myoxus_worker::JobError> {
    use myoxus_worker::JobError;
    let job_name = job.name.as_str();
    tracing::info!(job_id = %job.id, job_name, queue = "copilot", "processing copilot job");

    match job_name {
      "copilot.context.ingest" => {
        let input = serde_json::from_value(job.data.clone())
          .map_err(|_| JobError::Permanent("invalid context input identity".into()))?;
        self
          .transcription_state
          .context_ingestion()
          .await
          .map_err(|_| JobError::Retryable("context worker unavailable".into()))?
          .execute(input)
          .await
          .map_err(|_| JobError::Retryable("context execution failed".into()))?;
        Ok(None)
      }
      "copilot.generateTitle" => {
        use myoxus_application::copilot::provider::{LlmMessage, LlmProviderError, LlmRequest, LlmRole};
        use myoxus_domain::entities::CopilotMessageRole;

        // Generate a display title for a copilot session based on its messages.
        let session_id: uuid::Uuid = job.data["sessionId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("copilot.generateTitle missing sessionId".to_string()))
          .and_then(|s| {
            s.parse()
              .map_err(|_| JobError::Permanent(format!("invalid sessionId: {s}")))
          })?;

        // 2. Fetch session — skip if already titled or not found.
        let session = match self.copilot_service.get_session(session_id).await {
          Ok(s) => s,
          Err(e) => {
            tracing::warn!(job_id = %job.id, %session_id, error = %e, "copilot.generateTitle: session not found, skipping");
            return Ok(None);
          }
        };
        if session.title.as_ref().is_some_and(|t| !t.trim().is_empty()) {
          tracing::debug!(job_id = %job.id, %session_id, "copilot.generateTitle: session already has a title, skipping");
          return Ok(None);
        }

        // 3. Fetch messages — skip if none.
        let messages = self
          .copilot_service
          .list_messages(session_id, 10, 0)
          .await
          .map_err(|e| JobError::Retryable(format!("failed to list messages: {e}")))?;
        if messages.is_empty() {
          tracing::debug!(job_id = %job.id, %session_id, "copilot.generateTitle: no messages, skipping");
          return Ok(None);
        }

        // 4. Resolve live Copilot config and providers (hot-reloaded without restart).
        let (live_copilot, live_registry, _) = self.transcription_state.copilot_snapshot().await;
        let active_registry = if !live_registry.provider_ids().is_empty() {
          &live_registry
        } else {
          &self.provider_registry
        };
        if active_registry.provider_ids().is_empty() {
          tracing::warn!(job_id = %job.id, %session_id, "copilot.generateTitle: no AI providers configured, skipping");
          return Ok(None);
        }

        // 5. Format conversation as prompt.
        let mut conversation = String::new();
        for msg in &messages {
          let role_label = match msg.role {
            CopilotMessageRole::User => "User",
            CopilotMessageRole::Assistant => "Assistant",
            CopilotMessageRole::System => "System",
            CopilotMessageRole::Tool => "Tool",
          };
          let text = msg
            .content
            .get("text")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or_else(|| msg.content.as_str().map(|s| s.to_string()))
            .unwrap_or_else(|| msg.content.to_string());
          conversation.push_str(&format!("{role_label}: {text}\n"));
        }

        let prompt = format!(
          "Based on the following conversation, generate a concise title (5-10 words, no quotes):\n\n{conversation}"
        );

        // 6. Build the LLM request.
        let model = live_copilot
          .chat_models()
          .into_iter()
          .next()
          .or_else(|| self.default_model.clone())
          .unwrap_or_else(|| "gpt-4o-mini".to_string());
        let llm_request = LlmRequest {
          reasoning: None,
          model,
          messages: vec![LlmMessage {
            role: LlmRole::User,
            content: prompt.into(),
            name: None,
            tool_calls: Vec::new(),
            reasoning: None,
            tool_call_id: None,
          }],
          temperature: Some(0.3),
          max_tokens: Some(30),
          tools: Vec::new(),
          metadata: serde_json::json!({}),
        };

        // 7. Call the provider registry.
        let result = active_registry
          .complete_with_fallback(
            &llm_request,
            &live_copilot.default_provider,
            &live_copilot.fallback_providers,
          )
          .await;

        let (_provider_id, response) = match result {
          Ok(r) => r,
          Err(LlmProviderError::InvalidRequest(msg)) => {
            tracing::warn!(job_id = %job.id, %session_id, error = %msg, "copilot.generateTitle: permanent provider error");
            return Err(JobError::Permanent(format!("AI provider config error: {msg}")));
          }
          Err(
            LlmProviderError::Unavailable(msg) | LlmProviderError::RateLimited(msg) | LlmProviderError::Timeout(msg),
          ) => {
            tracing::warn!(job_id = %job.id, %session_id, error = %msg, "copilot.generateTitle: retryable provider error");
            return Err(JobError::Retryable(format!("AI provider error: {msg}")));
          }
          Err(LlmProviderError::Upstream(msg)) => {
            tracing::warn!(job_id = %job.id, %session_id, error = %msg, "copilot.generateTitle: upstream provider error");
            return Err(JobError::Permanent(format!("AI provider upstream error: {msg}")));
          }
          Err(error @ (LlmProviderError::ContextLimit | LlmProviderError::OutputTruncated)) => {
            return Err(JobError::Permanent(error.to_string()));
          }
        };

        // 8. Extract and clean the title.
        let raw_title = response.output_text.trim().to_string();
        if raw_title.is_empty() {
          tracing::warn!(job_id = %job.id, %session_id, "copilot.generateTitle: AI returned empty title, skipping");
          return Ok(None);
        }
        let generated_title = raw_title.trim_matches('"').trim_matches('\'').trim().to_string();

        tracing::info!(
          job_id = %job.id,
          %session_id,
          title = %generated_title,
          "copilot.generateTitle: updating session with AI-generated title"
        );

        // 9. Update the session title.
        self
          .copilot_service
          .update_session(session_id, Some(generated_title.clone()), None, None, None, None)
          .await
          .map_err(|e| JobError::Retryable(format!("failed to update session title: {e}")))?;

        Ok(Some(serde_json::json!({ "title": generated_title })))
      }

      "copilot.cleanExpiredSessions" => {
        let rows_affected = self
          .copilot_service
          .purge_deleted_sessions_before(chrono::Utc::now() - chrono::Duration::days(30))
          .await
          .map_err(|error| JobError::Retryable(format!("copilot.cleanExpiredSessions: {error}")))?;
        tracing::info!(job_id = %job.id, rows_affected, "copilot.cleanExpiredSessions: removed expired sessions");
        Ok(Some(serde_json::json!({ "rows_affected": rows_affected })))
      }

      "copilot.generateEmbeddings" => self.handle_embedding_bulk_index(job).await,

      // ── Session lifecycle jobs (P35-B-03) ──────────────────────────────
      "copilot.session.deleteDoc" => {
        // When a doc is deleted, null out doc_id in sessions that referenced it.
        let doc_id: uuid::Uuid = job.data["docId"]
          .as_str()
          .ok_or_else(|| JobError::Permanent("copilot.session.deleteDoc missing docId".to_string()))
          .and_then(|s| {
            s.parse()
              .map_err(|_| JobError::Permanent(format!("copilot.session.deleteDoc: invalid docId: {s}")))
          })?;

        let updated = self
          .copilot_service
          .clear_session_document(doc_id)
          .await
          .map_err(|error| JobError::Retryable(format!("copilot.session.deleteDoc: {error}")))?;
        tracing::info!(job_id = %job.id, %doc_id, updated, "copilot.session.deleteDoc: cleared doc_id references");
        Ok(Some(serde_json::json!({ "updated": updated })))
      }

      "copilot.session.cleanupEmptySessions" => {
        // Delete sessions with no messages that were created more than 30 days ago.
        let deleted = self
          .copilot_service
          .purge_empty_sessions_before(chrono::Utc::now() - chrono::Duration::days(30))
          .await
          .map_err(|error| JobError::Retryable(format!("copilot.session.cleanupEmptySessions: {error}")))?;
        tracing::info!(job_id = %job.id, deleted, "copilot.session.cleanupEmptySessions: removed empty stale sessions");
        Ok(Some(serde_json::json!({ "deleted": deleted })))
      }

      "copilot.session.generateMissingTitles" => {
        // Find sessions without titles that have at least one message, enqueue
        // generateTitle jobs for each (capped at 100 per run to avoid overload).
        let sessions = self
          .copilot_service
          .list_untitled_session_ids(100)
          .await
          .map_err(|error| JobError::Retryable(format!("copilot.session.generateMissingTitles: {error}")))?;

        let mut enqueued = 0u64;
        for session_id in &sessions {
          match self
            .queue
            .enqueue(
              "copilot",
              "copilot.generateTitle",
              serde_json::json!({ "sessionId": session_id.to_string() }),
              myoxus_worker::JobOptions::default(),
            )
            .await
          {
            Ok(_) => enqueued += 1,
            Err(e) => {
              tracing::warn!(job_id = %job.id, %session_id, error = %e, "copilot.session.generateMissingTitles: failed to enqueue generateTitle");
            }
          }
        }

        tracing::info!(job_id = %job.id, found = sessions.len(), enqueued, "copilot.session.generateMissingTitles: completed");
        Ok(Some(
          serde_json::json!({ "found": sessions.len(), "enqueued": enqueued }),
        ))
      }

      // ── P61-A: Embedding pipeline ─────────────────────────────────────
      "copilot.embedding.add" => self.handle_embedding_add(job).await,

      "copilot.embedding.delete" => self.handle_embedding_delete(job).await,

      "copilot.embedding.refresh" => {
        // Atomic source replacement retains the previous index on failure.
        self.handle_embedding_add(job).await
      }

      "copilot.embedding.bulkIndex" => self.handle_embedding_bulk_index(job).await,

      "copilot.embedding.cleanOrphans" => self.handle_embedding_clean_orphans(job).await,

      // ── P70-C: Transcript pipeline (Whisper API) ─────────────────────
      "copilot.transcript.generate" => self.handle_transcript_job(job, "generate").await,

      "copilot.transcript.delete" => self.handle_transcript_job(job, "delete").await,

      "copilot.transcript.refresh" => self.handle_transcript_job(job, "refresh").await,

      "copilot.transcript.bulkProcess" => self.handle_transcript_job(job, "bulkProcess").await,

      _ => {
        tracing::warn!(job_id = %job.id, job_name, "unknown copilot job type, skipping");
        Ok(None)
      }
    }
  }
}

// ── Embedding + Transcript (P70-C) helper methods on CopilotQueueHandler ──
impl CopilotQueueHandler {
  /// Parse workspace_id, source_type, source_id from a job's JSON data.
  fn parse_embedding_job_data(
    job: &myoxus_worker::Job,
  ) -> Result<(uuid::Uuid, myoxus_domain::entities::CopilotEmbeddingSourceType, String), myoxus_worker::JobError> {
    use myoxus_worker::JobError;

    let workspace_id: uuid::Uuid = job.data["workspaceId"]
      .as_str()
      .ok_or_else(|| JobError::Permanent("missing workspaceId".into()))
      .and_then(|s| {
        s.parse()
          .map_err(|_| JobError::Permanent(format!("invalid workspaceId: {s}")))
      })?;

    let source_type_str = job.data["sourceType"].as_str().unwrap_or("doc");
    let source_type = myoxus_domain::entities::CopilotEmbeddingSourceType::parse_or_doc(source_type_str);

    let source_id = job.data["sourceId"]
      .as_str()
      .ok_or_else(|| JobError::Permanent("missing sourceId".into()))?
      .to_string();

    Ok((workspace_id, source_type, source_id))
  }

  /// copilot.embedding.add — extract text from source, chunk, embed, store.
  async fn handle_embedding_add(
    &self,
    job: &myoxus_worker::Job,
  ) -> Result<Option<serde_json::Value>, myoxus_worker::JobError> {
    use myoxus_worker::JobError;
    let indexer = self
      .transcription_state
      .embedding_indexer()
      .await
      .map_err(|_| JobError::Retryable("embedding indexer unavailable".into()))?;
    let id = if let Some(id) = job.data["copilotJobId"].as_str() {
      uuid::Uuid::parse_str(id).map_err(|_| JobError::Permanent("invalid embedding job identity".into()))?
    } else {
      // Existing scheduled source jobs keep their deployed payload contract;
      // record their intent in the same SQL job owner before executing it.
      let (workspace, kind, source) = Self::parse_embedding_job_data(job)?;
      let user = job.data["userId"]
        .as_str()
        .map(uuid::Uuid::parse_str)
        .transpose()
        .map_err(|_| JobError::Permanent("invalid embedding job owner".into()))?;
      self
        .copilot_service
        .create_job(
          "copilot.embedding.add".into(),
          Some(workspace),
          user,
          serde_json::json!({"sourceId":source,"sourceType":kind.as_str(),"model":indexer.model}),
        )
        .await
        .map_err(|_| JobError::Retryable("embedding intent could not be saved".into()))?
        .id
    };
    let chunks = indexer
      .execute(id)
      .await
      .map_err(|_| JobError::Retryable("embedding execution failed".into()))?;
    Ok(Some(serde_json::json!({"copilotJobId":id,"chunks":chunks})))
  }

  /// copilot.embedding.delete — delete all embeddings for a source.
  async fn handle_embedding_delete(
    &self,
    job: &myoxus_worker::Job,
  ) -> Result<Option<serde_json::Value>, myoxus_worker::JobError> {
    use myoxus_domain::repositories::CopilotEmbeddingRepository;
    use myoxus_worker::JobError;

    let (workspace_id, source_type, source_id) = Self::parse_embedding_job_data(job)?;

    tracing::info!(
      job_id = %job.id, %workspace_id, source_type = source_type.as_str(), %source_id,
      "copilot.embedding.delete: starting"
    );

    let deleted = self
      .embedding_repo
      .delete_embeddings_by_source(workspace_id, &source_type, &source_id)
      .await
      .map_err(|e| {
        tracing::error!(job_id = %job.id, %source_id, error = %e, "copilot.embedding.delete: failed");
        JobError::Retryable(format!("failed to delete embeddings: {e}"))
      })?;

    tracing::info!(
      job_id = %job.id, %workspace_id, %source_id, deleted,
      "copilot.embedding.delete: completed"
    );
    Ok(Some(serde_json::json!({ "deleted": deleted })))
  }

  /// copilot.embedding.bulkIndex — list all docs in workspace, enqueue add jobs.
  async fn handle_embedding_bulk_index(
    &self,
    job: &myoxus_worker::Job,
  ) -> Result<Option<serde_json::Value>, myoxus_worker::JobError> {
    use myoxus_worker::JobError;

    let workspace_id: uuid::Uuid = job.data["workspaceId"]
      .as_str()
      .ok_or_else(|| JobError::Permanent("missing workspaceId".into()))
      .and_then(|s| {
        s.parse()
          .map_err(|_| JobError::Permanent(format!("invalid workspaceId: {s}")))
      })?;

    tracing::info!(job_id = %job.id, %workspace_id, "copilot.embedding.bulkIndex: starting");

    let docs = self
      .doc_service
      .list_content_docs_in_workspace(workspace_id, i64::MAX)
      .await
      .map_err(|error| {
        tracing::error!(job_id = %job.id, %error, "copilot.embedding.bulkIndex: failed to list docs");
        JobError::Retryable(format!("failed to list docs: {error}"))
      })?;

    let mut enqueued = 0_usize;
    let indexer = self
      .transcription_state
      .embedding_indexer()
      .await
      .map_err(|_| JobError::Retryable("embedding indexer unavailable".into()))?;
    let user = job.data["userId"]
      .as_str()
      .map(uuid::Uuid::parse_str)
      .transpose()
      .map_err(|_| JobError::Permanent("invalid embedding job owner".into()))?;
    let readable = if let Some(user) = user {
      Some(
        indexer
          .permissions
          .readable_doc_ids(user, workspace_id, &docs.iter().map(|doc| doc.id).collect::<Vec<_>>())
          .await
          .map_err(|_| JobError::Permanent("embedding source authorization unavailable".into()))?,
      )
    } else {
      None
    };
    for doc in &docs {
      if !myoxus_application::copilot::embedding::is_embedding_document(doc) {
        continue;
      }
      let doc_id = doc.id;
      if readable.as_ref().is_some_and(|ids| !ids.contains(&doc_id)) {
        continue;
      }
      indexer
        .queue_source(
          workspace_id,
          user,
          myoxus_domain::entities::CopilotEmbeddingSourceType::Doc,
          doc_id.to_string(),
        )
        .await
        .map_err(|_| JobError::Retryable("embedding source dispatch failed".into()))?;
      enqueued += 1;
    }

    tracing::info!(
      job_id = %job.id, %workspace_id, found = docs.len(), enqueued,
      "copilot.embedding.bulkIndex: completed"
    );
    Ok(Some(serde_json::json!({ "found": docs.len(), "enqueued": enqueued })))
  }

  /// copilot.embedding.cleanOrphans — remove embeddings for deleted sources.
  async fn handle_embedding_clean_orphans(
    &self,
    job: &myoxus_worker::Job,
  ) -> Result<Option<serde_json::Value>, myoxus_worker::JobError> {
    use myoxus_domain::repositories::CopilotEmbeddingRepository;
    use myoxus_worker::JobError;

    let workspace_id: uuid::Uuid = job.data["workspaceId"]
      .as_str()
      .ok_or_else(|| JobError::Permanent("missing workspaceId".into()))
      .and_then(|s| {
        s.parse()
          .map_err(|_| JobError::Permanent(format!("invalid workspaceId: {s}")))
      })?;

    tracing::info!(job_id = %job.id, %workspace_id, "copilot.embedding.cleanOrphans: starting");

    // 1. Get all distinct source_ids from copilot_embeddings for this workspace.
    let embedded_rows = self
      .embedding_repo
      .list_embedding_sources(workspace_id)
      .await
      .map_err(|error| JobError::Retryable(format!("failed to list embedded sources: {error}")))?;

    if embedded_rows.is_empty() {
      tracing::info!(job_id = %job.id, %workspace_id, "copilot.embedding.cleanOrphans: no embeddings found");
      return Ok(Some(serde_json::json!({ "cleaned": 0 })));
    }

    // 2. Check which source_ids still exist (docs in doc_snapshots, files in blobs).
    let mut valid_source_ids: Vec<String> = Vec::new();
    for (source_type_str, source_id_val) in &embedded_rows {
      let exists = match source_type_str.as_str() {
        "doc" => {
          if let Ok(doc_uuid) = uuid::Uuid::parse_str(source_id_val) {
            self
              .doc_service
              .get_metadata(doc_uuid)
              .await
              .map_err(|error| JobError::Retryable(format!("failed to check doc existence: {error}")))?
              .is_some_and(|doc| doc.workspace_id == Some(workspace_id))
          } else {
            false
          }
        }
        "file" | "attachment" => self
          .blob_service
          .get_blob_metadata(workspace_id, source_id_val)
          .await
          .map_err(|error| JobError::Retryable(format!("failed to check blob existence: {error}")))?
          .is_some_and(|blob| blob.deleted_at.is_none()),
        _ => false,
      };

      if exists {
        valid_source_ids.push(source_id_val.clone());
      }
    }

    // 3. Delete embeddings for missing sources.
    let deleted = self
      .embedding_repo
      .delete_orphan_embeddings(workspace_id, &valid_source_ids)
      .await
      .map_err(|e| {
        tracing::error!(job_id = %job.id, error = %e, "copilot.embedding.cleanOrphans: delete failed");
        JobError::Retryable(format!("failed to delete orphan embeddings: {e}"))
      })?;

    tracing::info!(
      job_id = %job.id, %workspace_id,
      total_embedded = embedded_rows.len(), valid = valid_source_ids.len(), deleted,
      "copilot.embedding.cleanOrphans: completed"
    );
    Ok(Some(
      serde_json::json!({ "cleaned": deleted, "total_checked": embedded_rows.len(), "still_valid": valid_source_ids.len() }),
    ))
  }

  async fn handle_transcript_job(
    &self,
    job: &myoxus_worker::Job,
    action: &str,
  ) -> Result<Option<serde_json::Value>, myoxus_worker::JobError> {
    self
      .transcription_state
      .transcription_pipeline()
      .map_err(|error| myoxus_worker::JobError::Retryable(error.to_string()))?
      .process_queued(
        action,
        &job.id,
        &job.data,
        self.transcription_state.transcription_service().await,
        self.transcription_state.transcription_job_policy(),
      )
      .await
      .map_err(|error| myoxus_worker::JobError::Retryable(error.to_string()))?;
    Ok(None)
  }
}
