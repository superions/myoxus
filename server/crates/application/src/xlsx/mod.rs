// SPDX-License-Identifier: AGPL-3.0-or-later

//! Headless XLSX package handling. Only the adapter works with GridCraft models.
mod adapter;
pub mod address;
pub use adapter::{Function, Language, WorkbookFunctionEntry, function_catalog as workbook_functions_catalog};
pub use address::{
  A1Range, AddressError, CellAddress, CsvExport, CsvExportOptions, CsvImportOptions, CsvMatrix, MAX_CSV_BYTES,
  MAX_CSV_CELLS, column_to_letters, format_cell, format_range, format_sheet_range, letters_to_column, parse_a1_cell,
  parse_a1_range, parse_csv_matrix, quote_sheet_name, resolve_cell_target, resolve_range_target, resolve_visible_sheet,
  sheet_to_csv, unquote_sheet_name, validate_sheet_name, workbook_from_csv,
};
mod calc_table;
pub use calc_table::{CalcBinding, CalcLink, CalcRange, CalcTable, InlineScope};
mod command;
mod mutation;
pub use command::{
  AutoFilterCommand, Block, BorderPreset, CellCommand, CellInput, CfColorScalePreset, CfHighlightOp, CfHighlightPreset,
  ConditionalFormatCommand, DecimalStep, MergeMode, NumberPreset, ReplaceCommand, SortKey, StyleChange, WorkbookEdit,
};
pub use mutation::{
  MAX_BATCH_COMMANDS, Publication, SheetCommand, StructureCommand, StructureImpact, VerifiedRevision, WorkbookCommit,
  WorkbookMutation, WorkbookOperation, WorkbookOutcome, WorkbookRequest, WorkbookWrite,
};
mod import;
mod lifecycle;
pub use import::{ImportReceipt, ImportSource, WorkbookImport, WorkbookImportError};
mod service;
pub mod view;
pub use lifecycle::WorkbookSeed;
pub use lifecycle::advance_signal;
pub use service::{WorkbookRevision, WorkbookSelection, WorkbookService};
pub use view::WorkbookPointer;

use std::time::Duration;

use bytes::Bytes;
use tokio::sync::Semaphore;

