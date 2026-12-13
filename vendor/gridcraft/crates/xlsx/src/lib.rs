//! Headless XLSX (SpreadsheetML) import and export.
//!
//! Clean-room implementation from ECMA-376 / ISO/IEC 29500 and observed behaviour. All entry
//! points work on byte slices (no file system access), so the crate builds for WebAssembly.
//!
//! Reading is lenient: unsupported or broken optional parts are skipped and reported in
//! [`ReadReport::warnings`]; only a missing/invalid package or workbook part is an error. Hostile
//! input is bounded: decompressed parts are capped at 512 MB (1 GB per package), cells outside
//! Excel's grid are dropped and XML nesting is limited.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod array_formula;
mod chart;
mod chartex;
mod controls;
mod drawing;
mod extlist;
mod feature_bags;
mod fmla;
mod omml;
mod package;
mod passthrough;
mod pivot;
mod python_part;
mod read;
mod richdata;
mod sheet_read;
mod sheet_write;
mod styles;
mod tables;
mod theme;
mod write;
mod xml;

use gridcraft_model::Workbook;

pub use package::{MAX_ENTRIES, MAX_PART, MAX_TOTAL, XML_LIMITS};
pub use passthrough::rebase_links;

// Myoxus: narrow output boundary for merging a cell into an existing package.
pub use craft_xlsx::encode_xstring;
pub use tables::{px_to_col_width, px_to_pt};
pub use write::METADATA as DYNAMIC_METADATA;

/// The same spelling and legacy intersection policy as the worksheet writer.
/// The flag says whether the result needs dynamic-array metadata.
pub fn cell_formula(
    wb: &Workbook,
    sheet: usize,
    at: gridcraft_core::CellRef,
    f: &gridcraft_model::Formula,
    functions: FunctionInfo,
) -> (String, bool) {
    if f.dynamic || wb.sheet(sheet).is_some_and(|s| s.spill_ranges.contains_key(&at)) {
        return (fmla::to_file(f), true);
    }
    match array_formula::export(wb, sheet, at, f, functions, &mut array_formula::NameCache::default()) {
        array_formula::Export::Legacy(e) => (fmla::to_file(&gridcraft_model::Formula::from_expr(e)), false),
        array_formula::Export::Dynamic => (fmla::to_file(f), true),
        array_formula::Export::Unchanged => (fmla::to_file(f), false),
    }
}

/// Errors from reading or writing files.
#[derive(Debug, thiserror::Error)]
pub enum IoError {
    #[error("the file is not a valid zip package: {0}")]
    Zip(String),
    #[error("the file contains invalid XML: {0}")]
    Xml(String),
    #[error("the file is not a valid spreadsheet: {0}")]
    Format(String),
    #[error("the file is too large: {0}")]
    TooLarge(String),
}

/// What a lenient read skipped or repaired.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReadReport {
    pub warnings: Vec<String>,
}

impl ReadReport {
    pub(crate) fn warn(&mut self, msg: impl Into<String>) {
        let m = msg.into();
        if self.warnings.len() < 1000 && !self.warnings.contains(&m) {
            self.warnings.push(m);
        }
    }
}

/// What reading and writing formulas needs to know about worksheet functions. The function
/// library sits beside this crate (format crates depend only on core, formula and model), so the
/// caller supplies its answers; the engine passes the library's.
///
/// It decides how legacy formulas (saved without dynamic-array metadata) are read with Excel's
/// implicit `@`, and which formulas are saved with dynamic-array metadata.
#[derive(Clone, Copy, Debug)]
pub struct FunctionInfo {
    /// Whether `name` (upper case, without `_xlfn.`) is a built-in worksheet function rather than
    /// an add-in, VBA or LAMBDA function.
    pub is_builtin: fn(&str) -> bool,
    /// Whether parameter `i` of the built-in function `name` takes a single value, as opposed to
    /// a reference or array taken as a whole.
    pub is_scalar_arg: fn(&str, usize) -> bool,
}

impl Default for FunctionInfo {
    /// Without the function library: every name counts as built in, and this crate's table of
    /// reference- and array-taking parameters alone decides parameter types.
    fn default() -> Self {
        FunctionInfo { is_builtin: |_| true, is_scalar_arg: |_, _| true }
    }
}

/// Reads an `.xlsx` / `.xlsm` / `.xltx` / `.xltm` package (the workbook part is found through the
/// package relationships, so every main-part content type is accepted), with the default
/// [`FunctionInfo`].
pub fn read_xlsx(bytes: &[u8]) -> Result<(Workbook, ReadReport), IoError> {
    read::read_xlsx(bytes, ReadOptions::default())
}

/// Caller-supplied function facts for [`read_xlsx_with`]: both legacy-formula [`FunctionInfo`]
/// and Google Sheets export unwrap predicate (`#2871`).
#[derive(Clone, Copy, Default)]
pub struct ReadOptions<'a> {
    pub functions: FunctionInfo,
    pub known_function: Option<&'a dyn Fn(&str) -> bool>,
}

