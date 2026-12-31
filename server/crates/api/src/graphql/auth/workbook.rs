// SPDX-License-Identifier: AGPL-3.0-or-later
//! Transport types for the revision-scoped workbook fields on WorkspaceDocType.
use async_graphql::{Context, Enum, Error, ErrorExtensions, InputObject, Result, SimpleObject};
use myoxus_application::{
  auth::AuthError,
  permission::{AccessController, DocResource},
  xlsx::{Language, SheetVisibility, WorkbookService, view as v},
};
use myoxus_domain::{entities::DocEditorKind, permission::DocAction, workbook::CellRange};
use std::sync::Arc;
use uuid::Uuid;

use super::WorkspaceDocType;
use crate::{
  graphql::utils::{map_gql_error, require_session},
  state::ApiState,
};

#[derive(Clone, Copy, PartialEq, Eq, Enum)]
pub enum DocumentEditorKind {
  Standard,
  Workbook,
  WordDocument,
}

impl From<DocEditorKind> for DocumentEditorKind {
  fn from(value: DocEditorKind) -> Self {
    match value {
      DocEditorKind::Standard => Self::Standard,
      DocEditorKind::Workbook => Self::Workbook,
      DocEditorKind::WordDocument => Self::WordDocument,
    }
  }
}

#[derive(Clone, Copy, PartialEq, Eq, Enum)]
enum WorkbookValueKind {
  Empty,
  Number,
  Text,
  Boolean,
  Error,
}

// Exhaustive conversion keeps the GraphQL vocabulary independent of vendor models.
macro_rules! projection_enum {
 ($name:ident,$source:ty,$($variant:ident),+) => {
  #[derive(Clone,Copy,PartialEq,Eq,Enum)]
  enum $name{$($variant),+}
  impl From<$name> for $source{
   fn from(value:$name)->Self{match value{$($name::$variant=><$source>::$variant),+}}
  }
  impl From<$source> for $name{
   fn from(value:$source)->Self{match value{$(<$source>::$variant=>Self::$variant),+}}
  }
 }
}
mod calc;
pub(crate) mod command;
pub use calc::{BindCalcRangeInput, CalcLinkInput, WorkbookCalcRange, WorkbookChoice, bind};
projection_enum!(
  WorkbookNumberPreset,
  myoxus_application::xlsx::NumberPreset,
  General,
  Number,
  Comma,
  Date,
  Percentage,
  Euro,
  Dollar,
  Pound
);
projection_enum!(
  WorkbookDecimalStep,
  myoxus_application::xlsx::DecimalStep,
  Increase,
  Decrease
);
projection_enum!(
  WorkbookBorderPreset,
  myoxus_application::xlsx::BorderPreset,
  None,
  All,
  Outside,
  Top,
  Bottom,
  BottomDouble,
  TopAndBottomDouble,
  Left,
  Right
);
projection_enum!(
  WorkbookMergeMode,
  myoxus_application::xlsx::MergeMode,
  MergeCenter,
  Merge,
  Unmerge
);
projection_enum!(
  WorkbookCfHighlightOp,
  myoxus_application::xlsx::CfHighlightOp,
  Greater,
  Less,
  Equal,
  NotEqual,
  Between,
  ContainsText,
  Duplicate
);
projection_enum!(
  WorkbookCfHighlightPreset,
  myoxus_application::xlsx::CfHighlightPreset,
  Red,
  Yellow,
  Green,
  Blue
);
projection_enum!(
  WorkbookCfColorScalePreset,
  myoxus_application::xlsx::CfColorScalePreset,
  GreenYellowRed,
  RedYellowGreen,
  BlueWhiteRed
);
projection_enum!(WorkbookVisibility, SheetVisibility, Visible, Hidden, VeryHidden);
projection_enum!(
  WorkbookAction,
  v::WorkbookAction,
  Inspect,
  Download,
  InspectFormula,
  Edit,
  Undo,
  Redo
);
projection_enum!(
  WorkbookCalculation,
  v::CalculationSummary,
  Imported,
  Updated,
  Pending,
  RequiresExcel
);
projection_enum!(
  WorkbookResultOrigin,
  v::ResultOrigin,
  Literal,
  Imported,
  Missing,
  Current,
  Pending,
  RequiresExcel
);
projection_enum!(
  WorkbookHorizontal,
  v::Horizontal,
  General,
  Left,
  Center,
  Right,
  Fill,
  Justify,
  CenterAcross,
  Distributed
);
projection_enum!(WorkbookVertical, v::Vertical, Top, Center, Bottom, Justify, Distributed);
projection_enum!(
  WorkbookDrawingKind,
  v::DrawingKind,
  Chart,
  Control,
  Image,
  Shape,
  Slicer
);

