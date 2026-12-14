// SPDX-License-Identifier: AGPL-3.0-or-later
//! State loading: read Myoxus docs from DB and Git files from the working tree.
//!
//! Decomposed into two focused submodules:
//! - [`myoxus`] — Myoxus DB metadata, Organizer snapshots, incremental
//!   document-graph selection, Markdown batch projection, and referenced-asset
//!   admission.
//! - [`git_tree`] — Single-pass Git working-tree scanning, pure
//!   [`myoxus_application::git_sync::classification`] partitioning, MIME
//!   detection/policy evaluation, and bounded scrubbed diagnostics.

pub mod git_tree;
pub mod myoxus;

pub use git_tree::{
  GitWorkingTreeScan, GitWorkingTreeScanInput, LoadedFileItem, LoadedGitDocument, MAX_FILE_SIZE_BYTES,
  extend_observed_with_previous_overviews, scan_git_working_tree,
};
pub use myoxus::{
  CaptureProjectionInput, CaptureProjectionResult, LoadResult, ProjectDocsInput, ProjectionMetrics,
  ProjectionSelection, ProjectionSelectionInput, admit_referenced_assets, capture_myoxus_docs_in_path_plan,
  capture_myoxus_docs_with_effective_paths, load_myoxus_docs, load_myoxus_docs_since, load_projection_snapshots,
  project_myoxus_docs_in_path_plan, project_myoxus_docs_with_effective_paths, select_projection_doc_ids,
  select_projection_doc_ids_with_moves,
};
