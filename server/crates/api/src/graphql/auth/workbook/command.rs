// SPDX-License-Identifier: AGPL-3.0-or-later
//! One explicit operation per mutation. There is no arbitrary package,
//! calculation cache or document update input.
use super::{
  WorkbookBorderPreset, WorkbookCfColorScalePreset, WorkbookCfHighlightOp, WorkbookCfHighlightPreset,
  WorkbookDecimalStep, WorkbookHorizontal, WorkbookMergeMode, WorkbookNumberPreset, WorkbookVertical, projection_error,
  uuid,
};
use crate::graphql::utils::{require_session, resolve_doc_id};
use async_graphql::{Context, Enum, InputObject, OneofObject, Result, SimpleObject};
use myoxus_application::{
  auth::AuthError,
  permission::DocResource,
  xlsx::{
    AutoFilterCommand, Block, CellCommand, CellInput, ConditionalFormatCommand, Language, ReplaceCommand, SheetCommand,
    SortKey, StructureCommand, StyleChange, WorkbookEdit, WorkbookMutation, WorkbookOutcome, WorkbookRequest,
    WorkbookService,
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
  Freeze(WorkbookFreezeInput),
  Merge(WorkbookMergeInput),
  PaintFormat(WorkbookPaintFormatInput),
  Sort(WorkbookSortInput),
  AutoFilter(WorkbookAutoFilterInput),
  ConditionalFormat(WorkbookConditionalFormatInput),
  Replace(WorkbookReplaceInput),
}

#[derive(InputObject)]
struct WorkbookFreezeInput {
  sheet_id: String,
  rows: u32,
  columns: u32,
}

#[derive(InputObject)]
struct WorkbookMergeInput {
  target: WorkbookRangeInput,
  mode: WorkbookMergeMode,
}

#[derive(InputObject)]
struct WorkbookPaintFormatInput {
  source: WorkbookRangeInput,
  target: WorkbookRangeInput,
}

#[derive(InputObject)]
struct WorkbookSortKeyInput {
  column: u32,
  #[graphql(default)]
  descending: bool,
}

#[derive(InputObject)]
struct WorkbookSortInput {
  target: WorkbookRangeInput,
  #[graphql(validator(min_items = 1, max_items = 8))]
  keys: Vec<WorkbookSortKeyInput>,
  has_header: Option<bool>,
  #[graphql(default)]
  match_case: bool,
  #[graphql(default)]
  auto_expand: bool,
}

#[derive(InputObject)]
struct WorkbookFilterValuesInput {
  sheet_id: String,
  column: u32,
  #[graphql(validator(max_items = 2000))]
  values: Vec<String>,
  #[graphql(default)]
  include_blanks: bool,
}

#[derive(InputObject)]
struct WorkbookFilterColumnInput {
  sheet_id: String,
  column: u32,
}

#[derive(OneofObject)]
enum WorkbookAutoFilterInput {
  Toggle(WorkbookRangeInput),
  FilterValues(WorkbookFilterValuesInput),
  ClearColumn(WorkbookFilterColumnInput),
  ClearAll(String),
}

#[derive(InputObject)]
struct WorkbookCfHighlightInput {
  target: WorkbookRangeInput,
  op: WorkbookCfHighlightOp,
  value_a: Option<String>,
  value_b: Option<String>,
  preset: WorkbookCfHighlightPreset,
}

#[derive(InputObject)]
struct WorkbookCfColorScaleInput {
  target: WorkbookRangeInput,
  preset: WorkbookCfColorScalePreset,
}

#[derive(InputObject)]
struct WorkbookCfDataBarInput {
  target: WorkbookRangeInput,
  /// Explicit `#RRGGBB` bar color.
  color: String,
}

#[derive(OneofObject)]
enum WorkbookConditionalFormatInput {
  Highlight(WorkbookCfHighlightInput),
  ColorScale(WorkbookCfColorScaleInput),
  DataBar(WorkbookCfDataBarInput),
  ClearRange(WorkbookRangeInput),
  ClearSheet(String),
}

#[derive(InputObject)]
struct WorkbookReplaceInput {
  sheet_id: Option<String>,
  target: Option<WorkbookRangeInput>,
  #[graphql(validator(min_length = 1, max_length = 256))]
  find: String,
  #[graphql(validator(max_length = 1024))]
  replace: String,
  #[graphql(default)]
  match_case: bool,
  #[graphql(default)]
  whole_cell: bool,
  #[graphql(default)]
  replace_all: bool,
}

#[derive(InputObject)]
struct WorkbookFormatInput {
  target: WorkbookRangeInput,
  change: WorkbookStyleChange,
}

#[derive(OneofObject)]
enum WorkbookStyleChange {
  Number(WorkbookNumberPreset),
  Decimals(WorkbookDecimalStep),
  Horizontal(WorkbookHorizontal),
  Vertical(WorkbookVertical),
  Wrap(bool),
  Bold(bool),
  Italic(bool),
  Underline(bool),
  Strike(bool),
  /// Explicit font family name, or empty string to restore workbook default font.
  FontFamily(String),
  /// Font size in points (`6..=72`).
  FontSize(i32),
  /// Explicit `#RRGGBB` text color, or empty string to restore automatic ink.
  Foreground(String),
  /// Explicit `#RRGGBB` solid cell fill, or empty string to clear fill.
  Background(String),
  Border(WorkbookBorderPreset),
}

fn parse_optional_rgb(value: String) -> Result<Option<u32>> {
  let trimmed = value.trim();
  if trimmed.is_empty() {
    return Ok(None);
  }
  let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
  if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
    return Err(projection_error(AuthError::InvalidInput(
      "MIX_WORKBOOK_INVALID_COMMAND".into(),
    )));
  }
  let rgb = u32::from_str_radix(hex, 16)
    .map_err(|_| projection_error(AuthError::InvalidInput("MIX_WORKBOOK_INVALID_COMMAND".into())))?;
  Ok(Some(rgb))
}

