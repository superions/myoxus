// SPDX-License-Identifier: AGPL-3.0-or-later
//! One explicit operation per mutation. There is no arbitrary package,
//! calculation cache or document update input.
use super::{WorkbookHorizontal, WorkbookNumberPreset, projection_error, uuid};
use crate::graphql::utils::{require_session, resolve_doc_id};
use async_graphql::{Context, Enum, InputObject, OneofObject, Result, SimpleObject};
use myoxus_application::{
  auth::AuthError,
  permission::DocResource,
  xlsx::{
    Block, CellCommand, CellInput, Language, SheetCommand, StructureCommand, StyleChange, WorkbookEdit,
    WorkbookMutation, WorkbookOutcome, WorkbookRequest, WorkbookService,
  },
};
use myoxus_domain::workbook::{CellRange, LineAction, LineAxis, LineEdit};

#[derive(InputObject)]
pub struct WorkbookCommandInput {
  calc_table: Option<super::CalcLinkInput>,
  workspace_id: String,
  doc_id: String,
  operation_id: String,
  base_revision: String,
  command: WorkbookOperationInput,
  locale: Option<String>,
  #[graphql(default)]
  accept_excel_calculation: bool,
}

#[derive(OneofObject)]
enum WorkbookOperationInput {
  Set(WorkbookSetInput),
  Clear(WorkbookRangeInput),
  Paste(WorkbookPasteInput),
  Fill(WorkbookFillInput),
  Action(WorkbookCommandAction),
  Structure(WorkbookStructureInput),
  Resize(WorkbookResizeInput),
  Format(WorkbookFormatInput),
}

#[derive(InputObject)]
struct WorkbookFormatInput {
  target: WorkbookRangeInput,
  change: WorkbookStyleChange,
}

#[derive(OneofObject)]
enum WorkbookStyleChange {
  Number(WorkbookNumberPreset),
  Horizontal(WorkbookHorizontal),
  Bold(bool),
  Italic(bool),
  Underline(bool),
}

#[derive(Clone, Copy, PartialEq, Eq, Enum)]
enum WorkbookCommandAction {
  Recalculate,
  Undo,
  Redo,
}

#[derive(Clone, Copy, PartialEq, Eq, Enum)]
enum WorkbookAxis {
  Rows,
  Columns,
}
impl From<WorkbookAxis> for LineAxis {
  fn from(value: WorkbookAxis) -> Self {
    match value {
      WorkbookAxis::Rows => Self::Rows,
      WorkbookAxis::Columns => Self::Columns,
    }
  }
}
#[derive(InputObject)]
struct WorkbookResizeInput {
  sheet_id: String,
  axis: WorkbookAxis,
  at: u32,
  pixels: u32,
}

#[derive(InputObject)]
struct WorkbookStructureInput {
  change: WorkbookStructureChange,
  #[graphql(validator(max_length = 64))]
  confirmation: Option<String>,
}
#[derive(OneofObject)]
enum WorkbookStructureChange {
  Insert(WorkbookLinesInput),
  Delete(WorkbookLinesInput),
  AddSheet(WorkbookSheetNameInput),
  RenameSheet(WorkbookSheetNameInput),
  MoveSheet(WorkbookMoveSheetInput),
  DeleteSheet(String),
}

#[derive(InputObject)]
struct WorkbookLinesInput {
  sheet_id: String,
  axis: WorkbookAxis,
  at: u32,
  count: u32,
}
impl WorkbookLinesInput {
  fn edit(self, action: LineAction) -> Result<StructureCommand> {
    Ok(StructureCommand::Lines(LineEdit {
      sheet_id: uuid(&self.sheet_id)?,
      axis: self.axis.into(),
      at: self.at,
      count: self.count,
      action,
    }))
  }
}

#[derive(InputObject)]
struct WorkbookSheetNameInput {
  /// Add inserts after this sheet. Rename addresses the sheet itself.
  sheet_id: String,
  #[graphql(validator(max_length = 124))]
  name: String,
}

#[derive(InputObject)]
struct WorkbookMoveSheetInput {
  sheet_id: String,
  /// Sheet currently occupying the desired final position.
  to: String,
}