#[derive(SimpleObject)]
#[graphql(complex)]
pub struct WorkbookInfo {
  calc_table: Option<calc::WorkbookCalcTable>,
  head_id: String,
  revision_id: String,
  sheets: Vec<WorkbookSheet>,
  signed: bool,
  structure_protected: bool,
  uses_1904_dates: bool,
  calculation: WorkbookCalculation,
  actions: Vec<WorkbookAction>,
  unsupported_features: bool,
}
#[derive(SimpleObject)]
struct WorkbookFunction {
  canonical: String,
  name: String,
  arguments: String,
}
#[derive(SimpleObject)]
struct WorkbookLanguage {
  separator: String,
  functions: Vec<WorkbookFunction>,
}
#[async_graphql::ComplexObject]
impl WorkbookInfo {
  async fn language(&self, locale: String) -> WorkbookLanguage {
    let l = Language::from_tag(Some(&locale));
    WorkbookLanguage {
      separator: l.separator().to_string(),
      functions: l
        .functions()
        .into_iter()
        .map(|f| WorkbookFunction {
          canonical: f.canonical.into(),
          name: f.name.into(),
          arguments: f.arguments.into(),
        })
        .collect(),
    }
  }
}
projection_enum!(
  WorkbookFindingKind,
  v::FindingKind,
  PreservedMissing,
  Missing,
  PreservedCached,
  Drawing,
  Cached
);

#[derive(SimpleObject)]
struct WorkbookFinding {
  kind: WorkbookFindingKind,
  count: usize,
  address: String,
}

#[derive(SimpleObject)]
struct WorkbookAutoFilter {
  row: u32,
  column: u32,
  rows: u32,
  columns: u32,
  filtered_columns: Vec<u32>,
}

#[derive(SimpleObject)]
struct WorkbookSheet {
  findings: Vec<WorkbookFinding>,
  id: String,
  name: String,
  visibility: WorkbookVisibility,
  active: bool,
  row_count: u32,
  column_count: u32,
  default_row_height: f32,
  default_column_width: f32,
  frozen_rows: u32,
  frozen_columns: u32,
  gridlines: bool,
  protected: bool,
  format_cells: bool,
  resize_rows: bool,
  resize_columns: bool,
  object_count: usize,
  auto_filter: Option<WorkbookAutoFilter>,
  conditional_format_count: usize,
}

#[derive(InputObject)]
pub struct WorkbookPositionInput {
  calc_table: Option<CalcLinkInput>,
  locale: Option<String>,
  revision_id: String,
  history_id: Option<String>,
  sheet_id: String,
  row: u32,
  column: u32,
}
#[derive(SimpleObject)]
pub struct WorkbookTile {
  revision_id: String,
  sheet_id: String,
  rows: Vec<WorkbookLine>,
  columns: Vec<WorkbookLine>,
  cells: Vec<WorkbookCell>,
  styles: Vec<WorkbookCellStyle>,
  merges: Vec<WorkbookMerge>,
  objects: Vec<WorkbookDrawing>,
}
#[derive(SimpleObject)]
struct WorkbookLine {
  index: u32,
  offset: f64,
  size: f32,
}
#[derive(SimpleObject)]
struct WorkbookMerge {
  row: u32,
  column: u32,
  rows: u32,
  columns: u32,
}
#[derive(SimpleObject)]
struct WorkbookDrawing {
  kind: WorkbookDrawingKind,
  row: u32,
  column: u32,
  dx: f32,
  dy: f32,
  width: f32,
  height: f32,
}

#[derive(SimpleObject)]
struct WorkbookConditionalStyle {
  foreground: Option<String>,
  background: Option<String>,
  bold: Option<bool>,
  italic: Option<bool>,
  underline: Option<bool>,
  strike: Option<bool>,
  data_bar_fraction: Option<f32>,
  data_bar_color: Option<String>,
  hide_value: bool,
}

