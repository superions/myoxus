// SPDX-License-Identifier: AGPL-3.0-or-later
//! Yjs CRDT utilities for the Myoxus server.
//!
//! This crate provides helpers for merging binary Yjs updates
//! ([`merge_updates`]), computing incremental diffs ([`get_missing_diff`]),
//! and encoding state vectors. It also re-exports the [`adapter`],
//! [`awareness`], and [`store`] sub-modules.
//!
//! The binary codec (`codec` module) is a clean reimplementation of the
//! Yjs v1 wire format with 21 documented deviations (see
//! `docs/dev/server/yjs-codec-reimplementation.md`).
//!
//! The [`markdown`] module owns pure conversion between Markdown and canonical
//! Virgultum Yjs documents. The root re-exports preserve the established crate
//! API without introducing a second implementation.
//!
//! ## Block ordering fallback (YJS-RV-03c)
//!
//! When the `affine:page` root block is present, blocks are rendered by
//! walking the tree from the root via `children` references — producing
//! semantically correct ordering. When no root is found (e.g. a partially
//! synced or non-standard document), the extractor falls back to rendering
//! all blocks in **lexicographic order of their block IDs**. This is
//! deterministic across runs but carries no semantic meaning.

use tracing::{debug, instrument, warn};
use uuid::Uuid;
use yrs::types::text::{Diff, YChange};
use yrs::types::{AsPrelim, Attrs};
use yrs::updates::decoder::Decode;
use yrs::{Any, Array, Doc, GetString, Map, ReadTxn, Text, Transact, Update};

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

pub mod adapter;
pub mod annotation;
pub mod attachment_page;
pub mod awareness;
pub mod codec;
pub mod document_embed;
pub use document_embed::{is_opaque_reference, opaque_reference_descendants};
pub mod document_field;
pub mod document_index;
pub mod document_mutation;
mod document_properties;
pub mod document_restore;
pub mod edgeless;
pub mod edgeless_mutation;
pub mod footnote;
pub mod markdown;
pub mod mermaid_gc;
pub mod native_snapshot;
pub mod native_text;
pub mod table_of_contents;
pub mod table_spans;
pub mod text_doc_guard;
pub use native_snapshot::document_to_snapshot;
pub use table_spans::TableCellSpan;
pub use text_doc_guard::{
  TEXT_DOC_MAX_BLOCKS_PER_STORY, TEXT_DOC_MAX_OBJECTS, TEXT_DOC_MAX_REVISIONS, TEXT_DOC_MAX_STORIES,
  TEXT_DOC_MAX_TABLE_COLS, TEXT_DOC_MAX_TABLE_DEPTH, TEXT_DOC_MAX_TABLE_ROWS, TEXT_DOC_MAX_TEXT_BYTES,
  TEXT_DOC_MAX_TOTAL_BLOCKS, TEXT_DOC_MAX_UPDATE_BYTES, TEXT_DOC_ROOT_KEY, TEXT_DOC_SCHEMA_VERSION, TextDocBlockKind,
  TextDocExtractResult, TextDocExtractedBlock, TextDocGuardError, extract_text_doc_blocks,
  extract_text_doc_blocks_from_doc, extract_text_doc_plain_text_from_doc, has_text_doc_root, validate_text_doc_bytes,
  validate_text_doc_doc, validate_text_doc_update,
};
pub mod order_key;
pub use document_restore::{DocumentRestoreError, restore_document_snapshot};
pub use markdown::{
  MarkdownDiagnostic, MarkdownDiagnosticCode, MarkdownDocumentReference, MarkdownFootnotePolicy, MarkdownImportResult,
  MarkdownLinkResolution, MarkdownLinkTarget, MarkdownResolvedAttachment, MarkdownResolvedReference, YjsExtractResult,
  extract_text_from_yjs, extract_text_from_yjs_with_image_filter, extract_text_from_yjs_with_options,
  extract_text_from_yjs_with_references, extract_text_from_yjs_with_references_and_images, markdown_to_yjs,
  markdown_to_yjs_with_link_and_attachment_resolver, markdown_to_yjs_with_link_resolver,
  markdown_to_yjs_with_references, markdown_to_yjs_with_reserved_blocks,
  markdown_to_yjs_with_reserved_blocks_and_attachments,
};
pub use page_registration::extract_page_title as extract_structural_document_title;
mod native_document_comparison;
mod native_template_repeat;
mod native_text_protection;
pub use native_document_comparison::native_documents_have_same_content;
pub use native_text_protection::preserves_fixed_text;
pub mod page_registration;
pub mod store;

pub use document_mutation::{
  DOCUMENT_FRAGMENT_SCHEMA, DocumentBlockProperties, DocumentFragment, DocumentFragmentBlock, DocumentListKind,
  DocumentMutation, DocumentMutationError, DocumentMutationOutput, DocumentTableAppearance, DocumentTableAxis,
  DocumentTableAxisChange, DocumentTableCoordinateProperties, DocumentTableDensity, DocumentTableProperties,
  DocumentTextField, DocumentTextFormatting, DocumentTextLinkChange, DocumentTextRangeUnit, DocumentTextSegment,
  apply_document_mutation, prepend_blocks_to_snapshot, snapshot_has_event_block, validate_prepend_blocks,
};
pub use mermaid_gc::{
  MANAGED_MERMAID_GFX_ROLES, MermaidOrphanPruneError, MermaidOrphanPruneResult, prune_orphaned_mermaid_surface_elements,
};