pub const MAX_XLSX_BYTES: usize = 32 << 20;
pub const XLSX_MIME: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
static WORKERS: Semaphore = Semaphore::const_new(2);

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum WorkbookError {
  #[error("invalid workbook package")]
  InvalidPackage,
  #[error("expected an XLSX workbook")]
  WrongFormat,
  #[error("encrypted and binary workbooks are unsupported")]
  EncryptedOrBinary,
  #[error("macro-enabled workbooks are unsupported")]
  Macros,
  #[error("signed workbooks are read-only")]
  SignedReadOnly,
  #[error("workbook exceeds processing limits")]
  LimitExceeded,
  #[error("could not produce a valid workbook")]
  InvalidOutput,
  #[error("workbook workers are busy")]
  Busy,
  #[error("workbook processing timed out")]
  TimedOut,
  #[error("workbook worker failed")]
  WorkerFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetVisibility {
  Visible,
  Hidden,
  VeryHidden,
}

/// Private import metadata. Even the names of hidden sheets must stay out of previews.
pub struct SheetInventory {
  pub file_id: u32,
  pub name: String,
  pub visibility: SheetVisibility,
  pub tables: usize,
  pub formulas: usize,
  pub conditional_formats: usize,
  pub objects: usize,
}

pub struct WorkbookInventory {
  pub sheets: Vec<SheetInventory>,
  pub defined_names: usize,
  pub formats: usize,
  pub external_targets: usize,
  pub signed: bool,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkbookLimitation {
  SignedReadOnly,
  CachedResultsOnly,
  ExternalDataDisabled,
  EmbeddedObjectsDisabled,
  UnsupportedFunctions,
  UnsupportedFeatures,
  PictureOmitted,
}

pub struct PreviewCell {
  pub row: u32,
  pub column: u32,
  pub text: String,
  pub thumbnail_webp: Option<Bytes>,
}

pub struct SheetPreview {
  pub name: String,
  pub cells: Vec<PreviewCell>,
}

pub struct WorkbookPreview {
  pub sheets: Vec<SheetPreview>,
  pub truncated: bool,
  pub limitations: std::collections::BTreeSet<WorkbookLimitation>,
}

/// Deliberately not serializable. Only the preview may cross a preview route.
pub struct PreparedWorkbook {
  original: Bytes,
  pub inventory: WorkbookInventory,
  pub preview: WorkbookPreview,
}

impl PreparedWorkbook {
  pub fn original(&self) -> &Bytes {
    &self.original
  }
}

/// A dropped or timed-out request cannot cancel an already running blocking job.
/// The permit must remain owned by that job through its last allocation.
async fn run_worker<T: Send + 'static>(
  workers: &'static Semaphore,
  timeout: Duration,
  work: impl FnOnce() -> Result<T, WorkbookError> + Send + 'static,
) -> Result<T, WorkbookError> {
  let permit = workers.try_acquire().map_err(|_| WorkbookError::Busy)?;
  let task = tokio::task::spawn_blocking(move || {
    let _permit = permit;
    work()
  });
  tokio::time::timeout(timeout, task)
    .await
    .map_err(|_| WorkbookError::TimedOut)?
    .map_err(|_| WorkbookError::WorkerFailed)?
}

/// Check transport metadata before dispatch. The package itself must independently
/// declare and resolve an XLSX workbook and all of its worksheets.
#[tracing::instrument(skip_all, fields(byte_len = bytes.len()))]
pub async fn prepare_xlsx(bytes: Bytes, filename: &str, mime: Option<&str>) -> Result<PreparedWorkbook, WorkbookError> {
  if bytes.len() > MAX_XLSX_BYTES {
    return Err(WorkbookError::LimitExceeded);
  }
  if !filename
    .rsplit_once('.')
    .is_some_and(|(stem, ext)| !stem.is_empty() && ext.eq_ignore_ascii_case("xlsx"))
    || mime.is_some_and(|m| {
      let m = m.split(';').next().unwrap_or_default().trim();
      !m.is_empty() && !m.eq_ignore_ascii_case(XLSX_MIME) && !m.eq_ignore_ascii_case("application/octet-stream")
    })
  {
    return Err(WorkbookError::WrongFormat);
  }
  run_worker(&WORKERS, Duration::from_secs(30), move || adapter::prepare(bytes)).await
}

/// Create the initial package for a native workbook, verifying it with the import reader.
pub fn blank_workbook() -> Result<Vec<u8>, WorkbookError> {
  adapter::blank()
}

/// Port implemented by the API transport layer to broadcast committed workbook
/// lifecycle deltas and `myoxus:workbook` Yjs signals to live Web/Electron clients.
#[async_trait::async_trait]
pub trait WorkbookLivePublisher: Send + Sync {
  async fn publish_lifecycle_commit(
    &self,
    workspace_id: uuid::Uuid,
    actor_id: uuid::Uuid,
    commit: &crate::doc::PageLifecycleCommit,
  );
  async fn publish_workbook_signal(
    &self,
    workspace_id: uuid::Uuid,
    doc_id: uuid::Uuid,
    external_id: &str,
    actor_id: uuid::Uuid,
  );
}

#[cfg(test)]
mod tests {
  use super::*;

  #[tokio::test]
  async fn a_detached_parser_still_occupies_its_worker() {
    static SINGLE: Semaphore = Semaphore::const_new(1);
    for cancel in [false, true] {
      let (started, ready) = tokio::sync::oneshot::channel();
      let (release, wait) = std::sync::mpsc::channel();
      let timeout = if cancel {
        Duration::from_secs(30)
      } else {
        Duration::from_millis(10)
      };
      let task = tokio::spawn(run_worker(&SINGLE, timeout, move || {
        let _ = started.send(());
        let _ = wait.recv_timeout(Duration::from_secs(5));
        Ok(())
      }));
      ready.await.unwrap();
      if cancel {
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
      } else {
        assert_eq!(task.await.unwrap(), Err(WorkbookError::TimedOut));
      }
      assert_eq!(run_worker(&SINGLE, timeout, || Ok(())).await, Err(WorkbookError::Busy));
      release.send(()).unwrap();
      drop(SINGLE.acquire().await.unwrap());
      assert_eq!(run_worker(&SINGLE, Duration::from_secs(5), || Ok(())).await, Ok(()));
    }
  }
}