#[derive(SimpleObject)]
struct WorkbookCell {
  row: u32,
  column: u32,
  kind: WorkbookValueKind,
  number: Option<f64>,
  text: Option<String>,
  boolean: Option<bool>,
  error: Option<String>,
  display: String,
  entry: Option<String>,
  style_id: u32,
  has_formula: bool,
  result: WorkbookResultOrigin,
  preserved_only: bool,
  spill: bool,
  conditional: Option<WorkbookConditionalStyle>,
}
#[derive(SimpleObject)]
struct WorkbookCellStyle {
  id: u32,
  font: Option<String>,
  font_size: Option<f32>,
  foreground: Option<String>,
  background: Option<String>,
  bold: bool,
  italic: bool,
  underline: bool,
  strike: bool,
  wrap: bool,
  horizontal: WorkbookHorizontal,
  vertical: WorkbookVertical,
  format: String,
  preset: Option<WorkbookNumberPreset>,
  borders: Vec<WorkbookBorder>,
}
#[derive(SimpleObject)]
struct WorkbookBorder {
  edge: String,
  color: Option<String>,
  width: u8,
  pattern: String,
}

#[derive(SimpleObject)]
pub struct WorkbookFormula {
  revision_id: String,
  sheet_id: String,
  cell: WorkbookCell,
  formula: Option<String>,
  hidden: bool,
  anchor: Option<String>,
}

impl From<v::Cell> for WorkbookCell {
  fn from(c: v::Cell) -> Self {
    use v::CellValue::*;
    let (kind, number, text, boolean, error) = match c.value {
      Empty => (WorkbookValueKind::Empty, None, None, None, None),
      Number(n) => (WorkbookValueKind::Number, Some(n), None, None, None),
      Text(t) => (WorkbookValueKind::Text, None, Some(t), None, None),
      Boolean(b) => (WorkbookValueKind::Boolean, None, None, Some(b), None),
      Error(e) => (WorkbookValueKind::Error, None, None, None, Some(e)),
    };
    Self {
      row: c.row,
      column: c.column,
      kind,
      number,
      text,
      boolean,
      error,
      display: c.display,
      entry: c.entry,
      style_id: c.style_id,
      has_formula: c.has_formula,
      result: c.result.into(),
      preserved_only: c.preserved_only,
      spill: c.spill,
      conditional: c.conditional.map(|cf| WorkbookConditionalStyle {
        foreground: cf.foreground,
        background: cf.background,
        bold: cf.bold,
        italic: cf.italic,
        underline: cf.underline,
        strike: cf.strike,
        data_bar_fraction: cf.data_bar_fraction,
        data_bar_color: cf.data_bar_color,
        hide_value: cf.hide_value,
      }),
    }
  }
}
impl From<v::Tile> for WorkbookTile {
  fn from(t: v::Tile) -> Self {
    let line = |l: v::Line| WorkbookLine {
      index: l.index,
      offset: l.offset,
      size: l.size,
    };
    Self {
      revision_id: t.revision_id.to_string(),
      sheet_id: t.sheet_id.to_string(),
      rows: t.rows.into_iter().map(line).collect(),
      columns: t.columns.into_iter().map(line).collect(),
      cells: t.cells.into_iter().map(Into::into).collect(),
      merges: t
        .merges
        .into_iter()
        .map(|m| WorkbookMerge {
          row: m.row,
          column: m.column,
          rows: m.rows,
          columns: m.columns,
        })
        .collect(),
      objects: t
        .objects
        .into_iter()
        .map(|o| WorkbookDrawing {
          kind: o.kind.into(),
          row: o.row,
          column: o.column,
          dx: o.dx,
          dy: o.dy,
          width: o.width,
          height: o.height,
        })
        .collect(),
      styles: t
        .styles
        .into_iter()
        .map(|s| WorkbookCellStyle {
          id: s.id,
          font: s.font,
          font_size: s.font_size,
          foreground: s.foreground,
          background: s.background,
          bold: s.bold,
          italic: s.italic,
          underline: s.underline,
          strike: s.strike,
          wrap: s.wrap,
          horizontal: s.horizontal.into(),
          vertical: s.vertical.into(),
          format: s.format,
          preset: s.preset.map(Into::into),
          borders: s
            .borders
            .into_iter()
            .map(|b| WorkbookBorder {
              edge: b.edge.into(),
              color: b.color,
              width: b.width,
              pattern: b.pattern.into(),
            })
            .collect(),
        })
        .collect(),
    }
  }
}

