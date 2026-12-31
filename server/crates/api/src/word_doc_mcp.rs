// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Concrete API live-broadcast adapter for `WordDocument` lifecycle and MCP
//! edit commits (pre-wired in `WD-04b` for GraphQL/HTTP and Wave 2 `WD-13`).

use std::sync::Arc;

use async_trait::async_trait;
use myoxus_application::{
  doc::PageLifecycleCommit,
  word_doc::{WordDocLivePublisher, WordDocPdfExportError},
};
use uuid::Uuid;

use crate::state::ApiState;

/// Publish a committed `WordDocument` lifecycle delta sequence (leaf -> workspace
/// root -> organizer) to live Socket.IO peers and wake outbox/resource listeners.
///
/// Failures in live fan-out are logged and never roll back an already committed
/// database write; reconnecting peers pull the exact same persisted deltas.
#[tracing::instrument(skip_all, fields(workspace_id = %workspace_id, actor_id = %actor_id))]
pub(crate) async fn publish_word_doc_lifecycle_commit(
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
        "WordDocument lifecycle committed with delayed live publication"
      );
      break;
    }
  }
  state.resource_updates.wake(workspace_id);
  crate::document_broadcast_outbox::wake_workspace_doc_broadcast_consumer(Arc::new(state.clone()));
}

/// Live WebSocket/outbox wakeup adapter injected into `McpToolState`.
pub struct ApiWordDocLivePublisher {
  state: Arc<ApiState>,
}

impl ApiWordDocLivePublisher {
  pub fn new(state: Arc<ApiState>) -> Self {
    Self { state }
  }
}

#[async_trait]
impl WordDocLivePublisher for ApiWordDocLivePublisher {
  #[tracing::instrument(skip_all, fields(workspace_id = %workspace_id, actor_id = %actor_id))]
  async fn publish_lifecycle_commit(&self, workspace_id: Uuid, actor_id: Uuid, commit: &PageLifecycleCommit) {
    publish_word_doc_lifecycle_commit(&self.state, workspace_id, actor_id, commit).await;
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
    markup_mode: myoxus_domain::word_doc::WordDocMarkupViewMode,
    show_comments: bool,
  ) -> Result<(Vec<u8>, String), WordDocPdfExportError> {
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
      axum::http::StatusCode::FORBIDDEN => WordDocPdfExportError::Forbidden,
      axum::http::StatusCode::NOT_FOUND => WordDocPdfExportError::NotFound,
      axum::http::StatusCode::PAYLOAD_TOO_LARGE => WordDocPdfExportError::TooLarge,
      axum::http::StatusCode::UNPROCESSABLE_ENTITY | axum::http::StatusCode::BAD_REQUEST => {
        WordDocPdfExportError::InvalidOrBlocked("Word PDF export blocked or invalid".to_string())
      }
      axum::http::StatusCode::SERVICE_UNAVAILABLE => {
        WordDocPdfExportError::Unavailable("Word PDF export is unavailable on this server".to_string())
      }
      status => WordDocPdfExportError::Internal(format!("Word PDF export failed ({status})")),
    })
  }
}
