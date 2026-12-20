// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Concrete [`PresentationRuntimePort`] adapter bridging [`ApiState`] into
//! [`myoxus_application::pptx::PresentationService`] for MCP presentation workflows.

use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::docx::{FontToEmbed, PreviewVisuals};
use myoxus_application::pptx::{PptxExportFonts, PresentationRuntimePort, PresentationService, ThemePaletteInput};
use myoxus_application::template_registry::bundle::TemplateBundleZipLimits;
use tracing::instrument;
use uuid::Uuid;

use crate::state::ApiState;

/// `ApiState`-backed runtime adapter implementing [`PresentationRuntimePort`].
#[derive(Clone)]
pub(crate) struct ApiPresentationRuntime {
  state: ApiState,
}

impl ApiPresentationRuntime {
  pub(crate) fn new(state: ApiState) -> Self {
    Self { state }
  }
}

#[async_trait]
impl PresentationRuntimePort for ApiPresentationRuntime {
  #[instrument(skip(self), fields(%workspace_id))]
  async fn load_effective_palette(&self, workspace_id: Uuid) -> ThemePaletteInput {
    crate::handlers::presentation_theme::load_effective_presentation_palette(&self.state, Some(workspace_id)).await
  }

  #[instrument(skip(self, extra_families), fields(%workspace_id, extra_count = extra_families.len()))]
  async fn load_approved_fonts(
    &self,
    workspace_id: Uuid,
    extra_families: &BTreeSet<String>,
  ) -> (PptxExportFonts, Vec<FontToEmbed>) {
    crate::handlers::docx::load_approved_pptx_export_fonts(&self.state, workspace_id, extra_families).await
  }

  #[instrument(skip(self), fields(blob_key))]
  async fn read_template_bundle_blob(&self, blob_key: &str) -> AuthResult<Vec<u8>> {
    let response = self
      .state
      .storage()
      .read_blob(blob_key)
      .await
      .map_err(|err| AuthError::Storage(format!("failed to read presentation template bundle blob: {err}")))?;
    Ok(response.data.to_vec())
  }

  async fn is_template_registry_enabled(&self) -> bool {
    crate::graphql::template_registry::is_template_registry_enabled(&self.state).await
  }

  #[instrument(skip(self, delta), fields(%workspace_id, document_key, delta_bytes = delta.len(), %actor_user_id))]
  async fn publish_live_doc_update(
    &self,
    workspace_id: Uuid,
    document_key: &str,
    delta: &[u8],
    actor_user_id: Uuid,
  ) -> bool {
    crate::websocket::publish_persisted_workspace_doc_update(
      &self.state,
      workspace_id,
      document_key,
      delta,
      actor_user_id,
    )
    .await
    .is_ok()
  }

  #[instrument(skip(self), fields(%workspace_id))]
  async fn load_preview_visuals(&self, workspace_id: Uuid) -> Option<PreviewVisuals> {
    self
      .state
      .preview_runtime
      .document_figure_context(&self.state, workspace_id)
      .await
      .ok()
  }
}

/// Constructs the authoritative [`PresentationService`] backed by [`ApiState`] for `McpToolState`.
pub(crate) fn build_presentation_service(state: &ApiState) -> Arc<PresentationService> {
  let zip_limits = TemplateBundleZipLimits {
    max_entries: state.config.template_registry.zip_limits.max_entries as usize,
    max_single_file_size: state.config.template_registry.zip_limits.max_entry_uncompressed_size_mb * 1024 * 1024,
    max_total_uncompressed_size: state.config.template_registry.zip_limits.max_total_uncompressed_size_mb * 1024 * 1024,
    max_compression_ratio: state.config.template_registry.zip_limits.max_compression_ratio,
    max_path_length: state.config.template_registry.zip_limits.max_path_length as usize,
  };
  let runtime = Arc::new(ApiPresentationRuntime::new(state.clone()));
  Arc::new(PresentationService::new(
    state.doc().clone(),
    state.document_metadata_service(),
    state.blob_service(),
    state.template_registry().cloned(),
    state.permission_service(),
    runtime,
    zip_limits,
    state.config.mcp.document_export_max_bytes,
  ))
}