impl WorkbookStructureChange {
  fn change(self) -> Result<StructureCommand> {
    Ok(StructureCommand::Sheet(match self {
      Self::Insert(v) => return v.edit(LineAction::Insert),
      Self::Delete(v) => return v.edit(LineAction::Delete),
      Self::AddSheet(v) => SheetCommand::Add {
        after: uuid(&v.sheet_id)?,
        name: v.name,
      },
      Self::RenameSheet(v) => SheetCommand::Rename {
        sheet_id: uuid(&v.sheet_id)?,
        name: v.name,
      },
      Self::MoveSheet(v) => SheetCommand::Move {
        sheet_id: uuid(&v.sheet_id)?,
        to: uuid(&v.to)?,
      },
      Self::DeleteSheet(id) => SheetCommand::Delete { sheet_id: uuid(&id)? },
    }))
  }
}

#[derive(SimpleObject)]
struct WorkbookStructureImpact {
  confirmation: String,
  sheets: Vec<String>,
  references: Vec<String>,
  formulas: usize,
  affected_results: usize,
  names: usize,
  broken: usize,
  deleted_cells: usize,
  deleted_anchors: usize,
}

#[derive(InputObject)]
pub(super) struct WorkbookRangeInput {
  sheet_id: String,
  row: u32,
  column: u32,
  rows: u32,
  columns: u32,
}

impl WorkbookRangeInput {
  pub(super) fn range(self) -> Result<CellRange> {
    Ok(CellRange {
      sheet_id: uuid(&self.sheet_id)?,
      row: self.row,
      column: self.column,
      rows: self.rows,
      columns: self.columns,
    })
  }
}

#[derive(OneofObject)]
enum WorkbookCellInput {
  Entry(String),
  Text(String),
  Formula(String),
  Number(f64),
  Boolean(bool),
  Clear(bool),
}
impl WorkbookCellInput {
  fn cell(self, language: Language) -> Result<CellInput> {
    Ok(match self {
      Self::Entry(text) => language.entry(text),
      Self::Text(text) => CellInput::Text(text),
      Self::Formula(formula) => CellInput::Formula(formula),
      Self::Number(n) => CellInput::Number(n),
      Self::Boolean(b) => CellInput::Boolean(b),
      Self::Clear(true) => CellInput::Clear,
      Self::Clear(false) => {
        return Err(projection_error(AuthError::InvalidInput(
          "MIX_WORKBOOK_INVALID_COMMAND".into(),
        )));
      }
    })
  }
}
#[derive(InputObject)]
struct WorkbookSetInput {
  target: WorkbookRangeInput,
  value: WorkbookCellInput,
}
#[derive(InputObject)]
struct WorkbookPasteInput {
  target: WorkbookRangeInput,
  #[graphql(validator(max_items = 16384))]
  cells: Vec<WorkbookCellInput>,
  origin: Option<WorkbookPasteOriginInput>,
}
#[derive(InputObject)]
struct WorkbookPasteOriginInput {
  row: u32,
  column: u32,
}
#[derive(InputObject)]
struct WorkbookFillInput {
  target: WorkbookRangeInput,
  source: WorkbookRangeInput,
}

impl WorkbookOperationInput {
  fn mutation(self, language: Language) -> Result<WorkbookMutation> {
    let (target, command) = match self {
      Self::Structure(v) => {
        return Ok(WorkbookMutation::Structure {
          change: v.change.change()?,
          confirmation: v.confirmation,
        });
      }
      Self::Format(v) => {
        use WorkbookStyleChange as C;
        return Ok(WorkbookMutation::Format {
          target: v.target.range()?,
          change: match v.change {
            C::Number(n) => StyleChange::Number(n.into()),
            C::Horizontal(h) => StyleChange::Horizontal(h.into()),
            C::Bold(value) => StyleChange::Bold(value),
            C::Italic(value) => StyleChange::Italic(value),
            C::Underline(value) => StyleChange::Underline(value),
          },
        });
      }
      Self::Resize(v) => {
        return Ok(WorkbookMutation::Resize {
          sheet_id: uuid(&v.sheet_id)?,
          axis: v.axis.into(),
          at: v.at,
          pixels: v.pixels,
        });
      }
      Self::Action(action) => {
        return Ok(match action {
          WorkbookCommandAction::Recalculate => WorkbookMutation::Recalculate,
          WorkbookCommandAction::Undo => WorkbookMutation::Undo,
          WorkbookCommandAction::Redo => WorkbookMutation::Redo,
        });
      }
      Self::Set(input) => (input.target, CellCommand::Set(input.value.cell(language)?)),
      Self::Clear(target) => (target, CellCommand::Clear),
      Self::Paste(input) => (
        input.target,
        CellCommand::Paste {
          cells: input
            .cells
            .into_iter()
            .map(|c| c.cell(language))
            .collect::<Result<_>>()?,
          origin: input.origin.map(|p| (p.row, p.column)),
        },
      ),
      Self::Fill(input) => (
        input.target,
        CellCommand::Fill {
          source: input.source.range()?,
        },
      ),
    };
    Ok(WorkbookMutation::Edit(WorkbookEdit {
      target: target.range()?,
      command,
    }))
  }
}

