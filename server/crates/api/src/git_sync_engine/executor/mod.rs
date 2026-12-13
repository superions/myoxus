// SPDX-License-Identifier: AGPL-3.0-or-later
//! Action execution: apply reconcile results to Git working tree and Myoxus DB.
//!
//! Decomposed into three focused submodules:
//! - [`blob_saga`] — Shared durable `git_sync_blob_promotions` staging,
//!   immutable promotion, verification, and rollback compensation saga reused
//!   by `files`, `codecs::office`, and `codecs::binary_document`.
//! - [`documents`] — Inbound document preparation, two-pass Git working-tree
//!   document writes/deletes, effective manifest assembly, and derived overview
//!   publication (format-dispatched via `codecs`).
//! - [`files`] — Non-Markdown file pipeline execution (`FileReconcileAction`).

pub mod blob_saga;
pub mod documents;
pub mod files;

pub use blob_saga::{BlobPromotionRequest, PulledFile, cleanup_file_promotions, promote_blob_durable};
pub use documents::{
  ActionBatchResult, EffectiveManifestInput, OverviewPublicationInput, PrepareMyoxusDocumentsInput,
  PreparedDocumentAsset, PreparedMyoxusDocumentActions, PreparedOverviewPublication, effective_manifest_documents,
  execute_git_actions, prepare_myoxus_document_actions_with_placements, prepare_overview_publication,
  target_write_repo_path,
};
pub use files::{
  FileConflict, FileExecutionError, FileExecutionResult, PushedFile, execute_file_git_actions,
  execute_file_myoxus_actions_durable,
};
