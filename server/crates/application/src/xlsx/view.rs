// SPDX-License-Identifier: AGPL-3.0-or-later
//! Authorized read projections. The cache holds immutable decoded content only.
//! A cache key never substitutes for the live owning document and its ACL.
use std::{
  sync::{Arc, LazyLock},
  time::Duration,
};

use moka::future::Cache;
use myoxus_domain::{permission::DocAction, workbook::CellRange};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::{
  SheetVisibility, WORKERS, WorkbookError, WorkbookSelection, WorkbookService, adapter::view::Decoded, run_worker,
};
use crate::{
  auth::{AuthError, AuthResult},
  permission::{AccessController, DocResource},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct WorkbookPointer {
  pub head_id: Uuid,
  pub revision_id: Uuid,
}

pub enum CalculationSummary {
  Imported,
  Updated,
  Pending,
  RequiresExcel,
}

pub struct WorkbookInfo {
  pub pointer: WorkbookPointer,
  pub sheets: Vec<SheetInfo>,
  pub signed: bool,
  pub structure_protected: bool,
  pub uses_1904_dates: bool,
  pub calculation: CalculationSummary,
  pub actions: Vec<WorkbookAction>,
  pub unsupported_features: bool,
}

pub enum WorkbookAction {
  Inspect,
  Download,
  InspectFormula,
  Edit,
  Undo,
  Redo,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FindingKind {
  PreservedMissing,
  Missing,
  PreservedCached,
  Drawing,
  Cached,
}

/// One navigable example per category on a visible sheet, bound to the selected revision.
#[derive(Clone)]
pub struct SheetFinding {
  pub kind: FindingKind,
  pub count: usize,
  pub address: String,
}

pub struct AutoFilterInfo {
  pub range: CellRange,
  pub filtered_columns: Vec<u32>,
}

pub struct SheetInfo {
  pub findings: Vec<SheetFinding>,
  pub id: Uuid,
  pub name: String,
  pub visibility: SheetVisibility,
  pub active: bool,
  pub row_count: u32,
  pub column_count: u32,
  pub default_row_height: f32,
  pub default_column_width: f32,
  pub frozen_rows: u32,
  pub frozen_columns: u32,
  pub gridlines: bool,
  pub protected: bool,
  pub format_cells: bool,
  pub resize_rows: bool,
  pub resize_columns: bool,
  pub object_count: usize,
  pub auto_filter: Option<AutoFilterInfo>,
  pub conditional_format_count: usize,
}

pub struct Tile {
  pub revision_id: Uuid,
  pub sheet_id: Uuid,
  pub rows: Vec<Line>,
  pub columns: Vec<Line>,
  pub cells: Vec<Cell>,
  pub styles: Vec<CellStyle>,
  pub merges: Vec<CellRange>,
  pub objects: Vec<Drawing>,
}

pub struct Line {
  pub index: u32,
  pub offset: f64,
  pub size: f32,
}

pub struct Drawing {
  pub kind: DrawingKind,
  pub row: u32,
  pub column: u32,
  pub dx: f32,
  pub dy: f32,
  pub width: f32,
  pub height: f32,
}
pub enum DrawingKind {
  Chart,
  Control,
  Image,
  Shape,
  Slicer,
}

pub struct ConditionalStyle {
  pub foreground: Option<String>,
  pub background: Option<String>,
  pub bold: Option<bool>,
  pub italic: Option<bool>,
  pub underline: Option<bool>,
  pub strike: Option<bool>,
  pub data_bar_fraction: Option<f32>,
  pub data_bar_color: Option<String>,
  pub hide_value: bool,
}

pub struct Cell {
  pub row: u32,
  pub column: u32,
  pub value: CellValue,
  pub display: String,
  pub entry: Option<String>,
  pub style_id: u32,
  pub has_formula: bool,
  pub result: ResultOrigin,
  pub preserved_only: bool,
  pub spill: bool,
  pub conditional: Option<ConditionalStyle>,
}

pub enum ResultOrigin {
  Current,
  Pending,
  RequiresExcel,
  Literal,
  Imported,
  Missing,
}
pub enum CellValue {
  Empty,
  Number(f64),
  Text(String),
  Boolean(bool),
  Error(String),
}

pub struct CellStyle {
  pub id: u32,
  pub font: Option<String>,
  pub font_size: Option<f32>,
  pub foreground: Option<String>,
  pub background: Option<String>,
  pub bold: bool,
  pub italic: bool,
  pub underline: bool,
  pub strike: bool,
  pub wrap: bool,
  pub horizontal: Horizontal,
  pub vertical: Vertical,
  pub format: String,
  pub preset: Option<super::NumberPreset>,
  pub borders: Vec<Border>,
}
pub struct Border {
  pub edge: &'static str,
  pub color: Option<String>,
  pub width: u8,
  pub pattern: &'static str,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
pub enum Horizontal {
  General,
  Left,
  Center,
  Right,
  Fill,
  Justify,
  CenterAcross,
  Distributed,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
pub enum Vertical {
  Top,
  Center,
  Bottom,
  Justify,
  Distributed,
}

#[derive(Default)]
pub struct Assistance {
  pub references: Vec<FormulaReference>,
  pub prefix: Option<String>,
  pub function: Option<String>,
  pub argument: u32,
  pub can_pick: bool,
  pub proposal: Option<String>,
}
pub struct FormulaReference {
  pub area: CellRange,
  pub label: String,
}

/// Row-major copy snapshot. A withheld or unsupported formula has no
/// executable source. Explicit paste-as-values can still use a known result.
pub struct ClipboardCell {
  pub cell: Cell,
  pub formula: Option<String>,
  pub date: bool,
}
pub struct FormulaDetail {
  pub revision_id: Uuid,
  pub sheet_id: Uuid,
  pub cell: Cell,
  pub formula: Option<String>,
  pub hidden: bool,
  pub anchor: Option<String>,
}

pub struct FindQuery {
  pub sheet_id: Option<Uuid>,
  pub query: String,
  pub match_case: bool,
  pub whole_cell: bool,
  pub look_in_formulas: bool,
  pub limit: usize,
}

pub struct FindMatch {
  pub sheet_id: Uuid,
  pub sheet_name: String,
  pub row: u32,
  pub column: u32,
  pub address: String,
  pub display: String,
  pub preview: String,
}

pub struct FindResult {
  pub total_count: usize,
  pub matches: Vec<FindMatch>,
}

pub struct FilterChoiceItem {
  pub value: String,
  pub count: usize,
  pub checked: bool,
}

pub struct FilterChoicesResult {
  pub column: u32,
  pub active: bool,
  pub has_blanks: bool,
  pub blanks_checked: bool,
  pub truncated: bool,
  pub items: Vec<FilterChoiceItem>,
}

#[derive(Clone, Copy)]
pub struct ViewRevision {
  pub language: super::Language,
  pub history_id: Option<i64>,
  pub revision_id: Uuid,
}

type Models = Cache<(Uuid, Uuid), Arc<Decoded>>;
static MODELS: LazyLock<Models> = LazyLock::new(|| {
  Cache::builder()
    .max_capacity(2)
    .time_to_idle(Duration::from_secs(60))
    .build()
});
static READERS: Semaphore = Semaphore::const_new(4);

fn changed() -> AuthError {
  AuthError::InvalidInput("MIX_WORKBOOK_HEAD_CHANGED".into())
}
fn processing(error: WorkbookError) -> AuthError {
  match error {
    WorkbookError::Busy => AuthError::InvalidInput("MIX_WORKBOOK_BUSY".into()),
    WorkbookError::TimedOut => AuthError::InvalidInput("MIX_WORKBOOK_TIMEOUT".into()),
    WorkbookError::LimitExceeded => AuthError::InvalidInput("MIX_WORKBOOK_VIEW_LIMIT".into()),
    _ => AuthError::Storage("workbook projection unavailable".into()),
  }
}
pub(super) fn invalid_range() -> AuthError {
  AuthError::InvalidInput("MIX_WORKBOOK_RANGE_INVALID".into())
}

impl WorkbookService<'_> {
  /// Discovery distinguishes an ordinary document from failed or denied resolution.
  pub async fn pointer(&self, source: &DocResource, history: Option<i64>) -> AuthResult<Option<WorkbookPointer>> {
    self.permission.assert(source, DocAction::Read).await?;
    self
      .documents
      .load
      .workbook_pointer(source.workspace_id, source.doc_id, history)
      .await
  }

  pub(super) async fn project<T: Send + 'static>(
    &self,
    source: &DocResource,
    history: Option<i64>,
    expected: Option<Uuid>,
    project: impl FnOnce(&Decoded, WorkbookPointer) -> AuthResult<T> + Send + 'static,
  ) -> AuthResult<T> {
    let _reader = READERS.try_acquire().map_err(|_| processing(WorkbookError::Busy))?;
    let pointer = self
      .pointer(source, history)
      .await?
      .ok_or_else(|| AuthError::NotFound("workbook".into()))?;
    if expected.is_some_and(|id| id != pointer.revision_id) {
      return Err(changed());
    }
    let key = (source.doc_id, pointer.revision_id);
    let decoded = if let Some(current) = MODELS.get(&key).await {
      current
    } else {
      let selection = history.map_or(WorkbookSelection::Current, WorkbookSelection::History);
      let revision = self.read(source, selection, None).await?;
      if revision.revision_id != pointer.revision_id {
        return Err(changed());
      }
      let decoded = run_worker(&WORKERS, Duration::from_secs(30), move || {
        Decoded::open(revision).map(Arc::new)
      })
      .await
      .map_err(processing)?;
      MODELS.insert(key, decoded.clone()).await;
      decoded
    };
    let result = run_worker(&WORKERS, Duration::from_secs(10), move || {
      Ok(project(&decoded, pointer))
    })
    .await
    .map_err(processing)??;
    if self.pointer(source, history).await? != Some(pointer) {
      return Err(changed());
    }
    Ok(result)
  }

  /// Project one exact immutable revision pinned by a server-verified binding
  /// (such as a historical Page capture or authorized static output). Never
  /// substitutes `head_revision_id` when the pinned revision is missing.
  pub(super) async fn project_revision<T: Send + 'static>(
    &self,
    source: &DocResource,
    revision_id: Uuid,
    project: impl FnOnce(&Decoded, WorkbookPointer) -> AuthResult<T> + Send + 'static,
  ) -> AuthResult<T> {
    let _reader = READERS.try_acquire().map_err(|_| processing(WorkbookError::Busy))?;
    self.permission.assert(source, DocAction::Read).await?;
    let head = self
      .pointer(source, None)
      .await?
      .ok_or_else(|| AuthError::NotFound("workbook".into()))?;
    let pointer = WorkbookPointer {
      head_id: head.head_id,
      revision_id,
    };
    let key = (source.doc_id, revision_id);
    let decoded = if let Some(current) = MODELS.get(&key).await {
      current
    } else {
      let revision = self
        .read(source, WorkbookSelection::Revision(revision_id), None)
        .await?;
      if revision.revision_id != revision_id {
        return Err(changed());
      }
      let decoded = run_worker(&WORKERS, Duration::from_secs(30), move || {
        Decoded::open(revision).map(Arc::new)
      })
      .await
      .map_err(processing)?;
      MODELS.insert(key, decoded.clone()).await;
      decoded
    };
    let result = run_worker(&WORKERS, Duration::from_secs(10), move || {
      Ok(project(&decoded, pointer))
    })
    .await
    .map_err(processing)??;
    self.permission.assert(source, DocAction::Read).await?;
    Ok(result)
  }

  #[tracing::instrument(skip_all)]
  pub async fn info(&self, source: &DocResource, history: Option<i64>) -> AuthResult<WorkbookInfo> {
    let mut info = self
      .project(source, history, None, |model, pointer| Ok(model.info(pointer)))
      .await?;
    // Never cache permission or actor-specific undo state with a decoded revision.
    if history.is_none() && !info.signed && self.permission.can(source, DocAction::Update).await {
      let (undo, redo) = self
        .documents
        .store()
        .workbook_history_actions(source, info.pointer.head_id, None)
        .await?;
      info.actions.push(WorkbookAction::Edit);
      if undo {
        info.actions.push(WorkbookAction::Undo);
      }
      if redo {
        info.actions.push(WorkbookAction::Redo);
      }
    }
    Ok(info)
  }

  #[tracing::instrument(skip_all)]
  pub async fn tile(&self, source: &DocResource, revision: ViewRevision, range: CellRange) -> AuthResult<Tile> {
    if !range.fits_viewport() {
      return Err(invalid_range());
    }
    self
      .project(
        source,
        revision.history_id,
        Some(revision.revision_id),
        move |model, pointer| model.tile(pointer.revision_id, range, revision.language),
      )
      .await
  }

  #[tracing::instrument(skip_all)]
  pub async fn clipboard(
    &self,
    source: &DocResource,
    revision: ViewRevision,
    range: CellRange,
  ) -> AuthResult<Vec<ClipboardCell>> {
    if !range.is_valid() || range.rows.saturating_mul(range.columns) > 16384 {
      return Err(invalid_range());
    }
    self
      .project(
        source,
        revision.history_id,
        Some(revision.revision_id),
        move |model, _| model.clipboard(range, revision.language),
      )
      .await
  }

  #[tracing::instrument(skip_all)]
  pub async fn assist(
    &self,
    source: &DocResource,
    revision: ViewRevision,
    target: CellRange,
    text: String,
    caret: u32,
  ) -> AuthResult<Assistance> {
    if target.rows > 16384
      || target.row.saturating_add(target.rows) >= CellRange::MAX_ROWS
      || target.column >= CellRange::MAX_COLUMNS
      || target.columns != 1
      || text.len() > 32772
      || text.encode_utf16().count() > 8193
      || caret > 8193
    {
      return Err(invalid_range());
    }
    self
      .project(
        source,
        revision.history_id,
        Some(revision.revision_id),
        move |model, _| model.assist(revision.language, target, text, caret),
      )
      .await
  }

  #[tracing::instrument(skip_all)]
  pub async fn formula(
    &self,
    source: &DocResource,
    revision: ViewRevision,
    sheet_id: Uuid,
    row: u32,
    column: u32,
  ) -> AuthResult<FormulaDetail> {
    if row >= CellRange::MAX_ROWS || column >= CellRange::MAX_COLUMNS {
      return Err(invalid_range());
    }
    self
      .project(
        source,
        revision.history_id,
        Some(revision.revision_id),
        move |model, pointer| model.formula(pointer.revision_id, sheet_id, row, column, revision.language),
      )
      .await
  }

  #[tracing::instrument(skip_all)]
  pub async fn find(&self, source: &DocResource, revision: ViewRevision, query: FindQuery) -> AuthResult<FindResult> {
    if query.query.is_empty() || query.query.chars().count() > 256 {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_INVALID_COMMAND".into()));
    }
    self
      .project(
        source,
        revision.history_id,
        Some(revision.revision_id),
        move |model, _| model.find(&query, revision.language),
      )
      .await
  }

  #[tracing::instrument(skip_all)]
  pub async fn filter_choices(
    &self,
    source: &DocResource,
    revision: ViewRevision,
    sheet_id: Uuid,
    column: u32,
  ) -> AuthResult<FilterChoicesResult> {
    if column >= CellRange::MAX_COLUMNS {
      return Err(invalid_range());
    }
    self
      .project(
        source,
        revision.history_id,
        Some(revision.revision_id),
        move |model, _| model.filter_choices(sheet_id, column),
      )
      .await
  }
}

/// One decoded immutable workbook revision pinned for a single static output
/// (PDF export or anonymous public render). Shared across multiple Calc Tables
/// referencing the same workbook within that output so all cells reflect one
/// consistent revision without re-decoding.
pub(crate) struct PinnedWorkbook {
  pub sheets: Vec<myoxus_domain::workbook::SheetIdentity>,
  decoded: Arc<Decoded>,
}

impl PinnedWorkbook {
  pub(crate) async fn open(doc_id: Uuid, revision: super::WorkbookRevision) -> AuthResult<Self> {
    let _reader = READERS.try_acquire().map_err(|_| processing(WorkbookError::Busy))?;
    let revision_id = revision.revision_id;
    let sheets = revision.sheets.clone();
    let key = (doc_id, revision_id);
    let decoded = if let Some(current) = MODELS.get(&key).await {
      current
    } else {
      let decoded = run_worker(&WORKERS, Duration::from_secs(30), move || {
        Decoded::open(revision).map(Arc::new)
      })
      .await
      .map_err(processing)?;
      MODELS.insert(key, decoded.clone()).await;
      decoded
    };
    Ok(Self { sheets, decoded })
  }

  pub(crate) async fn static_tables(
    &self,
    selection: super::CalcRange,
    language: super::Language,
  ) -> AuthResult<Vec<yjs::PortableSnapshotBlock>> {
    let _reader = READERS.try_acquire().map_err(|_| processing(WorkbookError::Busy))?;
    let decoded = self.decoded.clone();
    run_worker(&WORKERS, Duration::from_secs(10), move || {
      Ok(decoded.static_tables(&selection, language))
    })
    .await
    .map_err(processing)?
  }
}

/// Extract bounded, visible-only plain text (visible sheet names and visible
/// formatted cell display values) from one immutable workbook revision for
/// full-text search indexing. Hidden/very-hidden sheets and raw formulas are
/// strictly excluded.
pub(crate) async fn extract_workbook_search_text(
  doc_id: Uuid,
  revision: super::WorkbookRevision,
) -> AuthResult<String> {
  let _reader = READERS.try_acquire().map_err(|_| processing(WorkbookError::Busy))?;
  let key = (doc_id, revision.revision_id);
  let decoded = if let Some(current) = MODELS.get(&key).await {
    current
  } else {
    let decoded = run_worker(&WORKERS, Duration::from_secs(30), move || {
      Decoded::open(revision).map(Arc::new)
    })
    .await
    .map_err(processing)?;
    MODELS.insert(key, decoded.clone()).await;
    decoded
  };
  run_worker(&WORKERS, Duration::from_secs(10), move || {
    Ok(decoded.search_plain_text())
  })
  .await
  .map_err(processing)
}
