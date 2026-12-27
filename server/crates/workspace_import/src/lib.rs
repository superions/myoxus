// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pure, read-only decoding boundary for legacy workspace imports.
//!
//! This crate accepts untrusted SQLite and snapshot-ZIP inputs and projects
//! them into neutral source records. It deliberately has no repository,
//! GraphQL, worker, blob-storage, or product-write dependencies. Application
//! services are responsible for authorization, durable staging, target-id
//! planning, migration, and materialization.

mod archive;
mod config;
mod confluence;
mod database;
mod decoder;
mod diagnostic;
mod limits;
mod model;
mod notion;
mod obsidian;
mod okf_archive;
mod snapshot;
mod sqlite;

pub use archive::{
  ArchiveContainerKind, ArchiveEntry, ArchiveError, ArchiveIndex, ArchiveLimits, ExtractedArchiveAsset,
  InspectedZipArchive, PortableArchiveKind, ResolvedZipSource, SnapshotArchive, SnapshotDocument, asset_aliases,
  copy_validated_asset_from_depth1_zip, detect_archive_container, detect_portable_archive_kind,
  extract_validated_assets_from_archive, extract_validated_assets_from_depth1_zip, inspect_tar_gz_bytes,
  inspect_tar_gz_path, inspect_zip_bytes, is_dot_or_ignored_archive_entry, is_ignored_archive_entry,
  is_snapshot_json_path, open_inspected_zip, open_or_unwrap_depth1_zip, validate_snapshot_archive,
  validate_snapshot_archive_reader,
};
pub use config::WorkspaceImportConfig;
pub use database::extract_database_blocks;
pub use decoder::{WorkspaceDecoder, detect_workspace_format};
pub use diagnostic::{
  WorkspaceImportDiagnostic, WorkspaceImportDiagnosticCode, WorkspaceImportDiagnosticContext,
  WorkspaceImportDiagnosticSeverity,
};
pub use limits::WorkspaceImportLimits;
pub use model::{
  DecodedAsset, DecodedDocument, DecodedDocumentContent, DecodedOmittedObjectCounts, DecodedWorkspace,
  DecodedWorkspaceTag, WorkspaceImportFormat,
};
