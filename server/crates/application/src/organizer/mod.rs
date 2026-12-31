// SPDX-License-Identifier: AGPL-3.0-or-later
//! Authoritative codec and mutation service for workspace organizer documents.
//!
//! Organizer folders are stored as rows in the workspace `folders` Yjs system
//! document. This module is the shared application boundary for GraphQL,
//! workers and MCP: transports provide authorization and target-existence
//! checks, while this service owns row decoding, structural validation,
//! revisions and mutations.
//!
//! Legacy link rows omit `targetWorkspaceId`; those links target the workspace
//! that owns the system document. Cross-workspace links carry the optional
//! column explicitly. Unknown row columns are never rewritten by updates.

mod order_key;
mod reindex;
mod repair;
mod retirement;

use std::collections::{BTreeMap, BTreeSet, HashSet};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;
use yrs::updates::decoder::Decode;
use yrs::{Any, Doc, Map, MapRef, Out as YrsValue, ReadTxn, StateVector, Transact, TransactionMut, Update};

use crate::auth::AuthError;
use crate::doc::{DocRevisionCheckedUpdateOutcome, DocService, DocSpaceKind, canonical_yjs_revision};
use crate::workspace_content_operation::WorkspaceContentReferenceDecision;
use myoxus_domain::document_key::DocumentKey;
use myoxus_domain::workspace_content_operation::{
  WorkspaceContentIdMapping, WorkspaceContentResourceKind, WorkspaceContentResourceRef,
};

use self::order_key::{
  OrderKeyError, generate_base_key_between, generate_order_key_between, is_valid_order_key, validate_order_key,
};

pub use self::reindex::{OrganizerReindexGroup, OrganizerReindexPlan, OrganizerReindexRowChange};
pub use self::repair::{
  OrganizerDuplicateClassification, OrganizerDuplicateEntry, OrganizerDuplicateEntryAction, OrganizerDuplicateGroup,
  OrganizerDuplicateRepairPlan, OrganizerDuplicateRepairSelection, OrganizerDuplicateResolution,
};
pub use self::retirement::{
  OrganizerDocumentLinkRemoval, OrganizerOverviewReconciliation, list_live_folder_ids, list_organizer_doc_targets,
  reconcile_organizer_overview_projections, remove_document_links,
};

/// Stable error code emitted when CRDT ingress rejects a newly introduced duplicate link.
pub const ORGANIZER_DUPLICATE_INGRESS_CODE: &str = "ORGANIZER_DUPLICATE_RESOURCE";

const FOLDER_INDEX_MAP: &str = "myoxus$mcp_folder_index";
const DELETED_FLAG: &str = "$$DELETED";
const MAX_FOLDER_NAME_CHARS: usize = 256;
/// Reuse the native folder name rule during readonly accepted-setup preflight.
pub(crate) fn validate_project_folder_name(name: &str) -> Result<(), OrganizerError> {
  validate_folder_name(name)
}

/// Storage boundary for the organizer's workspace system document.
#[async_trait]
pub trait OrganizerDocumentPort: Clone + Send + Sync + 'static {
  async fn load_organizer_document(&self, workspace_id: Uuid) -> Result<Vec<u8>, OrganizerError>;
  /// The canonical Collection catalog is in the workspace root, independently
  /// of Organizer placements. Transport authorization remains with the caller.
  async fn load_workspace_root_document(&self, _workspace_id: Uuid) -> Result<Vec<u8>, OrganizerError> {
    Err(OrganizerError::Storage)
  }
  async fn persist_organizer_update(&self, workspace_id: Uuid, update: Vec<u8>) -> Result<(), OrganizerError>;
  async fn persist_organizer_revision_checked(
    &self,
    _workspace_id: Uuid,
    _expected_revision: &str,
    _update: Vec<u8>,
  ) -> Result<i64, OrganizerError> {
    Err(OrganizerError::Storage)
  }
}

#[async_trait]
impl OrganizerDocumentPort for DocService {
  async fn load_workspace_root_document(&self, workspace_id: Uuid) -> Result<Vec<u8>, OrganizerError> {
    self
      .load_full_doc_consistent(workspace_id, workspace_id)
      .await
      .map_err(|error| {
        tracing::error!(
          %workspace_id,
          stage = "load_workspace_root",
          error = %error,
          "organizer.storage_operation_failed"
        );
        OrganizerError::Storage
      })
  }
  async fn load_organizer_document(&self, workspace_id: Uuid) -> Result<Vec<u8>, OrganizerError> {
    let document_key = organizer_document_key(workspace_id)?;
    let Some(doc_id) = self
      .resolve_document_key(workspace_id, DocSpaceKind::Workspace, &document_key)
      .await
      .map_err(|error| {
        tracing::error!(
          %workspace_id,
          stage = "resolve_organizer_document",
          error = %error,
          "organizer.storage_operation_failed"
        );
        OrganizerError::Storage
      })?
    else {
      return Ok(Vec::new());
    };
    // Preflight and publication must observe one coherent snapshot/tail pair.
    // Separate reads can lose the tail when compaction deletes it between them.
    self
      .load_full_doc_consistent(workspace_id, doc_id)
      .await
      .map_err(|error| {
        tracing::error!(
          %workspace_id,
          %doc_id,
          stage = "load_organizer_document",
          error = %error,
          "organizer.storage_operation_failed"
        );
        OrganizerError::Storage
      })
  }

  async fn persist_organizer_update(&self, workspace_id: Uuid, update: Vec<u8>) -> Result<(), OrganizerError> {
    self
      .push_external_update_raw(
        workspace_id,
        organizer_document_key(workspace_id)?,
        update,
        DocSpaceKind::Workspace,
      )
      .await
      .map(|_| ())
      .map_err(|error| map_organizer_write_error(workspace_id, "persist_update", error))
  }

  async fn persist_organizer_revision_checked(
    &self,
    workspace_id: Uuid,
    expected_revision: &str,
    update: Vec<u8>,
  ) -> Result<i64, OrganizerError> {
    match self
      .push_revision_checked_external_update(
        workspace_id,
        organizer_document_key(workspace_id)?,
        expected_revision,
        update,
      )
      .await
      .map_err(|error| map_organizer_write_error(workspace_id, "persist_revision_checked", error))?
    {
      DocRevisionCheckedUpdateOutcome::Appended { sequence } => Ok(sequence),
      DocRevisionCheckedUpdateOutcome::Stale { current_revision } => Err(OrganizerError::StaleRevision {
        expected_revision: expected_revision.to_string(),
        current_revision,
      }),
    }
  }
}

fn map_organizer_write_error(workspace_id: Uuid, stage: &'static str, error: AuthError) -> OrganizerError {
  if let AuthError::InvalidInput(message) = &error
    && let Some(parsed) = parse_duplicate_ingress_error(workspace_id, message)
  {
    tracing::warn!(
      %workspace_id,
      stage,
      error_kind = parsed.diagnostic_kind(),
      entry_ids = ?parsed.affected_entry_ids(),
      diagnostic = %parsed.diagnostic_summary(workspace_id),
      "organizer.write_rejected_duplicate"
    );
    return parsed;
  }
  tracing::error!(
    %workspace_id,
    stage,
    error = %error,
    "organizer.storage_operation_failed"
  );
  OrganizerError::Storage
}

fn organizer_document_key(workspace_id: Uuid) -> Result<DocumentKey, OrganizerError> {
  DocumentKey::parse(format!("db${workspace_id}$folders")).map_err(|_| OrganizerError::InvalidDocumentKey)
}

/// Stable organizer failures suitable for transport-specific error mapping.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum OrganizerError {
  #[error("organizer system document key is invalid")]
  InvalidDocumentKey,
  #[error("organizer system document could not be decoded")]
  Decode,
  #[error("organizer storage operation failed")]
  Storage,
  #[error("organizer row `{0}` is malformed")]
  MalformedRow(String),
  #[error("organizer folder `{0}` was not found")]
  FolderNotFound(String),
  #[error("organizer entry `{0}` was not found")]
  EntryNotFound(String),
  #[error("organizer parent `{0}` is missing or is not a folder")]
  BrokenParent(String),
  #[error("organizer hierarchy contains a cycle at `{0}`")]
  Cycle(String),
  #[error(
    "organizer contains a duplicate resource link ({})",
    format_duplicate_resource_display(*workspace_id, *link_type, *target_workspace_id, target_id.as_deref(), entry_ids)
  )]
  DuplicateResource {
    workspace_id: Uuid,
    link_type: Option<OrganizerLinkType>,
    target_workspace_id: Option<Uuid>,
    target_id: Option<String>,
    entry_ids: Vec<String>,
  },
  #[error("organizer folder name must contain 1 to 256 characters")]
  InvalidFolderName,
  #[error("organizer link type is not supported")]
  UnsupportedLinkType,
  #[error("organizer target id must be non-empty")]
  InvalidTarget,
  #[error("organizer workspace target must be a UUID and match targetWorkspaceId")]
  InvalidWorkspaceTarget,
  #[error("organizer entries cannot be placed at the root")]
  EntryAtRoot,
  #[error("organizer mutation did not change any field")]
  EmptyMutation,
  #[error("MIX_ORGANIZER_ORDER_KEY_INVALID: organizer order key is not accepted by fractional-indexing")]
  InvalidOrderKey,
  #[error("MIX_ORGANIZER_REINDEX_REQUIRED: organizer sibling group contains invalid order keys")]
  ReindexRequired,
  #[error("MIX_ORGANIZER_REINDEX_STALE: planned revision {expected_revision} no longer matches {current_revision}")]
  StaleRevision {
    expected_revision: String,
    current_revision: String,
  },
  #[error(
    "MIX_ORGANIZER_REPAIR_CONFLICT: conflicting duplicate placements require explicit selection (workspace={workspace_id}, entries=[{}])",
    entry_ids.join(", ")
  )]
  RepairConflict { workspace_id: Uuid, entry_ids: Vec<String> },
  #[error("MIX_ORGANIZER_REPAIR_SELECTION_INVALID: {0}")]
  InvalidRepairSelection(String),
}

impl From<OrderKeyError> for OrganizerError {
  fn from(_error: OrderKeyError) -> Self {
    Self::InvalidOrderKey
  }
}

impl OrganizerError {
  pub fn duplicate_resource(
    workspace_id: Uuid,
    link_type: Option<OrganizerLinkType>,
    target_workspace_id: Option<Uuid>,
    target_id: Option<String>,
    mut entry_ids: Vec<String>,
  ) -> Self {
    entry_ids.sort();
    entry_ids.dedup();
    Self::DuplicateResource {
      workspace_id,
      link_type,
      target_workspace_id,
      target_id,
      entry_ids,
    }
  }

  /// Safe diagnostic identity, independent of potentially malformed row data.
  pub const fn diagnostic_kind(&self) -> &'static str {
    match self {
      Self::InvalidDocumentKey => "invalid_document_key",
      Self::Decode => "decode",
      Self::Storage => "storage",
      Self::MalformedRow(_) => "malformed_row",
      Self::FolderNotFound(_) => "folder_not_found",
      Self::EntryNotFound(_) => "entry_not_found",
      Self::BrokenParent(_) => "broken_parent",
      Self::Cycle(_) => "cycle",
      Self::DuplicateResource { .. } => "duplicate_resource",
      Self::InvalidFolderName => "invalid_folder_name",
      Self::UnsupportedLinkType => "unsupported_link_type",
      Self::InvalidTarget => "invalid_target",
      Self::InvalidWorkspaceTarget => "invalid_workspace_target",
      Self::EntryAtRoot => "entry_at_root",
      Self::EmptyMutation => "empty_mutation",
      Self::InvalidOrderKey => "invalid_order_key",
      Self::ReindexRequired => "reindex_required",
      Self::StaleRevision { .. } => "stale_revision",
      Self::RepairConflict { .. } => "repair_conflict",
      Self::InvalidRepairSelection(_) => "invalid_repair_selection",
    }
  }

  /// Affected Organizer entry/folder IDs for structured diagnostics.
  pub fn affected_entry_ids(&self) -> Vec<&str> {
    match self {
      Self::MalformedRow(id)
      | Self::FolderNotFound(id)
      | Self::EntryNotFound(id)
      | Self::BrokenParent(id)
      | Self::Cycle(id) => vec![id.as_str()],
      Self::DuplicateResource { entry_ids, .. } | Self::RepairConflict { entry_ids, .. } => {
        entry_ids.iter().map(String::as_str).collect()
      }
      _ => Vec::new(),
    }
  }

  /// Structured diagnostic summary preserving error kind, workspace, target identity, and affected entry IDs.
  pub fn diagnostic_summary(&self, workspace_id: Uuid) -> String {
    let mut parts = vec![
      format!("error_kind={}", self.diagnostic_kind()),
      format!("workspace_id={workspace_id}"),
    ];
    if let Self::DuplicateResource {
      link_type,
      target_workspace_id,
      target_id,
      ..
    } = self
    {
      if let Some(link_type) = link_type {
        parts.push(format!("link_type={}", link_type.as_str()));
      }
      if let Some(target_workspace_id) = target_workspace_id
        && *target_workspace_id != workspace_id
      {
        parts.push(format!("target_workspace_id={target_workspace_id}"));
      }
      if let Some(target_id) = target_id {
        parts.push(format!("target_id={target_id}"));
      }
    }
    let entries = self.affected_entry_ids();
    if !entries.is_empty() {
      parts.push(format!("entry_ids=[{}]", entries.join(",")));
    }
    parts.join(" ")
  }
}

fn format_duplicate_resource_display(
  workspace_id: Uuid,
  link_type: Option<OrganizerLinkType>,
  target_workspace_id: Option<Uuid>,
  target_id: Option<&str>,
  entry_ids: &[String],
) -> String {
  let mut parts = vec![format!("workspace={workspace_id}")];
  if let Some(link_type) = link_type {
    parts.push(format!("link_type={}", link_type.as_str()));
  }
  if let Some(target_workspace_id) = target_workspace_id
    && target_workspace_id != workspace_id
  {
    parts.push(format!("target_workspace={target_workspace_id}"));
  }
  if let Some(target_id) = target_id {
    parts.push(format!("target_id={target_id}"));
  }
  parts.push(format!("entries=[{}]", entry_ids.join(", ")));
  parts.join(", ")
}

/// Classification of a localized structural inconsistency observed during tolerant Organizer reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OrganizerInconsistencyKind {
  MalformedRow,
  DuplicateWorkspaceRoot,
  DuplicateRowId,
  DuplicateResourceLink,
  BrokenParent,
  EntryAtRoot,
  Cycle,
  UnsupportedLinkType,
  InvalidLinkTarget,
}

impl OrganizerInconsistencyKind {
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::MalformedRow => "malformed_row",
      Self::DuplicateWorkspaceRoot => "duplicate_workspace_root",
      Self::DuplicateRowId => "duplicate_row_id",
      Self::DuplicateResourceLink => "duplicate_resource_link",
      Self::BrokenParent => "broken_parent",
      Self::EntryAtRoot => "entry_at_root",
      Self::Cycle => "cycle",
      Self::UnsupportedLinkType => "unsupported_link_type",
      Self::InvalidLinkTarget => "invalid_link_target",
    }
  }
}

/// Structured, log-safe diagnostic for one localized Organizer inconsistency.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizerInconsistency {
  pub kind: OrganizerInconsistencyKind,
  pub workspace_id: Uuid,
  pub entry_ids: Vec<String>,
  pub parent_ids: Vec<Option<String>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub link_type: Option<OrganizerLinkType>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub target_workspace_id: Option<Uuid>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub target_id: Option<String>,
}

impl OrganizerInconsistency {
  /// Compact, log-safe structured summary preserving error kind, IDs, parents, and target reference.
  pub fn diagnostic_summary(&self) -> String {
    let mut parts = vec![format!("kind={}", self.kind.as_str())];
    if !self.entry_ids.is_empty() {
      parts.push(format!("entry_ids=[{}]", self.entry_ids.join(",")));
    }
    if !self.parent_ids.is_empty() {
      let parents = self
        .parent_ids
        .iter()
        .map(|parent| parent.as_deref().unwrap_or("(root)"))
        .collect::<Vec<_>>();
      parts.push(format!("parent_ids=[{}]", parents.join(",")));
    }
    if let Some(link_type) = self.link_type {
      parts.push(format!("link_type={}", link_type.as_str()));
    }
    if let Some(target_workspace_id) = self.target_workspace_id
      && target_workspace_id != self.workspace_id
    {
      parts.push(format!("target_workspace_id={target_workspace_id}"));
    }
    if let Some(target_id) = &self.target_id {
      parts.push(format!("target_id={target_id}"));
    }
    parts.join(" ")
  }
}

/// Tolerant Organizer projection preserving healthy subtrees alongside structured diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TolerantOrganizerSnapshot {
  pub snapshot: OrganizerSnapshot,
  pub inconsistencies: Vec<OrganizerInconsistency>,
}

/// Structured description of a newly introduced duplicate resource link caught at write ingress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntroducedOrganizerDuplicate {
  pub workspace_id: Uuid,
  pub link_type: OrganizerLinkType,
  pub target_workspace_id: Uuid,
  pub target_id: String,
  pub entry_ids: Vec<String>,
  pub parent_ids: Vec<Option<String>>,
}

impl IntroducedOrganizerDuplicate {
  pub fn error_message(&self) -> String {
    format!(
      "{ORGANIZER_DUPLICATE_INGRESS_CODE}: workspace_id={} link_type={} target_workspace_id={} target_id={} entry_ids=[{}]",
      self.workspace_id,
      self.link_type.as_str(),
      self.target_workspace_id,
      self.target_id,
      self.entry_ids.join(",")
    )
  }
}

fn parse_duplicate_ingress_error(fallback_workspace_id: Uuid, message: &str) -> Option<OrganizerError> {
  let rest = message
    .strip_prefix(ORGANIZER_DUPLICATE_INGRESS_CODE)?
    .trim_start_matches(':')
    .trim();
  let mut workspace_id = fallback_workspace_id;
  let mut link_type = None;
  let mut target_workspace_id = None;
  let mut target_id = None;
  let mut entry_ids = Vec::new();

  // Split `entry_ids=[...]` from the end first so spaces inside `target_id`
  // cannot corrupt tokenization.
  let head = if let Some((before_entries, entries_part)) = rest.rsplit_once(" entry_ids=[") {
    let inner = entries_part.trim_end().trim_end_matches(']');
    entry_ids = inner
      .split(',')
      .filter(|item| !item.is_empty())
      .map(str::to_string)
      .collect();
    before_entries
  } else {
    rest
  };

  let before_target = if let Some((prefix, target_part)) = head.split_once(" target_id=") {
    if !target_part.is_empty() {
      target_id = Some(target_part.to_string());
    }
    prefix
  } else {
    head
  };

  for token in before_target.split_whitespace() {
    if let Some(value) = token.strip_prefix("workspace_id=") {
      if let Ok(parsed) = Uuid::parse_str(value) {
        workspace_id = parsed;
      }
    } else if let Some(value) = token.strip_prefix("link_type=") {
      link_type = OrganizerLinkType::parse(value).ok();
    } else if let Some(value) = token.strip_prefix("target_workspace_id=") {
      target_workspace_id = Uuid::parse_str(value).ok();
    } else if let Some(value) = token.strip_prefix("target_id=")
      && !value.is_empty()
    {
      target_id = Some(value.to_string());
    } else if let Some(value) = token.strip_prefix("entry_ids=[") {
      let inner = value.trim_end_matches(']');
      entry_ids = inner
        .split(',')
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect();
    }
  }
  Some(OrganizerError::duplicate_resource(
    workspace_id,
    link_type,
    target_workspace_id,
    target_id,
    entry_ids,
  ))
}

/// Detect whether applying an Organizer update introduces any new duplicate resource link.
///
/// Pre-existing legacy duplicates are tolerated when untouched or reduced (for
/// example during repair or unrelated folder edits), while any newly created or
/// expanded duplicate link group—same folder or across folders—is rejected.
pub fn detect_introduced_duplicate_links(
  workspace_id: Uuid,
  before_payload: &[u8],
  after_payload: &[u8],
) -> Result<Option<IntroducedOrganizerDuplicate>, OrganizerError> {
  let (before_doc, _) = OrganizerDocument::decode_tolerant(workspace_id, before_payload.to_vec())?;
  let (after_doc, _) = OrganizerDocument::decode_tolerant(workspace_id, after_payload.to_vec())?;

  let mut before_groups = BTreeMap::<(OrganizerLinkType, Uuid, String), BTreeSet<String>>::new();
  for row in before_doc.rows.iter().filter(|row| !row.is_folder()) {
    let Ok(link_type) = row.link_type() else {
      continue;
    };
    before_groups
      .entry((
        link_type,
        row.effective_target_workspace_id(workspace_id),
        row.data.clone(),
      ))
      .or_default()
      .insert(row.id.clone());
  }

  let mut after_groups = BTreeMap::<(OrganizerLinkType, Uuid, String), Vec<&OrganizerRow>>::new();
  for row in after_doc.rows.iter().filter(|row| !row.is_folder()) {
    let Ok(link_type) = row.link_type() else {
      continue;
    };
    after_groups
      .entry((
        link_type,
        row.effective_target_workspace_id(workspace_id),
        row.data.clone(),
      ))
      .or_default()
      .push(row);
  }

  for ((link_type, target_workspace_id, target_id), rows) in after_groups {
    if rows.len() <= 1 {
      continue;
    }
    let preexisting_unchanged = before_groups
      .get(&(link_type, target_workspace_id, target_id.clone()))
      .is_some_and(|before_ids| before_ids.len() > 1 && rows.iter().all(|row| before_ids.contains(&row.id)));
    if preexisting_unchanged {
      continue;
    }
    let mut entry_ids = rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
    entry_ids.sort();
    entry_ids.dedup();
    let mut parent_ids = rows.iter().map(|row| row.parent_id.clone()).collect::<Vec<_>>();
    parent_ids.sort();
    parent_ids.dedup();
    return Ok(Some(IntroducedOrganizerDuplicate {
      workspace_id,
      link_type,
      target_workspace_id,
      target_id,
      entry_ids,
      parent_ids,
    }));
  }
  Ok(None)
}

/// Supported non-folder targets in the organizer document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OrganizerLinkType {
  FolderLink,
  Doc,
  Database,
  Collection,
  Tag,
  Workspace,
}

impl OrganizerLinkType {
  pub fn parse(value: &str) -> Result<Self, OrganizerError> {
    match value {
      "folder_link" => Ok(Self::FolderLink),
      "doc" => Ok(Self::Doc),
      "database" => Ok(Self::Database),
      "collection" => Ok(Self::Collection),
      "tag" => Ok(Self::Tag),
      "workspace" => Ok(Self::Workspace),
      _ => Err(OrganizerError::UnsupportedLinkType),
    }
  }

  pub const fn as_str(self) -> &'static str {
    match self {
      Self::FolderLink => "folder_link",
      Self::Doc => "doc",
      Self::Database => "database",
      Self::Collection => "collection",
      Self::Tag => "tag",
      Self::Workspace => "workspace",
    }
  }
}

fn organizer_resource_kind(link_type: OrganizerLinkType) -> Result<WorkspaceContentResourceKind, OrganizerError> {
  match link_type {
    OrganizerLinkType::FolderLink => Ok(WorkspaceContentResourceKind::Folder),
    OrganizerLinkType::Doc => Ok(WorkspaceContentResourceKind::Document),
    OrganizerLinkType::Database => Ok(WorkspaceContentResourceKind::Database),
    OrganizerLinkType::Collection => Ok(WorkspaceContentResourceKind::Collection),
    OrganizerLinkType::Tag => Ok(WorkspaceContentResourceKind::Tag),
    OrganizerLinkType::Workspace => Err(OrganizerError::UnsupportedLinkType),
  }
}

/// One decoded row from the organizer system document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizerRow {
  pub id: String,
  pub parent_id: Option<String>,
  /// Folder name for folders, target id for resource links.
  pub data: String,
  #[serde(rename = "type")]
  pub row_type: String,
  pub index: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub target_workspace_id: Option<Uuid>,
}

impl OrganizerRow {
  /// Structural containers include the identity retained as an Extract's
  /// workspace root. It is not an independently movable/deletable user folder.
  pub fn is_folder(&self) -> bool {
    self.row_type == "folder" || self.is_workspace_root()
  }

  pub fn is_workspace_root(&self) -> bool {
    self.row_type == "workspace-root"
  }

  pub fn link_type(&self) -> Result<OrganizerLinkType, OrganizerError> {
    OrganizerLinkType::parse(&self.row_type)
  }

  /// A decoded content-resource address, or no valid resource identity.
  pub fn resource_reference(
    &self,
    owner_workspace_id: Uuid,
  ) -> Result<Option<WorkspaceContentResourceRef>, OrganizerError> {
    let (kind, id) = if self.is_folder() {
      (WorkspaceContentResourceKind::Folder, self.id.as_str())
    } else {
      let kind = match self.link_type()? {
        OrganizerLinkType::FolderLink => WorkspaceContentResourceKind::Folder,
        OrganizerLinkType::Doc => WorkspaceContentResourceKind::Document,
        OrganizerLinkType::Database => WorkspaceContentResourceKind::Database,
        OrganizerLinkType::Tag => WorkspaceContentResourceKind::Tag,
        OrganizerLinkType::Collection => WorkspaceContentResourceKind::Collection,
        OrganizerLinkType::Workspace => return Ok(None),
      };
      (kind, self.data.as_str())
    };
    Ok(WorkspaceContentResourceRef::new(self.effective_target_workspace_id(owner_workspace_id), kind, id).ok())
  }

  /// Resolve a legacy-local or explicit cross-workspace target.
  pub fn effective_target_workspace_id(&self, owner_workspace_id: Uuid) -> Uuid {
    self.target_workspace_id.unwrap_or(owner_workspace_id)
  }
}

/// Recursive, deterministically ordered organizer node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizerSnapshotNode {
  #[serde(flatten)]
  pub row: OrganizerRow,
  pub children: Vec<OrganizerSnapshotNode>,
}

/// Validated organizer projection with a content-addressed Yjs revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizerSnapshot {
  pub workspace_id: Uuid,
  pub revision: String,
  pub roots: Vec<OrganizerSnapshotNode>,
}