impl<'a> From<FunctionInfo> for ReadOptions<'a> {
    fn from(functions: FunctionInfo) -> Self {
        Self { functions, known_function: None }
    }
}

impl<'a> From<(FunctionInfo, &'a dyn Fn(&str) -> bool)> for ReadOptions<'a> {
    fn from((functions, known): (FunctionInfo, &'a dyn Fn(&str) -> bool)) -> Self {
        Self { functions, known_function: Some(known) }
    }
}

impl<'a, F: Fn(&str) -> bool> From<&'a F> for ReadOptions<'a> {
    fn from(known: &'a F) -> Self {
        Self { functions: FunctionInfo::default(), known_function: Some(known) }
    }
}

/// [`read_xlsx`] with caller-supplied function facts and/or Google Sheets export unwrap predicate (#2871).
pub fn read_xlsx_with<'a>(bytes: &[u8], opts: impl Into<ReadOptions<'a>>) -> Result<(Workbook, ReadReport), IoError> {
    read::read_xlsx(bytes, opts.into())
}

/// The part of a zip package that declares more than [`MAX_PART`] unpacked bytes, with that size:
/// what an [`IoError::TooLarge`] from reading the package is about when one part is too large.
pub fn oversized_part(bytes: &[u8]) -> Option<(String, u64)> {
    package::oversized_part(bytes)
}

/// Which member of the SpreadsheetML family a package is saved as. Only the content type of the
/// workbook part differs (ECMA-376 Part 1 Workbook part; MS-OI29500 adds the macro-enabled types).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum XlsxKind {
    /// `.xlsx`
    #[default]
    Workbook,
    /// `.xlsm`
    MacroWorkbook,
    /// `.xltx`
    Template,
    /// `.xltm`
    MacroTemplate,
}

impl XlsxKind {
    /// The kind a file name's extension asks for; anything else is a plain workbook.
    pub fn from_path(path: &str) -> XlsxKind {
        let ext = std::path::Path::new(path).extension().and_then(std::ffi::OsStr::to_str).unwrap_or_default().to_ascii_lowercase();
        match ext.as_str() {
            "xlsm" => XlsxKind::MacroWorkbook,
            "xltx" => XlsxKind::Template,
            "xltm" => XlsxKind::MacroTemplate,
            _ => XlsxKind::Workbook,
        }
    }

    /// Content type of `/xl/workbook.xml`.
    pub fn main_content_type(self) -> &'static str {
        match self {
            XlsxKind::Workbook => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml",
            XlsxKind::MacroWorkbook => "application/vnd.ms-excel.sheet.macroEnabled.main+xml",
            XlsxKind::Template => "application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml",
            XlsxKind::MacroTemplate => "application/vnd.ms-excel.template.macroEnabled.main+xml",
        }
    }

    /// Whether this kind may carry a VBA project (`.xlsm`, `.xltm`).
    pub fn is_macro_enabled(self) -> bool {
        matches!(self, XlsxKind::MacroWorkbook | XlsxKind::MacroTemplate)
    }
}

/// Writes a workbook as an `.xlsx` package, or as an `.xlsm` one when it holds a VBA project,
/// with the default [`FunctionInfo`].
pub fn write_xlsx(wb: &Workbook) -> Result<Vec<u8>, IoError> {
    let kind = if wb.vba_project.is_some() { XlsxKind::MacroWorkbook } else { XlsxKind::Workbook };
    write::write_xlsx(wb, kind, FunctionInfo::default())
}

/// Writes a workbook as the given member of the `.xlsx` family, with the default [`FunctionInfo`].
pub fn write_xlsx_as(wb: &Workbook, kind: XlsxKind) -> Result<Vec<u8>, IoError> {
    write::write_xlsx(wb, kind, FunctionInfo::default())
}

/// [`write_xlsx_as`] with the function library's facts.
pub fn write_xlsx_with(wb: &Workbook, kind: XlsxKind, functions: FunctionInfo) -> Result<Vec<u8>, IoError> {
    write::write_xlsx(wb, kind, functions)
}

/// Writes a workbook as the given member of the `.xlsx` family for the file `book_name` (a bare
/// file name, used for the workbook in a PivotChart's link to its PivotTable).
pub fn write_xlsx_named(wb: &Workbook, kind: XlsxKind, book_name: &str) -> Result<Vec<u8>, IoError> {
    write::write_xlsx_named(wb, kind, Some(book_name))
}

/// Writes a workbook with caller-supplied function facts and file name.
pub fn write_xlsx_named_with(wb: &Workbook, kind: XlsxKind, book_name: &str, functions: FunctionInfo) -> Result<Vec<u8>, IoError> {
    write::write_xlsx_named_with(wb, kind, Some(book_name), functions)
}
