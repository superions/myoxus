// SPDX-License-Identifier: AGPL-3.0-or-later

//! Package preparation is expensive. Only sealed, verified output and
//! revision references may enter the short document write transaction.
use super::{Block, WORKERS, WorkbookEdit, WorkbookError, WorkbookSelection, WorkbookService, adapter, run_worker};
use crate::{
  auth::{AuthError, AuthResult},
  permission::{AccessController, DocResource},
};
use bytes::Bytes;
use myoxus_domain::{
  permission::DocAction,
  workbook::{CalculationState, SheetIdentity},
};
use sha2::{Digest, Sha256};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone, serde::Serialize)]
pub enum StructureCommand {
  Lines(myoxus_domain::workbook::LineEdit),
  Sheet(SheetCommand),
}

/// All positions refer to identities in the pinned input revision.
/// Move takes the destination's original position in the tab strip.
#[derive(Debug, Clone, serde::Serialize)]
pub enum SheetCommand {
  Add { after: Uuid, name: String },
  Rename { sheet_id: Uuid, name: String },
  Move { sheet_id: Uuid, to: Uuid },
  Delete { sheet_id: Uuid },
}

#[derive(Debug, Default, PartialEq)]
pub struct StructureImpact {
  pub confirmation: String,
  pub sheets: Vec<String>,
  /// First affected references in workbook order. Counts always cover the entire revision.
  pub references: Vec<String>,
  pub formulas: usize,
  pub affected_results: usize,
  pub names: usize,
  pub broken: usize,
  pub deleted_cells: usize,
  pub deleted_anchors: usize,
}

#[derive(serde::Serialize)]
pub enum WorkbookMutation {
  Structure {
    change: StructureCommand,
    confirmation: Option<String>,
  },
  Format {
    target: myoxus_domain::workbook::CellRange,
    change: super::StyleChange,
  },
  Resize {
    sheet_id: Uuid,
    axis: myoxus_domain::workbook::LineAxis,
    at: u32,
    pixels: u32,
  },
  Freeze {
    sheet_id: Uuid,
    rows: u32,
    columns: u32,
  },
  Merge {
    target: myoxus_domain::workbook::CellRange,
    mode: super::MergeMode,
  },
  PaintFormat {
    source: myoxus_domain::workbook::CellRange,
    target: myoxus_domain::workbook::CellRange,
  },
  Sort {
    target: myoxus_domain::workbook::CellRange,
    keys: Vec<super::SortKey>,
    has_header: Option<bool>,
    match_case: bool,
    auto_expand: bool,
  },
  AutoFilter(super::AutoFilterCommand),
  ConditionalFormat(super::ConditionalFormatCommand),
  Replace(super::ReplaceCommand),
  Edit(WorkbookEdit),
  Recalculate,
  Undo,
  Redo,
}

pub struct WorkbookRequest {
  pub operation_id: Uuid,
  pub base_revision: Uuid,
  pub command: WorkbookMutation,
  pub accept_excel_calculation: bool,
}

pub struct WorkbookOperation {
  pub id: Uuid,
  pub base_revision: Uuid,
  pub digest: [u8; 32],
}

#[derive(Debug)]
pub struct WorkbookCommit {
  /// Identity produced by this operation. A replay may refer to a superseded head.
  pub revision_id: Uuid,
  pub changed: bool,
  pub replayed: bool,
}

#[derive(Debug)]
pub enum WorkbookOutcome {
  Committed(WorkbookCommit),
  ConfirmExcel(usize),
  ConfirmStructure(StructureImpact),
  Blocked(Block),
}

pub struct VerifiedRevision {
  pub(super) package: Bytes,
  pub sheets: Vec<SheetIdentity>,
  pub calculation: CalculationState,
}
impl VerifiedRevision {
  pub fn package(&self) -> &[u8] {
    &self.package
  }
}

pub enum Publication {
  Replace(VerifiedRevision),
  Unchanged,
  Undo,
  Redo,
}

pub struct WorkbookWrite {
  pub inline: Option<super::InlineScope>,
  pub target: Option<myoxus_domain::workbook::CellRange>,
  pub anchor_epoch: Option<i64>,
  pub operation: WorkbookOperation,
  pub publication: Publication,
}

fn invalid(code: &str) -> AuthError {
  AuthError::InvalidInput(code.into())
}