impl OrganizerSnapshot {
  pub fn folder(&self, id: &str) -> Option<&OrganizerSnapshotNode> {
    fn find_folder<'a>(nodes: &'a [OrganizerSnapshotNode], id: &str) -> Option<&'a OrganizerSnapshotNode> {
      nodes.iter().filter(|node| node.row.is_folder()).find_map(|node| {
        if node.row.id == id {
          Some(node)
        } else {
          find_folder(&node.children, id)
        }
      })
    }
    find_folder(&self.roots, id)
  }

  /// Decode a transaction-local system snapshot with the canonical Organizer codec.
  pub fn from_update(workspace_id: Uuid, update: &[u8]) -> Result<Self, OrganizerError> {
    OrganizerDocument::decode(update.to_vec())?.snapshot(workspace_id)
  }

  /// Placements directly inside selected folders belong to the transfer projection.
  pub fn contained_resource_rows(&self, mappings: &[WorkspaceContentIdMapping]) -> Vec<OrganizerRow> {
    fn collect(nodes: &[OrganizerSnapshotNode], folders: &BTreeSet<&str>, rows: &mut Vec<OrganizerRow>) {
      for node in nodes {
        if !node.row.is_folder()
          && node
            .row
            .parent_id
            .as_deref()
            .is_some_and(|parent| folders.contains(parent))
        {
          rows.push(node.row.clone());
        }
        collect(&node.children, folders, rows);
      }
    }
    let folders = mappings
      .iter()
      .filter(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Folder)
      .map(|mapping| mapping.source.resource_id())
      .collect();
    let mut rows = Vec::new();
    collect(&self.roots, &folders, &mut rows);
    rows.sort_by(|left, right| left.id.cmp(&right.id));
    rows
  }

  /// Bind only the selected placements; unrelated Organizer edits are not stale reference proofs.
  pub fn contained_reference_revision(&self, mappings: &[WorkspaceContentIdMapping]) -> String {
    let rows = self.contained_resource_rows(mappings);
    let bytes = serde_json::to_vec(&(self.workspace_id, rows)).expect("typed Organizer rows are serializable");
    hex::encode(Sha256::digest(bytes))
  }

  /// Bind an XWS Link preview to visible placement, not CRDT maintenance or
  /// client bookkeeping. The byte revision remains the reindex write fence.
  pub fn content_revision(&self) -> String {
    let content =
      serde_json::to_vec(&(self.workspace_id, &self.roots)).expect("typed organizer rows are JSON serializable");
    hex::encode(Sha256::digest(content))
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedOrganizerFolder {
  pub folder_id: String,
  pub path: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum OrganizerFolderResolutionError {
  #[error("organizer folder was not found")]
  NotFound,
  #[error("organizer folder path segment `{segment}` at index {index} is ambiguous")]
  Ambiguous {
    index: usize,
    segment: String,
    candidate_ids: Vec<String>,
  },
}

/// Resolve an existing folder ID against one validated Organizer snapshot.
/// Consumers share this owner so MCP workflows cannot diverge on path meaning.
pub fn resolve_organizer_folder_id(snapshot: &OrganizerSnapshot, folder_id: &str) -> Option<ResolvedOrganizerFolder> {
  find_organizer_folder_path(&snapshot.roots, folder_id, &[])
}

/// Resolve an exact display-name path. Duplicate sibling names are an explicit
/// conflict rather than an arbitrary first match.
pub fn resolve_organizer_folder_path(
  snapshot: &OrganizerSnapshot,
  path: &[String],
) -> Result<ResolvedOrganizerFolder, OrganizerFolderResolutionError> {
  // Display paths start below Extract's structural root, matching navigation
  // and export paths rather than introducing the old folder's name again.
  let mut siblings = snapshot
    .roots
    .iter()
    .find(|node| node.row.is_workspace_root())
    .map_or(snapshot.roots.as_slice(), |root| root.children.as_slice());
  let mut folder_id = None;
  for (index, segment) in path.iter().enumerate() {
    let matches = siblings
      .iter()
      .filter(|node| node.row.is_folder() && node.row.data == *segment)
      .collect::<Vec<_>>();
    let [node] = matches.as_slice() else {
      if matches.is_empty() {
        return Err(OrganizerFolderResolutionError::NotFound);
      }
      let mut candidate_ids = matches.iter().map(|node| node.row.id.clone()).collect::<Vec<_>>();
      candidate_ids.sort_unstable();
      return Err(OrganizerFolderResolutionError::Ambiguous {
        index,
        segment: segment.clone(),
        candidate_ids,
      });
    };
    folder_id = Some(node.row.id.clone());
    siblings = &node.children;
  }
  Ok(ResolvedOrganizerFolder {
    folder_id: folder_id.ok_or(OrganizerFolderResolutionError::NotFound)?,
    path: path.to_vec(),
  })
}

fn find_organizer_folder_path(
  nodes: &[OrganizerSnapshotNode],
  folder_id: &str,
  parent: &[String],
) -> Option<ResolvedOrganizerFolder> {
  for node in nodes.iter().filter(|node| node.row.is_folder()) {
    let mut path = parent.to_vec();
    if !node.row.is_workspace_root() {
      path.push(node.row.data.clone());
    }
    if node.row.id == folder_id {
      return Some(ResolvedOrganizerFolder {
        folder_id: node.row.id.clone(),
        path,
      });
    }
    if let Some(found) = find_organizer_folder_path(&node.children, folder_id, &path) {
      return Some(found);
    }
  }
  None
}

/// Revisions and one target-relative Yjs update prepared for Copy staging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizerCopyProjection {
  pub source_reference_revision: String,
  pub source_revision: String,
  pub target_revision: String,
  pub rows: Vec<OrganizerRow>,
  #[serde(skip)]
  pub update: Vec<u8>,
}

/// Source and target deltas for one identity-preserving Move publication.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizerMoveProjection {
  pub source_reference_revision: String,
  pub source_revision: String,
  pub target_revision: String,
  pub source_rows: Vec<OrganizerRow>,
  pub target_rows: Vec<OrganizerRow>,
  #[serde(skip)]
  pub source_update: Vec<u8>,
  #[serde(skip)]
  pub target_update: Vec<u8>,
}

/// One validated organizer mutation prepared for atomic XWS Link publication.
///
/// An empty update denotes an exact idempotent replay of the operation-owned
/// row. The durable publication boundary still records and terminalizes that
/// replay, but must not append a duplicate Yjs update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizerLinkProjection {
  pub revision: String,
  pub row: OrganizerRow,
  #[serde(skip)]
  pub update: Vec<u8>,
}

