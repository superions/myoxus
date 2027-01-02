// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Concrete API live-broadcast adapter for text document lifecycle and MCP
//! edit commits.

use std::sync::Arc;

use async_trait::async_trait;
use myoxus_application::{
  doc::PageLifecycleCommit,
  text_doc::{TextDocLivePublisher, TextDocPdfExportError},
};
use uuid::Uuid;

use crate::state::ApiState;

/// Publish a committed text document lifecycle delta sequence (leaf -> workspace
/// root -> organizer) to live Socket.IO peers and wake outbox/resource listeners.
///
/// Failures in live fan-out are logged and never roll back an already committed
/// database write; reconnecting peers pull the exact same persisted deltas.
#[tracing::instrument(skip_all, fields(workspace_id = %workspace_id, actor_id = %actor_id))]
pub(crate) async fn publish_text_doc_lifecycle_commit(
  state: &ApiState,
  workspace_id: Uuid,
  actor_id: Uuid,
  commit: &PageLifecycleCommit,
) {
  let mut updates: Vec<(String, &[u8])> = Vec::with_capacity(3);
  if let Some(leaf) = &commit.leaf {
    updates.push((commit.document.external_id.clone(), leaf.delta.as_slice()));
  }
  updates.push((workspace_id.to_string(), commit.workspace_root.delta.as_slice()));
  if let Some(organizer) = &commit.organizer {
    updates.push((format!("db${workspace_id}$folders"), organizer.delta.as_slice()));
  }
  for (key, delta) in updates {
    if crate::websocket::publish_persisted_workspace_doc_update(state, workspace_id, &key, delta, actor_id)
      .await
      .is_err()
    {
      tracing::warn!(
        workspace_id = %workspace_id,
        "TextDocument lifecycle committed with delayed live publication"
      );
      break;
    }
  }
  state.resource_updates.wake(workspace_id);
  crate::document_broadcast_outbox::wake_workspace_doc_broadcast_consumer(Arc::new(state.clone()));
}

/// Live WebSocket/outbox wakeup adapter injected into `McpToolState`.
pub struct ApiTextDocLivePublisher {
  state: Arc<ApiState>,
}

impl ApiTextDocLivePublisher {
  pub fn new(state: Arc<ApiState>) -> Self {
    Self { state }
  }
}

#[async_trait]
impl TextDocLivePublisher for ApiTextDocLivePublisher {
  #[tracing::instrument(skip_all, fields(workspace_id = %workspace_id, actor_id = %actor_id))]
  async fn publish_lifecycle_commit(&self, workspace_id: Uuid, actor_id: Uuid, commit: &PageLifecycleCommit) {
    publish_text_doc_lifecycle_commit(&self.state, workspace_id, actor_id, commit).await;
  }

  #[tracing::instrument(skip_all, fields(workspace_id = %workspace_id, doc_id = %doc_id))]
  async fn wake_workspace_doc(&self, workspace_id: Uuid, doc_id: Uuid) {
    let _ = doc_id;
    self.state.resource_updates.wake(workspace_id);
    crate::document_broadcast_outbox::wake_workspace_doc_broadcast_consumer(self.state.clone());
  }

  #[tracing::instrument(skip_all, fields(workspace_id = %workspace_id, actor_id = %actor_id, doc_id = %doc_id))]
  async fn export_audited_pdf(
    &self,
    workspace_id: Uuid,
    actor_id: Uuid,
    doc_id: Uuid,
    markup_mode: myoxus_domain::text_doc::TextDocMarkupViewMode,
    show_comments: bool,
  ) -> Result<(Vec<u8>, String), TextDocPdfExportError> {
    crate::handlers::word_doc::render_word_pdf_authorized(
      &self.state,
      actor_id,
      workspace_id,
      doc_id,
      markup_mode,
      show_comments,
    )
    .await
    .map_err(|response| match response.status() {
      axum::http::StatusCode::FORBIDDEN => TextDocPdfExportError::Forbidden,
      axum::http::StatusCode::NOT_FOUND => TextDocPdfExportError::NotFound,
      axum::http::StatusCode::PAYLOAD_TOO_LARGE => TextDocPdfExportError::TooLarge,
      axum::http::StatusCode::UNPROCESSABLE_ENTITY | axum::http::StatusCode::BAD_REQUEST => {
        TextDocPdfExportError::InvalidOrBlocked("Text document PDF export blocked or invalid".to_string())
      }
      axum::http::StatusCode::SERVICE_UNAVAILABLE => {
        TextDocPdfExportError::Unavailable("Text document PDF export is unavailable on this server".to_string())
      }
      status => TextDocPdfExportError::Internal(format!("Text document PDF export failed ({status})")),
    })
  }
}