fn projection_error(error: AuthError) -> Error {
  match error {
    AuthError::InvalidInput(code) if code.starts_with("MIX_WORKBOOK_") => {
      Error::new(&code).extend_with(|_, ext| ext.set("code", code))
    }
    AuthError::Storage(_) => Error::new("Workbook unavailable"),
    other => map_gql_error(other),
  }
}
fn uuid(id: &str) -> Result<Uuid> {
  Uuid::parse_str(id).map_err(|_| Error::new("Invalid workbook identifier"))
}
fn history(value: Option<String>) -> Result<Option<i64>> {
  value
    .map(|s| {
      s.parse()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| Error::new("Invalid history identifier"))
    })
    .transpose()
}
impl WorkbookPositionInput {
  fn target(&self) -> Result<(v::ViewRevision, Uuid)> {
    Ok((
      v::ViewRevision {
        language: Language::from_tag(self.locale.as_deref()),
        history_id: history(self.history_id.clone())?,
        revision_id: uuid(&self.revision_id)?,
      },
      uuid(&self.sheet_id)?,
    ))
  }
}

#[derive(SimpleObject)]
struct WorkbookReference {
  sheet_id: String,
  label: String,
  row: u32,
  column: u32,
  rows: u32,
  columns: u32,
}
#[derive(SimpleObject)]
pub struct WorkbookAssistance {
  references: Vec<WorkbookReference>,
  prefix: Option<String>,
  function: Option<String>,
  argument: u32,
  can_pick: bool,
  proposal: Option<String>,
}

#[derive(SimpleObject)]
pub struct WorkbookClipboardCell {
  cell: WorkbookCell,
  formula: Option<String>,
  date: bool,
}

#[derive(InputObject)]
pub struct WorkbookFindInput {
  revision_id: String,
  history_id: Option<String>,
  locale: Option<String>,
  sheet_id: Option<String>,
  #[graphql(validator(min_length = 1, max_length = 256))]
  query: String,
  #[graphql(default)]
  match_case: bool,
  #[graphql(default)]
  whole_cell: bool,
  #[graphql(default)]
  look_in_formulas: bool,
  limit: Option<u32>,
}

#[derive(SimpleObject)]
pub struct WorkbookFindMatch {
  sheet_id: String,
  sheet_name: String,
  row: u32,
  column: u32,
  address: String,
  display: String,
  preview: String,
}

#[derive(SimpleObject)]
pub struct WorkbookFindResult {
  total_count: usize,
  matches: Vec<WorkbookFindMatch>,
}

#[derive(SimpleObject)]
pub struct WorkbookFilterChoiceItem {
  value: String,
  count: usize,
  checked: bool,
}

#[derive(SimpleObject)]
pub struct WorkbookFilterChoices {
  column: u32,
  active: bool,
  has_blanks: bool,
  blanks_checked: bool,
  truncated: bool,
  items: Vec<WorkbookFilterChoiceItem>,
}

pub struct Read {
  state: Arc<ApiState>,
  source: DocResource,
}
impl Read {
  pub async fn new(ctx: &Context<'_>, doc: &WorkspaceDocType) -> Result<Self> {
    let (state, snapshot) = require_session(ctx).await?;
    Ok(Self {
      state,
      source: DocResource {
        user_id: snapshot.user.id,
        workspace_id: uuid(&doc.workspace_id)?,
        doc_id: doc.doc_uuid,
      },
    })
  }
  pub async fn kind(&self) -> Result<DocumentEditorKind> {
    self
      .state
      .permission_service()
      .assert(&self.source, DocAction::Read)
      .await
      .map_err(projection_error)?;
    let doc = self
      .state
      .doc()
      .get_doc_metadata(self.source.doc_id)
      .await
      .map_err(projection_error)?
      .filter(|doc| doc.workspace_id == Some(self.source.workspace_id) && !doc.blocked && doc.deleted_at.is_none())
      .ok_or_else(|| projection_error(AuthError::NotFound("document".into())))?;
    Ok(doc.editor_kind.into())
  }