fn parse_optional_font_family(value: String) -> Result<Option<String>> {
  let trimmed = value.trim();
  if trimmed.is_empty() {
    return Ok(None);
  }
  if trimmed.chars().count() > 64 || trimmed.chars().any(char::is_control) {
    return Err(projection_error(AuthError::InvalidInput(
      "MIX_WORKBOOK_INVALID_COMMAND".into(),
    )));
  }
  Ok(Some(trimmed.to_owned()))
}

fn parse_font_size(value: i32) -> Result<u16> {
  if !(6..=72).contains(&value) {
    return Err(projection_error(AuthError::InvalidInput(
      "MIX_WORKBOOK_INVALID_COMMAND".into(),
    )));
  }
  Ok(value as u16)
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
            C::Decimals(d) => StyleChange::Decimals(d.into()),
            C::Horizontal(h) => StyleChange::Horizontal(h.into()),
            C::Vertical(val) => StyleChange::Vertical(val.into()),
            C::Wrap(value) => StyleChange::Wrap(value),
            C::Bold(value) => StyleChange::Bold(value),
            C::Italic(value) => StyleChange::Italic(value),
            C::Underline(value) => StyleChange::Underline(value),
            C::Strike(value) => StyleChange::Strike(value),
            C::FontFamily(value) => StyleChange::FontFamily(parse_optional_font_family(value)?),
            C::FontSize(value) => StyleChange::FontSize(parse_font_size(value)?),
            C::Foreground(value) => StyleChange::Foreground(parse_optional_rgb(value)?),
            C::Background(value) => StyleChange::Background(parse_optional_rgb(value)?),
            C::Border(b) => StyleChange::Border(b.into()),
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
      Self::Freeze(v) => {
        return Ok(WorkbookMutation::Freeze {
          sheet_id: uuid(&v.sheet_id)?,
          rows: v.rows,
          columns: v.columns,
        });
      }
      Self::Merge(v) => {
        return Ok(WorkbookMutation::Merge {
          target: v.target.range()?,
          mode: v.mode.into(),
        });
      }
      Self::PaintFormat(v) => {
        return Ok(WorkbookMutation::PaintFormat {
          source: v.source.range()?,
          target: v.target.range()?,
        });
      }
      Self::Sort(v) => {
        return Ok(WorkbookMutation::Sort {
          target: v.target.range()?,
          keys: v
            .keys
            .into_iter()
            .map(|k| SortKey {
              column: k.column,
              descending: k.descending,
            })
            .collect(),
          has_header: v.has_header,
          match_case: v.match_case,
          auto_expand: v.auto_expand,
        });
      }
      Self::AutoFilter(v) => {
        return Ok(WorkbookMutation::AutoFilter(match v {
          WorkbookAutoFilterInput::Toggle(target) => AutoFilterCommand::Toggle {
            target: target.range()?,
          },
          WorkbookAutoFilterInput::FilterValues(f) => AutoFilterCommand::FilterValues {
            sheet_id: uuid(&f.sheet_id)?,
            column: f.column,
            values: f.values,
            include_blanks: f.include_blanks,
          },
          WorkbookAutoFilterInput::ClearColumn(c) => AutoFilterCommand::ClearColumn {
            sheet_id: uuid(&c.sheet_id)?,
            column: c.column,
          },
          WorkbookAutoFilterInput::ClearAll(sheet_id) => AutoFilterCommand::ClearAll {
            sheet_id: uuid(&sheet_id)?,
          },
        }));
      }
      Self::ConditionalFormat(v) => {
        return Ok(WorkbookMutation::ConditionalFormat(match v {
          WorkbookConditionalFormatInput::Highlight(h) => ConditionalFormatCommand::Highlight {
            target: h.target.range()?,
            op: h.op.into(),
            value_a: h.value_a,
            value_b: h.value_b,
            preset: h.preset.into(),
          },
          WorkbookConditionalFormatInput::ColorScale(c) => ConditionalFormatCommand::ColorScale {
            target: c.target.range()?,
            preset: c.preset.into(),
          },
          WorkbookConditionalFormatInput::DataBar(d) => {
            let rgb = parse_optional_rgb(d.color)?.unwrap_or(0x3B_82_F6);
            ConditionalFormatCommand::DataBar {
              target: d.target.range()?,
              color: rgb,
            }
          }
          WorkbookConditionalFormatInput::ClearRange(r) => ConditionalFormatCommand::ClearRange { target: r.range()? },
          WorkbookConditionalFormatInput::ClearSheet(sheet_id) => ConditionalFormatCommand::ClearSheet {
            sheet_id: uuid(&sheet_id)?,
          },
        }));
      }
      Self::Replace(v) => {
        return Ok(WorkbookMutation::Replace(ReplaceCommand {
          sheet_id: v.sheet_id.as_deref().map(uuid).transpose()?,
          target: v.target.map(WorkbookRangeInput::range).transpose()?,
          find: v.find,
          replace: v.replace,
          match_case: v.match_case,
          whole_cell: v.whole_cell,
          replace_all: v.replace_all,
          language,
        }));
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
