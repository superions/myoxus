// SPDX-License-Identifier: AGPL-3.0-or-later

//! Concrete API live-broadcast adapter for MCP workbook lifecycle and edit commits.

use std::sync::Arc;

use async_trait::async_trait;
use myoxus_application::{doc::PageLifecycleCommit, xlsx::WorkbookLivePublisher};
use uuid::Uuid;

use crate::state::ApiState;

pub struct ApiWorkbookLivePublisher {
  state: Arc<ApiState>,
}

impl ApiWorkbookLivePublisher {
  pub fn new(state: Arc<ApiState>) -> Self {
    Self { state }
  }
}

#[async_trait]
impl WorkbookLivePublisher for ApiWorkbookLivePublisher {
  #[tracing::instrument(skip_all, fields(workspace_id = %workspace_id, actor_id = %actor_id))]
  async fn publish_lifecycle_commit(&self, workspace_id: Uuid, actor_id: Uuid, commit: &PageLifecycleCommit) {
    let mut updates: Vec<(String, &[u8])> = Vec::with_capacity(3);
    if let Some(leaf) = &commit.leaf {
      updates.push((commit.document.external_id.clone(), leaf.delta.as_slice()));
    }
    updates.push((workspace_id.to_string(), commit.workspace_root.delta.as_slice()));
    if let Some(organizer) = &commit.organizer {
      updates.push((format!("db${workspace_id}$folders"), organizer.delta.as_slice()));
    }
    for (key, delta) in updates {
      if crate::websocket::publish_persisted_workspace_doc_update(&self.state, workspace_id, &key, delta, actor_id)
        .await
        .is_err()
      {
        tracing::warn!(workspace_id = %workspace_id, "MCP workbook lifecycle committed with delayed live publication");
        break;
      }
    }
    self.state.resource_updates.wake(workspace_id);
    crate::document_broadcast_outbox::wake_workspace_doc_broadcast_consumer(self.state.clone());
  }

  #[tracing::instrument(skip_all, fields(workspace_id = %workspace_id, doc_id = %doc_id, actor_id = %actor_id))]
  async fn publish_workbook_signal(&self, workspace_id: Uuid, doc_id: Uuid, _external_id: &str, actor_id: Uuid) {
    // `commit_workbook` persists the `myoxus:workbook` Yjs signal delta into both
    // `doc_updates` and `workspace_doc_broadcast_outbox` inside the commit transaction.
    // Waking the outbox consumer and resource update hub delivers the delta immediately
    // to connected Web/Electron sheets and live embedded Calc Tables.
    let _ = (doc_id, actor_id);
    self.state.resource_updates.wake(workspace_id);
    crate::document_broadcast_outbox::wake_workspace_doc_broadcast_consumer(self.state.clone());
  }
}