  pub async fn info(&self, history_id: Option<String>, calc_table: Option<CalcLinkInput>) -> Result<WorkbookInfo> {
    let service = WorkbookService {
      documents: self.state.doc(),
      permission: &self.state.permission_service(),
    };
    let (info, calc_table) = if let Some(link) = calc_table {
      let table = match history(history_id)? {
        Some(history_id) => service
          .historical_calc_table(&self.source, history_id, link.parse()?)
          .await
          .map_err(projection_error)?,
        None => service
          .calc_table(&self.source, link.parse()?)
          .await
          .map_err(projection_error)?,
      };
      let (binding, info) = table.info().await.map_err(projection_error)?;
      (info, Some(binding.into()))
    } else {
      (
        service
          .info(&self.source, history(history_id)?)
          .await
          .map_err(projection_error)?,
        None,
      )
    };
    Ok(WorkbookInfo {
      calc_table,
      head_id: info.pointer.head_id.to_string(),
      revision_id: info.pointer.revision_id.to_string(),
      signed: info.signed,
      structure_protected: info.structure_protected,
      uses_1904_dates: info.uses_1904_dates,
      unsupported_features: info.unsupported_features,
      calculation: info.calculation.into(),
      actions: info.actions.into_iter().map(Into::into).collect(),
      sheets: info
        .sheets
        .into_iter()
        .map(|s| WorkbookSheet {
          id: s.id.to_string(),
          name: s.name,
          visibility: s.visibility.into(),
          active: s.active,
          row_count: s.row_count,
          column_count: s.column_count,
          default_row_height: s.default_row_height,
          default_column_width: s.default_column_width,
          frozen_rows: s.frozen_rows,
          frozen_columns: s.frozen_columns,
          gridlines: s.gridlines,
          protected: s.protected,
          format_cells: s.format_cells,
          resize_rows: s.resize_rows,
          resize_columns: s.resize_columns,
          object_count: s.object_count,
          auto_filter: s.auto_filter.map(|af| WorkbookAutoFilter {
            row: af.range.row,
            column: af.range.column,
            rows: af.range.rows,
            columns: af.range.columns,
            filtered_columns: af.filtered_columns,
          }),
          conditional_format_count: s.conditional_format_count,
          findings: s
            .findings
            .into_iter()
            .map(|f| WorkbookFinding {
              kind: f.kind.into(),
              count: f.count,
              address: f.address,
            })
            .collect(),
        })
        .collect(),
    })
  }

  pub async fn tile(&self, input: WorkbookPositionInput, rows: u32, columns: u32) -> Result<WorkbookTile> {
    let (revision, sheet_id) = input.target()?;
    let service = WorkbookService {
      documents: self.state.doc(),
      permission: &self.state.permission_service(),
    };
    let range = CellRange {
      sheet_id,
      row: input.row,
      column: input.column,
      rows,
      columns,
    };
    match input.calc_table {
      Some(link) => {
        let table = match revision.history_id {
          Some(history_id) => service
            .historical_calc_table(&self.source, history_id, link.parse()?)
            .await
            .map_err(projection_error)?,
          None => service
            .calc_table(&self.source, link.parse()?)
            .await
            .map_err(projection_error)?,
        };
        table.tile(revision, range).await
      }
      None => service.tile(&self.source, revision, range).await,
    }
    .map(Into::into)
    .map_err(projection_error)
  }

  pub async fn clipboard(
    &self,
    input: WorkbookPositionInput,
    rows: u32,
    columns: u32,
  ) -> Result<Vec<WorkbookClipboardCell>> {
    let (revision, sheet_id) = input.target()?;
    let service = WorkbookService {
      documents: self.state.doc(),
      permission: &self.state.permission_service(),
    };
    let range = CellRange {
      sheet_id,
      row: input.row,
      column: input.column,
      rows,
      columns,
    };
    let cells = match input.calc_table {
      Some(link) => {
        let table = match revision.history_id {
          Some(history_id) => service
            .historical_calc_table(&self.source, history_id, link.parse()?)
            .await
            .map_err(projection_error)?,
          None => service
            .calc_table(&self.source, link.parse()?)
            .await
            .map_err(projection_error)?,
        };
        table.clipboard(revision, range).await
      }
      None => service.clipboard(&self.source, revision, range).await,
    }
    .map_err(projection_error)?;
    Ok(
      cells
        .into_iter()
        .map(|c| WorkbookClipboardCell {
          cell: c.cell.into(),
          formula: c.formula,
          date: c.date,
        })
        .collect(),
    )
  }

