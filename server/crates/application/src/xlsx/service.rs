// SPDX-License-Identifier: AGPL-3.0-or-later

use bytes::Bytes;
use myoxus_domain::{
  permission::{DocAction, WorkspaceAction},
  workbook::{CalculationState, SheetIdentity},
};
use uuid::Uuid;

use crate::{
  auth::{AuthError, AuthResult},
  doc::{
    DocService, PageLifecycleCommit,
    history::{HistoryCaptureError, HistoryRestoreCommit},
  },
  permission::{AccessController, DocResource, PermissionService, WorkspaceResource},
};

#[derive(Debug, Clone, Copy)]
pub enum WorkbookSelection {
  Current,
  Original,
  History(i64),
  /// Pin one exact immutable revision (used for historical Page Calc Tables and
  /// authorized static outputs; never falls back to head_revision_id).
  Revision(Uuid),
}

/// An immutable package and its metadata, selected in one database statement.
/// The sequence belongs to the live head even when reading an older package.
pub struct WorkbookRevision {
  /// A link may be allocated without modifying the source XLSX.
  pub anchor_epoch: i64,
  pub head_id: Uuid,
  pub revision_id: Uuid,
  pub sequence: i64,
  pub title: String,
  pub package: Bytes,
  pub sha256: [u8; 32],
  pub sheets: Vec<SheetIdentity>,
  pub calculation: CalculationState,
  pub signed: bool,
}

/// All workbook reads use current permissions on the owning document.
/// A sheet, historical capture or previous download grants no separate access.
pub struct WorkbookService<'a> {
  pub documents: &'a DocService,
  pub permission: &'a PermissionService,
}

impl WorkbookService<'_> {
  #[tracing::instrument(skip_all)]
  pub async fn read(
    &self,
    source: &DocResource,
    selection: WorkbookSelection,
    expected_head: Option<Uuid>,
  ) -> AuthResult<WorkbookRevision> {
    self.permission.assert(source, DocAction::Read).await?;
    let revision = self
      .documents
      .load
      .workbook_revision(source.workspace_id, source.doc_id, selection)
      .await?;
    self.permission.assert(source, DocAction::Read).await?;
    if expected_head.is_some_and(|expected| expected != revision.head_id) {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_HEAD_CHANGED".into()));
    }
    Ok(revision)
  }

  /// Duplicate is scoped to the same workspace. Cross-workspace operations
  /// require the transfer planner and cannot use this permission as a shortcut.
  #[tracing::instrument(skip_all)]
  pub async fn duplicate(
    &self,
    source: &DocResource,
    selection: WorkbookSelection,
    expected_head: Uuid,
    title: &str,
    folder_id: Option<String>,
  ) -> AuthResult<PageLifecycleCommit> {
    self.permission.assert(source, DocAction::Duplicate).await?;
    let selected = self.read(source, selection, Some(expected_head)).await?;
    let destination = WorkspaceResource {
      workspace_id: source.workspace_id,
      user_id: source.user_id,
    };
    self.permission.assert(&destination, WorkspaceAction::CreateDoc).await?;
    if folder_id.is_some() {
      self
        .permission
        .assert(&destination, WorkspaceAction::OrganizeUpdate)
        .await?;
    }
    self.permission.assert(source, DocAction::Duplicate).await?;
    self
      .documents
      .page_lifecycle
      .create_workbook_seed(
        source.workspace_id,
        Uuid::new_v4(),
        source.user_id,
        title,
        super::WorkbookSeed::duplicate(selected, folder_id),
      )
      .await
  }

  #[tracing::instrument(skip_all)]
  pub async fn restore(
    &self,
    source: &DocResource,
    history_id: i64,
    expected_head: Uuid,
  ) -> Result<HistoryRestoreCommit, HistoryCaptureError> {
    self.permission.assert(source, DocAction::Restore).await?;
    let selected = self
      .read(source, WorkbookSelection::History(history_id), Some(expected_head))
      .await?;
    self.permission.assert(source, DocAction::Restore).await?;
    self
      .documents
      .history
      .restore_workbook(source, history_id, selected.sequence)
      .await
  }
}
