// SPDX-License-Identifier: AGPL-3.0-or-later
//! Server-owned workspace interchange exports (Obsidian Vault and OKF v0.3
//! bundles).
//!
//! Both export formats share a single authorized workspace/subtree capture
//! boundary (`capture.rs`), safe path planning (`paths.rs`), and bounded
//! streaming ZIP assembly (`archive.rs`). Format-specific serialization lives
//! cleanly in `obsidian.rs` and `okf_bundle.rs`.

pub mod archive;
pub mod capture;
pub mod obsidian;
pub mod okf_bundle;
pub mod paths;
pub mod selection;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::auth::{AuthError, AuthResult};
use crate::workspace_path::WorkspacePathPlanError;

pub const MAX_EXPORT_DOCUMENTS: i64 = 10_000;
pub const MAX_EXPORT_BLOBS: i64 = 10_000;
pub const MAX_EXPORT_UNCOMPRESSED_BYTES: usize = 512 * 1024 * 1024;

pub use obsidian::{
  ObsidianVaultExportArtifact, ObsidianVaultExportReport, ObsidianVaultExportService, VaultExportDocumentFinding,
  VaultExportEntryReport,
};
pub use okf_bundle::{
  OkfBundleExportArtifact, OkfBundleExportPreview, OkfBundleExportRequest, OkfBundleExportService,
  OkfBundleExportSummary, OkfBundleValidationFinding, OkfBundleValidationSummary,
};
pub use paths::portable_markdown_asset_path;

/// Scope of a workspace interchange export.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ExportScope {
  /// Export the entire workspace.
  #[default]
  Workspace,
  /// Export one Organizer folder subtree (its overview becomes the bundle root
  /// `index.md`, and descendant folders/documents sit beneath it).
  Folder {
    #[serde(rename = "folderId")]
    folder_id: String,
  },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceExportProvenance {
  pub kind: String,
  pub source_path: String,
  pub target_id: String,
}

#[async_trait]
pub trait WorkspaceExportProvenancePort: Send + Sync {
  async fn latest_obsidian_provenance(&self, workspace_id: Uuid) -> AuthResult<Vec<WorkspaceExportProvenance>>;
}

#[derive(Debug, Error)]
pub enum WorkspaceExportError {
  #[error(transparent)]
  Authorization(#[from] AuthError),
  #[error("workspace not found")]
  WorkspaceNotFound,
  #[error("folder not found: {0}")]
  FolderNotFound(String),
  #[error("workspace export exceeds the supported document or blob inventory limit")]
  InventoryLimit,
  #[error("required export content is missing: {0}")]
  MissingContent(String),
  #[error("workspace path planning failed: {0}")]
  Path(#[from] WorkspacePathPlanError),
  #[error("document projection failed")]
  Projection,
  #[error("archive creation failed")]
  Archive,
  #[error("workspace export exceeds the {MAX_EXPORT_UNCOMPRESSED_BYTES}-byte uncompressed limit")]
  OutputLimit,
}