impl WorkbookService<'_> {
  #[tracing::instrument(skip_all)]
  pub async fn execute(&self, source: &DocResource, request: WorkbookRequest) -> AuthResult<WorkbookOutcome> {
    self.execute_scoped(source, request, None).await
  }

  pub(super) async fn execute_scoped(
    &self,
    source: &DocResource,
    request: WorkbookRequest,
    inline: Option<super::InlineScope>,
  ) -> AuthResult<WorkbookOutcome> {
    self.permission.assert(source, DocAction::Update).await?;
    if request.operation_id.is_nil() || request.base_revision.is_nil() {
      return Err(invalid("MIX_WORKBOOK_INVALID_COMMAND"));
    }
    let mut digest = Sha256::new();
    digest.update(request.base_revision.as_bytes());
    digest.update([u8::from(request.accept_excel_calculation)]);
    digest.update(serde_json::to_vec(&request.command).map_err(|_| invalid("MIX_WORKBOOK_INVALID_COMMAND"))?);
    if let Some(scope) = &inline {
      digest.update(scope.page_id.as_bytes());
      digest.update(serde_json::to_vec(&scope.link).map_err(|_| invalid("MIX_WORKBOOK_INVALID_COMMAND"))?);
    }
    let target = match &request.command {
      WorkbookMutation::Edit(edit) => Some(edit.target),
      WorkbookMutation::Format { target, .. }
      | WorkbookMutation::Merge { target, .. }
      | WorkbookMutation::PaintFormat { target, .. } => Some(*target),
      _ => None,
    };
    let mut anchor_epoch = None;
    let operation = WorkbookOperation {
      id: request.operation_id,
      base_revision: request.base_revision,
      digest: digest.finalize().into(),
    };
    let store = &self.documents.write.store;
    if let Some(replay) = store.workbook_command_receipt(source, &operation).await? {
      return Ok(WorkbookOutcome::Committed(replay));
    }
    let publication = match request.command {
      WorkbookMutation::Undo => Publication::Undo,
      WorkbookMutation::Redo => Publication::Redo,
      command => {
        let current = self
          .documents
          .load
          .workbook_revision(source.workspace_id, source.doc_id, WorkbookSelection::Current)
          .await?;
        if current.head_id != operation.base_revision {
          // A concurrent retry may have won between receipt lookup and package read.
          if let Some(replay) = store.workbook_command_receipt(source, &operation).await? {
            return Ok(WorkbookOutcome::Committed(replay));
          }
          return Err(invalid("MIX_WORKBOOK_HEAD_CHANGED"));
        }
        anchor_epoch = Some(current.anchor_epoch);
        if current.signed {
          return Err(invalid("MIX_WORKBOOK_SIGNED_READ_ONLY"));
        }
        let prepared = run_worker(&WORKERS, Duration::from_secs(12), move || {
          Ok(adapter::prepare_revision(current, command))
        })
        .await
        .map_err(processing)?;
        self.permission.assert(source, DocAction::Update).await?;
        if let Some(scope) = &inline {
          self
            .permission
            .assert(
              &DocResource {
                doc_id: scope.page_id,
                ..*source
              },
              DocAction::Update,
            )
            .await?;
          self
            .documents
            .store()
            .calc_binding(source, scope.page_id, scope.sequence, &scope.link)
            .await?;
        }
        match prepared? {
          adapter::Preparation::Blocked(reason) => return Ok(WorkbookOutcome::Blocked(reason)),
          adapter::Preparation::Confirm(impact) => return Ok(WorkbookOutcome::ConfirmStructure(impact)),
          adapter::Preparation::Unchanged => Publication::Unchanged,
          adapter::Preparation::Verified(candidate, count) => {
            if count > 0 && !request.accept_excel_calculation {
              return Ok(WorkbookOutcome::ConfirmExcel(count));
            }
            Publication::Replace(candidate)
          }
        }
      }
    };
    let commit = store
      .commit_workbook(
        source,
        WorkbookWrite {
          operation,
          publication,
          inline,
          target,
          anchor_epoch,
        },
      )
      .await?;
    if commit.changed && !commit.replayed {
      if let Some(cache) = &self.documents.write.doc_cache {
        cache.invalidate_snapshot(source.workspace_id, source.doc_id).await;
        cache.invalidate_metadata(source.doc_id).await;
        cache.invalidate_timestamps(source.workspace_id).await;
      }
      self
        .documents
        .compaction
        .schedule_maybe_compact(source.workspace_id, source.doc_id);
    }
    Ok(WorkbookOutcome::Committed(commit))
  }
}

pub(super) fn processing(error: WorkbookError) -> AuthError {
  invalid(match error {
    WorkbookError::Busy => "MIX_WORKBOOK_BUSY",
    WorkbookError::TimedOut => "MIX_WORKBOOK_TIMEOUT",
    WorkbookError::LimitExceeded => "MIX_WORKBOOK_EDIT_LIMIT",
    WorkbookError::SignedReadOnly => "MIX_WORKBOOK_SIGNED_READ_ONLY",
    _ => "MIX_WORKBOOK_UNSAFE_EDIT",
  })
}
