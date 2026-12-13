// SPDX-License-Identifier: AGPL-3.0-or-later
//! One explicit operation per mutation. There is no arbitrary package,
//! calculation cache or document update input.
use super::{projection_error, uuid};
use crate::graphql::utils::{require_session, resolve_doc_id};
use async_graphql::{Context, Enum, InputObject, OneofObject, Result, SimpleObject};
use myoxus_application::{
  auth::AuthError,
  permission::DocResource,
  xlsx::{
    Block, CellCommand, CellInput, Language, WorkbookEdit, WorkbookMutation, WorkbookOutcome, WorkbookRequest,
    WorkbookService,
  },
};
use myoxus_domain::workbook::CellRange;

#[derive(InputObject)]
pub struct WorkbookCommandInput {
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
}

#[derive(Clone, Copy, PartialEq, Eq, Enum)]
enum WorkbookCommandAction {
  Recalculate,
  Undo,
  Redo,
}

#[derive(InputObject)]
struct WorkbookRangeInput {
  sheet_id: String,
  row: u32,
  column: u32,
  rows: u32,
  columns: u32,
}

impl WorkbookRangeInput {
  fn range(self) -> Result<CellRange> {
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
  Ok(
    match service.execute(&source, request).await.map_err(projection_error)? {
      WorkbookOutcome::Committed(receipt) => WorkbookCommandResult {
        revision_id: Some(receipt.revision_id.to_string()),
        changed: receipt.changed,
        replayed: receipt.replayed,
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
    },
  )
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