  pub async fn assist(
    &self,
    input: WorkbookPositionInput,
    text: String,
    caret: u32,
    sum_rows: Option<u32>,
  ) -> Result<WorkbookAssistance> {
    let (revision, sheet_id) = input.target()?;
    let service = WorkbookService {
      documents: self.state.doc(),
      permission: &self.state.permission_service(),
    };
    let target = CellRange {
      sheet_id,
      row: input.row,
      column: input.column,
      rows: sum_rows.unwrap_or_default(),
      columns: 1,
    };
    let help = match input.calc_table {
      Some(link) => {
        let table = match revision.history_id {
          Some(history_id) => service
            .historical_calc_table(&self.source, history_id, link.parse()?)
            .await
            .map_err(projection_error)?,
          None => service
            .calc_table(&self.source, link.parse()?)
            .await
            .map_err(projection_error)?,
        };
        table.assist(revision, target, text, caret).await
      }
      None => service.assist(&self.source, revision, target, text, caret).await,
    }
    .map_err(projection_error)?;
    Ok(WorkbookAssistance {
      references: help
        .references
        .into_iter()
        .map(|r| WorkbookReference {
          sheet_id: r.area.sheet_id.to_string(),
          label: r.label,
          row: r.area.row,
          column: r.area.column,
          rows: r.area.rows,
          columns: r.area.columns,
        })
        .collect(),
      prefix: help.prefix,
      function: help.function,
      argument: help.argument,
      can_pick: help.can_pick,
      proposal: help.proposal,
    })
  }
  pub async fn formula(&self, input: WorkbookPositionInput) -> Result<WorkbookFormula> {
    let (revision, sheet_id) = input.target()?;
    let service = WorkbookService {
      documents: self.state.doc(),
      permission: &self.state.permission_service(),
    };
    let f = match input.calc_table {
      Some(link) => {
        let table = match revision.history_id {
          Some(history_id) => service
            .historical_calc_table(&self.source, history_id, link.parse()?)
            .await
            .map_err(projection_error)?,
          None => service
            .calc_table(&self.source, link.parse()?)
            .await
            .map_err(projection_error)?,
        };
        table
          .formula(
            revision,
            CellRange {
              sheet_id,
              row: input.row,
              column: input.column,
              rows: 1,
              columns: 1,
            },
          )
          .await
      }
      None => {
        service
          .formula(&self.source, revision, sheet_id, input.row, input.column)
          .await
      }
    }
    .map_err(projection_error)?;
    Ok(WorkbookFormula {
      revision_id: f.revision_id.to_string(),
      sheet_id: f.sheet_id.to_string(),
      cell: f.cell.into(),
      formula: f.formula,
      hidden: f.hidden,
      anchor: f.anchor,
    })
  }

  pub async fn find(&self, input: WorkbookFindInput) -> Result<WorkbookFindResult> {
    let revision = v::ViewRevision {
      language: Language::from_tag(input.locale.as_deref()),
      history_id: history(input.history_id)?,
      revision_id: uuid(&input.revision_id)?,
    };
    let sheet_id = input.sheet_id.as_deref().map(uuid).transpose()?;
    let service = WorkbookService {
      documents: self.state.doc(),
      permission: &self.state.permission_service(),
    };
    let res = service
      .find(
        &self.source,
        revision,
        v::FindQuery {
          sheet_id,
          query: input.query,
          match_case: input.match_case,
          whole_cell: input.whole_cell,
          look_in_formulas: input.look_in_formulas,
          limit: input.limit.unwrap_or(200) as usize,
        },
      )
      .await
      .map_err(projection_error)?;
    Ok(WorkbookFindResult {
      total_count: res.total_count,
      matches: res
        .matches
        .into_iter()
        .map(|m| WorkbookFindMatch {
          sheet_id: m.sheet_id.to_string(),
          sheet_name: m.sheet_name,
          row: m.row,
          column: m.column,
          address: m.address,
          display: m.display,
          preview: m.preview,
        })
        .collect(),
    })
  }

  pub async fn filter_choices(
    &self,
    revision_id: String,
    history_id: Option<String>,
    sheet_id: String,
    column: u32,
  ) -> Result<WorkbookFilterChoices> {
    let revision = v::ViewRevision {
      language: Language::En,
      history_id: history(history_id)?,
      revision_id: uuid(&revision_id)?,
    };
    let sheet_uuid = uuid(&sheet_id)?;
    let service = WorkbookService {
      documents: self.state.doc(),
      permission: &self.state.permission_service(),
    };
    let res = service
      .filter_choices(&self.source, revision, sheet_uuid, column)
      .await
      .map_err(projection_error)?;
    Ok(WorkbookFilterChoices {
      column: res.column,
      active: res.active,
      has_blanks: res.has_blanks,
      blanks_checked: res.blanks_checked,
      truncated: res.truncated,
      items: res
        .items
        .into_iter()
        .map(|i| WorkbookFilterChoiceItem {
          value: i.value,
          count: i.count,
          checked: i.checked,
        })
        .collect(),
    })
  }
}