projection_enum!(
  WorkbookEditBlock,
  Block,
  Shared,
  Merged,
  Array,
  Spill,
  Protected,
  RichValue,
  Metadata,
  Formula,
  Unsupported
);

#[derive(SimpleObject, Default)]
pub struct WorkbookCommandResult {
  /// Absent for a refused edit or a required confirmation. A retry returns
  /// its original receipt, so always refresh the current head after success.
  revision_id: Option<String>,
  changed: bool,
  replayed: bool,
  blocked: Option<WorkbookEditBlock>,
  confirm_excel: usize,
  confirm_structure: Option<WorkbookStructureImpact>,
}

pub async fn execute(ctx: &Context<'_>, input: WorkbookCommandInput) -> Result<WorkbookCommandResult> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_id = uuid(&input.workspace_id)?;
  let source = DocResource {
    user_id: snapshot.user.id,
    workspace_id,
    doc_id: resolve_doc_id(&state, workspace_id, &input.doc_id).await?,
  };
  let service = WorkbookService {
    documents: state.doc(),
    permission: &state.permission_service(),
  };
  let request = WorkbookRequest {
    operation_id: uuid(&input.operation_id)?,
    base_revision: uuid(&input.base_revision)?,
    command: input.command.mutation(Language::from_tag(input.locale.as_deref()))?,
    accept_excel_calculation: input.accept_excel_calculation,
  };
  let outcome = match input.calc_table {
    Some(link) => {
      service
        .calc_table(&source, link.parse()?)
        .await
        .map_err(projection_error)?
        .execute(request)
        .await
    }
    None => service.execute(&source, request).await,
  };
  Ok(match outcome.map_err(projection_error)? {
    WorkbookOutcome::Committed(receipt) => WorkbookCommandResult {
      revision_id: Some(receipt.revision_id.to_string()),
      changed: receipt.changed,
      replayed: receipt.replayed,
      ..Default::default()
    },
    WorkbookOutcome::ConfirmStructure(v) => WorkbookCommandResult {
      confirm_structure: Some(WorkbookStructureImpact {
        confirmation: v.confirmation,
        sheets: v.sheets,
        references: v.references,
        formulas: v.formulas,
        affected_results: v.affected_results,
        names: v.names,
        broken: v.broken,
        deleted_cells: v.deleted_cells,
        deleted_anchors: v.deleted_anchors,
      }),
      ..Default::default()
    },
    WorkbookOutcome::ConfirmExcel(count) => WorkbookCommandResult {
      confirm_excel: count,
      ..Default::default()
    },
    WorkbookOutcome::Blocked(reason) => WorkbookCommandResult {
      blocked: Some(reason.into()),
      ..Default::default()
    },
  })
}

#[derive(InputObject)]
pub struct CreateWorkbookInput {
  workspace_id: String,
  operation_id: String,
  title: String,
  folder_id: Option<String>,
}

pub async fn create(ctx: &Context<'_>, input: CreateWorkbookInput) -> Result<String> {
  use myoxus_application::{
    permission::WorkspaceResource,
    xlsx::{ImportSource, WorkbookImport, WorkbookImportError},
  };
  let (state, snapshot) = require_session(ctx).await?;
  let scope = WorkspaceResource {
    workspace_id: uuid(&input.workspace_id)?,
    user_id: snapshot.user.id,
  };
  let request = WorkbookImport {
    operation_id: uuid(&input.operation_id)?,
    filename: format!("{}.xlsx", input.title.trim()),
    folder_id: input.folder_id,
    source: ImportSource::Blank,
  };
  let (_, doc) = crate::handlers::xlsx::create_document(&state, &scope, request)
    .await
    .map_err(|error| match error {
      WorkbookImportError::Access(e) => projection_error(e),
      WorkbookImportError::Package(_) => async_graphql::Error::new("Workbook unavailable"),
    })?;
  Ok(doc.external_id)
}