/// One native Organizer delta for a receipt's reserved folder and entries.
#[derive(Debug, Clone)]
pub struct ProjectStarterPlacementProjection {
  pub revision: String,
  pub update: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct CreateOrganizerFolder {
  pub id: String,
  pub parent_id: Option<String>,
  pub name: String,
  pub index: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateOrganizerFolder {
  pub name: Option<String>,
  /// `None` means no parent update; `Some(None)` moves the folder to root.
  pub parent_id: Option<Option<String>>,
  pub index: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CreateOrganizerLink {
  pub id: String,
  pub parent_id: String,
  pub link_type: OrganizerLinkType,
  pub target_id: String,
  pub target_workspace_id: Option<Uuid>,
  pub index: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateOrganizerLink {
  pub parent_id: Option<String>,
  pub link_type: Option<OrganizerLinkType>,
  pub target_id: Option<String>,
  /// `None` means no update; `Some(None)` restores legacy/local semantics.
  pub target_workspace_id: Option<Option<Uuid>>,
  pub index: Option<String>,
}

/// Shared organizer service. It is deliberately independent of API transports.
#[derive(Clone)]
pub struct OrganizerService<P> {
  port: P,
}

impl<P: OrganizerDocumentPort> OrganizerService<P> {
  pub fn new(port: P) -> Self {
    Self { port }
  }

  #[tracing::instrument(skip(self), fields(%workspace_id))]
  pub async fn snapshot(&self, workspace_id: Uuid) -> Result<OrganizerSnapshot, OrganizerError> {
    let (snapshot, _) = self.snapshot_with_payload(workspace_id).await?;
    Ok(snapshot)
  }

  /// Load and validate the Organizer snapshot alongside its raw Yjs payload so
  /// callers (e.g. Git Sync planning) can project deterministic deltas without
  /// issuing a second document read.
  #[tracing::instrument(skip(self), fields(%workspace_id))]
  pub async fn snapshot_with_payload(
    &self,
    workspace_id: Uuid,
  ) -> Result<(OrganizerSnapshot, Vec<u8>), OrganizerError> {
    let payload = self.port.load_organizer_document(workspace_id).await?;
    let document = OrganizerDocument::decode(payload.clone())?;
    let snapshot = document.snapshot(workspace_id).inspect_err(|error| {
      tracing::warn!(
        %workspace_id,
        revision = %document.revision,
        error_kind = error.diagnostic_kind(),
        entry_ids = ?error.affected_entry_ids(),
        diagnostic = %error.diagnostic_summary(workspace_id),
        "organizer.snapshot.validation_failed"
      );
    })?;
    Ok((snapshot, payload))
  }

  /// Tolerant read projection for overview displays. Preserves valid folders
  /// and unambiguous links while reporting localized inconsistencies explicitly.
  /// Strict consumers such as Git-Sync must continue using [`Self::snapshot`].
  #[tracing::instrument(skip(self), fields(%workspace_id))]
  pub async fn snapshot_tolerant(&self, workspace_id: Uuid) -> Result<TolerantOrganizerSnapshot, OrganizerError> {
    let (document, decode_inconsistencies) = self.load_document_tolerant(workspace_id).await?;
    let tolerant = document.tolerant_snapshot(workspace_id, decode_inconsistencies);
    if !tolerant.inconsistencies.is_empty() {
      let inconsistencies = tolerant
        .inconsistencies
        .iter()
        .map(OrganizerInconsistency::diagnostic_summary)
        .collect::<Vec<_>>();
      tracing::warn!(
        %workspace_id,
        revision = %tolerant.snapshot.revision,
        inconsistency_count = tolerant.inconsistencies.len(),
        ?inconsistencies,
        "organizer.snapshot_tolerant.inconsistencies_isolated"
      );
    }
    Ok(tolerant)
  }

  /// Build a deterministic index-only repair plan without persistence.
  pub async fn plan_reindex(&self, workspace_id: Uuid) -> Result<OrganizerReindexPlan, OrganizerError> {
    let document = self.load_document(workspace_id).await?;
    document.validate(workspace_id)?;
    reindex::plan(workspace_id, &document)
  }

  /// Apply one previously built plan against its exact locked revision.
  pub async fn apply_reindex(&self, plan: &OrganizerReindexPlan) -> Result<Option<i64>, OrganizerError> {
    if plan.is_empty() {
      return Ok(None);
    }
    self
      .port
      .persist_organizer_revision_checked(plan.workspace_id, &plan.revision, plan.delta.clone())
      .await
      .map(Some)
  }

  /// Preview a targeted duplicate link repair plan without persisting changes.
  #[tracing::instrument(skip(self, selection), fields(%workspace_id, safe_only = selection.safe_only))]
  pub async fn plan_duplicate_repair(
    &self,
    workspace_id: Uuid,
    selection: &OrganizerDuplicateRepairSelection,
  ) -> Result<OrganizerDuplicateRepairPlan, OrganizerError> {
    let (document, decode_inconsistencies) = self.load_document_tolerant(workspace_id).await?;
    let tolerant = document.tolerant_snapshot(workspace_id, decode_inconsistencies);
    let plan = repair::plan(
      workspace_id,
      &document.source,
      &document.revision,
      &document.rows,
      &tolerant,
      selection,
    )
    .inspect_err(|error| {
      tracing::warn!(
        %workspace_id,
        revision = %document.revision,
        safe_only = selection.safe_only,
        error_kind = error.diagnostic_kind(),
        error = %error,
        "organizer.duplicate_repair.plan_rejected"
      );
    })?;
    if !plan.groups.is_empty() || !plan.other_inconsistencies.is_empty() {
      tracing::info!(
        %workspace_id,
        revision = %plan.revision,
        safe_only = plan.safe_only,
        duplicate_group_count = plan.groups.len(),
        removable_entry_count = plan.removed_entry_ids.len(),
        unresolved_conflict_count = plan.unresolved_conflict_count(),
        other_inconsistency_count = plan.other_inconsistencies.len(),
        removed_entry_ids = ?plan.removed_entry_ids,
        unresolved_entry_ids = ?plan.unresolved_entry_ids,
        "organizer.duplicate_repair.planned"
      );
    }
    Ok(plan)
  }

  /// Apply a previously previewed duplicate repair plan against its exact revision.
  #[tracing::instrument(skip(self, plan), fields(workspace_id = %plan.workspace_id, revision = %plan.revision, safe_only = plan.safe_only))]
  pub async fn apply_duplicate_repair(
    &self,
    plan: &OrganizerDuplicateRepairPlan,
  ) -> Result<Option<i64>, OrganizerError> {
    if !plan.safe_only && plan.has_unresolved_conflicts() {
      tracing::warn!(
        workspace_id = %plan.workspace_id,
        revision = %plan.revision,
        unresolved_entry_ids = ?plan.unresolved_entry_ids,
        "organizer.duplicate_repair.blocked_by_unresolved_conflicts"
      );
      return Err(OrganizerError::RepairConflict {
        workspace_id: plan.workspace_id,
        entry_ids: plan.unresolved_entry_ids.clone(),
      });
    }
    if plan.removed_entry_ids.is_empty() || plan.delta.is_empty() {
      return Ok(None);
    }
    let sequence = self
      .port
      .persist_organizer_revision_checked(plan.workspace_id, &plan.revision, plan.delta.clone())
      .await
      .inspect_err(|error| {
        tracing::warn!(
          workspace_id = %plan.workspace_id,
          revision = %plan.revision,
          error_kind = error.diagnostic_kind(),
          removed_entry_ids = ?plan.removed_entry_ids,
          error = %error,
          "organizer.duplicate_repair.apply_failed"
        );
      })?;
    tracing::info!(
      workspace_id = %plan.workspace_id,
      revision = %plan.revision,
      sequence,
      safe_only = plan.safe_only,
      removed_entries = ?plan.removed_entry_ids,
      kept_entries = ?plan.kept_entry_ids(),
      skipped_conflict_groups = plan.unresolved_conflict_count(),
      "organizer.duplicate_repair.applied"
    );
    Ok(Some(sequence))
  }

  /// Re-plan against live Organizer state and apply only if its current revision
  /// matches `expected_revision` from a prior dry-run preview.
  #[tracing::instrument(skip(self, selection), fields(%workspace_id, expected_revision, safe_only = selection.safe_only))]
  pub async fn apply_duplicate_repair_at_revision(
    &self,
    workspace_id: Uuid,
    expected_revision: &str,
    selection: &OrganizerDuplicateRepairSelection,
  ) -> Result<(OrganizerDuplicateRepairPlan, Option<i64>), OrganizerError> {
    let plan = self.plan_duplicate_repair(workspace_id, selection).await?;
    if plan.revision != expected_revision {
      tracing::warn!(
        %workspace_id,
        expected_revision,
        current_revision = %plan.revision,
        "organizer.duplicate_repair.stale_revision"
      );
      return Err(OrganizerError::StaleRevision {
        expected_revision: expected_revision.to_string(),
        current_revision: plan.revision,
      });
    }
    let sequence = self.apply_duplicate_repair(&plan).await?;
    Ok((plan, sequence))
  }

  /// Build one deterministic, target-relative organizer update for Copy.
  ///
  /// Top-level folders attach to the destination's structural root. Resource
  /// links are copied only when their containing folder is part of the mapping,
  /// so a direct document selection
  /// never invents an implicit destination folder. The returned revisions are
  /// rechecked immediately before publication.
  pub async fn project_copy(
    &self,
    operation_id: Uuid,
    source_workspace_id: Uuid,
    target_workspace_id: Uuid,
    mappings: &[WorkspaceContentIdMapping],
    reference_decisions: &[(String, WorkspaceContentReferenceDecision)],
  ) -> Result<OrganizerCopyProjection, OrganizerError> {
    if mappings.iter().any(|mapping| {
      mapping.source.kind() == WorkspaceContentResourceKind::Collection
        || mapping.target.kind() == WorkspaceContentResourceKind::Collection
    }) {
      return Err(OrganizerError::UnsupportedLinkType);
    }
    let source = self.load_document(source_workspace_id).await?;
    source.validate(source_workspace_id)?;
    let mut target = self.load_document(target_workspace_id).await?;
    target.validate(target_workspace_id)?;
    let source_snapshot = source.snapshot(source_workspace_id)?;
    let source_reference_revision = source_snapshot.contained_reference_revision(mappings);
    let source_revision = source_snapshot.revision;
    let target_revision = target.snapshot(target_workspace_id)?.revision;
    let mapped = mappings
      .iter()
      .map(|mapping| {
        (
          (mapping.source.kind(), mapping.source.resource_id().to_string()),
          mapping.target.clone(),
        )
      })
      .collect::<BTreeMap<_, _>>();
    let mapped_folders = mappings
      .iter()
      .filter(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Folder)
      .map(|mapping| (mapping.source.resource_id(), mapping.target.resource_id()))
      .collect::<BTreeMap<_, _>>();
    let mut rows = Vec::new();
    let local_collections = if source.rows.iter().any(|row| {
      row.row_type == OrganizerLinkType::Collection.as_str()
        && row.effective_target_workspace_id(source_workspace_id) == source_workspace_id
        && row
          .parent_id
          .as_deref()
          .is_some_and(|parent| mapped_folders.contains_key(parent))
    }) {
      self.collection_ids(source_workspace_id).await?
    } else {
      BTreeSet::new()
    };
    for source_row in &source.rows {
      if source_row.is_folder() {
        let Some(target_id) = mapped_folders.get(source_row.id.as_str()) else {
          continue;
        };
        if source_row.is_workspace_root() {
          return Err(OrganizerError::InvalidTarget);
        }
        rows.push(OrganizerRow {
          id: (*target_id).to_string(),
          parent_id: source_row
            .parent_id
            .as_deref()
            .and_then(|parent| mapped_folders.get(parent))
            .map(|parent| (*parent).to_string()),
          data: source_row.data.clone(),
          row_type: source_row.row_type.clone(),
          index: source_row.index.clone(),
          target_workspace_id: None,
        });
        continue;
      }
      let Some(parent_id) = source_row
        .parent_id
        .as_deref()
        .and_then(|parent| mapped_folders.get(parent))
      else {
        continue;
      };
      let link_type = source_row.link_type()?;
      if reference_decisions
        .iter()
        .any(|(id, decision)| id == &source_row.id && matches!(decision, WorkspaceContentReferenceDecision::Omit))
      {
        continue;
      }
      let source_target_workspace = source_row.effective_target_workspace_id(source_workspace_id);
      if link_type == OrganizerLinkType::Collection {
        if source_target_workspace == source_workspace_id && !local_collections.contains(&source_row.data) {
          continue;
        }
        rows.push(OrganizerRow {
          id: Uuid::new_v5(&operation_id, format!("organizer-row:{}", source_row.id).as_bytes()).to_string(),
          parent_id: Some((*parent_id).to_string()),
          target_workspace_id: Some(source_target_workspace),
          ..source_row.clone()
        });
        continue;
      }
      let mut transferred = source_row.clone();
      transferred.parent_id = Some((*parent_id).to_string());
      if !matches!(link_type, OrganizerLinkType::Workspace | OrganizerLinkType::FolderLink) {
        project_reference_row(
          &mut transferred,
          source_workspace_id,
          target_workspace_id,
          &mapped,
          reference_decisions,
        )?;
      }
      transferred.id = Uuid::new_v5(&operation_id, format!("organizer-row:{}", source_row.id).as_bytes()).to_string();
      rows.push(transferred);
    }
    rows.sort_by(|left, right| left.index.cmp(&right.index).then_with(|| left.id.cmp(&right.id)));
    target.retain_unique_tag_links(&mut rows, target_workspace_id);
    target.attach_to_workspace_root(&mut rows);
    target.validate_inserted_rows(&rows)?;
    for row in &rows {
      if target.rows.iter().any(|current| current.id == row.id && current != row) {
        return Err(OrganizerError::duplicate_resource(
          target_workspace_id,
          row.link_type().ok(),
          Some(row.effective_target_workspace_id(target_workspace_id)),
          Some(row.data.clone()),
          vec![row.id.clone()],
        ));
      }
      if !row.is_folder() {
        target.assert_unique_link(row, Some(&row.id), target_workspace_id)?;
      }
    }
    let update = target.write_rows(&rows, target_workspace_id)?;
    Ok(OrganizerCopyProjection {
      source_reference_revision,
      source_revision,
      target_revision,
      rows,
      update,
    })
  }

  /// Build both organizer mutations required by an identity-preserving Move.
  ///
  /// Rows contained by moved folders transfer to the target. References that
  /// remain in the source are retained as explicit cross-workspace links, so
  /// moving a document never silently removes an independently placed link.
  pub async fn project_move(
    &self,
    source_workspace_id: Uuid,
    target_workspace_id: Uuid,
    mappings: &[WorkspaceContentIdMapping],
    reference_decisions: &[(String, WorkspaceContentReferenceDecision)],
  ) -> Result<OrganizerMoveProjection, OrganizerError> {
    self
      .project_transfer(
        source_workspace_id,
        target_workspace_id,
        mappings,
        reference_decisions,
        None,
        None,
      )
      .await
  }

  /// Build the same identity-preserving transfer projection as Move while
  /// replacing the selected source folder in place with a Workspace link.
  pub async fn project_extract(
    &self,
    source_workspace_id: Uuid,
    target_workspace_id: Uuid,
    source_folder_id: &str,
    mappings: &[WorkspaceContentIdMapping],
    reference_decisions: &[(String, WorkspaceContentReferenceDecision)],
  ) -> Result<OrganizerMoveProjection, OrganizerError> {
    if source_folder_id.is_empty() || source_folder_id.chars().any(char::is_control) {
      return Err(OrganizerError::FolderNotFound(source_folder_id.to_string()));
    }
    self
      .project_transfer(
        source_workspace_id,
        target_workspace_id,
        mappings,
        reference_decisions,
        Some(source_folder_id),
        None,
      )
      .await
  }

  /// Restore only the original Extract slot authenticated by its publication
  /// receipt. A removed slot is vacant; a retargeted or foreign row is protected.
  pub async fn project_undo_extract(
    &self,
    source_workspace_id: Uuid,
    target_workspace_id: Uuid,
    folder_id: &str,
    mappings: &[WorkspaceContentIdMapping],
    reference_decisions: &[(String, WorkspaceContentReferenceDecision)],
  ) -> Result<OrganizerMoveProjection, OrganizerError> {
    self
      .project_transfer(
        source_workspace_id,
        target_workspace_id,
        mappings,
        reference_decisions,
        None,
        Some(folder_id),
      )
      .await
  }

  async fn project_transfer(
    &self,
    source_workspace_id: Uuid,
    target_workspace_id: Uuid,
    mappings: &[WorkspaceContentIdMapping],
    reference_decisions: &[(String, WorkspaceContentReferenceDecision)],
    extract_source_folder_id: Option<&str>,
    undo_extract_folder_id: Option<&str>,
  ) -> Result<OrganizerMoveProjection, OrganizerError> {
    if mappings.iter().any(|mapping| {
      mapping.source.kind() == WorkspaceContentResourceKind::Collection
        || mapping.target.kind() == WorkspaceContentResourceKind::Collection
    }) {
      return Err(OrganizerError::UnsupportedLinkType);
    }
    let mut source = self.load_document(source_workspace_id).await?;
    source.validate(source_workspace_id)?;
    let mut target = self.load_document(target_workspace_id).await?;
    target.validate(target_workspace_id)?;
    let source_snapshot = source.snapshot(source_workspace_id)?;
    let source_reference_revision = source_snapshot.contained_reference_revision(mappings);
    let source_revision = source_snapshot.revision;
    let target_revision = target.snapshot(target_workspace_id)?.revision;
    let undo_placeholder = if let Some(folder_id) = undo_extract_folder_id {
      if !mappings.iter().any(|mapping| {
        mapping.target.kind() == WorkspaceContentResourceKind::Folder && mapping.target.resource_id() == folder_id
      }) {
        return Err(OrganizerError::InvalidTarget);
      }
      let row = target.rows.iter().find(|row| row.id == folder_id);
      if row.is_some_and(|row| {
        row.row_type != OrganizerLinkType::Workspace.as_str()
          || row.data != source_workspace_id.to_string()
          || row.effective_target_workspace_id(target_workspace_id) != source_workspace_id
      }) {
        return Err(OrganizerError::duplicate_resource(
          target_workspace_id,
          Some(OrganizerLinkType::Workspace),
          Some(source_workspace_id),
          Some(source_workspace_id.to_string()),
          vec![folder_id.to_string()],
        ));
      }
      row.cloned()
    } else {
      None
    };
    let mapped = mappings
      .iter()
      .map(|mapping| {
        (
          (mapping.source.kind(), mapping.source.resource_id().to_string()),
          mapping.target.clone(),
        )
      })
      .collect::<BTreeMap<_, _>>();
    let mapped_folders = mappings
      .iter()
      .filter(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Folder)
      .map(|mapping| {
        (
          mapping.source.resource_id().to_string(),
          mapping.target.resource_id().to_string(),
        )
      })
      .collect::<BTreeMap<_, _>>();

    let moved_folder_ids = mapped_folders.keys().cloned().collect::<BTreeSet<_>>();
    let local_collections = if source.rows.iter().any(|row| {
      row.row_type == OrganizerLinkType::Collection.as_str()
        && row.effective_target_workspace_id(source_workspace_id) == source_workspace_id
        && row
          .parent_id
          .as_ref()
          .is_some_and(|parent| moved_folder_ids.contains(parent))
    }) {
      self.collection_ids(source_workspace_id).await?
    } else {
      BTreeSet::new()
    };
    let mut target_rows = Vec::new();
    let mut source_rows = Vec::new();
    let mut removed_ids = Vec::new();

    for row in source.rows.clone() {
      if row.is_folder() && moved_folder_ids.contains(&row.id) {
        if row.is_workspace_root() && undo_extract_folder_id.is_none() {
          return Err(OrganizerError::InvalidTarget);
        }
        let target_id = mapped_folders.get(&row.id).ok_or(OrganizerError::InvalidTarget)?;
        target_rows.push(OrganizerRow {
          id: target_id.clone(),
          parent_id: row.parent_id.as_ref().and_then(|id| mapped_folders.get(id)).cloned(),
          data: row.data.clone(),
          row_type: if extract_source_folder_id == Some(row.id.as_str()) {
            "workspace-root".into()
          } else if row.is_workspace_root() && undo_extract_folder_id.is_some() {
            "folder".into()
          } else {
            row.row_type.clone()
          },
          index: row.index.clone(),
          target_workspace_id: None,
        });
        if extract_source_folder_id == Some(row.id.as_str()) {
          source_rows.push(OrganizerRow {
            id: row.id,
            parent_id: row.parent_id,
            data: target_workspace_id.to_string(),
            row_type: OrganizerLinkType::Workspace.as_str().to_string(),
            index: row.index,
            target_workspace_id: Some(target_workspace_id),
          });
        } else {
          removed_ids.push(row.id);
        }
        continue;
      }
      if !row.is_folder() {
        let parent_is_moved = row
          .parent_id
          .as_deref()
          .is_some_and(|parent| moved_folder_ids.contains(parent));
        let link_type = row.link_type()?;
        let source_target_workspace = row.effective_target_workspace_id(source_workspace_id);

        if parent_is_moved {
          if reference_decisions
            .iter()
            .any(|(id, decision)| id == &row.id && matches!(decision, WorkspaceContentReferenceDecision::Omit))
          {
            removed_ids.push(row.id);
            continue;
          }
          let parent_id = row
            .parent_id
            .as_deref()
            .and_then(|parent| mapped_folders.get(parent))
            .cloned()
            .ok_or(OrganizerError::InvalidTarget)?;
          let mut transferred = row.clone();
          transferred.parent_id = Some(parent_id);
          if link_type == OrganizerLinkType::Collection {
            // Never adopt a lateral catalog. Only a proved missing local
            // definition is omitted; foreign existence stays unknown here.
            if source_target_workspace == source_workspace_id && !local_collections.contains(&row.data) {
              removed_ids.push(row.id);
              continue;
            }
            transferred.target_workspace_id = Some(source_target_workspace);
          } else if !matches!(link_type, OrganizerLinkType::Workspace | OrganizerLinkType::FolderLink) {
            project_reference_row(
              &mut transferred,
              source_workspace_id,
              target_workspace_id,
              &mapped,
              reference_decisions,
            )?;
          }
          target_rows.push(transferred);
          removed_ids.push(row.id);
          continue;
        }

        // A placement outside the selected tree changes only when its local
        // resource moves. Cross-workspace and Workspace links remain exactly
        // where they are. Tags remain in the source catalog, so their outside
        // placements also remain local rather than becoming relocation links.
        if source_target_workspace == source_workspace_id
          && !matches!(link_type, OrganizerLinkType::Workspace | OrganizerLinkType::Tag)
        {
          let kind = organizer_resource_kind(link_type)?;
          if let Some(mapped_target) = mapped.get(&(kind, row.data.clone())) {
            source_rows.push(OrganizerRow {
              data: mapped_target.resource_id().to_string(),
              target_workspace_id: Some(target_workspace_id),
              ..row
            });
          }
        }
      }
    }
    target_rows.sort_by(|left, right| left.index.cmp(&right.index).then_with(|| left.id.cmp(&right.id)));
    target.retain_unique_tag_links(&mut target_rows, target_workspace_id);
    target.attach_to_workspace_root(&mut target_rows);
    target.assign_append_indices(&mut target_rows)?;
    if let Some(placeholder) = &undo_placeholder {
      let restored = target_rows
        .iter_mut()
        .find(|row| row.is_folder() && row.id == placeholder.id)
        .ok_or(OrganizerError::InvalidTarget)?;
      restored.parent_id = placeholder.parent_id.clone();
      restored.index = placeholder.index.clone();
    }
    for row in &target_rows {
      if target
        .rows
        .iter()
        .any(|current| current.id == row.id && current != row && undo_placeholder.as_ref() != Some(current))
      {
        return Err(OrganizerError::duplicate_resource(
          target_workspace_id,
          row.link_type().ok(),
          Some(row.effective_target_workspace_id(target_workspace_id)),
          Some(row.data.clone()),
          vec![row.id.clone()],
        ));
      }
      if !row.is_folder() {
        target.assert_unique_link(row, Some(&row.id), target_workspace_id)?;
      }
    }
    let source_update = source.replace_and_delete_rows(&source_rows, &removed_ids, source_workspace_id)?;
    let target_update = target.write_rows(&target_rows, target_workspace_id)?;
    Ok(OrganizerMoveProjection {
      source_reference_revision,
      source_revision,
      target_revision,
      source_rows,
      target_rows,
      source_update,
      target_update,
    })
  }

  async fn collection_ids(&self, workspace_id: Uuid) -> Result<BTreeSet<String>, OrganizerError> {
    let root = self.port.load_workspace_root_document(workspace_id).await?;
    let catalog = yjs::extract_workspace_collections(&root).map_err(|_| OrganizerError::Decode)?;
    Ok(
      catalog
        .into_iter()
        .filter_map(|value| value.get("id").and_then(serde_json::Value::as_str).map(str::to_string))
        .collect(),
    )
  }

  pub async fn create_folder(
    &self,
    workspace_id: Uuid,
    request: CreateOrganizerFolder,
  ) -> Result<OrganizerRow, OrganizerError> {
    validate_folder_name(&request.name)?;
    let mut document = self.load_document(workspace_id).await?;
    document.validate(workspace_id)?;
    if document.rows.iter().any(|row| row.id == request.id) {
      return Err(OrganizerError::duplicate_resource(
        workspace_id,
        None,
        None,
        None,
        vec![request.id],
      ));
    }
    let parent_id = request.parent_id.or_else(|| document.workspace_root_id());
    if let Some(parent_id) = &parent_id {
      document.assert_folder(parent_id)?;
    }
    let index = document.resolve_placement_index(parent_id.as_deref(), None, request.index.as_deref())?;
    let row = OrganizerRow {
      id: request.id,
      parent_id,
      data: request.name,
      row_type: "folder".to_string(),
      index,
      target_workspace_id: None,
    };
    let update = document.write_row(&row, true)?;
    self.port.persist_organizer_update(workspace_id, update).await?;
    Ok(row)
  }

  pub async fn update_folder(
    &self,
    workspace_id: Uuid,
    folder_id: &str,
    patch: UpdateOrganizerFolder,
  ) -> Result<OrganizerRow, OrganizerError> {
    if patch.name.is_none() && patch.parent_id.is_none() && patch.index.is_none() {
      return Err(OrganizerError::EmptyMutation);
    }
    if let Some(name) = &patch.name {
      validate_folder_name(name)?;
    }
    let mut document = self.load_document(workspace_id).await?;
    document.validate(workspace_id)?;
    let current = document
      .rows
      .iter()
      .find(|row| row.id == folder_id && row.is_folder())
      .cloned()
      .ok_or_else(|| OrganizerError::FolderNotFound(folder_id.to_string()))?;
    if current.is_workspace_root() {
      return Err(OrganizerError::InvalidTarget);
    }
    let next_parent = patch
      .parent_id
      .clone()
      .map(|parent| parent.or_else(|| document.workspace_root_id()))
      .unwrap_or_else(|| current.parent_id.clone());
    if let Some(parent_id) = &next_parent {
      document.assert_folder(parent_id)?;
      if parent_id == folder_id || document.is_ancestor(parent_id, folder_id)? {
        return Err(OrganizerError::Cycle(folder_id.to_string()));
      }
    }
    let parent_changed = next_parent != current.parent_id;
    let index_update = if parent_changed || patch.index.is_some() {
      Some(document.resolve_placement_index(next_parent.as_deref(), Some(folder_id), patch.index.as_deref())?)
    } else {
      None
    };
    let updated = OrganizerRow {
      data: patch.name.clone().unwrap_or_else(|| current.data.clone()),
      parent_id: next_parent,
      index: index_update.clone().unwrap_or_else(|| current.index.clone()),
      ..current
    };
    let row = document.doc.get_or_insert_map(folder_id);
    let update = document.mutate(|txn| {
      if let Some(name) = patch.name {
        row.insert(txn, "data", name);
      }
      if patch.parent_id.is_some() {
        insert_optional_string(&row, txn, "parentId", updated.parent_id.clone());
      }
      if let Some(index) = index_update {
        row.insert(txn, "index", index);
      }
    });
    self.port.persist_organizer_update(workspace_id, update).await?;
    Ok(updated)
  }

  pub async fn delete_folder(&self, workspace_id: Uuid, folder_id: &str) -> Result<Vec<String>, OrganizerError> {
    let mut document = self.load_document(workspace_id).await?;
    document.validate(workspace_id)?;
    if !document.rows.iter().any(|row| row.id == folder_id && row.is_folder()) {
      return Err(OrganizerError::FolderNotFound(folder_id.to_string()));
    }
    if document
      .rows
      .iter()
      .any(|row| row.id == folder_id && row.is_workspace_root())
    {
      return Err(OrganizerError::InvalidTarget);
    }
    let deleted_ids = document.subtree_ids(folder_id)?;
    let update = document.delete_rows(&deleted_ids);
    self.port.persist_organizer_update(workspace_id, update).await?;
    Ok(deleted_ids)
  }

  /// Atomically tombstone `folder_id` and its entire Organizer subtree in one
  /// Yjs transaction, soft-delete any bound `doc_kind = 'overview'` documents
  /// (`folder_deleted_at = now()`, `docs.deleted_at = now()`), and remove
  /// orphaned `overview_settings.folders.<id>` presentation entries.
  pub async fn delete_folder_with_cascade(
    &self,
    workspace_id: Uuid,
    folder_id: &str,
    actor_id: Uuid,
    overview_store: &dyn crate::workspace_overview::WorkspaceOverviewStore,
  ) -> Result<crate::workspace_overview::FolderDeleteCascadeResult, OrganizerError> {
    overview_store
      .delete_folder_with_cascade_atomic(workspace_id, folder_id, actor_id)
      .await
  }

  #[tracing::instrument(skip(self, request), fields(%workspace_id, entry_id = %request.id, parent_id = %request.parent_id, link_type = request.link_type.as_str()))]
  pub async fn create_link(
    &self,
    workspace_id: Uuid,
    request: CreateOrganizerLink,
  ) -> Result<OrganizerRow, OrganizerError> {
    validate_link_target(request.link_type, &request.target_id, request.target_workspace_id)?;
    let mut document = self.load_document(workspace_id).await?;
    document.validate(workspace_id).inspect_err(|error| {
      tracing::warn!(
        %workspace_id,
        entry_id = %request.id,
        error_kind = error.diagnostic_kind(),
        diagnostic = %error.diagnostic_summary(workspace_id),
        "organizer.create_link.precondition_failed"
      );
    })?;
    document.assert_folder(&request.parent_id)?;
    if document.rows.iter().any(|row| row.id == request.id) {
      let err = OrganizerError::duplicate_resource(
        workspace_id,
        Some(request.link_type),
        Some(request.target_workspace_id.unwrap_or(workspace_id)),
        Some(request.target_id),
        vec![request.id],
      );
      tracing::warn!(
        %workspace_id,
        error_kind = err.diagnostic_kind(),
        diagnostic = %err.diagnostic_summary(workspace_id),
        "organizer.create_link.duplicate_rejected"
      );
      return Err(err);
    }
    let index = document.resolve_placement_index(Some(&request.parent_id), None, request.index.as_deref())?;
    let row = OrganizerRow {
      id: request.id,
      parent_id: Some(request.parent_id),
      data: request.target_id,
      row_type: request.link_type.as_str().to_string(),
      index,
      target_workspace_id: request.target_workspace_id,
    };
    document
      .assert_unique_link(&row, None, workspace_id)
      .inspect_err(|error| {
        tracing::warn!(
          %workspace_id,
          entry_id = %row.id,
          parent_id = ?row.parent_id,
          error_kind = error.diagnostic_kind(),
          diagnostic = %error.diagnostic_summary(workspace_id),
          "organizer.create_link.duplicate_rejected"
        );
      })?;
    let update = document.write_row(&row, true)?;
    self.port.persist_organizer_update(workspace_id, update).await?;
    Ok(row)
  }

  /// Prepare an operation-owned link without writing product state.
  ///
  /// XWS publication uses this projection to commit the organizer update,
  /// publication outbox, terminal operation status, and lease release in one
  /// PostgreSQL transaction. Ordinary organizer mutations continue to use the
  /// direct persistence methods above.
  pub async fn project_operation_link(
    &self,
    workspace_id: Uuid,
    request: CreateOrganizerLink,
  ) -> Result<OrganizerLinkProjection, OrganizerError> {
    validate_link_target(request.link_type, &request.target_id, request.target_workspace_id)?;
    if let Some(index) = request.index.as_deref() {
      validate_order_key(index).map_err(|_| OrganizerError::InvalidOrderKey)?;
    }
    let mut document = self.load_document(workspace_id).await?;
    document.validate(workspace_id)?;
    let revision = document.snapshot(workspace_id)?.content_revision();
    if let Some(current) = document.rows.iter().find(|current| current.id == request.id) {
      let index_matches = request.index.as_ref().is_none_or(|index| current.index == *index);
      let semantics_match = current.parent_id.as_deref() == Some(request.parent_id.as_str())
        && current.data == request.target_id
        && current.row_type == request.link_type.as_str()
        && current.target_workspace_id == request.target_workspace_id;
      return if index_matches && semantics_match {
        Ok(OrganizerLinkProjection {
          revision,
          row: current.clone(),
          update: Vec::new(),
        })
      } else {
        Err(OrganizerError::duplicate_resource(
          workspace_id,
          Some(request.link_type),
          Some(request.target_workspace_id.unwrap_or(workspace_id)),
          Some(request.target_id),
          vec![request.id],
        ))
      };
    }
    let index = document.resolve_placement_index(Some(&request.parent_id), None, request.index.as_deref())?;
    let row = OrganizerRow {
      id: request.id,
      parent_id: Some(request.parent_id),
      data: request.target_id,
      row_type: request.link_type.as_str().to_string(),
      index,
      target_workspace_id: request.target_workspace_id,
    };
    document.assert_folder(row.parent_id.as_deref().expect("link parent is present"))?;
    document.assert_unique_link(&row, None, workspace_id)?;
    let update = document.write_row(&row, true)?;
    Ok(OrganizerLinkProjection { revision, row, update })
  }

  /// Project a single accepted placement batch without touching document bodies.
  /// Reserved IDs must still be absent: atomic ACK means an unacknowledged
  /// preexisting row is not ours to adopt, even if its visible fields match.
  pub async fn project_starter_placement(
    &self,
    accepted: &crate::workspace::AcceptedProjectStarter,
    stage: &crate::workspace::ProjectPlacementStage,
  ) -> Result<ProjectStarterPlacementProjection, OrganizerError> {
    self
      .document_starter_placement(&accepted.document_receipt(), stage)
      .await
  }
  pub async fn document_starter_placement(
    &self,
    accepted: &crate::workspace::StarterDocumentReceipt,
    stage: &crate::workspace::ProjectPlacementStage,
  ) -> Result<ProjectStarterPlacementProjection, OrganizerError> {
    use myoxus_domain::assistant_package::AssistantFolderDestination;
    let workspace = accepted.workspace_id;
    let mut document = self.load_document(workspace).await?;
    document.validate(workspace)?;
    let revision = document.snapshot(workspace)?.content_revision();
    let before = document.doc.transact().state_vector();
    let folder_id = accepted.folder_id.as_ref().ok_or(OrganizerError::InvalidTarget)?;
    match accepted.folder.as_ref().ok_or(OrganizerError::InvalidTarget)? {
      AssistantFolderDestination::Existing { id } => {
        if id != folder_id {
          return Err(OrganizerError::InvalidTarget);
        }
        document.assert_folder(id)?;
      }
      AssistantFolderDestination::New { .. } if *stage != crate::workspace::ProjectPlacementStage::Folder => {
        document.assert_folder(folder_id)?;
      }
      AssistantFolderDestination::New { name, parent } => {
        validate_folder_name(name)?;
        if document.rows.iter().any(|row| row.id == *folder_id) {
          return Err(OrganizerError::duplicate_resource(
            workspace,
            None,
            None,
            None,
            vec![folder_id.clone()],
          ));
        }
        let parent_id = parent.clone().or_else(|| document.workspace_root_id());
        if let Some(parent) = &parent_id {
          document.assert_folder(parent)?;
        }
        let index = document.resolve_placement_index(parent_id.as_deref(), None, None)?;
        document.write_rows(
          &[OrganizerRow {
            id: folder_id.clone(),
            parent_id,
            data: name.clone(),
            row_type: "folder".into(),
            index,
            target_workspace_id: None,
          }],
          workspace,
        )?;
      }
    }
    let mut links = Vec::new();
    match stage {
      crate::workspace::ProjectPlacementStage::Folder => {}
      crate::workspace::ProjectPlacementStage::NativeLink { component_id } => {
        links.push(starter_setup_link(accepted, component_id)?);
      }
      crate::workspace::ProjectPlacementStage::CompleteDocuments => {}
      crate::workspace::ProjectPlacementStage::Project => {
        let crate::workspace::StarterDocumentOrigin::Project { database_id, entry_id } = &accepted.origin else {
          return Err(OrganizerError::InvalidTarget);
        };
        links.push((
          entry_id.clone().ok_or(OrganizerError::InvalidTarget)?,
          OrganizerLinkType::Database,
          database_id.to_string(),
        ));
      }
      crate::workspace::ProjectPlacementStage::Document { component_id } => {
        let ids = accepted
          .ids
          .iter()
          .find(|ids| ids.component_id == *component_id)
          .ok_or(OrganizerError::InvalidTarget)?;
        let created = accepted
          .progress
          .documents
          .get(component_id)
          .ok_or(OrganizerError::InvalidTarget)?;
        if created.doc_id != ids.doc_id {
          return Err(OrganizerError::InvalidTarget);
        }
        links.push((
          ids.entry_id.clone(),
          OrganizerLinkType::Doc,
          created.external_id.clone(),
        ));
      }
    }
    for (id, kind, target) in links {
      validate_link_target(kind, &target, None)?;
      if document.rows.iter().any(|row| row.id == id) {
        return Err(OrganizerError::duplicate_resource(
          workspace,
          Some(kind),
          Some(workspace),
          Some(target),
          vec![id],
        ));
      }
      let row = OrganizerRow {
        id,
        parent_id: Some(folder_id.clone()),
        data: target,
        row_type: kind.as_str().into(),
        index: document.resolve_placement_index(Some(folder_id), None, None)?,
        target_workspace_id: None,
      };
      document.assert_unique_link(&row, None, workspace)?;
      document.write_rows(&[row], workspace)?;
    }
    let update = document.doc.transact().encode_state_as_update_v1(&before);
    Ok(ProjectStarterPlacementProjection { revision, update })
  }

  #[tracing::instrument(skip(self, patch), fields(%workspace_id, entry_id))]
  pub async fn update_link(
    &self,
    workspace_id: Uuid,
    entry_id: &str,
    patch: UpdateOrganizerLink,
  ) -> Result<OrganizerRow, OrganizerError> {
    if patch.parent_id.is_none()
      && patch.link_type.is_none()
      && patch.target_id.is_none()
      && patch.target_workspace_id.is_none()
      && patch.index.is_none()
    {
      return Err(OrganizerError::EmptyMutation);
    }
    let mut document = self.load_document(workspace_id).await?;
    document.validate(workspace_id).inspect_err(|error| {
      tracing::warn!(
        %workspace_id,
        entry_id,
        error_kind = error.diagnostic_kind(),
        diagnostic = %error.diagnostic_summary(workspace_id),
        "organizer.update_link.precondition_failed"
      );
    })?;
    let current = document
      .rows
      .iter()
      .find(|row| row.id == entry_id && !row.is_folder())
      .cloned()
      .ok_or_else(|| OrganizerError::EntryNotFound(entry_id.to_string()))?;
    let parent_id = patch
      .parent_id
      .clone()
      .or_else(|| current.parent_id.clone())
      .ok_or(OrganizerError::EntryAtRoot)?;
    document.assert_folder(&parent_id)?;
    let link_type = patch.link_type.unwrap_or(current.link_type()?);
    let target_id = patch.target_id.clone().unwrap_or_else(|| current.data.clone());
    let target_workspace_id = patch.target_workspace_id.unwrap_or(current.target_workspace_id);
    validate_link_target(link_type, &target_id, target_workspace_id)?;
    let parent_changed = current.parent_id.as_deref() != Some(parent_id.as_str());
    let index_update = if parent_changed || patch.index.is_some() {
      Some(document.resolve_placement_index(Some(&parent_id), Some(entry_id), patch.index.as_deref())?)
    } else {
      None
    };
    let updated = OrganizerRow {
      id: current.id,
      parent_id: Some(parent_id),
      data: target_id,
      row_type: link_type.as_str().to_string(),
      index: index_update.clone().unwrap_or(current.index),
      target_workspace_id,
    };
    document
      .assert_unique_link(&updated, Some(entry_id), workspace_id)
      .inspect_err(|error| {
        tracing::warn!(
          %workspace_id,
          entry_id,
          parent_id = ?updated.parent_id,
          error_kind = error.diagnostic_kind(),
          diagnostic = %error.diagnostic_summary(workspace_id),
          "organizer.update_link.duplicate_rejected"
        );
      })?;
    let row = document.doc.get_or_insert_map(entry_id);
    let update = document.mutate(|txn| {
      if let Some(parent_id) = patch.parent_id {
        row.insert(txn, "parentId", parent_id);
      }
      if let Some(link_type) = patch.link_type {
        row.insert(txn, "type", link_type.as_str());
      }
      if let Some(target_id) = patch.target_id {
        row.insert(txn, "data", target_id);
      }
      if let Some(target_workspace_id) = patch.target_workspace_id {
        insert_optional_uuid(&row, txn, "targetWorkspaceId", target_workspace_id);
      }
      if let Some(index) = index_update {
        row.insert(txn, "index", index);
      }
    });
    self.port.persist_organizer_update(workspace_id, update).await?;
    Ok(updated)
  }

  #[tracing::instrument(skip(self), fields(%workspace_id, entry_id))]
  pub async fn delete_link(&self, workspace_id: Uuid, entry_id: &str) -> Result<(), OrganizerError> {
    // Allow removing an individual link even when the Organizer contains
    // duplicate links or other localized inconsistencies elsewhere.
    let (mut document, decode_inconsistencies) = self.load_document_tolerant(workspace_id).await?;
    let target_row = document
      .rows
      .iter()
      .find(|row| row.id == entry_id && !row.is_folder())
      .cloned();
    let Some(target_row) = target_row else {
      tracing::warn!(%workspace_id, entry_id, "organizer.delete_link.entry_not_found");
      return Err(OrganizerError::EntryNotFound(entry_id.to_string()));
    };
    let had_inconsistencies = !decode_inconsistencies.is_empty() || document.validate(workspace_id).is_err();
    let update = document.delete_rows(&[entry_id.to_string()]);
    self.port.persist_organizer_update(workspace_id, update).await?;
    tracing::info!(
      %workspace_id,
      entry_id,
      parent_id = ?target_row.parent_id,
      row_type = %target_row.row_type,
      target_id = %target_row.data,
      had_inconsistencies,
      "organizer.delete_link.applied"
    );
    Ok(())
  }

  async fn load_document(&self, workspace_id: Uuid) -> Result<OrganizerDocument, OrganizerError> {
    let payload = self.port.load_organizer_document(workspace_id).await?;
    OrganizerDocument::decode(payload).inspect_err(|error| {
      if matches!(error, OrganizerError::MalformedRow(_)) {
        tracing::warn!(
          %workspace_id,
          error_kind = error.diagnostic_kind(),
          entry_ids = ?error.affected_entry_ids(),
          diagnostic = %error.diagnostic_summary(workspace_id),
          "organizer.document.malformed_row"
        );
      }
    })
  }

  async fn load_document_tolerant(
    &self,
    workspace_id: Uuid,
  ) -> Result<(OrganizerDocument, Vec<OrganizerInconsistency>), OrganizerError> {
    OrganizerDocument::decode_tolerant(workspace_id, self.port.load_organizer_document(workspace_id).await?)
  }
}

struct OrganizerDocument {
  doc: Doc,
  rows: Vec<OrganizerRow>,
  revision: String,
  source: Vec<u8>,
}

impl OrganizerDocument {
  fn decode(payload: Vec<u8>) -> Result<Self, OrganizerError> {
    let (doc, revision) = decode_yjs_document(&payload)?;
    let rows = decode_rows(&doc)?;
    Ok(Self {
      doc,
      rows,
      revision,
      source: payload,
    })
  }

  fn decode_tolerant(
    workspace_id: Uuid,
    payload: Vec<u8>,
  ) -> Result<(Self, Vec<OrganizerInconsistency>), OrganizerError> {
    let (doc, revision) = decode_yjs_document(&payload)?;
    let (rows, inconsistencies) = decode_rows_tolerant(&doc, workspace_id);
    Ok((
      Self {
        doc,
        rows,
        revision,
        source: payload,
      },
      inconsistencies,
    ))
  }

  fn validate(&self, workspace_id: Uuid) -> Result<(), OrganizerError> {
    let workspace_roots = self
      .rows
      .iter()
      .filter(|row| row.is_workspace_root())
      .collect::<Vec<_>>();
    if workspace_roots.len() > 1 || workspace_roots.iter().any(|row| row.parent_id.is_some()) {
      return Err(OrganizerError::duplicate_resource(
        workspace_id,
        None,
        None,
        None,
        workspace_roots.iter().map(|row| row.id.clone()).collect(),
      ));
    }
    let mut rows_by_id = BTreeMap::<&str, usize>::new();
    for row in &self.rows {
      *rows_by_id.entry(row.id.as_str()).or_default() += 1;
    }
    let duplicate_ids = rows_by_id
      .into_iter()
      .filter(|&(_, count)| count > 1)
      .map(|(id, _)| id.to_string())
      .collect::<Vec<_>>();
    if !duplicate_ids.is_empty() {
      return Err(OrganizerError::duplicate_resource(
        workspace_id,
        None,
        None,
        None,
        duplicate_ids,
      ));
    }
    let mut links = BTreeMap::<(OrganizerLinkType, Uuid, &str), Vec<String>>::new();
    for row in &self.rows {
      if let Some(parent_id) = &row.parent_id {
        self.assert_folder(parent_id)?;
      } else if !row.is_folder() && row.link_type()? != OrganizerLinkType::Workspace {
        return Err(OrganizerError::EntryAtRoot);
      }
      if !row.is_folder() {
        let link_type = row.link_type()?;
        // Broken persisted resource targets are readable. Workspace-link
        // structure and all newly authored placements remain strict.
        if matches!(link_type, OrganizerLinkType::Workspace | OrganizerLinkType::FolderLink) {
          validate_link_target(link_type, &row.data, row.target_workspace_id)?;
        }
        links
          .entry((
            link_type,
            row.effective_target_workspace_id(workspace_id),
            row.data.as_str(),
          ))
          .or_default()
          .push(row.id.clone());
      }
    }
    if let Some(((link_type, target_workspace_id, target_id), entry_ids)) =
      links.into_iter().find(|(_, entry_ids)| entry_ids.len() > 1)
    {
      return Err(OrganizerError::duplicate_resource(
        workspace_id,
        Some(link_type),
        Some(target_workspace_id),
        Some(target_id.to_string()),
        entry_ids,
      ));
    }
    for row in self.rows.iter().filter(|row| row.is_folder()) {
      self.ancestor_chain(&row.id)?;
    }
    Ok(())
  }

  /// Build a fault-tolerant snapshot that keeps valid folders and unambiguous
  /// links usable while isolating localized inconsistencies for diagnostics.
  fn tolerant_snapshot(
    &self,
    workspace_id: Uuid,
    mut inconsistencies: Vec<OrganizerInconsistency>,
  ) -> TolerantOrganizerSnapshot {
    // 1. Deduplicate identical row IDs deterministically.
    let mut by_id = BTreeMap::<&str, Vec<&OrganizerRow>>::new();
    for row in &self.rows {
      by_id.entry(row.id.as_str()).or_default().push(row);
    }
    let mut unique_rows = Vec::with_capacity(by_id.len());
    for (id, rows) in by_id {
      if rows.len() > 1 {
        let mut parent_ids = rows.iter().map(|row| row.parent_id.clone()).collect::<Vec<_>>();
        parent_ids.sort();
        parent_ids.dedup();
        inconsistencies.push(OrganizerInconsistency {
          kind: OrganizerInconsistencyKind::DuplicateRowId,
          workspace_id,
          entry_ids: vec![id.to_string()],
          parent_ids,
          link_type: None,
          target_workspace_id: None,
          target_id: None,
        });
      }
      unique_rows.push(rows[0]);
    }

    // 2. Enforce at most one top-level workspace-root container.
    let mut workspace_roots = unique_rows
      .iter()
      .copied()
      .filter(|row| row.is_workspace_root())
      .collect::<Vec<_>>();
    workspace_roots.sort_by(|left, right| left.id.cmp(&right.id));
    let canonical_workspace_root = workspace_roots
      .iter()
      .copied()
      .find(|row| row.parent_id.is_none())
      .map(|row| row.id.as_str());
    let invalid_workspace_roots = workspace_roots
      .iter()
      .filter(|row| Some(row.id.as_str()) != canonical_workspace_root)
      .collect::<Vec<_>>();
    if !invalid_workspace_roots.is_empty() {
      let mut entry_ids = workspace_roots.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
      entry_ids.sort();
      let mut parent_ids = workspace_roots
        .iter()
        .map(|row| row.parent_id.clone())
        .collect::<Vec<_>>();
      parent_ids.sort();
      parent_ids.dedup();
      inconsistencies.push(OrganizerInconsistency {
        kind: OrganizerInconsistencyKind::DuplicateWorkspaceRoot,
        workspace_id,
        entry_ids,
        parent_ids,
        link_type: None,
        target_workspace_id: None,
        target_id: None,
      });
    }

    // 3. Validate folder hierarchy: isolate broken parents and cycles without
    // blocking healthy sibling subtrees.
    let candidate_folders = unique_rows
      .iter()
      .copied()
      .filter(|row| row.is_folder() && (!row.is_workspace_root() || Some(row.id.as_str()) == canonical_workspace_root))
      .map(|row| (row.id.as_str(), row))
      .collect::<BTreeMap<_, _>>();
    let mut valid_folders = BTreeMap::<&str, &OrganizerRow>::new();
    let mut reported_cycles = BTreeSet::<Vec<String>>::new();
    for (&folder_id, &folder_row) in &candidate_folders {
      let mut current = Some(folder_id);
      let mut trail: Vec<&str> = Vec::new();
      let mut trail_index = BTreeMap::<&str, usize>::new();
      let mut valid = true;
      while let Some(id) = current {
        if let Some(&cycle_start) = trail_index.get(id) {
          let mut cycle_ids = trail[cycle_start..]
            .iter()
            .map(|item| (*item).to_string())
            .collect::<Vec<_>>();
          cycle_ids.sort();
          if reported_cycles.insert(cycle_ids.clone()) {
            inconsistencies.push(OrganizerInconsistency {
              kind: OrganizerInconsistencyKind::Cycle,
              workspace_id,
              entry_ids: cycle_ids,
              parent_ids: Vec::new(),
              link_type: None,
              target_workspace_id: None,
              target_id: None,
            });
          }
          if !trail[cycle_start..].contains(&folder_id) {
            inconsistencies.push(OrganizerInconsistency {
              kind: OrganizerInconsistencyKind::BrokenParent,
              workspace_id,
              entry_ids: vec![folder_id.to_string()],
              parent_ids: vec![folder_row.parent_id.clone()],
              link_type: None,
              target_workspace_id: None,
              target_id: None,
            });
          }
          valid = false;
          break;
        }
        let Some(row) = candidate_folders.get(id) else {
          inconsistencies.push(OrganizerInconsistency {
            kind: OrganizerInconsistencyKind::BrokenParent,
            workspace_id,
            entry_ids: vec![folder_id.to_string()],
            parent_ids: vec![folder_row.parent_id.clone()],
            link_type: None,
            target_workspace_id: None,
            target_id: None,
          });
          valid = false;
          break;
        };
        trail_index.insert(id, trail.len());
        trail.push(id);
        current = row.parent_id.as_deref();
      }
      if valid {
        valid_folders.insert(folder_id, folder_row);
      }
    }

    // 4. Validate non-folder link rows and isolate localized link defects.
    let mut candidate_links = Vec::new();
    for row in unique_rows.into_iter().filter(|row| !row.is_folder()) {
      let Ok(link_type) = row.link_type() else {
        inconsistencies.push(OrganizerInconsistency {
          kind: OrganizerInconsistencyKind::UnsupportedLinkType,
          workspace_id,
          entry_ids: vec![row.id.clone()],
          parent_ids: vec![row.parent_id.clone()],
          link_type: None,
          target_workspace_id: row.target_workspace_id,
          target_id: Some(row.data.clone()),
        });
        continue;
      };
      let target_workspace_id = row.effective_target_workspace_id(workspace_id);
      if let Some(parent_id) = row.parent_id.as_deref() {
        if !valid_folders.contains_key(parent_id) {
          inconsistencies.push(OrganizerInconsistency {
            kind: OrganizerInconsistencyKind::BrokenParent,
            workspace_id,
            entry_ids: vec![row.id.clone()],
            parent_ids: vec![row.parent_id.clone()],
            link_type: Some(link_type),
            target_workspace_id: Some(target_workspace_id),
            target_id: Some(row.data.clone()),
          });
          continue;
        }
      } else if link_type != OrganizerLinkType::Workspace {
        inconsistencies.push(OrganizerInconsistency {
          kind: OrganizerInconsistencyKind::EntryAtRoot,
          workspace_id,
          entry_ids: vec![row.id.clone()],
          parent_ids: vec![None],
          link_type: Some(link_type),
          target_workspace_id: Some(target_workspace_id),
          target_id: Some(row.data.clone()),
        });
        continue;
      }
      if matches!(link_type, OrganizerLinkType::Workspace | OrganizerLinkType::FolderLink)
        && validate_link_target(link_type, &row.data, row.target_workspace_id).is_err()
      {
        inconsistencies.push(OrganizerInconsistency {
          kind: OrganizerInconsistencyKind::InvalidLinkTarget,
          workspace_id,
          entry_ids: vec![row.id.clone()],
          parent_ids: vec![row.parent_id.clone()],
          link_type: Some(link_type),
          target_workspace_id: Some(target_workspace_id),
          target_id: Some(row.data.clone()),
        });
        continue;
      }
      candidate_links.push((link_type, target_workspace_id, row));
    }

    // 5. Group surviving links by canonical uniqueness key. Same-folder
    // duplicates retain one deterministic display entry while flagging the
    // folder incomplete; conflicting cross-folder duplicates are quarantined so
    // tolerant reads never guess which folder owns the placement.
    let mut links_by_key = BTreeMap::<(OrganizerLinkType, Uuid, &str), Vec<&OrganizerRow>>::new();
    for (link_type, target_workspace_id, row) in candidate_links {
      links_by_key
        .entry((link_type, target_workspace_id, row.data.as_str()))
        .or_default()
        .push(row);
    }
    let mut surviving_rows = valid_folders.into_values().collect::<Vec<_>>();
    for ((link_type, target_workspace_id, target_id), mut rows) in links_by_key {
      if rows.len() == 1 {
        surviving_rows.push(rows[0]);
        continue;
      }
      rows.sort_by(|left, right| left.index.cmp(&right.index).then_with(|| left.id.cmp(&right.id)));
      let mut entry_ids = rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
      entry_ids.sort();
      let mut parent_ids = rows.iter().map(|row| row.parent_id.clone()).collect::<Vec<_>>();
      parent_ids.sort();
      parent_ids.dedup();
      inconsistencies.push(OrganizerInconsistency {
        kind: OrganizerInconsistencyKind::DuplicateResourceLink,
        workspace_id,
        entry_ids,
        parent_ids: parent_ids.clone(),
        link_type: Some(link_type),
        target_workspace_id: Some(target_workspace_id),
        target_id: Some(target_id.to_string()),
      });
      if parent_ids.len() == 1 && parent_ids[0].is_some() {
        surviving_rows.push(rows[0]);
      }
    }

    inconsistencies.sort();
    inconsistencies.dedup();

    let mut children = BTreeMap::<Option<&str>, Vec<&OrganizerRow>>::new();
    for row in surviving_rows {
      children.entry(row.parent_id.as_deref()).or_default().push(row);
    }
    for rows in children.values_mut() {
      rows.sort_by(|left, right| left.index.cmp(&right.index).then_with(|| left.id.cmp(&right.id)));
    }
    let roots = build_snapshot_nodes(None, &children);
    TolerantOrganizerSnapshot {
      snapshot: OrganizerSnapshot {
        workspace_id,
        revision: self.revision.clone(),
        roots,
      },
      inconsistencies,
    }
  }

  fn resolve_placement_index(
    &self,
    parent_id: Option<&str>,
    ignored_id: Option<&str>,
    explicit_index: Option<&str>,
  ) -> Result<String, OrganizerError> {
    if let Some(index) = explicit_index {
      validate_order_key(index).map_err(|_| OrganizerError::InvalidOrderKey)?;
    }
    let siblings = self
      .rows
      .iter()
      .filter(|row| row.parent_id.as_deref() == parent_id && Some(row.id.as_str()) != ignored_id)
      .collect::<Vec<_>>();
    if siblings.iter().any(|row| !is_valid_order_key(&row.index)) {
      return Err(OrganizerError::ReindexRequired);
    }
    if let Some(index) = explicit_index {
      return Ok(index.to_string());
    }
    let lower = siblings.iter().map(|row| row.index.as_str()).max();
    generate_order_key_between(lower, None).map_err(OrganizerError::from)
  }

  fn validate_inserted_rows(&self, rows: &[OrganizerRow]) -> Result<(), OrganizerError> {
    let parents = rows.iter().map(|row| row.parent_id.as_deref()).collect::<BTreeSet<_>>();
    if rows.iter().any(|row| !is_valid_order_key(&row.index))
      || self
        .rows
        .iter()
        .any(|row| parents.contains(&row.parent_id.as_deref()) && !is_valid_order_key(&row.index))
    {
      return Err(OrganizerError::ReindexRequired);
    }
    Ok(())
  }

  fn assign_append_indices(&self, rows: &mut [OrganizerRow]) -> Result<(), OrganizerError> {
    let mut groups = BTreeMap::<Option<String>, Vec<usize>>::new();
    for (position, row) in rows.iter().enumerate() {
      groups.entry(row.parent_id.clone()).or_default().push(position);
    }
    for (parent_id, mut positions) in groups {
      let existing = self
        .rows
        .iter()
        .filter(|row| row.parent_id == parent_id)
        .collect::<Vec<_>>();
      if existing.iter().any(|row| !is_valid_order_key(&row.index)) {
        return Err(OrganizerError::ReindexRequired);
      }
      positions.sort_by(|left, right| {
        rows[*left]
          .index
          .cmp(&rows[*right].index)
          .then_with(|| rows[*left].id.cmp(&rows[*right].id))
      });
      let mut lower = existing.iter().map(|row| row.index.clone()).max();
      for position in positions {
        let index = generate_order_key_between(lower.as_deref(), None)?;
        rows[position].index = index.clone();
        lower = Some(index);
      }
    }
    Ok(())
  }

  /// Deterministic append key without random jitter, used by Git Sync so
  /// planning-time and commit-time projections produce identical Organizer
  /// updates and revisions.
  fn resolve_deterministic_append_index(
    &self,
    parent_id: Option<&str>,
    ignored_id: Option<&str>,
  ) -> Result<String, OrganizerError> {
    let mut max_index: Option<&str> = None;
    for row in self
      .rows
      .iter()
      .filter(|row| row.parent_id.as_deref() == parent_id && Some(row.id.as_str()) != ignored_id)
    {
      if !is_valid_order_key(&row.index) {
        return Err(OrganizerError::ReindexRequired);
      }
      if max_index.is_none_or(|current| row.index.as_str() > current) {
        max_index = Some(row.index.as_str());
      }
    }
    Ok(generate_base_key_between(max_index, None)?)
  }

  /// New top-level placements belong to the destination's structural root,
  /// whether they come from Copy, Move or normal folder creation.
  fn workspace_root_id(&self) -> Option<String> {
    self
      .rows
      .iter()
      .find(|row| row.is_workspace_root())
      .map(|row| row.id.clone())
  }

  fn attach_to_workspace_root(&self, rows: &mut [OrganizerRow]) {
    if let Some(root_id) = self.workspace_root_id() {
      for row in rows
        .iter_mut()
        .filter(|row| row.parent_id.is_none() && !row.is_workspace_root())
      {
        row.parent_id = Some(root_id.clone());
      }
    }
  }

  fn snapshot(&self, workspace_id: Uuid) -> Result<OrganizerSnapshot, OrganizerError> {
    self.validate(workspace_id)?;
    let mut children = BTreeMap::<Option<&str>, Vec<&OrganizerRow>>::new();
    for row in &self.rows {
      children.entry(row.parent_id.as_deref()).or_default().push(row);
    }
    for rows in children.values_mut() {
      rows.sort_by(|left, right| left.index.cmp(&right.index).then_with(|| left.id.cmp(&right.id)));
    }
    let roots = build_snapshot_nodes(None, &children);
    Ok(OrganizerSnapshot {
      workspace_id,
      revision: self.revision.clone(),
      roots,
    })
  }

  fn assert_folder(&self, folder_id: &str) -> Result<(), OrganizerError> {
    if self.rows.iter().any(|row| row.id == folder_id && row.is_folder()) {
      Ok(())
    } else {
      Err(OrganizerError::BrokenParent(folder_id.to_string()))
    }
  }

  fn ancestor_chain(&self, folder_id: &str) -> Result<Vec<String>, OrganizerError> {
    let mut chain = Vec::new();
    let mut current = Some(folder_id);
    let mut seen = HashSet::new();
    while let Some(id) = current {
      if !seen.insert(id) {
        return Err(OrganizerError::Cycle(id.to_string()));
      }
      chain.push(id.to_string());
      let row = self
        .rows
        .iter()
        .find(|row| row.id == id)
        .ok_or_else(|| OrganizerError::BrokenParent(id.to_string()))?;
      current = row.parent_id.as_deref();
    }
    Ok(chain)
  }

  fn is_ancestor(&self, child_id: &str, possible_ancestor: &str) -> Result<bool, OrganizerError> {
    Ok(
      self
        .ancestor_chain(child_id)?
        .iter()
        .skip(1)
        .any(|id| id == possible_ancestor),
    )
  }

  fn subtree_ids(&self, folder_id: &str) -> Result<Vec<String>, OrganizerError> {
    self.ancestor_chain(folder_id)?;
    let mut result = Vec::new();
    let mut stack = vec![folder_id.to_string()];
    while let Some(id) = stack.pop() {
      if result.contains(&id) {
        return Err(OrganizerError::Cycle(id));
      }
      result.push(id.clone());
      let mut child_ids = self
        .rows
        .iter()
        .filter(|row| row.parent_id.as_deref() == Some(id.as_str()))
        .map(|row| row.id.clone())
        .collect::<Vec<_>>();
      child_ids.sort();
      child_ids.reverse();
      stack.extend(child_ids);
    }
    Ok(result)
  }

  fn assert_unique_link(
    &self,
    candidate: &OrganizerRow,
    ignored_id: Option<&str>,
    workspace_id: Uuid,
  ) -> Result<(), OrganizerError> {
    let candidate_type = candidate.link_type()?;
    let candidate_workspace = candidate.effective_target_workspace_id(workspace_id);
    let mut conflicting = self
      .rows
      .iter()
      .filter(|row| {
        !row.is_folder()
          && Some(row.id.as_str()) != ignored_id
          && row.link_type().ok() == Some(candidate_type)
          && row.effective_target_workspace_id(workspace_id) == candidate_workspace
          && row.data == candidate.data
      })
      .map(|row| row.id.clone())
      .collect::<Vec<_>>();
    if !conflicting.is_empty() {
      conflicting.push(candidate.id.clone());
      Err(OrganizerError::duplicate_resource(
        workspace_id,
        Some(candidate_type),
        Some(candidate_workspace),
        Some(candidate.data.clone()),
        conflicting,
      ))
    } else {
      Ok(())
    }
  }

  /// Tag reconciliation can merge several source IDs. Preserve the existing
  /// canonical placement, otherwise the first stable incoming placement, just
  /// as document classifications deduplicate their mapped Tag IDs.
  fn retain_unique_tag_links(&self, rows: &mut Vec<OrganizerRow>, workspace_id: Uuid) {
    let mut targets = self
      .rows
      .iter()
      .filter(|row| row.row_type == OrganizerLinkType::Tag.as_str())
      .map(|row| (row.effective_target_workspace_id(workspace_id), row.data.clone()))
      .collect::<BTreeSet<_>>();
    rows.retain(|row| {
      row.row_type != OrganizerLinkType::Tag.as_str()
        || targets.insert((row.effective_target_workspace_id(workspace_id), row.data.clone()))
        || self.rows.iter().any(|existing| existing == row)
    });
  }

  fn write_row(&mut self, record: &OrganizerRow, maintain_index: bool) -> Result<Vec<u8>, OrganizerError> {
    let index_map = self.doc.get_or_insert_map(FOLDER_INDEX_MAP);
    let row = self.doc.get_or_insert_map(record.id.as_str());
    Ok(self.mutate(|txn| {
      row.insert(txn, "id", record.id.clone());
      insert_optional_string(&row, txn, "parentId", record.parent_id.clone());
      row.insert(txn, "data", record.data.clone());
      row.insert(txn, "type", record.row_type.clone());
      row.insert(txn, "index", record.index.clone());
      insert_optional_uuid(&row, txn, "targetWorkspaceId", record.target_workspace_id);
      if maintain_index {
        index_map.insert(txn, DELETED_FLAG, true);
        index_map.insert(txn, record.id.clone(), true);
      }
    }))
  }

  fn write_rows(&mut self, records: &[OrganizerRow], workspace_id: Uuid) -> Result<Vec<u8>, OrganizerError> {
    for record in records.iter().filter(|record| !record.is_folder()) {
      validate_link_target(record.link_type()?, &record.data, record.target_workspace_id)?;
    }
    let before = self.doc.transact().state_vector();
    let index_map = self.doc.get_or_insert_map(FOLDER_INDEX_MAP);
    let rows = records
      .iter()
      .map(|record| (record, self.doc.get_or_insert_map(record.id.as_str())))
      .collect::<Vec<_>>();
    {
      let mut txn = self.doc.transact_mut();
      for (record, row) in &rows {
        row.remove(&mut txn, DELETED_FLAG);
        row.insert(&mut txn, "id", record.id.clone());
        insert_optional_string(row, &mut txn, "parentId", record.parent_id.clone());
        row.insert(&mut txn, "data", record.data.clone());
        row.insert(&mut txn, "type", record.row_type.clone());
        row.insert(&mut txn, "index", record.index.clone());
        insert_optional_uuid(row, &mut txn, "targetWorkspaceId", record.target_workspace_id);
        index_map.insert(&mut txn, DELETED_FLAG, true);
        index_map.insert(&mut txn, record.id.clone(), true);
      }
    }
    // Yjs writes replace maps by row identity; keep the validation projection
    // consistent when the caller admitted an existing Extract placeholder.
    self
      .rows
      .retain(|row| !records.iter().any(|record| record.id == row.id));
    self.rows.extend(records.iter().cloned());
    self.validate(workspace_id)?;
    Ok(self.doc.transact().encode_state_as_update_v1(&before))
  }

  fn delete_rows(&mut self, row_ids: &[String]) -> Vec<u8> {
    let index_map = self.doc.get_or_insert_map(FOLDER_INDEX_MAP);
    let rows = row_ids
      .iter()
      .map(|id| (id, self.doc.get_or_insert_map(id.as_str())))
      .collect::<Vec<_>>();
    self.mutate(|txn| {
      index_map.insert(txn, DELETED_FLAG, true);
      for (id, row) in &rows {
        tombstone_organizer_row(row, txn, id);
        index_map.remove(txn, id.as_str());
      }
    })
  }

  fn replace_and_delete_rows(
    &mut self,
    replacements: &[OrganizerRow],
    row_ids: &[String],
    workspace_id: Uuid,
  ) -> Result<Vec<u8>, OrganizerError> {
    let before = self.doc.transact().state_vector();
    let index_map = self.doc.get_or_insert_map(FOLDER_INDEX_MAP);
    let replacement_rows = replacements
      .iter()
      .map(|record| (record, self.doc.get_or_insert_map(record.id.as_str())))
      .collect::<Vec<_>>();
    let deleted_rows = row_ids
      .iter()
      .map(|id| (id, self.doc.get_or_insert_map(id.as_str())))
      .collect::<Vec<_>>();
    {
      let mut txn = self.doc.transact_mut();
      for (record, row) in replacement_rows {
        row.insert(&mut txn, "id", record.id.clone());
        insert_optional_string(&row, &mut txn, "parentId", record.parent_id.clone());
        row.insert(&mut txn, "data", record.data.clone());
        row.insert(&mut txn, "type", record.row_type.clone());
        row.insert(&mut txn, "index", record.index.clone());
        insert_optional_uuid(&row, &mut txn, "targetWorkspaceId", record.target_workspace_id);
        if record.row_type != "folder" {
          // Non-folder rows (e.g. Extract `workspace` placeholders) must never
          // retain a stale read-only `overviewDocId` projection.
          row.remove(&mut txn, "overviewDocId");
        }
      }
      for (id, row) in deleted_rows {
        tombstone_organizer_row(&row, &mut txn, id);
        index_map.remove(&mut txn, id.as_str());
      }
    }
    self.rows.retain(|row| !row_ids.contains(&row.id));
    for replacement in replacements {
      if let Some(row) = self.rows.iter_mut().find(|row| row.id == replacement.id) {
        *row = replacement.clone();
      }
    }
    self.validate(workspace_id)?;
    Ok(self.doc.transact().encode_state_as_update_v1(&before))
  }

  fn mutate<F>(&mut self, mutate: F) -> Vec<u8>
  where
    F: FnOnce(&mut TransactionMut),
  {
    let mut txn = self.doc.transact_mut();
    mutate(&mut txn);
    // Full-state updates include newly created root maps in yrs 0.17 and remain
    // idempotent when appended to the collaborative document update stream.
    txn.encode_state_as_update_v1(&StateVector::default())
  }
}

fn decode_yjs_document(payload: &[u8]) -> Result<(Doc, String), OrganizerError> {
  let revision = canonical_yjs_revision(payload).map_err(|error| {
    tracing::error!(
      payload_bytes = payload.len(),
      error = %error,
      "organizer.yjs_revision_failed"
    );
    OrganizerError::Decode
  })?;
  let doc = Doc::new();
  if !payload.is_empty() {
    let update = Update::decode_v1(payload).map_err(|error| {
      tracing::error!(
        payload_bytes = payload.len(),
        error = %error,
        "organizer.yjs_decode_failed"
      );
      OrganizerError::Decode
    })?;
    doc.transact_mut().apply_update(update).map_err(|error| {
      tracing::error!(
        payload_bytes = payload.len(),
        error = %error,
        "organizer.yjs_apply_failed"
      );
      OrganizerError::Decode
    })?;
  }
  Ok((doc, revision))
}

fn collect_candidate_row_ids(doc: &Doc) -> Vec<String> {
  let index = doc.get_or_insert_map(FOLDER_INDEX_MAP);
  let txn = doc.transact();
  let mut ids = BTreeSet::new();
  for (id, value) in index.iter(&txn) {
    if matches!(value, YrsValue::Any(Any::Bool(true))) && id != DELETED_FLAG {
      ids.insert(id.to_string());
    }
  }
  // Always union canonical root maps with `myoxus$mcp_folder_index`. Browser
  // ORM mutations write row maps independently from index backfills, and
  // freshly decoded Yjs root refs lack Map type tags until resolved through
  // `txn.get_map(name)`. Require row-defining keys (`type` and `data`) for
  // unindexed maps so unrelated collaborative metadata maps are preserved
  // while unindexed folders/links cannot bypass CRDT duplicate checks or stay
  // invisible to server snapshots and repair.
  for (name, _) in txn.root_refs() {
    if name == FOLDER_INDEX_MAP || ids.contains(name) {
      continue;
    }
    if let Some(map) = txn.get_map(name)
      && !matches!(map.get(&txn, DELETED_FLAG), Some(YrsValue::Any(Any::Bool(true))))
      && map.get(&txn, "type").is_some()
      && map.get(&txn, "data").is_some()
    {
      ids.insert(name.to_string());
    }
  }
  ids.into_iter().collect()
}

fn decode_single_row<T: ReadTxn>(root_id: &str, map: &MapRef, txn: &T) -> Result<Option<OrganizerRow>, OrganizerError> {
  if matches!(map.get(txn, DELETED_FLAG), Some(YrsValue::Any(Any::Bool(true)))) {
    return Ok(None);
  }
  let id = map_optional_string(map, txn, "id")
    .map_err(|_| OrganizerError::MalformedRow(root_id.to_string()))?
    .unwrap_or_else(|| root_id.to_string());
  let row_type = map_optional_string(map, txn, "type")
    .map_err(|_| OrganizerError::MalformedRow(id.clone()))?
    .ok_or_else(|| OrganizerError::MalformedRow(id.clone()))?;
  let data = map_optional_string(map, txn, "data")
    .map_err(|_| OrganizerError::MalformedRow(id.clone()))?
    .ok_or_else(|| OrganizerError::MalformedRow(id.clone()))?;
  let target_workspace_id =
    match map_optional_string(map, txn, "targetWorkspaceId").map_err(|_| OrganizerError::MalformedRow(id.clone()))? {
      Some(value) => Some(Uuid::parse_str(&value).map_err(|_| OrganizerError::MalformedRow(id.clone()))?),
      None => None,
    };
  Ok(Some(OrganizerRow {
    id,
    parent_id: map_optional_string(map, txn, "parentId")
      .map_err(|_| OrganizerError::MalformedRow(root_id.to_string()))?,
    data,
    row_type,
    index: map_optional_string(map, txn, "index")
      .map_err(|_| OrganizerError::MalformedRow(root_id.to_string()))?
      .unwrap_or_default(),
    target_workspace_id,
  }))
}

fn decode_rows(doc: &Doc) -> Result<Vec<OrganizerRow>, OrganizerError> {
  let ids = collect_candidate_row_ids(doc);
  let row_maps = ids
    .iter()
    .map(|id| (id, doc.get_or_insert_map(id.as_str())))
    .collect::<Vec<_>>();
  let txn = doc.transact();
  let mut rows = Vec::new();
  for (root_id, map) in row_maps {
    if let Some(row) = decode_single_row(root_id, &map, &txn)? {
      rows.push(row);
    }
  }
  Ok(rows)
}

fn decode_rows_tolerant(doc: &Doc, workspace_id: Uuid) -> (Vec<OrganizerRow>, Vec<OrganizerInconsistency>) {
  let ids = collect_candidate_row_ids(doc);
  let row_maps = ids
    .iter()
    .map(|id| (id, doc.get_or_insert_map(id.as_str())))
    .collect::<Vec<_>>();
  let txn = doc.transact();
  let mut rows = Vec::new();
  let mut inconsistencies = Vec::new();
  for (root_id, map) in row_maps {
    match decode_single_row(root_id, &map, &txn) {
      Ok(Some(row)) => rows.push(row),
      Ok(None) => {}
      Err(OrganizerError::MalformedRow(entry_id)) => {
        inconsistencies.push(OrganizerInconsistency {
          kind: OrganizerInconsistencyKind::MalformedRow,
          workspace_id,
          entry_ids: vec![entry_id],
          parent_ids: Vec::new(),
          link_type: None,
          target_workspace_id: None,
          target_id: None,
        });
      }
      Err(_) => {}
    }
  }
  (rows, inconsistencies)
}

fn map_optional_string<T: ReadTxn>(map: &MapRef, txn: &T, key: &str) -> Result<Option<String>, ()> {
  match map.get(txn, key) {
    Some(YrsValue::Any(Any::String(value))) => Ok(Some(value.to_string())),
    Some(YrsValue::Any(Any::Null | Any::Undefined)) | None => Ok(None),
    _ => Err(()),
  }
}

fn insert_optional_string(map: &MapRef, txn: &mut TransactionMut, key: &str, value: Option<String>) {
  if let Some(value) = value {
    map.insert(txn, key, value);
  } else {
    map.insert(txn, key, Any::Null);
  }
}

fn tombstone_organizer_row(row: &MapRef, txn: &mut TransactionMut, id: &str) {
  // Browser ORM observers key rows by `id`, including tombstones. Both normal
  // deletion and Move must retain it to withdraw subscribed source rows.
  row.insert(txn, "id", id);
  for field in [
    "parentId",
    "data",
    "type",
    "index",
    "targetWorkspaceId",
    "overviewDocId",
  ] {
    row.remove(txn, field);
  }
  row.insert(txn, DELETED_FLAG, true);
}

/// Folder to create during a batched workspace/OKF bundle import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportOrganizerFolderSpec {
  pub id: String,
  pub parent_id: Option<String>,
  pub name: String,
  pub overview_doc_external_id: Option<String>,
}

/// Document link to create during a batched workspace/OKF bundle import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportOrganizerDocLinkSpec {
  pub entry_id: String,
  pub folder_id: String,
  pub doc_external_id: String,
}

/// Batched Organizer placement input for Mode (a) existing-workspace and Mode (c)
/// new-workspace OKF bundle imports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportOrganizerPlacementInput {
  pub target_folder_id: Option<String>,
  pub folders: Vec<ImportOrganizerFolderSpec>,
  pub links: Vec<ImportOrganizerDocLinkSpec>,
  /// Optional `(existing_folder_id, overview_doc_external_id)` bound when
  /// importing directly into an existing folder without an existing overview.
  pub existing_folder_overview: Option<(String, String)>,
}

/// Compute **one single batched Yjs update** placing all imported folders,
/// document links, and read-only folder `overviewDocId` projections on top of
/// the current Organizer document state (`payload`, empty when initializing a
/// fresh Organizer doc).
pub fn project_import_placement(
  payload: &[u8],
  workspace_id: Uuid,
  input: &ImportOrganizerPlacementInput,
) -> Result<Vec<u8>, OrganizerError> {
  if input.folders.is_empty() && input.links.is_empty() && input.existing_folder_overview.is_none() {
    if let Some(target_folder_id) = input.target_folder_id.as_deref() {
      let document = OrganizerDocument::decode(payload.to_vec())?;
      document.validate(workspace_id)?;
      document.assert_folder(target_folder_id)?;
    }
    return Ok(Vec::new());
  }

  let mut document = OrganizerDocument::decode(payload.to_vec())?;
  if !payload.is_empty() {
    document.validate(workspace_id)?;
  }
  if let Some(target_folder_id) = input.target_folder_id.as_deref() {
    document.assert_folder(target_folder_id)?;
  }
  if let Some((existing_folder_id, _)) = &input.existing_folder_overview {
    document.assert_folder(existing_folder_id)?;
  }

  let before = document.doc.transact().state_vector();
  let default_parent = input.target_folder_id.clone().or_else(|| document.workspace_root_id());

  let mut new_rows: Vec<(OrganizerRow, Option<String>)> = Vec::with_capacity(input.folders.len() + input.links.len());

  for folder in &input.folders {
    validate_folder_name(&folder.name)?;
    if document.rows.iter().any(|row| row.id == folder.id) {
      return Err(OrganizerError::duplicate_resource(
        workspace_id,
        None,
        None,
        None,
        vec![folder.id.clone()],
      ));
    }
    let parent_id = folder.parent_id.clone().or_else(|| default_parent.clone());
    if let Some(parent_id) = parent_id.as_deref() {
      document.assert_folder(parent_id)?;
    }
    let index = document.resolve_placement_index(parent_id.as_deref(), None, None)?;
    let row = OrganizerRow {
      id: folder.id.clone(),
      parent_id,
      data: folder.name.clone(),
      row_type: "folder".to_string(),
      index,
      target_workspace_id: None,
    };
    document.rows.push(row.clone());
    new_rows.push((row, folder.overview_doc_external_id.clone()));
  }

  for link in &input.links {
    validate_link_target(OrganizerLinkType::Doc, &link.doc_external_id, None)?;
    if document.rows.iter().any(|row| row.id == link.entry_id) {
      return Err(OrganizerError::duplicate_resource(
        workspace_id,
        Some(OrganizerLinkType::Doc),
        Some(workspace_id),
        Some(link.doc_external_id.clone()),
        vec![link.entry_id.clone()],
      ));
    }
    document.assert_folder(&link.folder_id)?;
    let index = document.resolve_placement_index(Some(&link.folder_id), None, None)?;
    let row = OrganizerRow {
      id: link.entry_id.clone(),
      parent_id: Some(link.folder_id.clone()),
      data: link.doc_external_id.clone(),
      row_type: OrganizerLinkType::Doc.as_str().to_string(),
      index,
      target_workspace_id: None,
    };
    document.assert_unique_link(&row, None, workspace_id)?;
    document.rows.push(row.clone());
    new_rows.push((row, None));
  }

  let index_map = document.doc.get_or_insert_map(FOLDER_INDEX_MAP);
  let row_maps = new_rows
    .iter()
    .map(|(record, overview_ext_id)| {
      (
        record,
        overview_ext_id.as_deref(),
        document.doc.get_or_insert_map(record.id.as_str()),
      )
    })
    .collect::<Vec<_>>();
  let existing_folder_map = input
    .existing_folder_overview
    .as_ref()
    .map(|(folder_id, overview_ext_id)| {
      (
        document.doc.get_or_insert_map(folder_id.as_str()),
        overview_ext_id.as_str(),
      )
    });

  {
    let mut txn = document.doc.transact_mut();
    for (record, overview_ext_id, row) in &row_maps {
      row.remove(&mut txn, DELETED_FLAG);
      row.insert(&mut txn, "id", record.id.clone());
      insert_optional_string(row, &mut txn, "parentId", record.parent_id.clone());
      row.insert(&mut txn, "data", record.data.clone());
      row.insert(&mut txn, "type", record.row_type.clone());
      row.insert(&mut txn, "index", record.index.clone());
      insert_optional_uuid(row, &mut txn, "targetWorkspaceId", record.target_workspace_id);
      if let Some(overview_ext_id) = overview_ext_id.filter(|id| !id.is_empty()) {
        row.insert(&mut txn, "overviewDocId", overview_ext_id.to_string());
      }
      index_map.insert(&mut txn, DELETED_FLAG, true);
      index_map.insert(&mut txn, record.id.clone(), true);
    }
    if let Some((folder_map, overview_ext_id)) = &existing_folder_map
      && !overview_ext_id.is_empty()
    {
      folder_map.insert(&mut txn, "overviewDocId", (*overview_ext_id).to_string());
    }
  }

  document.validate(workspace_id)?;
  Ok(document.doc.transact().encode_state_as_update_v1(&before))
}

/// Deterministic batched Yjs update and post-plan snapshot computed from a
/// [`crate::git_sync::hierarchy::PreparedOrganizerPlan`].
#[derive(Debug, Clone)]
pub struct GitSyncOrganizerDelta {
  /// Single idempotent Yjs v1 update ready to append to `db$<ws>$folders`.
  /// Empty when the locked Organizer state already satisfies the plan.
  pub update: Vec<u8>,
  /// Validated post-mutation Organizer snapshot (with exact post-update revision).
  pub snapshot: OrganizerSnapshot,
  /// Actual count of folders created or pruned by this delta.
  pub folders_synced: i32,
}

fn deterministic_git_sync_client_id(
  workspace_id: Uuid,
  plan: &crate::git_sync::hierarchy::PreparedOrganizerPlan,
  existing_state_vector: &StateVector,
) -> yrs::block::ClientID {
  const MASK_53: u64 = (1u64 << 53) - 1;
  let mut hasher = Sha256::new();
  hasher.update(b"myoxus:git-sync:organizer:v1:");
  hasher.update(workspace_id.as_bytes());
  hasher.update(b":");
  hasher.update(plan.expected_organizer_revision.as_bytes());
  for create in &plan.folder_creates {
    hasher.update(b"\n+F:");
    hasher.update(create.folder_id.as_bytes());
    hasher.update(b":");
    hasher.update(create.parent_folder_id.as_deref().unwrap_or("").as_bytes());
    hasher.update(b":");
    hasher.update(create.name.as_bytes());
  }
  for mutation in &plan.doc_link_mutations {
    match mutation {
      crate::git_sync::hierarchy::PreparedOrganizerDocLinkMutation::Create {
        entry_id,
        external_id,
        parent_folder_id,
        ..
      } => {
        hasher.update(b"\n+L:");
        hasher.update(entry_id.as_bytes());
        hasher.update(b":");
        hasher.update(external_id.as_bytes());
        hasher.update(b":");
        hasher.update(parent_folder_id.as_bytes());
      }
      crate::git_sync::hierarchy::PreparedOrganizerDocLinkMutation::Move {
        existing_entry_id,
        external_id,
        target_parent_folder_id,
        ..
      } => {
        hasher.update(b"\n~L:");
        hasher.update(existing_entry_id.as_bytes());
        hasher.update(b":");
        hasher.update(external_id.as_bytes());
        hasher.update(b":");
        hasher.update(target_parent_folder_id.as_bytes());
      }
      crate::git_sync::hierarchy::PreparedOrganizerDocLinkMutation::Delete { external_id, .. } => {
        hasher.update(b"\n-L:");
        hasher.update(external_id.as_bytes());
      }
    }
  }
  for delete in &plan.folder_deletes {
    hasher.update(b"\n-F:");
    hasher.update(delete.folder_id.as_bytes());
  }
  let digest = hasher.finalize();
  let mut raw = u64::from_le_bytes(digest[..8].try_into().expect("sha256 has >= 8 bytes")) & MASK_53;
  if raw == 0 {
    raw = 1;
  }
  let mut client_id = yrs::block::ClientID::new(raw);
  while existing_state_vector.contains_client(&client_id) {
    raw = raw.wrapping_add(1) & MASK_53;
    if raw == 0 {
      raw = 1;
    }
    client_id = yrs::block::ClientID::new(raw);
  }
  client_id
}

/// Pure, deterministic sync batch-delta helper encoding one idempotent Yjs
/// update for `db$<workspace_id>$folders` from a locked Organizer payload and
/// [`crate::git_sync::hierarchy::PreparedOrganizerPlan`].
///
/// Reuses the batched encoding and validation contract of
/// [`project_import_placement`] while tolerating non-conflicting concurrent
/// Organizer edits (skipping folder prunes that concurrently acquired children
/// and failing closed when a required parent folder disappeared).
pub fn project_git_sync_organizer_plan(
  payload: &[u8],
  workspace_id: Uuid,
  plan: &crate::git_sync::hierarchy::PreparedOrganizerPlan,
) -> Result<GitSyncOrganizerDelta, OrganizerError> {
  plan.validate().map_err(|_| OrganizerError::InvalidTarget)?;

  // Inspect existing state vector first so our deterministic client_id never
  // collides with any existing clock in the collaborative Yjs document.
  let (probe_doc, initial_revision) = decode_yjs_document(payload)?;
  let before_sv = probe_doc.transact().state_vector();
  drop(probe_doc);

  let client_id = deterministic_git_sync_client_id(workspace_id, plan, &before_sv);
  let doc = Doc::with_options(yrs::Options {
    client_id,
    ..yrs::Options::default()
  });
  if !payload.is_empty() {
    let update = Update::decode_v1(payload).map_err(|_| OrganizerError::Decode)?;
    doc
      .transact_mut()
      .apply_update(update)
      .map_err(|_| OrganizerError::Decode)?;
  }
  let rows = decode_rows(&doc)?;
  let mut document = OrganizerDocument {
    doc,
    rows,
    revision: initial_revision,
    source: payload.to_vec(),
  };
  if !payload.is_empty() {
    document.validate(workspace_id)?;
  }
  if plan.is_empty() {
    let snapshot = document.snapshot(workspace_id)?;
    return Ok(GitSyncOrganizerDelta {
      update: Vec::new(),
      snapshot,
      folders_synced: 0,
    });
  }

  let before = document.doc.transact().state_vector();
  let default_parent = document.workspace_root_id();
  let mut upsert_rows: Vec<OrganizerRow> = Vec::new();
  let mut delete_row_ids: Vec<String> = Vec::new();
  let mut folders_created = 0i32;
  let mut folders_deleted = 0i32;

  // 1. Folder creates (parent-before-child).
  for create in &plan.folder_creates {
    validate_folder_name(&create.name)?;
    let effective_parent = create.parent_folder_id.clone().or_else(|| default_parent.clone());
    if let Some(existing) = document.rows.iter().find(|row| row.id == create.folder_id) {
      if existing.is_folder() && existing.parent_id == effective_parent {
        continue;
      }
      return Err(OrganizerError::duplicate_resource(
        workspace_id,
        None,
        None,
        None,
        vec![create.folder_id.clone()],
      ));
    }
    if let Some(parent_id) = effective_parent.as_deref() {
      document.assert_folder(parent_id)?;
    }
    let create_name_lower = create.name.to_lowercase();
    let create_slug = crate::git_sync::export::title_to_slug(&create.name);
    if let Some(sibling_collision) = document.rows.iter().find(|row| {
      row.is_folder()
        && row.id != create.folder_id
        && row.parent_id == effective_parent
        && (row.data.to_lowercase() == create_name_lower
          || crate::git_sync::export::title_to_slug(&row.data) == create_slug)
    }) {
      return Err(OrganizerError::duplicate_resource(
        workspace_id,
        None,
        None,
        None,
        vec![sibling_collision.id.clone(), create.folder_id.clone()],
      ));
    }
    let index = document.resolve_deterministic_append_index(effective_parent.as_deref(), None)?;
    let row = OrganizerRow {
      id: create.folder_id.clone(),
      parent_id: effective_parent,
      data: create.name.clone(),
      row_type: "folder".to_string(),
      index,
      target_workspace_id: None,
    };
    document.rows.push(row.clone());
    upsert_rows.push(row);
    folders_created += 1;
  }

  // 2. Document link creates, reparents, and removals.
  for mutation in &plan.doc_link_mutations {
    match mutation {
      crate::git_sync::hierarchy::PreparedOrganizerDocLinkMutation::Create {
        entry_id,
        external_id,
        parent_folder_id,
        ..
      } => {
        validate_link_target(OrganizerLinkType::Doc, external_id, None)?;
        document.assert_folder(parent_folder_id)?;
        let existing_pos = document.rows.iter().position(|row| {
          !row.is_folder()
            && row.link_type().ok() == Some(OrganizerLinkType::Doc)
            && row.effective_target_workspace_id(workspace_id) == workspace_id
            && row.data == *external_id
        });
        if let Some(pos) = existing_pos {
          if document.rows[pos].parent_id.as_deref() == Some(parent_folder_id.as_str()) {
            continue;
          }
          let existing_id = document.rows[pos].id.clone();
          let index = document.resolve_deterministic_append_index(Some(parent_folder_id), Some(&existing_id))?;
          document.rows[pos].parent_id = Some(parent_folder_id.clone());
          document.rows[pos].index = index;
          let updated = document.rows[pos].clone();
          upsert_rows.retain(|row| row.id != updated.id);
          upsert_rows.push(updated);
          continue;
        }
        if document.rows.iter().any(|row| row.id == *entry_id) {
          return Err(OrganizerError::duplicate_resource(
            workspace_id,
            Some(OrganizerLinkType::Doc),
            Some(workspace_id),
            Some(external_id.clone()),
            vec![entry_id.clone()],
          ));
        }
        let index = document.resolve_deterministic_append_index(Some(parent_folder_id), None)?;
        let row = OrganizerRow {
          id: entry_id.clone(),
          parent_id: Some(parent_folder_id.clone()),
          data: external_id.clone(),
          row_type: OrganizerLinkType::Doc.as_str().to_string(),
          index,
          target_workspace_id: None,
        };
        document.assert_unique_link(&row, None, workspace_id)?;
        document.rows.push(row.clone());
        upsert_rows.push(row);
      }
      crate::git_sync::hierarchy::PreparedOrganizerDocLinkMutation::Move {
        existing_entry_id,
        external_id,
        target_parent_folder_id,
        ..
      } => {
        validate_link_target(OrganizerLinkType::Doc, external_id, None)?;
        document.assert_folder(target_parent_folder_id)?;
        let existing_pos = document
          .rows
          .iter()
          .position(|row| row.id == *existing_entry_id && !row.is_folder())
          .or_else(|| {
            document.rows.iter().position(|row| {
              !row.is_folder()
                && row.link_type().ok() == Some(OrganizerLinkType::Doc)
                && row.effective_target_workspace_id(workspace_id) == workspace_id
                && row.data == *external_id
            })
          });
        if let Some(pos) = existing_pos {
          if document.rows[pos].parent_id.as_deref() == Some(target_parent_folder_id.as_str()) {
            continue;
          }
          let row_id = document.rows[pos].id.clone();
          let index = document.resolve_deterministic_append_index(Some(target_parent_folder_id), Some(&row_id))?;
          document.rows[pos].parent_id = Some(target_parent_folder_id.clone());
          document.rows[pos].index = index;
          let updated = document.rows[pos].clone();
          upsert_rows.retain(|row| row.id != updated.id);
          upsert_rows.push(updated);
        } else {
          // Concurrent edit deleted the old link; recreate under target folder so
          // the Git-moved document still lands in its planned Organizer folder.
          let entry_id = if document.rows.iter().any(|row| row.id == *existing_entry_id) {
            return Err(OrganizerError::duplicate_resource(
              workspace_id,
              Some(OrganizerLinkType::Doc),
              Some(workspace_id),
              Some(external_id.clone()),
              vec![existing_entry_id.clone()],
            ));
          } else {
            existing_entry_id.clone()
          };
          let index = document.resolve_deterministic_append_index(Some(target_parent_folder_id), None)?;
          let row = OrganizerRow {
            id: entry_id,
            parent_id: Some(target_parent_folder_id.clone()),
            data: external_id.clone(),
            row_type: OrganizerLinkType::Doc.as_str().to_string(),
            index,
            target_workspace_id: None,
          };
          document.assert_unique_link(&row, None, workspace_id)?;
          document.rows.push(row.clone());
          upsert_rows.push(row);
        }
      }
      crate::git_sync::hierarchy::PreparedOrganizerDocLinkMutation::Delete { external_id, .. } => {
        let matching_ids: Vec<String> = document
          .rows
          .iter()
          .filter(|row| {
            !row.is_folder()
              && row.link_type().ok() == Some(OrganizerLinkType::Doc)
              && row.effective_target_workspace_id(workspace_id) == workspace_id
              && row.data == *external_id
          })
          .map(|row| row.id.clone())
          .collect();
        if !matching_ids.is_empty() {
          document.rows.retain(|row| !matching_ids.contains(&row.id));
          upsert_rows.retain(|row| !matching_ids.contains(&row.id));
          delete_row_ids.extend(matching_ids);
        }
      }
    }
  }

  // 3. Guarded empty-folder prunes (child-before-parent). Re-verify under the
  // locked current state that every folder still has zero live children so
  // concurrent browser edits inside a folder are never clobbered.
  for delete in &plan.folder_deletes {
    let Some(folder_pos) = document
      .rows
      .iter()
      .position(|row| row.id == delete.folder_id && row.is_folder() && !row.is_workspace_root())
    else {
      continue;
    };
    let has_live_children = document
      .rows
      .iter()
      .any(|row| row.parent_id.as_deref() == Some(delete.folder_id.as_str()));
    if has_live_children {
      continue;
    }
    document.rows.remove(folder_pos);
    upsert_rows.retain(|row| row.id != delete.folder_id);
    delete_row_ids.push(delete.folder_id.clone());
    folders_deleted += 1;
  }

  if upsert_rows.is_empty() && delete_row_ids.is_empty() {
    let snapshot = document.snapshot(workspace_id)?;
    return Ok(GitSyncOrganizerDelta {
      update: Vec::new(),
      snapshot,
      folders_synced: 0,
    });
  }

  // Deduplicate delete_row_ids while preserving order.
  let mut seen_deletes = HashSet::new();
  delete_row_ids.retain(|id| seen_deletes.insert(id.clone()));

  // Encode all creates, reparents, and tombstones in one Yjs transaction.
  let index_map = document.doc.get_or_insert_map(FOLDER_INDEX_MAP);
  let upsert_maps = upsert_rows
    .iter()
    .map(|record| (record, document.doc.get_or_insert_map(record.id.as_str())))
    .collect::<Vec<_>>();
  let delete_maps = delete_row_ids
    .iter()
    .map(|id| (id, document.doc.get_or_insert_map(id.as_str())))
    .collect::<Vec<_>>();
  {
    let mut txn = document.doc.transact_mut();
    index_map.insert(&mut txn, DELETED_FLAG, true);
    for (record, row) in &upsert_maps {
      row.remove(&mut txn, DELETED_FLAG);
      row.insert(&mut txn, "id", record.id.clone());
      insert_optional_string(row, &mut txn, "parentId", record.parent_id.clone());
      row.insert(&mut txn, "data", record.data.clone());
      row.insert(&mut txn, "type", record.row_type.clone());
      row.insert(&mut txn, "index", record.index.clone());
      insert_optional_uuid(row, &mut txn, "targetWorkspaceId", record.target_workspace_id);
      index_map.insert(&mut txn, record.id.clone(), true);
    }
    for (id, row) in &delete_maps {
      tombstone_organizer_row(row, &mut txn, id);
      index_map.remove(&mut txn, id.as_str());
    }
  }

  document.validate(workspace_id)?;
  let update = document.doc.transact().encode_state_as_update_v1(&before);
  let full_state = document
    .doc
    .transact()
    .encode_state_as_update_v1(&StateVector::default());
  document.revision = canonical_yjs_revision(&full_state).map_err(|_| OrganizerError::Decode)?;
  let snapshot = document.snapshot(workspace_id)?;
  Ok(GitSyncOrganizerDelta {
    update,
    snapshot,
    folders_synced: folders_created + folders_deleted,
  })
}

/// Pure single-transaction subtree tombstone plan used by transactional
/// cascading folder deletion (`delete_folder_with_cascade_atomic`).
#[derive(Debug, Clone)]
pub struct FolderSubtreeDeletePlan {
  pub deleted_ids: Vec<String>,
  pub deleted_folder_ids: Vec<String>,
  pub update: Vec<u8>,
}

/// Validate `folder_id` in the Organizer payload and compute one atomic Yjs
/// tombstone delta covering the entire folder subtree without mutating storage.
pub fn compute_folder_subtree_delete_update(
  payload: &[u8],
  workspace_id: Uuid,
  folder_id: &str,
) -> Result<FolderSubtreeDeletePlan, OrganizerError> {
  let mut document = OrganizerDocument::decode(payload.to_vec())?;
  document.validate(workspace_id)?;
  if !document.rows.iter().any(|row| row.id == folder_id && row.is_folder()) {
    return Err(OrganizerError::FolderNotFound(folder_id.to_string()));
  }
  if document
    .rows
    .iter()
    .any(|row| row.id == folder_id && row.is_workspace_root())
  {
    return Err(OrganizerError::InvalidTarget);
  }
  let deleted_ids = document.subtree_ids(folder_id)?;
  let deleted_set: HashSet<&str> = deleted_ids.iter().map(String::as_str).collect();
  let deleted_folder_ids = document
    .rows
    .iter()
    .filter(|row| row.row_type == "folder" && deleted_set.contains(row.id.as_str()))
    .map(|row| row.id.clone())
    .collect::<Vec<_>>();
  let update = document.delete_rows(&deleted_ids);
  Ok(FolderSubtreeDeletePlan {
    deleted_ids,
    deleted_folder_ids,
    update,
  })
}

fn insert_optional_uuid(map: &MapRef, txn: &mut TransactionMut, key: &str, value: Option<Uuid>) {
  if let Some(value) = value {
    map.insert(txn, key, value.to_string());
  } else {
    map.remove(txn, key);
  }
}

/// Recheck the acknowledged destination against the currently locked native
/// Organizer. Renames are user edits; deletion or a type change is unavailable.
pub fn verify_project_starter_destination(
  payload: &[u8],
  accepted: &crate::workspace::AcceptedProjectStarter,
) -> Result<(), OrganizerError> {
  verify_document_starter_destination(payload, &accepted.document_receipt())
}
pub fn verify_document_starter_destination(
  payload: &[u8],
  accepted: &crate::workspace::StarterDocumentReceipt,
) -> Result<(), OrganizerError> {
  let document = OrganizerDocument::decode(payload.to_vec())?;
  document.validate(accepted.workspace_id)?;
  document.assert_folder(accepted.folder_id.as_ref().ok_or(OrganizerError::InvalidTarget)?)
}

/// Check the canonical postwrite projection before acknowledging placement.
pub fn verify_project_starter_placement(
  payload: &[u8],
  accepted: &crate::workspace::AcceptedProjectStarter,
  stage: &crate::workspace::ProjectPlacementStage,
) -> Result<(), OrganizerError> {
  verify_document_starter_placement(payload, &accepted.document_receipt(), stage)
}
fn starter_setup_link(
  accepted: &crate::workspace::StarterDocumentReceipt,
  component: &str,
) -> Result<(String, OrganizerLinkType, String), OrganizerError> {
  let crate::workspace::StarterDocumentOrigin::WorkspaceSetup { links } = &accepted.origin else {
    return Err(OrganizerError::InvalidTarget);
  };
  let link = links.get(component).ok_or(OrganizerError::InvalidTarget)?;
  let (kind, target) = match &link.target {
    myoxus_domain::workspace_automation::WorkspaceSetupResult::Database { database_id } => {
      (OrganizerLinkType::Database, database_id.to_string())
    }
    myoxus_domain::workspace_automation::WorkspaceSetupResult::Document { document_id } => {
      let document = accepted
        .progress
        .documents
        .values()
        .find(|document| document.doc_id == *document_id)
        .ok_or(OrganizerError::InvalidTarget)?;
      (OrganizerLinkType::Doc, document.external_id.clone())
    }
    _ => return Err(OrganizerError::InvalidTarget),
  };
  Ok((link.entry_id.clone(), kind, target))
}

pub fn verify_document_starter_placement(
  payload: &[u8],
  accepted: &crate::workspace::StarterDocumentReceipt,
  stage: &crate::workspace::ProjectPlacementStage,
) -> Result<(), OrganizerError> {
  let document = OrganizerDocument::decode(payload.to_vec())?;
  document.validate(accepted.workspace_id)?;
  let folder = accepted.folder_id.as_ref().ok_or(OrganizerError::InvalidTarget)?;
  document.assert_folder(folder)?;
  if let (
    crate::workspace::ProjectPlacementStage::Folder,
    Some(myoxus_domain::assistant_package::AssistantFolderDestination::New { name, parent }),
  ) = (stage, &accepted.folder)
  {
    let expected_parent = parent.clone().or_else(|| document.workspace_root_id());
    if !document
      .rows
      .iter()
      .any(|row| row.id == *folder && row.row_type == "folder" && row.data == *name && row.parent_id == expected_parent)
    {
      return Err(OrganizerError::InvalidTarget);
    }
  }
  let mut expected = Vec::new();
  match stage {
    crate::workspace::ProjectPlacementStage::Folder => {}
    crate::workspace::ProjectPlacementStage::NativeLink { component_id } => {
      let (entry, kind, target) = starter_setup_link(accepted, component_id)?;
      let kind = match kind {
        OrganizerLinkType::Database => "database",
        OrganizerLinkType::Doc => "doc",
        _ => return Err(OrganizerError::InvalidTarget),
      };
      // Setup entry identity is owned by the accepted native reservation.
      if !document.rows.iter().any(|row| {
        row.id == entry
          && row.row_type == kind
          && row.data == target
          && row.parent_id.as_ref() == Some(folder)
          && row.effective_target_workspace_id(accepted.workspace_id) == accepted.workspace_id
      }) {
        return Err(OrganizerError::InvalidTarget);
      }
    }
    crate::workspace::ProjectPlacementStage::CompleteDocuments => {
      for ids in &accepted.ids {
        let created = accepted
          .progress
          .documents
          .get(&ids.component_id)
          .ok_or(OrganizerError::InvalidTarget)?;
        expected.push((ids.entry_id.as_str(), "doc", created.external_id.clone()));
      }
    }
    crate::workspace::ProjectPlacementStage::Project => {
      let crate::workspace::StarterDocumentOrigin::Project { database_id, entry_id } = &accepted.origin else {
        return Err(OrganizerError::InvalidTarget);
      };
      expected.push((
        entry_id.as_deref().ok_or(OrganizerError::InvalidTarget)?,
        "database",
        database_id.to_string(),
      ));
      for ids in &accepted.ids {
        let created = accepted
          .progress
          .documents
          .get(&ids.component_id)
          .ok_or(OrganizerError::InvalidTarget)?;
        expected.push((ids.entry_id.as_str(), "doc", created.external_id.clone()));
      }
    }
    crate::workspace::ProjectPlacementStage::Document { component_id } => {
      let ids = accepted
        .ids
        .iter()
        .find(|ids| ids.component_id == *component_id)
        .ok_or(OrganizerError::InvalidTarget)?;
      let created = accepted
        .progress
        .documents
        .get(component_id)
        .ok_or(OrganizerError::InvalidTarget)?;
      expected.push((ids.entry_id.as_str(), "doc", created.external_id.clone()));
    }
  }
  for (id, kind, target) in expected {
    if !document.rows.iter().any(|row| {
      row.id == id
        && row.row_type == kind
        && row.data == target
        && row.parent_id.as_ref() == Some(folder)
        && row.effective_target_workspace_id(accepted.workspace_id) == accepted.workspace_id
    }) {
      return Err(OrganizerError::InvalidTarget);
    }
  }
  Ok(())
}

fn validate_folder_name(name: &str) -> Result<(), OrganizerError> {
  let length = name.chars().count();
  if length == 0 || length > MAX_FOLDER_NAME_CHARS {
    Err(OrganizerError::InvalidFolderName)
  } else {
    Ok(())
  }
}

/// Decisions bind the source revision and row ID. Unknown foreign existence
/// preserves qualification; live local ownership still requires its admitted map.
fn project_reference_row(
  row: &mut OrganizerRow,
  source_workspace_id: Uuid,
  target_workspace_id: Uuid,
  mappings: &BTreeMap<(WorkspaceContentResourceKind, String), WorkspaceContentResourceRef>,
  decisions: &[(String, WorkspaceContentReferenceDecision)],
) -> Result<(), OrganizerError> {
  let kind = organizer_resource_kind(row.link_type()?)?;
  let canonical = decisions
    .iter()
    .find(|(id, _)| id == &row.id)
    .and_then(|(_, decision)| match decision {
      WorkspaceContentReferenceDecision::Keep { target } | WorkspaceContentReferenceDecision::Remap { target } => {
        Some(target)
      }
      _ => None,
    });
  let scope = canonical.map_or_else(
    || row.effective_target_workspace_id(source_workspace_id),
    |target| target.workspace_id(),
  );
  let id = canonical.map_or(row.data.as_str(), |target| target.resource_id());
  if scope == source_workspace_id {
    let mapped = mappings
      .get(&(kind, id.to_string()))
      .ok_or(OrganizerError::InvalidTarget)?;
    row.data = mapped.resource_id().to_string();
    row.target_workspace_id = (mapped.workspace_id() != target_workspace_id).then_some(mapped.workspace_id());
  } else {
    row.data = id.to_string();
    row.target_workspace_id = Some(scope);
  }
  Ok(())
}

fn validate_link_target(
  link_type: OrganizerLinkType,
  target_id: &str,
  target_workspace_id: Option<Uuid>,
) -> Result<(), OrganizerError> {
  if target_id.trim().is_empty() {
    return Err(OrganizerError::InvalidTarget);
  }
  if link_type == OrganizerLinkType::FolderLink && target_workspace_id.is_none() {
    return Err(OrganizerError::InvalidWorkspaceTarget);
  }
  if link_type == OrganizerLinkType::Workspace {
    let target = Uuid::parse_str(target_id).map_err(|_| OrganizerError::InvalidWorkspaceTarget)?;
    if target_workspace_id != Some(target) {
      return Err(OrganizerError::InvalidWorkspaceTarget);
    }
  }
  Ok(())
}

fn build_snapshot_nodes(
  parent_id: Option<&str>,
  children: &BTreeMap<Option<&str>, Vec<&OrganizerRow>>,
) -> Vec<OrganizerSnapshotNode> {
  children
    .get(&parent_id)
    .into_iter()
    .flatten()
    .map(|row| OrganizerSnapshotNode {
      row: (*row).clone(),
      children: if row.is_folder() {
        build_snapshot_nodes(Some(row.id.as_str()), children)
      } else {
        Vec::new()
      },
    })
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;
  use myoxus_domain::workspace_content_operation::WorkspaceContentResourceRef;
  use std::collections::HashMap;
  use std::sync::{Arc, Mutex};

  #[derive(Clone, Default)]
  struct MemoryPort {
    payload: Arc<Mutex<Vec<u8>>>,
  }

  #[async_trait]
  impl OrganizerDocumentPort for MemoryPort {
    async fn load_organizer_document(&self, _workspace_id: Uuid) -> Result<Vec<u8>, OrganizerError> {
      Ok(self.payload.lock().expect("payload lock").clone())
    }

    async fn persist_organizer_update(&self, _workspace_id: Uuid, update: Vec<u8>) -> Result<(), OrganizerError> {
      *self.payload.lock().expect("payload lock") = update;
      Ok(())
    }
  }

  fn folder(id: &str, parent_id: Option<&str>, index: &str) -> CreateOrganizerFolder {
    CreateOrganizerFolder {
      id: id.to_string(),
      parent_id: parent_id.map(ToOwned::to_owned),
      name: id.to_string(),
      index: Some(index.to_string()),
    }
  }

  #[derive(Clone, Default)]
  struct WorkspaceMemoryPort {
    payloads: Arc<Mutex<HashMap<Uuid, Vec<u8>>>>,
    roots: Arc<Mutex<HashMap<Uuid, Vec<u8>>>>,
  }

  #[async_trait]
  impl OrganizerDocumentPort for WorkspaceMemoryPort {
    async fn load_workspace_root_document(&self, workspace_id: Uuid) -> Result<Vec<u8>, OrganizerError> {
      self
        .roots
        .lock()
        .expect("root lock")
        .get(&workspace_id)
        .cloned()
        .ok_or(OrganizerError::Storage)
    }
    async fn load_organizer_document(&self, workspace_id: Uuid) -> Result<Vec<u8>, OrganizerError> {
      Ok(
        self
          .payloads
          .lock()
          .expect("payload lock")
          .get(&workspace_id)
          .cloned()
          .unwrap_or_default(),
      )
    }

    async fn persist_organizer_update(&self, workspace_id: Uuid, update: Vec<u8>) -> Result<(), OrganizerError> {
      let mut payloads = self.payloads.lock().expect("payload lock");
      let current = payloads.remove(&workspace_id).unwrap_or_default();
      let merged = if current.is_empty() {
        update
      } else {
        yjs::merge_updates(vec![current, update]).map_err(|_| OrganizerError::Storage)?
      };
      payloads.insert(workspace_id, merged);
      Ok(())
    }

    async fn persist_organizer_revision_checked(
      &self,
      workspace_id: Uuid,
      expected_revision: &str,
      update: Vec<u8>,
    ) -> Result<i64, OrganizerError> {
      let mut payloads = self.payloads.lock().expect("payload lock");
      let current = payloads.get(&workspace_id).cloned().unwrap_or_default();
      let current_revision = crate::doc::canonical_yjs_revision(&current).map_err(|_| OrganizerError::Decode)?;
      if current_revision != expected_revision {
        return Err(OrganizerError::StaleRevision {
          expected_revision: expected_revision.to_string(),
          current_revision,
        });
      }
      let merged = if current.is_empty() {
        update
      } else {
        yjs::merge_updates(vec![current, update]).map_err(|_| OrganizerError::Storage)?
      };
      payloads.insert(workspace_id, merged);
      Ok(1)
    }
  }

  #[tokio::test]
  async fn uuid_default_organizer_control_preserves_explicit_order_and_non_order_mutations() {
    let workspace_id = Uuid::new_v4();
    let document_id = Uuid::new_v4();
    let port = MemoryPort::default();
    let service = OrganizerService::new(port);

    service
      .create_folder(workspace_id, folder("root", None, "a0"))
      .await
      .expect("create explicitly ordered root");
    service
      .create_link(
        workspace_id,
        CreateOrganizerLink {
          id: "document-link".to_string(),
          parent_id: "root".to_string(),
          link_type: OrganizerLinkType::Doc,
          target_id: document_id.to_string(),
          target_workspace_id: None,
          index: Some("a0".to_string()),
        },
      )
      .await
      .expect("create explicitly ordered document link");

    let renamed = service
      .update_folder(
        workspace_id,
        "root",
        UpdateOrganizerFolder {
          name: Some("Renamed root".to_string()),
          ..Default::default()
        },
      )
      .await
      .expect("rename folder without authoring order");
    assert_eq!(renamed.index, "a0");

    let retargeted = service
      .update_link(
        workspace_id,
        "document-link",
        UpdateOrganizerLink {
          target_id: Some(Uuid::new_v4().to_string()),
          ..Default::default()
        },
      )
      .await
      .expect("retarget link without authoring order");
    assert_eq!(retargeted.index, "a0");
    service
      .delete_link(workspace_id, "document-link")
      .await
      .expect("delete link without reading order as a bound");
    assert_eq!(service.delete_folder(workspace_id, "root").await.unwrap(), ["root"]);
  }

  #[tokio::test]
  async fn legacy_and_cross_workspace_rows_roundtrip_without_unknown_field_loss() {
    let workspace_id = Uuid::new_v4();
    let target_workspace_id = Uuid::new_v4();
    let port = MemoryPort::default();
    let service = OrganizerService::new(port.clone());
    service
      .create_folder(workspace_id, folder("root", None, "a0"))
      .await
      .expect("create root");
    service
      .create_link(
        workspace_id,
        CreateOrganizerLink {
          id: "local".to_string(),
          parent_id: "root".to_string(),
          link_type: OrganizerLinkType::Doc,
          target_id: "doc-local".to_string(),
          target_workspace_id: None,
          index: Some("a0".to_string()),
        },
      )
      .await
      .expect("create legacy-local link");
    service
      .create_link(
        workspace_id,
        CreateOrganizerLink {
          id: "remote".to_string(),
          parent_id: "root".to_string(),
          link_type: OrganizerLinkType::Database,
          target_id: "database-remote".to_string(),
          target_workspace_id: Some(target_workspace_id),
          index: Some("a1".to_string()),
        },
      )
      .await
      .expect("create cross-workspace link");
    service
      .create_link(
        workspace_id,
        CreateOrganizerLink {
          id: "explicit-local".to_string(),
          parent_id: "root".to_string(),
          link_type: OrganizerLinkType::Tag,
          target_id: "tag-local".to_string(),
          target_workspace_id: Some(workspace_id),
          index: Some("a2".to_string()),
        },
      )
      .await
      .expect("accept explicit owner workspace");

    let payload = port.payload.lock().expect("payload lock").clone();
    let mut doc = OrganizerDocument::decode(payload).expect("decode rows");
    let remote = doc.rows.iter().find(|row| row.id == "remote").expect("remote row");
    assert_eq!(remote.target_workspace_id, Some(target_workspace_id));
    let local = doc.rows.iter().find(|row| row.id == "local").expect("local row");
    assert_eq!(local.target_workspace_id, None);
    let explicit_local = doc
      .rows
      .iter()
      .find(|row| row.id == "explicit-local")
      .expect("explicit local row");
    assert_eq!(explicit_local.target_workspace_id, Some(workspace_id));

    let remote_map = doc.doc.get_or_insert_map("remote");
    let with_unknown = doc.mutate(|txn| {
      remote_map.insert(txn, "futureColumn", "preserve-me");
    });
    *port.payload.lock().expect("payload lock") = with_unknown;
    service
      .update_link(
        workspace_id,
        "remote",
        UpdateOrganizerLink {
          index: Some("a2".to_string()),
          ..Default::default()
        },
      )
      .await
      .expect("update known field");
    let mut decoded =
      OrganizerDocument::decode(port.payload.lock().expect("payload lock").clone()).expect("decode update");
    let map = decoded.doc.get_or_insert_map("remote");
    assert_eq!(
      map_optional_string(&map, &decoded.doc.transact(), "futureColumn")
        .expect("known string field")
        .as_deref(),
      Some("preserve-me")
    );
    let malformed = decoded.mutate(|txn| {
      map.insert(txn, "targetWorkspaceId", 17_i64);
    });
    assert!(matches!(
      OrganizerDocument::decode(malformed),
      Err(OrganizerError::MalformedRow(id)) if id == "remote"
    ));
  }

  #[tokio::test]
  async fn recursive_snapshot_is_stable_and_rejects_structural_corruption() {
    let workspace_id = Uuid::new_v4();
    let port = MemoryPort::default();
    let service = OrganizerService::new(port.clone());
    service
      .create_folder(workspace_id, folder("root", None, "a1"))
      .await
      .expect("create root");
    service
      .create_folder(workspace_id, folder("child", Some("root"), "a0"))
      .await
      .expect("create child");
    service
      .create_link(
        workspace_id,
        CreateOrganizerLink {
          id: "doc".to_string(),
          parent_id: "child".to_string(),
          link_type: OrganizerLinkType::Doc,
          target_id: "doc-1".to_string(),
          target_workspace_id: None,
          index: Some("a0".to_string()),
        },
      )
      .await
      .expect("create link");
    let first = service.snapshot(workspace_id).await.expect("snapshot");
    let second = service.snapshot(workspace_id).await.expect("snapshot replay");
    assert_eq!(first, second);
    assert_eq!(first.roots[0].children[0].children[0].row.id, "doc");

    let mut document = OrganizerDocument::decode(port.payload.lock().expect("payload lock").clone()).expect("decode");
    let root = document.doc.get_or_insert_map("root");
    let corrupt = document.mutate(|txn| {
      root.insert(txn, "parentId", "child");
    });
    *port.payload.lock().expect("payload lock") = corrupt;
    assert!(matches!(
      service.snapshot(workspace_id).await,
      Err(OrganizerError::Cycle(_))
    ));
  }

  #[tokio::test]
  async fn mutations_reject_duplicates_broken_parents_and_descendant_moves() {
    let workspace_id = Uuid::new_v4();
    let port = MemoryPort::default();
    let service = OrganizerService::new(port);
    service
      .create_folder(workspace_id, folder("root", None, "a0"))
      .await
      .expect("create root");
    service
      .create_folder(workspace_id, folder("child", Some("root"), "a0"))
      .await
      .expect("create child");
    assert!(matches!(
      service
        .update_folder(
          workspace_id,
          "root",
          UpdateOrganizerFolder {
            parent_id: Some(Some("child".to_string())),
            ..Default::default()
          },
        )
        .await,
      Err(OrganizerError::Cycle(_))
    ));
    assert!(matches!(
      service
        .create_link(
          workspace_id,
          CreateOrganizerLink {
            id: "broken".to_string(),
            parent_id: "missing".to_string(),
            link_type: OrganizerLinkType::Tag,
            target_id: "tag-1".to_string(),
            target_workspace_id: None,
            index: Some("a0".to_string()),
          },
        )
        .await,
      Err(OrganizerError::BrokenParent(_))
    ));
    service
      .create_link(
        workspace_id,
        CreateOrganizerLink {
          id: "tag-a".to_string(),
          parent_id: "root".to_string(),
          link_type: OrganizerLinkType::Tag,
          target_id: "tag-1".to_string(),
          target_workspace_id: None,
          index: Some("a0".to_string()),
        },
      )
      .await
      .expect("create tag");
    assert!(matches!(
      service
        .create_link(
          workspace_id,
          CreateOrganizerLink {
            id: "tag-b".to_string(),
            parent_id: "child".to_string(),
            link_type: OrganizerLinkType::Tag,
            target_id: "tag-1".to_string(),
            target_workspace_id: None,
            index: Some("a1".to_string()),
          },
        )
        .await,
      Err(OrganizerError::DuplicateResource {
        workspace_id: ws,
        link_type: Some(OrganizerLinkType::Tag),
        ref entry_ids,
        ..
      }) if ws == workspace_id && entry_ids == &vec!["tag-a".to_string(), "tag-b".to_string()]
    ));
  }

  #[tokio::test]
  async fn operation_link_projection_is_pure_and_rejects_conflicting_reuse() {
    let workspace_id = Uuid::new_v4();
    let target_workspace_id = Uuid::new_v4();
    let port = MemoryPort::default();
    let service = OrganizerService::new(port.clone());
    service
      .create_folder(workspace_id, folder("root", None, "a0"))
      .await
      .expect("create root");
    let request = CreateOrganizerLink {
      id: "operation-link".to_string(),
      parent_id: "root".to_string(),
      link_type: OrganizerLinkType::Doc,
      target_id: Uuid::new_v4().to_string(),
      target_workspace_id: Some(target_workspace_id),
      index: Some("a1".to_string()),
    };

    let projection = service
      .project_operation_link(workspace_id, request.clone())
      .await
      .expect("project operation link");
    assert!(!projection.update.is_empty());
    assert_eq!(projection.row.id, request.id);
    assert_eq!(service.snapshot(workspace_id).await.unwrap().roots[0].children.len(), 0);

    port
      .persist_organizer_update(workspace_id, projection.update)
      .await
      .unwrap();
    let replay = service
      .project_operation_link(workspace_id, request.clone())
      .await
      .expect("project exact replay");
    assert!(replay.update.is_empty());
    assert_eq!(replay.row.id, request.id);

    assert!(matches!(
      service
        .project_operation_link(
          workspace_id,
          CreateOrganizerLink {
            target_id: Uuid::new_v4().to_string(),
            ..request
          },
        )
        .await
        .expect_err("entry identity cannot be reused for another target"),
      OrganizerError::DuplicateResource {
        workspace_id: ws,
        ref entry_ids,
        ..
      } if ws == workspace_id && entry_ids == &vec!["operation-link".to_string()]
    ));
  }

  #[tokio::test]
  async fn extracted_root_keeps_identity_and_accepts_normal_copy_and_move_placements() {
    let source = Uuid::new_v4();
    let target = Uuid::new_v4();
    let port = WorkspaceMemoryPort::default();
    let service = OrganizerService::new(port.clone());
    for request in [
      folder("root", None, "a0"),
      folder("child", Some("root"), "a0"),
      folder("incoming", None, "a1"),
    ] {
      service.create_folder(source, request).await.unwrap();
    }
    let mapping = |id: &str, target_id: &str| {
      WorkspaceContentIdMapping::new(
        WorkspaceContentResourceRef::new(source, WorkspaceContentResourceKind::Folder, id).unwrap(),
        WorkspaceContentResourceRef::new(target, WorkspaceContentResourceKind::Folder, target_id).unwrap(),
      )
      .unwrap()
    };
    let extract = service
      .project_extract(
        source,
        target,
        "root",
        &[mapping("root", "root"), mapping("child", "child")],
        &[],
      )
      .await
      .unwrap();
    port
      .persist_organizer_update(source, extract.source_update)
      .await
      .unwrap();
    port
      .persist_organizer_update(target, extract.target_update)
      .await
      .unwrap();
    let snapshot = service.snapshot(target).await.unwrap();
    assert_eq!(snapshot.roots.len(), 1);
    assert!(snapshot.roots[0].row.is_workspace_root());
    assert_eq!(snapshot.roots[0].row.id, "root");
    assert_eq!(snapshot.roots[0].children[0].row.id, "child");
    assert_eq!(
      resolve_organizer_folder_id(&snapshot, "root").unwrap().path,
      Vec::<String>::new()
    );
    assert_eq!(resolve_organizer_folder_id(&snapshot, "child").unwrap().path, ["child"]);
    assert_eq!(
      resolve_organizer_folder_path(&snapshot, &["child".into()])
        .unwrap()
        .folder_id,
      "child"
    );
    let created = service
      .create_folder(target, folder("created", None, "a1"))
      .await
      .unwrap();
    assert_eq!(created.parent_id.as_deref(), Some("root"));
    for parent in [Some("created".into()), None] {
      let updated = service
        .update_folder(
          target,
          "child",
          UpdateOrganizerFolder {
            parent_id: Some(parent),
            ..Default::default()
          },
        )
        .await
        .unwrap();
      assert_eq!(updated.id, "child");
    }
    let snapshot = service.snapshot(target).await.unwrap();
    assert_eq!(
      snapshot.roots[0]
        .children
        .iter()
        .filter(|node| node.row.id == "child")
        .count(),
      1
    );
    let copy = service
      .project_copy(Uuid::new_v4(), source, target, &[mapping("incoming", "copied")], &[])
      .await
      .unwrap();
    assert_eq!(copy.rows[0].parent_id.as_deref(), Some("root"));
    port.persist_organizer_update(target, copy.update).await.unwrap();
    let moved = service
      .project_move(source, target, &[mapping("incoming", "incoming")], &[])
      .await
      .unwrap();
    assert_eq!(moved.target_rows[0].parent_id.as_deref(), Some("root"));
    port
      .persist_organizer_update(target, moved.target_update)
      .await
      .unwrap();
    assert_eq!(service.snapshot(target).await.unwrap().roots[0].children.len(), 4);
    assert_eq!(
      service.delete_folder(target, "root").await.unwrap_err(),
      OrganizerError::InvalidTarget
    );
  }

  #[tokio::test]
  async fn copy_projection_preserves_the_selected_tree_and_rewrites_resource_links() {
    let source_workspace_id = Uuid::new_v4();
    let target_workspace_id = Uuid::new_v4();
    let operation_id = Uuid::new_v4();
    let source_doc_id = "source-doc";
    let target_doc_id = "target-doc";
    let port = WorkspaceMemoryPort::default();
    let service = OrganizerService::new(port.clone());
    service
      .create_folder(source_workspace_id, folder("root", None, "a0"))
      .await
      .unwrap();
    service
      .create_folder(source_workspace_id, folder("child", Some("root"), "a1"))
      .await
      .unwrap();
    service
      .create_link(
        source_workspace_id,
        CreateOrganizerLink {
          id: "source-link".to_string(),
          parent_id: "child".to_string(),
          link_type: OrganizerLinkType::Doc,
          target_id: source_doc_id.to_string(),
          target_workspace_id: None,
          index: Some("a2".to_string()),
        },
      )
      .await
      .unwrap();
    let mapping = |kind, source: &str, target: &str| {
      WorkspaceContentIdMapping::new(
        WorkspaceContentResourceRef::new(source_workspace_id, kind, source).unwrap(),
        WorkspaceContentResourceRef::new(target_workspace_id, kind, target).unwrap(),
      )
      .unwrap()
    };
    let source_tags = [Uuid::new_v4(), Uuid::new_v4()];
    let target_tag = Uuid::new_v4();
    for (position, tag) in source_tags.iter().enumerate() {
      service
        .create_link(
          source_workspace_id,
          CreateOrganizerLink {
            id: format!("tag-placement-{position}"),
            parent_id: "child".into(),
            link_type: OrganizerLinkType::Tag,
            target_id: tag.to_string(),
            target_workspace_id: None,
            index: Some(format!("a{}", position + 3)),
          },
        )
        .await
        .unwrap();
    }
    let mut mappings = vec![
      mapping(WorkspaceContentResourceKind::Folder, "root", "target-root"),
      mapping(WorkspaceContentResourceKind::Folder, "child", "target-child"),
      mapping(WorkspaceContentResourceKind::Document, source_doc_id, target_doc_id),
    ];
    mappings.extend(source_tags.iter().map(|tag| {
      mapping(
        WorkspaceContentResourceKind::Tag,
        &tag.to_string(),
        &target_tag.to_string(),
      )
    }));
    let projection = service
      .project_copy(operation_id, source_workspace_id, target_workspace_id, &mappings, &[])
      .await
      .expect("project selected organizer subtree");
    assert_eq!(projection.rows.len(), 4);
    for rows in [
      projection.rows.clone(),
      service
        .project_move(source_workspace_id, target_workspace_id, &mappings, &[])
        .await
        .unwrap()
        .target_rows,
      service
        .project_extract(source_workspace_id, target_workspace_id, "root", &mappings, &[])
        .await
        .unwrap()
        .target_rows,
    ] {
      let tags = rows.iter().filter(|row| row.row_type == "tag").collect::<Vec<_>>();
      assert_eq!(
        tags.len(),
        1,
        "many-to-one Tag reconciliation respects canonical Organizer uniqueness"
      );
      assert_eq!(tags[0].data, target_tag.to_string());
    }
    assert_eq!(
      projection
        .rows
        .iter()
        .find(|row| row.id == "target-child")
        .and_then(|row| row.parent_id.as_deref()),
      Some("target-root")
    );
    let target_link = projection
      .rows
      .iter()
      .find(|row| row.row_type == "doc")
      .expect("projected resource link");
    assert_eq!(target_link.data, target_doc_id);
    assert_eq!(target_link.parent_id.as_deref(), Some("target-child"));
    assert_eq!(target_link.target_workspace_id, None);
    port
      .persist_organizer_update(target_workspace_id, projection.update)
      .await
      .unwrap();
    assert_eq!(
      service.snapshot(target_workspace_id).await.unwrap().roots[0].row.id,
      "target-root"
    );
  }

  #[tokio::test]
  async fn collection_shortcuts_are_catalog_checked_lateral_references_in_all_transfer_projections() {
    let source = Uuid::new_v4();
    let target = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let port = WorkspaceMemoryPort::default();
    let service = OrganizerService::new(port.clone());
    let root = Doc::new();
    let setting = root.get_or_insert_map("setting");
    let catalog = Any::Array(
      vec![Any::Map(Arc::new(HashMap::from([
        ("id".to_string(), Any::from("local")),
        (
          "rules".to_string(),
          Any::Map(Arc::new(HashMap::from([(
            "future".to_string(),
            Any::from("preserved"),
          )]))),
        ),
      ])))]
      .into(),
    );
    setting.insert(&mut root.transact_mut(), "collections", catalog);
    let root_bytes = root.transact().encode_state_as_update_v1(&StateVector::default());
    port.roots.lock().unwrap().insert(source, root_bytes.clone());
    service.create_folder(source, folder("root", None, "a0")).await.unwrap();
    for (id, data, workspace, index) in [
      ("local-placement", "local", None, "a0"),
      ("missing-placement", "missing", None, "a1"),
      ("foreign-placement", "unknown-in-foreign", Some(foreign), "a2"),
    ] {
      service
        .create_link(
          source,
          CreateOrganizerLink {
            id: id.into(),
            parent_id: "root".into(),
            link_type: OrganizerLinkType::Collection,
            target_id: data.into(),
            target_workspace_id: workspace,
            index: Some(index.into()),
          },
        )
        .await
        .unwrap();
    }
    let mappings = [WorkspaceContentIdMapping::new(
      WorkspaceContentResourceRef::new(source, WorkspaceContentResourceKind::Folder, "root").unwrap(),
      WorkspaceContentResourceRef::new(target, WorkspaceContentResourceKind::Folder, "target-root").unwrap(),
    )
    .unwrap()];
    let before = service.snapshot(source).await.unwrap();
    let copy = service
      .project_copy(Uuid::new_v4(), source, target, &mappings, &[])
      .await
      .unwrap();
    let moved = service.project_move(source, target, &mappings, &[]).await.unwrap();
    let extracted = service
      .project_extract(source, target, "root", &mappings, &[])
      .await
      .unwrap();
    for rows in [&copy.rows, &moved.target_rows, &extracted.target_rows] {
      assert_eq!(rows.len(), 3, "folder plus valid local and unproven foreign references");
      assert!(
        rows
          .iter()
          .any(|row| row.data == "local" && row.target_workspace_id == Some(source))
      );
      assert!(
        rows
          .iter()
          .any(|row| row.data == "unknown-in-foreign" && row.target_workspace_id == Some(foreign))
      );
      assert!(!rows.iter().any(|row| row.data == "missing"));
    }
    assert_eq!(
      service.snapshot(source).await.unwrap(),
      before,
      "projections do not write the source"
    );
    assert_eq!(
      port.roots.lock().unwrap().get(&source),
      Some(&root_bytes),
      "catalog and unknown rules are untouched"
    );
    port.roots.lock().unwrap().remove(&source);
    assert_eq!(
      service
        .project_copy(Uuid::new_v4(), source, target, &mappings, &[])
        .await
        .unwrap_err(),
      OrganizerError::Storage,
      "unknown catalog state is never treated as proof of absence"
    );
    let ownership = WorkspaceContentIdMapping::new(
      WorkspaceContentResourceRef::new(source, WorkspaceContentResourceKind::Collection, "local").unwrap(),
      WorkspaceContentResourceRef::new(target, WorkspaceContentResourceKind::Collection, "other").unwrap(),
    )
    .unwrap();
    assert_eq!(
      service
        .project_move(source, target, &[ownership], &[])
        .await
        .unwrap_err(),
      OrganizerError::UnsupportedLinkType
    );
  }

  #[tokio::test]
  async fn move_projection_transfers_selected_tree_and_preserves_external_source_links() {
    let source_workspace_id = Uuid::new_v4();
    let target_workspace_id = Uuid::new_v4();
    let port = WorkspaceMemoryPort::default();
    let service = OrganizerService::new(port.clone());
    service
      .create_folder(source_workspace_id, folder("moved", None, "a0"))
      .await
      .unwrap();
    service
      .create_folder(source_workspace_id, folder("retained", None, "a1"))
      .await
      .unwrap();
    for (id, parent, target, index) in [
      ("moved-link", "moved", "doc-a", "a0"),
      ("retained-link", "retained", "doc-b", "a1"),
    ] {
      service
        .create_link(
          source_workspace_id,
          CreateOrganizerLink {
            id: id.to_string(),
            parent_id: parent.to_string(),
            link_type: OrganizerLinkType::Doc,
            target_id: target.to_string(),
            target_workspace_id: None,
            index: Some(index.to_string()),
          },
        )
        .await
        .unwrap();
    }
    let source_tag = Uuid::new_v4();
    service
      .create_link(
        source_workspace_id,
        CreateOrganizerLink {
          id: "retained-tag".into(),
          parent_id: "retained".into(),
          link_type: OrganizerLinkType::Tag,
          target_id: source_tag.to_string(),
          target_workspace_id: None,
          index: Some("a2".into()),
        },
      )
      .await
      .unwrap();
    let tag_mapping = WorkspaceContentIdMapping::new(
      WorkspaceContentResourceRef::new(
        source_workspace_id,
        WorkspaceContentResourceKind::Tag,
        source_tag.to_string(),
      )
      .unwrap(),
      WorkspaceContentResourceRef::new(
        target_workspace_id,
        WorkspaceContentResourceKind::Tag,
        Uuid::new_v4().to_string(),
      )
      .unwrap(),
    )
    .unwrap();
    let mapping = |kind, id: &str| {
      WorkspaceContentIdMapping::new(
        WorkspaceContentResourceRef::new(source_workspace_id, kind, id).unwrap(),
        WorkspaceContentResourceRef::new(target_workspace_id, kind, id).unwrap(),
      )
      .unwrap()
    };
    let projection = service
      .project_move(
        source_workspace_id,
        target_workspace_id,
        &[
          mapping(WorkspaceContentResourceKind::Folder, "moved"),
          mapping(WorkspaceContentResourceKind::Document, "doc-a"),
          mapping(WorkspaceContentResourceKind::Document, "doc-b"),
          tag_mapping,
        ],
        &[],
      )
      .await
      .expect("project move");

    assert_eq!(
      projection
        .target_rows
        .iter()
        .map(|row| row.id.as_str())
        .collect::<Vec<_>>(),
      vec!["moved", "moved-link"]
    );
    let retained = projection
      .source_rows
      .iter()
      .find(|row| row.id == "retained-link")
      .expect("outside source link remains");
    assert_eq!(retained.data, "doc-b");
    assert_eq!(retained.target_workspace_id, Some(target_workspace_id));
    assert!(!projection.source_update.is_empty());
    assert!(!projection.target_update.is_empty());
    assert!(!projection.source_rows.iter().any(|row| row.id == "retained-tag"));
    port
      .persist_organizer_update(source_workspace_id, projection.source_update)
      .await
      .unwrap();
    let after = service.snapshot(source_workspace_id).await.unwrap();
    let deleted_source = service.load_document(source_workspace_id).await.unwrap();
    let deleted_folder = deleted_source.doc.get_or_insert_map("moved");
    let txn = deleted_source.doc.transact();
    assert_eq!(
      map_optional_string(&deleted_folder, &txn, "id").unwrap().as_deref(),
      Some("moved")
    );
    assert!(matches!(
      deleted_folder.get(&txn, DELETED_FLAG),
      Some(YrsValue::Any(Any::Bool(true)))
    ));
    let tag = after
      .roots
      .iter()
      .find(|node| node.row.id == "retained")
      .unwrap()
      .children
      .iter()
      .find(|node| node.row.id == "retained-tag")
      .unwrap();
    assert_eq!(tag.row.data, source_tag.to_string());
    assert_eq!(
      tag.row.target_workspace_id, None,
      "the retained source catalog is still local"
    );
  }

  #[tokio::test]
  async fn transfer_preserves_unrelated_links_and_moves_links_inside_the_selected_tree() {
    for extract in [false, true] {
      let source_workspace_id = Uuid::new_v4();
      let target_workspace_id = Uuid::new_v4();
      let remote_workspace_id = Uuid::new_v4();
      let linked_workspace_id = Uuid::new_v4();
      let unrelated_workspace_id = Uuid::new_v4();
      let port = WorkspaceMemoryPort::default();
      let service = OrganizerService::new(port.clone());
      service
        .create_folder(source_workspace_id, folder("moved", None, "a0"))
        .await
        .unwrap();
      service
        .create_folder(source_workspace_id, folder("retained", None, "a1"))
        .await
        .unwrap();
      for request in [
        CreateOrganizerLink {
          id: "remote-document".to_string(),
          parent_id: "moved".to_string(),
          link_type: OrganizerLinkType::Doc,
          target_id: "remote-doc".to_string(),
          target_workspace_id: Some(remote_workspace_id),
          index: Some("a0".to_string()),
        },
        CreateOrganizerLink {
          id: "nested-workspace".to_string(),
          parent_id: "moved".to_string(),
          link_type: OrganizerLinkType::Workspace,
          target_id: linked_workspace_id.to_string(),
          target_workspace_id: Some(linked_workspace_id),
          index: Some("a1".to_string()),
        },
        CreateOrganizerLink {
          id: "unrelated-workspace".to_string(),
          parent_id: "retained".to_string(),
          link_type: OrganizerLinkType::Workspace,
          target_id: unrelated_workspace_id.to_string(),
          target_workspace_id: Some(unrelated_workspace_id),
          index: Some("a0".to_string()),
        },
      ] {
        service.create_link(source_workspace_id, request).await.unwrap();
      }
      let folder_mapping = WorkspaceContentIdMapping::new(
        WorkspaceContentResourceRef::new(source_workspace_id, WorkspaceContentResourceKind::Folder, "moved").unwrap(),
        WorkspaceContentResourceRef::new(target_workspace_id, WorkspaceContentResourceKind::Folder, "moved").unwrap(),
      )
      .unwrap();

      let projection = if extract {
        service
          .project_extract(
            source_workspace_id,
            target_workspace_id,
            "moved",
            std::slice::from_ref(&folder_mapping),
            &[],
          )
          .await
          .expect("project Extract with retained links")
      } else {
        service
          .project_move(
            source_workspace_id,
            target_workspace_id,
            std::slice::from_ref(&folder_mapping),
            &[],
          )
          .await
          .expect("project Move with retained links")
      };

      let remote = projection
        .target_rows
        .iter()
        .find(|row| row.id == "remote-document")
        .expect("cross-workspace document link is transferred");
      assert_eq!(remote.parent_id.as_deref(), Some("moved"));
      assert_eq!(remote.data, "remote-doc");
      assert_eq!(remote.target_workspace_id, Some(remote_workspace_id));
      let workspace = projection
        .target_rows
        .iter()
        .find(|row| row.id == "nested-workspace")
        .expect("Workspace link is transferred");
      assert_eq!(workspace.parent_id.as_deref(), Some("moved"));
      assert_eq!(workspace.target_workspace_id, Some(linked_workspace_id));

      port
        .persist_organizer_update(source_workspace_id, projection.source_update)
        .await
        .unwrap();
      port
        .persist_organizer_update(target_workspace_id, projection.target_update)
        .await
        .unwrap();
      let source = service.snapshot(source_workspace_id).await.unwrap();
      let retained = source
        .roots
        .iter()
        .find(|node| node.row.id == "retained")
        .expect("unselected folder remains");
      assert!(retained.children.iter().any(|node| {
        node.row.id == "unrelated-workspace" && node.row.target_workspace_id == Some(unrelated_workspace_id)
      }));
      assert_eq!(
        source.roots.iter().any(|node| node.row.id == "moved"),
        extract,
        "Extract replaces the selected folder while Move removes it"
      );
      let target = service.snapshot(target_workspace_id).await.unwrap();
      assert_eq!(target.roots[0].children.len(), 2);
      assert_eq!(target.roots[0].row.is_workspace_root(), extract);
      if extract {
        let reverse =
          WorkspaceContentIdMapping::new(folder_mapping.target.clone(), folder_mapping.source.clone()).unwrap();
        let placeholder = source.roots.iter().find(|node| node.row.id == "moved").unwrap();
        let undo = service
          .project_undo_extract(target_workspace_id, source_workspace_id, "moved", &[reverse], &[])
          .await
          .expect("replace the authenticated Extract placeholder without a duplicate row");
        let restored = undo.target_rows.iter().find(|row| row.id == "moved").unwrap();
        assert_eq!(restored.parent_id, placeholder.row.parent_id);
        assert_eq!(restored.index, placeholder.row.index);
        assert_eq!(restored.row_type, "folder");
        port
          .persist_organizer_update(target_workspace_id, undo.source_update)
          .await
          .unwrap();
        port
          .persist_organizer_update(source_workspace_id, undo.target_update)
          .await
          .unwrap();
        let restored = service.snapshot(source_workspace_id).await.unwrap();
        let folder = restored.roots.iter().find(|node| node.row.id == "moved").unwrap();
        assert!(folder.row.is_folder());
        assert_eq!(folder.children.len(), 2);
        assert_eq!(restored.roots.len(), 2);
      }
    }
  }

  #[tokio::test]
  async fn generated_order_keys_cover_append_reparent_and_legacy_invalid_groups() {
    let workspace_id = Uuid::new_v4();
    let port = MemoryPort::default();
    let service = OrganizerService::new(port.clone());

    for id in ["source", "destination", "legacy"] {
      service
        .create_folder(
          workspace_id,
          CreateOrganizerFolder {
            id: id.to_string(),
            parent_id: None,
            name: id.to_string(),
            index: None,
          },
        )
        .await
        .expect("owner-generated folder index");
    }
    let destination_link = service
      .create_link(
        workspace_id,
        CreateOrganizerLink {
          id: "destination-link".to_string(),
          parent_id: "destination".to_string(),
          link_type: OrganizerLinkType::Doc,
          target_id: Uuid::new_v4().to_string(),
          target_workspace_id: None,
          index: None,
        },
      )
      .await
      .expect("owner-generated destination index");
    let source_link = service
      .create_link(
        workspace_id,
        CreateOrganizerLink {
          id: "source-link".to_string(),
          parent_id: "source".to_string(),
          link_type: OrganizerLinkType::Doc,
          target_id: Uuid::new_v4().to_string(),
          target_workspace_id: None,
          index: None,
        },
      )
      .await
      .expect("owner-generated source index");
    assert!(is_valid_order_key(&source_link.index));
    let moved = service
      .update_link(
        workspace_id,
        "source-link",
        UpdateOrganizerLink {
          parent_id: Some("destination".to_string()),
          ..Default::default()
        },
      )
      .await
      .expect("reparent generates destination append key");
    assert!(is_valid_order_key(&moved.index));
    assert!(destination_link.index < moved.index);

    let before_invalid = port.payload.lock().expect("payload lock").clone();
    assert_eq!(
      service
        .create_folder(
          workspace_id,
          CreateOrganizerFolder {
            id: "invalid-explicit".to_string(),
            parent_id: None,
            name: "invalid".to_string(),
            index: Some("0000".to_string()),
          },
        )
        .await,
      Err(OrganizerError::InvalidOrderKey)
    );
    assert_eq!(*port.payload.lock().expect("payload lock"), before_invalid);

    let mut document = OrganizerDocument::decode(before_invalid).expect("decode fixture");
    let legacy = document.doc.get_or_insert_map("legacy");
    document.mutate(|txn| {
      legacy.insert(txn, "index", "0000");
    });
    *port.payload.lock().expect("payload lock") = document
      .doc
      .transact()
      .encode_state_as_update_v1(&StateVector::default());

    let renamed = service
      .update_folder(
        workspace_id,
        "legacy",
        UpdateOrganizerFolder {
          name: Some("legacy renamed".to_string()),
          ..Default::default()
        },
      )
      .await
      .expect("non-order rename remains available");
    assert_eq!(renamed.index, "0000");
    let before_reindex_required = port.payload.lock().expect("payload lock").clone();
    assert_eq!(
      service
        .create_folder(
          workspace_id,
          CreateOrganizerFolder {
            id: "blocked-append".to_string(),
            parent_id: None,
            name: "blocked".to_string(),
            index: None,
          },
        )
        .await,
      Err(OrganizerError::ReindexRequired)
    );
    assert_eq!(*port.payload.lock().expect("payload lock"), before_reindex_required);
    service
      .delete_folder(workspace_id, "legacy")
      .await
      .expect("legacy-invalid row remains deletable");
  }
  #[tokio::test]
  async fn overview_projects_native_folders_without_losing_unplaced_or_disclosing_private_branches() {
    use crate::workspace_overview::{OverviewDocument, compose_git_workspace_overview, compose_workspace_overview};
    use myoxus_domain::workspace_overview::WorkspaceOverviewSettings;
    let workspace_id = Uuid::new_v4();
    let foreign_workspace = Uuid::new_v4();
    let port = MemoryPort::default();
    let organizer = OrganizerService::new(port.clone());
    for (id, parent, index) in [
      ("ancestor", None, "a0"),
      ("chapter", Some("ancestor"), "a0"),
      ("private-only", Some("ancestor"), "a1"),
      ("intro-only", None, "a1"),
      ("empty", None, "a2"),
    ] {
      organizer
        .create_folder(workspace_id, folder(id, parent, index))
        .await
        .unwrap();
    }
    for (id, parent, link_type, target, target_workspace) in [
      ("placed", "chapter", OrganizerLinkType::Doc, "shared key", None),
      (
        "foreign",
        "chapter",
        OrganizerLinkType::Doc,
        "shared key",
        Some(foreign_workspace),
      ),
      ("private", "private-only", OrganizerLinkType::Doc, "private doc", None),
      (
        "collection",
        "empty",
        OrganizerLinkType::Collection,
        "must-not-be-a-chapter",
        None,
      ),
      (
        "database",
        "empty",
        OrganizerLinkType::Database,
        "must-not-be-a-document",
        None,
      ),
    ] {
      organizer
        .create_link(
          workspace_id,
          CreateOrganizerLink {
            id: id.into(),
            parent_id: parent.into(),
            link_type,
            target_id: target.into(),
            target_workspace_id: target_workspace,
            index: None,
          },
        )
        .await
        .unwrap();
    }
    fn reference(workspace: Uuid, key: &str) -> WorkspaceContentResourceRef {
      WorkspaceContentResourceRef::new(workspace, WorkspaceContentResourceKind::Document, key).unwrap()
    }
    let fact = |workspace, key: &str| OverviewDocument {
      reference: reference(workspace, key),
      doc_id: Uuid::new_v4(),
      title: key.into(),
      updated_at: chrono::Utc::now(),
      public_mode: Some("Page".into()),
      is_page: true,
      can_edit: false,
      register: None,
    };
    let published = vec![
      fact(workspace_id, "shared key"),
      fact(foreign_workspace, "shared key"),
      fact(workspace_id, "unplaced"),
      fact(workspace_id, "introduction"),
    ];
    let overviews = BTreeMap::from([(Some("intro-only".to_string()), fact(workspace_id, "overview-intro"))]);
    let mut settings = WorkspaceOverviewSettings::default();
    let snapshot = organizer.snapshot(workspace_id).await.unwrap();
    let public = compose_workspace_overview(&snapshot, &settings, published.clone(), &overviews, true).unwrap();
    assert_eq!(
      public
        .root
        .children
        .iter()
        .map(|folder| folder.id.as_str())
        .collect::<Vec<_>>(),
      ["ancestor", "intro-only"]
    );
    assert_eq!(
      public.root.documents.len(),
      3,
      "root retains the complete local index, including unplaced pages"
    );
    assert!(
      public
        .root
        .documents
        .iter()
        .any(|doc| doc.reference.resource_id() == "unplaced")
    );
    let chapter = public.page(&snapshot, Some("chapter")).unwrap();
    assert_eq!(
      chapter
        .breadcrumbs
        .iter()
        .map(|folder| folder.id.as_str())
        .collect::<Vec<_>>(),
      ["ancestor", "chapter"]
    );
    assert_eq!(
      chapter.documents.len(),
      2,
      "qualified same-key references remain distinct"
    );
    assert!(
      public.page(&snapshot, Some("ancestor")).unwrap().documents.is_empty(),
      "parent registers do not absorb child documents"
    );
    assert!(public.page(&snapshot, Some("private-only")).is_err());
    assert!(
      public.page(&snapshot, Some("empty")).is_err(),
      "Collection/Database links do not qualify a chapter"
    );
    assert!(
      public
        .page(&snapshot, Some("intro-only"))
        .unwrap()
        .introduction
        .is_some()
    );

    // One native capture owns ordering for every format adapter. Canonical IDs
    // and timestamps sort before paging; display labels never become sort keys.
    let epoch = chrono::DateTime::parse_from_rfc3339("2024-01-02T03:04:05Z")
      .unwrap()
      .with_timezone(&chrono::Utc);
    let mut sortable = published.clone();
    for document in &mut sortable {
      let rank = match document.reference.resource_id() {
        "shared key" => 1,
        "unplaced" => 2,
        _ => 3,
      };
      document.updated_at = epoch;
      document.register = Some(crate::workspace_overview::OverviewRegisterFacts {
        labels: Default::default(),
        metadata: myoxus_domain::entities::DocumentMetadataIndexRow {
          responsible_user_id: None,
          doc_id: document.doc_id,
          external_id: document.reference.resource_id().into(),
          doc_kind: myoxus_domain::entities::DocKind::Content,
          editor_kind: myoxus_domain::entities::DocEditorKind::Standard,
          created_by: Some(Uuid::from_u128(rank)),
          updated_by: None,
          journal_date: None,
          is_template: false,
          template_state: None,
          template_origin: None,
          template_category: None,
          template_tags: None,
          primary_mode: None,
          page_width: None,
          edgeless_color_theme: None,
          integration_type: None,
          status_id: None,
          document_type_id: None,
          current_version_id: None,
          dirty_since_current_version: false,
          review_due_at: None,
          valid_until: None,
          classification_id: None,
        },
        created_at: epoch + chrono::Duration::seconds(if rank == 1 { 1 } else { 2 }),
        responsible_name: None,
        created_by_name: Some(
          match rank {
            1 => "ZZZ",
            2 => "AAA",
            _ => "MMM",
          }
          .into(),
        ),
        tag_ids: if rank == 1 {
          vec![Uuid::from_u128(3), Uuid::from_u128(1)]
        } else {
          vec![Uuid::from_u128(if rank == 2 { 4 } else { 2 })]
        },
        tags: Vec::new(),
        can_publish: false,
      });
    }
    let mut sorted_settings = settings.clone();
    for (key, desc, expected) in [
      ("updatedAt", true, ["introduction", "shared key", "unplaced"]),
      ("title", false, ["introduction", "shared key", "unplaced"]),
      ("createdBy", false, ["shared key", "unplaced", "introduction"]),
      ("createdAt", true, ["introduction", "unplaced", "shared key"]),
      ("tags", false, ["shared key", "introduction", "unplaced"]),
    ] {
      sorted_settings.register_presentation = Some(myoxus_domain::workspace_overview::OverviewRegisterPresentation {
        selection: Default::default(),
        display_properties: vec!["system:title".into()],
        order_by: myoxus_domain::workspace_overview::OverviewOrderBy {
          property_type: "system".into(),
          key: key.into(),
          desc,
        },
      });
      let sorted =
        compose_workspace_overview(&snapshot, &sorted_settings, sortable.clone(), &overviews, false).unwrap();
      assert_eq!(
        sorted
          .root
          .documents
          .iter()
          .map(|document| document.reference.resource_id())
          .collect::<Vec<_>>(),
        expected,
        "canonical {key} order"
      );
      let direct = &sorted.page(&snapshot, Some("chapter")).unwrap().documents;
      assert!(
        direct.windows(2).all(|pair| pair[0].reference < pair[1].reference),
        "qualified ties stay ascending for {key}"
      );
      assert_eq!(
        direct[0].register.as_ref().unwrap().tag_ids,
        vec![Uuid::from_u128(3), Uuid::from_u128(1)],
        "sorting must preserve Tag assignment order"
      );
    }

    let mut internal_facts = published.clone();
    let mut private_fact = fact(workspace_id, "private doc");
    private_fact.public_mode = None;
    internal_facts.push(private_fact);
    settings.folder_ids = Some(vec!["chapter".into()]);
    let git = compose_git_workspace_overview(&snapshot, &settings, internal_facts.clone(), &overviews, &[]).unwrap();
    assert!(
      git
        .root
        .documents
        .iter()
        .any(|document| document.reference.resource_id() == "private doc")
    );
    assert!(git.page(&snapshot, Some("empty")).is_ok());
    let internal = compose_workspace_overview(&snapshot, &settings, internal_facts, &overviews, false).unwrap();
    assert_eq!(internal.root.children[0].id, "ancestor");
    assert!(
      internal.page(&snapshot, Some("empty")).is_ok(),
      "root selection never removes internally readable folders"
    );
    let selected_public =
      compose_workspace_overview(&snapshot, &settings, published.clone(), &overviews, true).unwrap();
    assert_eq!(selected_public.root.children.len(), 1);
    assert!(selected_public.page(&snapshot, Some("intro-only")).is_err());
    settings.folder_ids = Some(Vec::new());
    let hidden_navigation =
      compose_workspace_overview(&snapshot, &settings, published.clone(), &overviews, true).unwrap();
    assert!(hidden_navigation.root.children.is_empty());
    assert_eq!(hidden_navigation.root.documents.len(), public.root.documents.len());

    settings.folder_ids = None;
    let empty_overviews = BTreeMap::new();
    let revoked = compose_workspace_overview(
      &snapshot,
      &settings,
      published
        .into_iter()
        .filter(|doc| doc.reference.resource_id() == "unplaced")
        .collect(),
      &empty_overviews,
      true,
    )
    .unwrap();
    assert!(
      revoked.root.children.is_empty(),
      "last-public-document revocation removes its ancestors"
    );
    assert!(
      revoked.folders.is_empty(),
      "private names are absent from the result, not merely hidden by an adapter"
    );

    organizer.delete_folder(workspace_id, "intro-only").await.unwrap();
    organizer.delete_folder(workspace_id, "empty").await.unwrap();
    let mut retained = OrganizerDocument::decode(port.payload.lock().unwrap().clone()).unwrap();
    let root = retained.doc.get_or_insert_map("ancestor");
    let update = retained.mutate(|txn| {
      root.insert(txn, "type", "workspace-root");
    });
    let retained_snapshot = OrganizerSnapshot::from_update(workspace_id, &update).unwrap();
    let overview =
      compose_workspace_overview(&retained_snapshot, &settings, Vec::new(), &empty_overviews, false).unwrap();
    assert!(
      overview
        .page(&retained_snapshot, Some("ancestor"))
        .unwrap()
        .folder
        .is_none()
    );
    assert!(
      !overview
        .folders
        .iter()
        .any(|page| page.folder.as_ref().is_some_and(|folder| folder.id == "ancestor"))
    );
  }

  type RawOrganizerRow<'a> = (&'a str, Option<&'a str>, &'a str, &'a str, &'a str, Option<&'a str>);

  fn build_raw_organizer_update(rows: &[RawOrganizerRow<'_>]) -> Vec<u8> {
    let doc = Doc::new();
    let index = doc.get_or_insert_map(FOLDER_INDEX_MAP);
    {
      let mut txn = doc.transact_mut();
      index.insert(&mut txn, DELETED_FLAG, true);
      for (id, _, _, _, _, _) in rows {
        index.insert(&mut txn, *id, true);
      }
    }
    for (id, parent_id, row_type, data, order, target_workspace_id) in rows {
      let row = doc.get_or_insert_map(*id);
      let mut txn = doc.transact_mut();
      row.insert(&mut txn, "id", *id);
      if let Some(parent_id) = parent_id {
        row.insert(&mut txn, "parentId", *parent_id);
      }
      row.insert(&mut txn, "type", *row_type);
      row.insert(&mut txn, "data", *data);
      row.insert(&mut txn, "index", *order);
      if let Some(target_workspace_id) = target_workspace_id {
        row.insert(&mut txn, "targetWorkspaceId", *target_workspace_id);
      }
    }
    doc.transact().encode_state_as_update_v1(&StateVector::default())
  }

  #[tokio::test]
  async fn tolerant_organizer_isolates_duplicates_cycles_broken_parents_and_enables_targeted_repair() {
    use crate::workspace_overview::{OverviewDocument, compose_workspace_overview_with_inconsistencies};
    use myoxus_domain::workspace_content_operation::WorkspaceContentResourceKind;
    use myoxus_domain::workspace_overview::{
      FolderOverviewSettings, OverviewRegisterPresentation, OverviewRegisterSelection, WorkspaceOverviewSettings,
    };

    let workspace_id = Uuid::new_v4();
    let port = WorkspaceMemoryPort::default();
    let service = OrganizerService::new(port.clone());

    // Reproduce the office duplicate scenario plus unrelated localized defects:
    // - "Debian Upgrade" is a completely healthy folder
    // - "Ticket-Text" has 3 active links across "Postgres Migration" and "Projekte"
    // - "SameFolderDup" has 2 duplicate links inside one folder ("Safe Folder")
    // - "BrokenChild" points to a nonexistent parent folder
    // - "CycleA" <-> "CycleB" form a folder cycle
    let raw = build_raw_organizer_update(&[
      ("debian-upgrade", None, "folder", "Debian Upgrade", "a0", None),
      ("postgres-migration", None, "folder", "Postgres Migration", "a1", None),
      ("projekte", None, "folder", "Projekte", "a2", None),
      ("safe-folder", None, "folder", "Safe Folder", "a3", None),
      ("parent-of-projekte", None, "folder", "Parent Subtree", "a4", None),
      (
        "projekte-sub",
        Some("parent-of-projekte"),
        "folder",
        "Sub Projekte",
        "a0",
        None,
      ),
      ("cycle-a", Some("cycle-b"), "folder", "Cycle A", "a5", None),
      ("cycle-b", Some("cycle-a"), "folder", "Cycle B", "a6", None),
      ("broken-folder", Some("missing-parent"), "folder", "Orphan", "a7", None),
      (
        "link-debian-doc",
        Some("debian-upgrade"),
        "doc",
        "doc-debian",
        "a0",
        None,
      ),
      (
        "HFrOuhXGb_pS5Cjyn6d1P",
        Some("postgres-migration"),
        "doc",
        "ticket-text",
        "a0",
        None,
      ),
      (
        "iUoCNDio3Dtu7mZFTyFc7",
        Some("projekte"),
        "doc",
        "ticket-text",
        "a0",
        None,
      ),
      (
        "ywrQRcNe88WllTJwMC0jB",
        Some("projekte"),
        "doc",
        "ticket-text",
        "a1",
        None,
      ),
      ("safe-dup-1", Some("safe-folder"), "doc", "doc-safe", "a0", None),
      ("safe-dup-2", Some("safe-folder"), "doc", "doc-safe", "a1", None),
      ("sub-dup-1", Some("projekte-sub"), "doc", "doc-sub", "a0", None),
      ("sub-dup-2", Some("projekte-sub"), "doc", "doc-sub", "a1", None),
    ]);
    port.payloads.lock().unwrap().insert(workspace_id, raw.clone());

    // Strict snapshot (used by Git-Sync) MUST fail closed with diagnostic details
    // on duplicate links alone as well as on combined structural defects.
    let dup_only = build_raw_organizer_update(&[
      ("postgres-migration", None, "folder", "Postgres Migration", "a1", None),
      ("projekte", None, "folder", "Projekte", "a2", None),
      (
        "HFrOuhXGb_pS5Cjyn6d1P",
        Some("postgres-migration"),
        "doc",
        "ticket-text",
        "a0",
        None,
      ),
      (
        "iUoCNDio3Dtu7mZFTyFc7",
        Some("projekte"),
        "doc",
        "ticket-text",
        "a0",
        None,
      ),
      (
        "ywrQRcNe88WllTJwMC0jB",
        Some("projekte"),
        "doc",
        "ticket-text",
        "a1",
        None,
      ),
    ]);
    port.payloads.lock().unwrap().insert(workspace_id, dup_only);
    let dup_err = service.snapshot(workspace_id).await.unwrap_err();
    match &dup_err {
      OrganizerError::DuplicateResource {
        workspace_id: err_ws,
        entry_ids,
        ..
      } => {
        assert_eq!(*err_ws, workspace_id);
        assert_eq!(entry_ids.len(), 3);
      }
      other => panic!("expected DuplicateResource, got {other:?}"),
    }
    assert!(
      dup_err
        .diagnostic_summary(workspace_id)
        .contains(&workspace_id.to_string())
    );
    assert!(
      dup_err
        .diagnostic_summary(workspace_id)
        .contains("HFrOuhXGb_pS5Cjyn6d1P")
    );

    port.payloads.lock().unwrap().insert(workspace_id, raw.clone());
    let strict_err = service.snapshot(workspace_id).await.unwrap_err();
    assert!(matches!(strict_err, OrganizerError::BrokenParent(ref id) if id == "missing-parent"));
    assert!(
      strict_err
        .diagnostic_summary(workspace_id)
        .contains(&workspace_id.to_string())
    );

    // Tolerant snapshot keeps healthy folders usable and records every defect kind.
    let tolerant = service
      .snapshot_tolerant(workspace_id)
      .await
      .expect("tolerant snapshot");
    assert!(
      tolerant
        .inconsistencies
        .iter()
        .any(|issue| issue.kind == OrganizerInconsistencyKind::DuplicateResourceLink
          && issue.target_id.as_deref() == Some("ticket-text")
          && issue.entry_ids
            == vec![
              "HFrOuhXGb_pS5Cjyn6d1P".to_string(),
              "iUoCNDio3Dtu7mZFTyFc7".to_string(),
              "ywrQRcNe88WllTJwMC0jB".to_string(),
            ]),
      "cross-folder duplicate must preserve all 3 entry IDs: {:?}",
      tolerant.inconsistencies
    );
    assert!(
      tolerant
        .inconsistencies
        .iter()
        .any(|issue| issue.kind == OrganizerInconsistencyKind::Cycle),
      "cycle must be reported"
    );
    assert!(
      tolerant
        .inconsistencies
        .iter()
        .any(|issue| issue.kind == OrganizerInconsistencyKind::BrokenParent),
      "broken parent must be reported"
    );

    let now = chrono::Utc::now();
    let make_doc = |key: &str| OverviewDocument {
      reference: WorkspaceContentResourceRef::new(workspace_id, WorkspaceContentResourceKind::Document, key).unwrap(),
      doc_id: Uuid::new_v4(),
      title: key.to_string(),
      updated_at: now,
      public_mode: None,
      is_page: true,
      can_edit: true,
      register: None,
    };
    let mut settings = WorkspaceOverviewSettings::default();
    settings.folders.insert(
      "parent-of-projekte".into(),
      FolderOverviewSettings {
        register_presentation: Some(OverviewRegisterPresentation {
          selection: OverviewRegisterSelection {
            subtree: true,
            ..Default::default()
          },
          ..Default::default()
        }),
      },
    );
    let overview = compose_workspace_overview_with_inconsistencies(
      &tolerant.snapshot,
      &settings,
      vec![
        make_doc("doc-debian"),
        make_doc("ticket-text"),
        make_doc("doc-safe"),
        make_doc("doc-sub"),
      ],
      &BTreeMap::new(),
      false,
      &tolerant.inconsistencies,
    )
    .expect("tolerant overview composition");

    // Unrelated healthy folder "Debian Upgrade" is usable and NOT incomplete.
    let debian_page = overview
      .page(&tolerant.snapshot, Some("debian-upgrade"))
      .expect("Debian Upgrade page");
    assert!(
      !debian_page.incomplete,
      "healthy unrelated folder must not be marked incomplete"
    );
    assert_eq!(debian_page.documents.len(), 1);
    assert_eq!(debian_page.documents[0].title, "doc-debian");

    // Affected folders, subtree parent, and workspace root are marked incomplete.
    assert!(overview.root.incomplete);
    let projekte_page = overview
      .page(&tolerant.snapshot, Some("projekte"))
      .expect("Projekte page");
    assert!(projekte_page.incomplete);
    assert!(
      projekte_page.documents.is_empty(),
      "conflicting cross-folder duplicate must be quarantined instead of guessing a folder"
    );
    let pg_page = overview
      .page(&tolerant.snapshot, Some("postgres-migration"))
      .expect("Postgres Migration page");
    assert!(pg_page.incomplete);
    assert!(pg_page.documents.is_empty());
    let safe_page = overview
      .page(&tolerant.snapshot, Some("safe-folder"))
      .expect("Safe Folder page");
    assert!(safe_page.incomplete);
    assert_eq!(
      safe_page.documents.len(),
      1,
      "same-folder duplicate retains one display entry"
    );
    let subtree_parent = overview
      .page(&tolerant.snapshot, Some("parent-of-projekte"))
      .expect("Parent Subtree page");
    assert!(
      subtree_parent.incomplete,
      "subtree parent must reflect descendant inconsistency"
    );

    // delete_link() must work on an Organizer that still contains duplicates.
    service
      .delete_link(workspace_id, "ywrQRcNe88WllTJwMC0jB")
      .await
      .expect("delete_link must not fail pre-deletion on global duplicates");

    // Planning duplicate repair classifies same-folder as AutoResolvable and
    // cross-folder as ManualDecisionRequired; applying without selection refuses to guess.
    let plan = service
      .plan_duplicate_repair(workspace_id, &OrganizerDuplicateRepairSelection::default())
      .await
      .expect("plan duplicate repair");
    assert_eq!(plan.unresolved_conflict_count(), 1);
    assert!(matches!(
      service
        .apply_duplicate_repair_at_revision(
          workspace_id,
          &plan.revision,
          &OrganizerDuplicateRepairSelection::default(),
        )
        .await,
      Err(OrganizerError::RepairConflict { ref entry_ids, .. })
        if entry_ids.contains(&"HFrOuhXGb_pS5Cjyn6d1P".to_string())
    ));

    // Stale revision fails closed without writing.
    assert!(matches!(
      service
        .apply_duplicate_repair_at_revision(
          workspace_id,
          "stale-revision-token",
          &OrganizerDuplicateRepairSelection {
            safe_only: true,
            ..Default::default()
          }
        )
        .await,
      Err(OrganizerError::StaleRevision { .. })
    ));

    // safe_only cleans same-folder duplicates while leaving conflicting cross-folder untouched.
    let (safe_plan, safe_seq) = service
      .apply_duplicate_repair_at_revision(
        workspace_id,
        &plan.revision,
        &OrganizerDuplicateRepairSelection {
          safe_only: true,
          ..Default::default()
        },
      )
      .await
      .expect("safe_only repair");
    assert!(safe_seq.is_some());
    assert_eq!(safe_plan.removed_entry_ids.len(), 2);
    assert_eq!(safe_plan.unresolved_conflict_count(), 1);

    // Explicit keep_entries resolves the remaining cross-folder conflict cleanly.
    let next_plan = service
      .plan_duplicate_repair(workspace_id, &OrganizerDuplicateRepairSelection::default())
      .await
      .expect("re-plan remaining conflict");
    let (resolved_plan, resolved_seq) = service
      .apply_duplicate_repair_at_revision(
        workspace_id,
        &next_plan.revision,
        &OrganizerDuplicateRepairSelection {
          keep_entries: ["HFrOuhXGb_pS5Cjyn6d1P".to_string()].into_iter().collect(),
          ..Default::default()
        },
      )
      .await
      .expect("explicit conflict resolution");
    assert!(resolved_seq.is_some());
    assert_eq!(
      resolved_plan.removed_entry_ids,
      vec!["iUoCNDio3Dtu7mZFTyFc7".to_string()]
    );
    assert_eq!(
      resolved_plan.kept_entry_ids(),
      vec!["HFrOuhXGb_pS5Cjyn6d1P".to_string()]
    );

    // detect_introduced_duplicate_links blocks new same-folder and cross-folder
    // duplicates while tolerating untouched pre-existing duplicates.
    let clean_base = build_raw_organizer_update(&[
      ("f1", None, "folder", "F1", "a0", None),
      ("f2", None, "folder", "F2", "a1", None),
      ("e1", Some("f1"), "doc", "doc-1", "a0", None),
    ]);
    let same_folder_dup = build_raw_organizer_update(&[
      ("f1", None, "folder", "F1", "a0", None),
      ("f2", None, "folder", "F2", "a1", None),
      ("e1", Some("f1"), "doc", "doc-1", "a0", None),
      ("e2", Some("f1"), "doc", "doc-1", "a1", None),
    ]);
    let cross_folder_dup = build_raw_organizer_update(&[
      ("f1", None, "folder", "F1", "a0", None),
      ("f2", None, "folder", "F2", "a1", None),
      ("e1", Some("f1"), "doc", "doc-1", "a0", None),
      ("e2", Some("f2"), "doc", "doc-1", "a0", None),
    ]);
    assert!(
      detect_introduced_duplicate_links(workspace_id, &clean_base, &same_folder_dup)
        .unwrap()
        .is_some()
    );
    assert!(
      detect_introduced_duplicate_links(workspace_id, &clean_base, &cross_folder_dup)
        .unwrap()
        .is_some()
    );
    assert!(
      detect_introduced_duplicate_links(workspace_id, &cross_folder_dup, &cross_folder_dup)
        .unwrap()
        .is_none(),
      "pre-existing unchanged duplicate must not block unrelated edits"
    );
  }

  #[tokio::test]
  async fn unindexed_rows_cycle_descendants_and_ingress_diagnostics_stay_consistent() {
    let workspace_id = Uuid::new_v4();
    let foreign_workspace_id = Uuid::new_v4();

    // 1. Unindexed duplicate row (created without touching myoxus$mcp_folder_index)
    // must be detected by CRDT ingress, strict snapshot, tolerant snapshot, and repair.
    let base = build_raw_organizer_update(&[
      ("f1", None, "folder", "Projekte", "a0", None),
      ("f2", None, "folder", "Postgres Migration", "a1", None),
      ("e1", Some("f1"), "doc", "ticket-text", "a0", None),
    ]);
    let rogue = Doc::new();
    rogue
      .transact_mut()
      .apply_update(Update::decode_v1(&base).unwrap())
      .unwrap();
    let unindexed = rogue.get_or_insert_map("e-unindexed");
    let aux_meta = rogue.get_or_insert_map("fixture$collaboration");
    {
      let mut txn = rogue.transact_mut();
      unindexed.insert(&mut txn, "id", "e-unindexed");
      unindexed.insert(&mut txn, "parentId", "f2");
      unindexed.insert(&mut txn, "type", "doc");
      unindexed.insert(&mut txn, "data", "ticket-text");
      unindexed.insert(&mut txn, "index", "a0");
      aux_meta.insert(&mut txn, "revision", "v1");
    }
    let with_unindexed_dup = rogue.transact().encode_state_as_update_v1(&StateVector::default());

    let introduced = detect_introduced_duplicate_links(workspace_id, &base, &with_unindexed_dup)
      .unwrap()
      .expect("unindexed duplicate row must not bypass CRDT ingress check");
    assert_eq!(introduced.entry_ids, vec!["e-unindexed".to_string(), "e1".to_string()]);

    let port = WorkspaceMemoryPort::default();
    port
      .payloads
      .lock()
      .unwrap()
      .insert(workspace_id, with_unindexed_dup.clone());
    let service = OrganizerService::new(port.clone());

    let strict_err = service.snapshot(workspace_id).await.unwrap_err();
    assert!(matches!(strict_err, OrganizerError::DuplicateResource { .. }));
    assert!(strict_err.to_string().contains("link_type=doc"));
    assert!(strict_err.to_string().contains("target_id=ticket-text"));
    assert!(strict_err.diagnostic_summary(workspace_id).contains("link_type=doc"));
    assert!(
      strict_err
        .diagnostic_summary(workspace_id)
        .contains("target_id=ticket-text")
    );
    assert!(strict_err.diagnostic_summary(workspace_id).contains("e-unindexed"));

    let plan = service
      .plan_duplicate_repair(workspace_id, &OrganizerDuplicateRepairSelection::default())
      .await
      .expect("repair plan sees unindexed duplicates");
    assert_eq!(plan.groups.len(), 1);
    assert_eq!(plan.groups[0].entries.len(), 2);

    service
      .delete_link(workspace_id, "e-unindexed")
      .await
      .expect("delete_link tombstones unindexed duplicate");
    assert!(service.snapshot(workspace_id).await.is_ok());

    // 2. Folder sorting alphabetically before a cycle must still record BrokenParent.
    let cycle_with_earlier_descendant = build_raw_organizer_update(&[
      ("aaa-child", Some("bbb-cycle"), "folder", "Child", "a0", None),
      ("bbb-cycle", Some("ccc-cycle"), "folder", "B", "a1", None),
      ("ccc-cycle", Some("bbb-cycle"), "folder", "C", "a2", None),
      ("healthy", None, "folder", "Debian Upgrade", "a3", None),
    ]);
    port
      .payloads
      .lock()
      .unwrap()
      .insert(workspace_id, cycle_with_earlier_descendant);
    let tolerant = service
      .snapshot_tolerant(workspace_id)
      .await
      .expect("tolerant snapshot with earlier cycle child");
    assert!(tolerant.snapshot.folder("healthy").is_some());
    assert!(tolerant.inconsistencies.iter().any(|issue| {
      issue.kind == OrganizerInconsistencyKind::Cycle
        && issue.entry_ids == vec!["bbb-cycle".to_string(), "ccc-cycle".to_string()]
    }));
    assert!(tolerant.inconsistencies.iter().any(|issue| {
      issue.kind == OrganizerInconsistencyKind::BrokenParent && issue.entry_ids == vec!["aaa-child".to_string()]
    }));

    // 3. Ingress duplicate parser preserves target_id even when it contains spaces.
    let msg = IntroducedOrganizerDuplicate {
      workspace_id,
      link_type: OrganizerLinkType::Doc,
      target_workspace_id: foreign_workspace_id,
      target_id: "legacy doc key".to_string(),
      entry_ids: vec!["entry-a".to_string(), "entry-b".to_string()],
      parent_ids: vec![Some("f1".to_string()), Some("f2".to_string())],
    }
    .error_message();
    let parsed = parse_duplicate_ingress_error(Uuid::nil(), &msg).expect("parse ingress message");
    assert_eq!(
      parsed,
      OrganizerError::duplicate_resource(
        workspace_id,
        Some(OrganizerLinkType::Doc),
        Some(foreign_workspace_id),
        Some("legacy doc key".to_string()),
        vec!["entry-a".to_string(), "entry-b".to_string()],
      )
    );
  }

  #[test]
  fn project_git_sync_organizer_plan_is_deterministic_idempotent_and_concurrent_safe() {
    use crate::git_sync::hierarchy::{
      PreparedOrganizerDocLinkMutation, PreparedOrganizerFolderCreate, PreparedOrganizerFolderDelete,
      PreparedOrganizerPlan,
    };

    let workspace_id = Uuid::new_v4();
    let doc_a = Uuid::new_v4();
    let doc_b = Uuid::new_v4();

    // 1. Create nested folders + link from empty payload.
    let plan1 = PreparedOrganizerPlan {
      expected_organizer_revision: canonical_yjs_revision(&[]).expect("empty rev"),
      folder_creates: vec![
        PreparedOrganizerFolderCreate {
          folder_id: "f-team".into(),
          parent_folder_id: None,
          name: "Team".into(),
          repo_dir: "Team".into(),
        },
        PreparedOrganizerFolderCreate {
          folder_id: "f-sub".into(),
          parent_folder_id: Some("f-team".into()),
          name: "Sub".into(),
          repo_dir: "Team/Sub".into(),
        },
      ],
      doc_link_mutations: vec![PreparedOrganizerDocLinkMutation::Create {
        entry_id: "e-doc-a".into(),
        doc_id: doc_a,
        external_id: doc_a.to_string(),
        parent_folder_id: "f-sub".into(),
      }],
      folder_deletes: vec![],
      folder_repo_dirs: BTreeMap::new(),
      folders_synced: 2,
    };
    let delta1 = project_git_sync_organizer_plan(&[], workspace_id, &plan1).expect("delta1");
    assert!(!delta1.update.is_empty());
    assert_eq!(delta1.folders_synced, 2);

    // Replaying delta1 into a fresh Doc must yield the exact same snapshot & revision.
    let replayed1 = OrganizerDocument::decode(delta1.update.clone())
      .expect("decode delta1")
      .snapshot(workspace_id)
      .expect("snapshot1");
    assert_eq!(replayed1, delta1.snapshot);

    // Calling project_git_sync_organizer_plan again on the same payload yields byte-identical update.
    let delta1_repeat = project_git_sync_organizer_plan(&[], workspace_id, &plan1).expect("repeat");
    assert_eq!(delta1_repeat.update, delta1.update);
    assert_eq!(delta1_repeat.snapshot.revision, delta1.snapshot.revision);

    // Re-applying plan1 onto already-committed state is an idempotent no-op.
    let noop = project_git_sync_organizer_plan(&delta1.update, workspace_id, &plan1).expect("noop");
    assert!(noop.update.is_empty());
    assert_eq!(noop.folders_synced, 0);

    // 2. Move doc_a to a new Archive folder and prune empty f-sub; verify replay matches.
    let plan2 = PreparedOrganizerPlan {
      expected_organizer_revision: delta1.snapshot.revision.clone(),
      folder_creates: vec![PreparedOrganizerFolderCreate {
        folder_id: "f-archive".into(),
        parent_folder_id: None,
        name: "Archive".into(),
        repo_dir: "Archive".into(),
      }],
      doc_link_mutations: vec![PreparedOrganizerDocLinkMutation::Move {
        existing_entry_id: "e-doc-a".into(),
        doc_id: doc_a,
        external_id: doc_a.to_string(),
        target_parent_folder_id: "f-archive".into(),
      }],
      folder_deletes: vec![PreparedOrganizerFolderDelete {
        folder_id: "f-sub".into(),
      }],
      folder_repo_dirs: BTreeMap::new(),
      folders_synced: 2,
    };
    let delta2 = project_git_sync_organizer_plan(&delta1.update, workspace_id, &plan2).expect("delta2");
    assert!(!delta2.update.is_empty());
    assert_eq!(delta2.folders_synced, 2);

    let merged_doc = Doc::new();
    {
      let mut txn = merged_doc.transact_mut();
      txn.apply_update(Update::decode_v1(&delta1.update).unwrap()).unwrap();
      txn.apply_update(Update::decode_v1(&delta2.update).unwrap()).unwrap();
    }
    let merged_bytes = merged_doc.transact().encode_state_as_update_v1(&StateVector::default());
    let replayed2 = OrganizerDocument::decode(merged_bytes.clone())
      .expect("decode merged2")
      .snapshot(workspace_id)
      .expect("snapshot2");
    assert_eq!(replayed2, delta2.snapshot);
    assert!(replayed2.folder("f-sub").is_none());
    assert!(replayed2.folder("f-archive").is_some());

    // 3. Concurrent browser edit inserts doc_b into f-team; a plan trying to prune
    // f-team must preserve f-team instead of clobbering the concurrent child.
    let concurrent_add = PreparedOrganizerPlan {
      expected_organizer_revision: delta2.snapshot.revision.clone(),
      folder_creates: vec![],
      doc_link_mutations: vec![PreparedOrganizerDocLinkMutation::Create {
        entry_id: "e-doc-b".into(),
        doc_id: doc_b,
        external_id: doc_b.to_string(),
        parent_folder_id: "f-team".into(),
      }],
      folder_deletes: vec![],
      folder_repo_dirs: BTreeMap::new(),
      folders_synced: 0,
    };
    let concurrent_delta =
      project_git_sync_organizer_plan(&merged_bytes, workspace_id, &concurrent_add).expect("concurrent add");
    let concurrent_doc = Doc::new();
    {
      let mut txn = concurrent_doc.transact_mut();
      txn.apply_update(Update::decode_v1(&merged_bytes).unwrap()).unwrap();
      txn
        .apply_update(Update::decode_v1(&concurrent_delta.update).unwrap())
        .unwrap();
    }
    let concurrent_bytes = concurrent_doc
      .transact()
      .encode_state_as_update_v1(&StateVector::default());

    let stale_prune = PreparedOrganizerPlan {
      expected_organizer_revision: delta2.snapshot.revision,
      folder_creates: vec![],
      doc_link_mutations: vec![],
      folder_deletes: vec![PreparedOrganizerFolderDelete {
        folder_id: "f-team".into(),
      }],
      folder_repo_dirs: BTreeMap::new(),
      folders_synced: 1,
    };
    let preserved = project_git_sync_organizer_plan(&concurrent_bytes, workspace_id, &stale_prune)
      .expect("must skip prune when folder concurrently gained a child");
    assert!(preserved.update.is_empty());
    assert!(preserved.snapshot.folder("f-team").is_some());
  }
}
