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
  workbook::{CalculationState, CellRange, SheetIdentity},
};
use sha2::{Digest, Sha256};
use std::time::Duration;
use uuid::Uuid;

pub const MAX_BATCH_COMMANDS: usize = 64;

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
  /// Add a worksheet with a caller-assigned UUID so later commands in the same
  /// atomic batch can populate and format the newly created sheet immediately.
  AddSheetWithId {
    after: Uuid,
    id: Uuid,
    name: String,
  },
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

  /// Execute 1..=64 ordered workbook mutations atomically in ONE worker open,
  /// ONE incremental recalculation, ONE cold-reopen check, ONE immutable
  /// `workbook_revisions` commit, ONE `workbook_undo_revisions` slot, and ONE
  /// `myoxus:workbook` Yjs signal advance.
  #[tracing::instrument(skip_all)]
  pub async fn execute_batch(
    &self,
    source: &DocResource,
    operation_id: Uuid,
    base_revision: Uuid,
    commands: Vec<WorkbookMutation>,
    accept_excel_calculation: bool,
  ) -> AuthResult<WorkbookOutcome> {
    self
      .execute_batch_scoped(
        source,
        operation_id,
        base_revision,
        commands,
        accept_excel_calculation,
        None,
      )
      .await
  }

  /// Execute 1..=64 ordered mutations scoped to a live embedded Calc Table on a Page.
  #[tracing::instrument(skip_all)]
  #[allow(clippy::too_many_arguments)]
  pub async fn execute_batch_in_calc_table(
    &self,
    page: &DocResource,
    source: &DocResource,
    link: super::CalcLink,
    operation_id: Uuid,
    base_revision: Uuid,
    commands: Vec<WorkbookMutation>,
    accept_excel_calculation: bool,
  ) -> AuthResult<WorkbookOutcome> {
    self.permission.assert(page, DocAction::Update).await?;
    self.permission.assert(source, DocAction::Update).await?;
    if commands.is_empty() || commands.len() > MAX_BATCH_COMMANDS {
      return Err(invalid("MIX_WORKBOOK_INVALID_COMMAND"));
    }
    let table = self.calc_table(page, link.clone()).await?;
    let sequence = table.check().await?;
    let (binding, _) = table.info().await?;
    let area = binding.selection.area;
    let contains = |r: CellRange| -> AuthResult<()> {
      area
        .contains(r)
        .then_some(())
        .ok_or_else(|| invalid("MIX_WORKBOOK_INVALID_RANGE"))
    };
    for command in &commands {
      match command {
        WorkbookMutation::Edit(edit) => {
          contains(edit.target)?;
          if let super::CellCommand::Fill { source: fill_src } = edit.command {
            contains(fill_src)?;
          }
        }
        WorkbookMutation::Format { target, .. } => contains(*target)?,
        WorkbookMutation::PaintFormat { source: src, target } => {
          contains(*src)?;
          contains(*target)?;
        }
        WorkbookMutation::Merge { target, .. } => contains(*target)?,
        WorkbookMutation::Sort {
          target, auto_expand, ..
        } => {
          if *auto_expand {
            return Err(invalid("MIX_WORKBOOK_INVALID_RANGE"));
          }
          contains(*target)?;
        }
        WorkbookMutation::Undo | WorkbookMutation::Redo if commands.len() == 1 => {}
        _ => return Err(invalid("MIX_WORKBOOK_INVALID_RANGE")),
      }
    }
    let inline = super::InlineScope {
      page_id: page.doc_id,
      sequence,
      link,
      area,
    };
    self
      .execute_batch_scoped(
        source,
        operation_id,
        base_revision,
        commands,
        accept_excel_calculation,
        Some(inline),
      )
      .await
  }

  pub(super) async fn execute_batch_scoped(
    &self,
    source: &DocResource,
    operation_id: Uuid,
    base_revision: Uuid,
    mut commands: Vec<WorkbookMutation>,
    accept_excel_calculation: bool,
    inline: Option<super::InlineScope>,
  ) -> AuthResult<WorkbookOutcome> {
    if commands.is_empty() || commands.len() > MAX_BATCH_COMMANDS {
      return Err(invalid("MIX_WORKBOOK_INVALID_COMMAND"));
    }
    if commands.len() == 1 {
      let command = commands.remove(0);
      return self
        .execute_scoped(
          source,
          WorkbookRequest {
            operation_id,
            base_revision,
            command,
            accept_excel_calculation,
          },
          inline,
        )
        .await;
    }
    self.permission.assert(source, DocAction::Update).await?;
    if operation_id.is_nil() || base_revision.is_nil() {
      return Err(invalid("MIX_WORKBOOK_INVALID_COMMAND"));
    }
    if commands
      .iter()
      .any(|cmd| matches!(cmd, WorkbookMutation::Undo | WorkbookMutation::Redo))
    {
      return Err(invalid("MIX_WORKBOOK_INVALID_COMMAND"));
    }
    let mut digest = Sha256::new();
    digest.update(b"batch:v1");
    digest.update(base_revision.as_bytes());
    digest.update([u8::from(accept_excel_calculation)]);
    digest.update(serde_json::to_vec(&commands).map_err(|_| invalid("MIX_WORKBOOK_INVALID_COMMAND"))?);
    if let Some(scope) = &inline {
      digest.update(scope.page_id.as_bytes());
      digest.update(serde_json::to_vec(&scope.link).map_err(|_| invalid("MIX_WORKBOOK_INVALID_COMMAND"))?);
    }
    let target = batch_cell_target(&commands);
    let operation = WorkbookOperation {
      id: operation_id,
      base_revision,
      digest: digest.finalize().into(),
    };
    let store = &self.documents.write.store;
    if let Some(replay) = store.workbook_command_receipt(source, &operation).await? {
      return Ok(WorkbookOutcome::Committed(replay));
    }
    let current = self
      .documents
      .load
      .workbook_revision(source.workspace_id, source.doc_id, WorkbookSelection::Current)
      .await?;
    if current.head_id != operation.base_revision {
      if let Some(replay) = store.workbook_command_receipt(source, &operation).await? {
        return Ok(WorkbookOutcome::Committed(replay));
      }
      return Err(invalid("MIX_WORKBOOK_HEAD_CHANGED"));
    }
    let anchor_epoch = Some(current.anchor_epoch);
    if current.signed {
      return Err(invalid("MIX_WORKBOOK_SIGNED_READ_ONLY"));
    }
    let prepared = run_worker(&WORKERS, Duration::from_secs(12), move || {
      Ok(adapter::prepare_batch(current, commands))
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
    let publication = match prepared? {
      adapter::Preparation::Blocked(reason) => return Ok(WorkbookOutcome::Blocked(reason)),
      adapter::Preparation::Confirm(impact) => return Ok(WorkbookOutcome::ConfirmStructure(impact)),
      adapter::Preparation::Unchanged => Publication::Unchanged,
      adapter::Preparation::Verified(candidate, count) => {
        if count > 0 && !accept_excel_calculation {
          return Ok(WorkbookOutcome::ConfirmExcel(count));
        }
        Publication::Replace(candidate)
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

/// Compute the bounding single-sheet `CellRange` for a batch when every command
/// targets cells/styles on the same worksheet (used for inline Calc Table undo).
fn batch_cell_target(commands: &[WorkbookMutation]) -> Option<CellRange> {
  let mut acc: Option<CellRange> = None;
  for cmd in commands {
    let range = match cmd {
      WorkbookMutation::Edit(edit) => edit.target,
      WorkbookMutation::Format { target, .. }
      | WorkbookMutation::Merge { target, .. }
      | WorkbookMutation::PaintFormat { target, .. } => *target,
      _ => return None,
    };
    acc = Some(match acc {
      None => range,
      Some(prev) if prev.sheet_id == range.sheet_id => {
        let min_r = prev.row.min(range.row);
        let min_c = prev.column.min(range.column);
        let max_r = (prev.row + prev.rows).max(range.row + range.rows);
        let max_c = (prev.column + prev.columns).max(range.column + range.columns);
        CellRange {
          sheet_id: prev.sheet_id,
          row: min_r,
          column: min_c,
          rows: max_r - min_r,
          columns: max_c - min_c,
        }
      }
      Some(_) => return None,
    });
  }
  acc
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::xlsx::{
    AutoFilterCommand, BorderPreset, CellCommand, CellInput, CfHighlightOp, CfHighlightPreset,
    ConditionalFormatCommand, Language, NumberPreset, StyleChange, WorkbookEdit, WorkbookRevision, blank_workbook,
    view::CellValue,
  };
  use myoxus_domain::workbook::{LineAction, LineAxis, LineEdit};

  fn blank_revision() -> WorkbookRevision {
    let package = blank_workbook().expect("blank workbook");
    WorkbookRevision {
      anchor_epoch: 0,
      head_id: Uuid::new_v4(),
      revision_id: Uuid::new_v4(),
      sequence: 1,
      title: "Model".to_string(),
      package: Bytes::from(package),
      sha256: [0u8; 32],
      sheets: vec![SheetIdentity {
        id: Uuid::new_v4(),
        name: "Sheet1".to_string(),
        file_id: 1,
        anchors: Vec::new(),
      }],
      calculation: CalculationState::Imported,
      signed: false,
    }
  }

  #[test]
  fn prepare_batch_commits_multi_sheet_formulas_formatting_freeze_filter_and_cf_atomically() {
    let rev = blank_revision();
    let sheet1_id = rev.sheets[0].id;
    let summary_id = Uuid::new_v4();
    let lookup_id = Uuid::new_v4();

    let commands = vec![
      // Rename Sheet1 -> Revenue, add Summary and Lookup sheets in one batch.
      WorkbookMutation::Structure {
        change: StructureCommand::Sheet(SheetCommand::Rename {
          sheet_id: sheet1_id,
          name: "Revenue".to_string(),
        }),
        confirmation: None,
      },
      WorkbookMutation::AddSheetWithId {
        after: sheet1_id,
        id: summary_id,
        name: "Summary".to_string(),
      },
      WorkbookMutation::AddSheetWithId {
        after: summary_id,
        id: lookup_id,
        name: "Rates".to_string(),
      },
      // Populate lookup table on Rates!A1:B3.
      WorkbookMutation::Edit(WorkbookEdit {
        target: CellRange {
          sheet_id: lookup_id,
          row: 0,
          column: 0,
          rows: 3,
          columns: 2,
        },
        command: CellCommand::Paste {
          cells: vec![
            CellInput::Text("SKU".into()),
            CellInput::Text("Price".into()),
            CellInput::Text("PRO".into()),
            CellInput::Number(100.0),
            CellInput::Text("ENT".into()),
            CellInput::Number(250.0),
          ],
          origin: None,
        },
      }),
      // Populate Revenue!A1:D4 with XLOOKUP and SUM formulas.
      WorkbookMutation::Edit(WorkbookEdit {
        target: CellRange {
          sheet_id: sheet1_id,
          row: 0,
          column: 0,
          rows: 4,
          columns: 4,
        },
        command: CellCommand::Paste {
          cells: vec![
            CellInput::Text("SKU".into()),
            CellInput::Text("Units".into()),
            CellInput::Text("UnitPrice".into()),
            CellInput::Text("Total".into()),
            CellInput::Text("PRO".into()),
            CellInput::Number(3.0),
            CellInput::Formula("=XLOOKUP(A2,Rates!$A$2:$A$3,Rates!$B$2:$B$3)".into()),
            CellInput::Formula("=B2*C2".into()),
            CellInput::Text("ENT".into()),
            CellInput::Number(2.0),
            CellInput::Formula("=XLOOKUP(A3,Rates!$A$2:$A$3,Rates!$B$2:$B$3)".into()),
            CellInput::Formula("=B3*C3".into()),
            CellInput::Text("Grand Total".into()),
            CellInput::Formula("=SUM(B2:B3)".into()),
            CellInput::Clear,
            CellInput::Formula("=SUM(D2:D3)".into()),
          ],
          origin: None,
        },
      }),
      // Populate Summary!A1:B2 referencing Revenue!D4.
      WorkbookMutation::Edit(WorkbookEdit {
        target: CellRange {
          sheet_id: summary_id,
          row: 0,
          column: 0,
          rows: 2,
          columns: 2,
        },
        command: CellCommand::Paste {
          cells: vec![
            CellInput::Text("Metric".into()),
            CellInput::Text("Value".into()),
            CellInput::Text("Total Revenue".into()),
            CellInput::Formula("=Revenue!D4".into()),
          ],
          origin: None,
        },
      }),
      // Multi-property header formatting + number formatting + borders + resize + freeze + AutoFilter + CF.
      WorkbookMutation::Format {
        target: CellRange {
          sheet_id: sheet1_id,
          row: 0,
          column: 0,
          rows: 1,
          columns: 4,
        },
        change: StyleChange::Bold(true),
      },
      WorkbookMutation::Format {
        target: CellRange {
          sheet_id: sheet1_id,
          row: 0,
          column: 0,
          rows: 1,
          columns: 4,
        },
        change: StyleChange::Background(Some(0x1E_3A_8A)),
      },
      WorkbookMutation::Format {
        target: CellRange {
          sheet_id: sheet1_id,
          row: 1,
          column: 2,
          rows: 3,
          columns: 2,
        },
        change: StyleChange::Number(NumberPreset::Dollar),
      },
      WorkbookMutation::Format {
        target: CellRange {
          sheet_id: sheet1_id,
          row: 0,
          column: 0,
          rows: 4,
          columns: 4,
        },
        change: StyleChange::Border(BorderPreset::All),
      },
      WorkbookMutation::Resize {
        sheet_id: sheet1_id,
        axis: LineAxis::Columns,
        at: 0,
        pixels: 160,
      },
      WorkbookMutation::Freeze {
        sheet_id: sheet1_id,
        rows: 1,
        columns: 0,
      },
      WorkbookMutation::AutoFilter(AutoFilterCommand::Toggle {
        target: CellRange {
          sheet_id: sheet1_id,
          row: 0,
          column: 0,
          rows: 3,
          columns: 4,
        },
      }),
      WorkbookMutation::ConditionalFormat(ConditionalFormatCommand::Highlight {
        target: CellRange {
          sheet_id: sheet1_id,
          row: 1,
          column: 3,
          rows: 2,
          columns: 1,
        },
        op: CfHighlightOp::Greater,
        value_a: Some("400".into()),
        value_b: None,
        preset: CfHighlightPreset::Green,
      }),
    ];

    let prepared = adapter::prepare_batch(rev, commands).expect("prepare batch");
    let adapter::Preparation::Verified(verified, warnings) = prepared else {
      panic!("expected verified batch candidate");
    };
    assert_eq!(warnings, 0);
    assert_eq!(verified.sheets.len(), 3);
    assert_eq!(verified.sheets[0].name, "Revenue");
    assert_eq!(verified.sheets[1].name, "Summary");
    assert_eq!(verified.sheets[2].name, "Rates");

    // Reopen the committed package cold and verify calculated values, freeze, AutoFilter, and CF.
    let next_rev = WorkbookRevision {
      anchor_epoch: 0,
      head_id: Uuid::new_v4(),
      revision_id: Uuid::new_v4(),
      sequence: 2,
      title: "Model".to_string(),
      package: verified.package.clone(),
      sha256: [0u8; 32],
      sheets: verified.sheets.clone(),
      calculation: verified.calculation,
      signed: false,
    };
    let decoded = adapter::view::Decoded::open(next_rev).expect("open verified batch package");
    let pointer = crate::xlsx::WorkbookPointer {
      head_id: Uuid::new_v4(),
      revision_id: Uuid::new_v4(),
    };
    let info = decoded.info(pointer);
    assert_eq!(info.sheets[0].frozen_rows, 1);
    assert!(info.sheets[0].auto_filter.is_some());
    assert_eq!(info.sheets[0].conditional_format_count, 1);

    let rev_tile = decoded
      .tile(
        pointer.revision_id,
        CellRange {
          sheet_id: sheet1_id,
          row: 0,
          column: 0,
          rows: 4,
          columns: 4,
        },
        Language::En,
      )
      .expect("read Revenue tile");
    let cell_num = |r: u32, c: u32| {
      rev_tile
        .cells
        .iter()
        .find(|cell| cell.row == r && cell.column == c)
        .and_then(|cell| match cell.value {
          CellValue::Number(n) => Some(n),
          _ => None,
        })
    };
    assert_eq!(cell_num(1, 2), Some(100.0));
    assert_eq!(cell_num(1, 3), Some(300.0));
    assert_eq!(cell_num(2, 2), Some(250.0));
    assert_eq!(cell_num(2, 3), Some(500.0));
    assert_eq!(cell_num(3, 1), Some(5.0));
    assert_eq!(cell_num(3, 3), Some(800.0));

    let sum_tile = decoded
      .tile(
        pointer.revision_id,
        CellRange {
          sheet_id: summary_id,
          row: 1,
          column: 1,
          rows: 1,
          columns: 1,
        },
        Language::En,
      )
      .expect("read Summary tile");
    assert!(matches!(sum_tile.cells[0].value, CellValue::Number(n) if (n - 800.0).abs() < f64::EPSILON));
  }

  #[test]
  fn prepare_batch_rejects_undo_and_short_circuits_on_destructive_confirm() {
    let rev = blank_revision();
    let sheet_id = rev.sheets[0].id;
    let err = adapter::prepare_batch(
      rev,
      vec![
        WorkbookMutation::Edit(WorkbookEdit {
          target: CellRange {
            sheet_id,
            row: 0,
            column: 0,
            rows: 1,
            columns: 1,
          },
          command: CellCommand::Set(CellInput::Number(1.0)),
        }),
        WorkbookMutation::Undo,
      ],
    );
    assert!(err.is_err());

    // Destructive row delete without confirmation returns ConfirmStructure with zero commit.
    let rev2 = blank_revision();
    let sheet_id2 = rev2.sheets[0].id;
    let outcome = adapter::prepare_batch(
      rev2,
      vec![
        WorkbookMutation::Edit(WorkbookEdit {
          target: CellRange {
            sheet_id: sheet_id2,
            row: 0,
            column: 0,
            rows: 2,
            columns: 1,
          },
          command: CellCommand::Paste {
            cells: vec![CellInput::Number(10.0), CellInput::Number(20.0)],
            origin: None,
          },
        }),
        WorkbookMutation::Structure {
          change: StructureCommand::Lines(LineEdit {
            sheet_id: sheet_id2,
            axis: LineAxis::Rows,
            action: LineAction::Delete,
            at: 0,
            count: 1,
          }),
          confirmation: None,
        },
      ],
    )
    .expect("destructive structure needs confirmation");
    assert!(matches!(outcome, adapter::Preparation::Confirm(impact) if !impact.confirmation.is_empty()));
  }
}