mod builder;
mod legacy_database;
mod materialization;
mod native_template_references;
mod portable_snapshot;
mod references;
mod resource_rewrite;
mod template_instantiation;
mod workspace_root;

#[cfg(test)]
mod tests;

pub use builder::{NativeMemberMention, YjsContentContext, YjsDocumentBuilder, YjsTextSegment};
pub use legacy_database::{
  DatabaseRowReference, LegacyDatabaseBlock, LegacyDatabaseReferenceRewrite, LegacyDatabaseRewriteResult,
  LegacyDatabaseRow, PortableAssetReference, extract_legacy_database_blocks, has_database_row_reference,
  has_opaque_database_reference, rewrite_database_row_references, rewrite_legacy_database_references,
};
pub use materialization::{
  ClassifiedYjsCandidate, DecodedYjsUpdate, MaterializedYjsCandidate, MaterializedYjsDiff, MaterializedYjsDoc,
  ValidatedYjsUpdate, YjsCandidatePlan, YjsCandidateSession, YjsDiffMaterializationError, YjsGuardedDecodeError,
  YjsStructClockNovelty, YjsUpdateValidationError, decode_update_v1, decode_update_v1_guarded, empty_state_vector_v1,
  get_missing_diff, get_state_vector, materialize_candidate_v1, materialize_diff_v1, materialize_doc_v1, merge_updates,
  validate_update_v1,
};
pub use native_template_references::{
  NativeTemplateReferenceTargets, bind_native_template_references, inspect_native_template_references,
};
pub use native_template_repeat::{REPEAT_SOURCES, RepeatSourceSpec};
pub use portable_snapshot::{PortableSnapshotBlock, snapshot_blocks_to_yjs, snapshot_rich_text_plain_text};
pub use references::{
  DocumentReferenceExtraction, DocumentReferenceLinkKind, DocumentReferenceOccurrence, NativeReferencePosition,
  NativeReferenceReplacement, NativeReferenceRewrite, NativeReferenceRewriteResult, YjsBlockExtractResult,
  YjsBlockInfo, document_blob_keys, document_blob_keys_from_doc, extract_blocks_from_yjs,
  extract_document_references_from_yjs, extract_portable_asset_references, extract_portable_attachment_names,
  resolve_flavour, rewrite_native_references,
};
pub use resource_rewrite::{
  ImportedAttachment, append_imported_attachments, collect_yjs_resource_values, extract_workspace_collections,
  rewrite_resource_values_deterministic, rewrite_snapshot_resource_uris,
};
pub use template_instantiation::{
  NativeTemplateDiagnostic, NativeTemplateFieldInspection, NativeTemplateInspection, NativeTemplateInstantiation,
  NativeTemplateVariable, OPTIONAL_TEMPLATE_VARIABLE_NAMESPACES, OptionalTemplateVariableNamespace,
  inspect_native_template, instantiate_native_template, is_optional_template_variable,
  optional_template_variable_names,
};
pub use workspace_root::{
  ImportedWorkspacePage, RootLabelReconciliation, RootMetadataProjectionState, RootPageMetadataMutation,
  RootPageRemoval, RootTagRemoval, TrashEntry, WorkspaceRootMetadata, WorkspaceRootPage, add_pages_to_root_doc,
  add_pages_to_root_doc_with_kinds, add_pages_to_root_doc_with_kinds_and_overview, create_imported_workspace_doc,
  create_imported_workspace_doc_with_overview, create_initial_workspace_doc, extract_page_trash_state,
  extract_page_trash_state_from_updates, extract_root_metadata_projection, extract_workspace_root_metadata,
  project_workspace_tags_in_root_doc, reconcile_root_doc_kind_and_overview_projection, reconcile_root_overview_doc_id,
  reconcile_root_pages_system_doc_kind, reconcile_workspace_labels_in_root_doc, remove_pages_from_root_doc,
  remove_workspace_tags_from_root_doc, update_document_title, update_root_page_metadata,
};

pub(crate) use builder::{create_yjs_block, create_yjs_table_block, create_yjs_text_block, insert_yjs_segments};
pub(crate) use legacy_database::{
  block_children, block_prop_json, block_string, yjs_any_to_json, yjs_any_to_string, yjs_out_to_json,
};
pub(crate) use portable_snapshot::{
  NATIVE_BOXED_MARKER, SNAPSHOT_NATIVE_MARKERS, SNAPSHOT_SURFACE_MAP_MARKERS, SNAPSHOT_SURFACE_TEXT_MARKERS,
  SNAPSHOT_TEXT_MARKERS, json_to_yjs_any, snapshot_marker, snapshot_property_is_opaque_reference,
  snapshot_property_is_rich_text,
};
pub(crate) use template_instantiation::rewrite_native_template_chunks;
