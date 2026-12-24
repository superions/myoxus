// SPDX-License-Identifier: AGPL-3.0-or-later
//! Neutral pure Notion format parser, CSV table decoder, and Yjs body converter.
//!
//! This module sits alongside [`crate::markdown`] as a product-neutral format
//! boundary shared by both single-database Notion import/export
//! (`database/import_export/notion_import`) and full Notion Workspace
//! ZIP import (`workspace_import`).
//!
//! ## Architectural invariants
//!
//! - **Zero database coupling:** Must not import from the Database application
//!   or domain subsystems. Projection from [`NotionDocument`] into
//!   `DatabaseSnapshot` belongs strictly in `database/import_export/notion_import`.
//! - **Zero RAM asset buffering in body conversion:** Page-body conversion
//!   consumes metadata-only `asset_sizes: &BTreeMap<String, u64>` plus a narrow
//!   [`NotionUriResolver`] instead of raw `Vec<u8>` file payloads.
//! - **No UI / editor runtime coupling:** Pure server-side parsing and Yjs
//!   block emission through [`yjs::YjsDocumentBuilder`] and [`yjs::markdown`].

pub mod body;
pub mod csv;
pub mod parser;

pub use body::{
  NotionUriResolver, PageBodyContext, PageBodyConversion, convert_page_body, extract_page_body, extract_page_title,
};
pub use csv::{
  NotionCsvParseLimits, NotionCsvParseOutcome, NotionCsvRowBody, parse_notion_csv, parse_notion_csv_with_bodies,
};
pub use parser::{derive_page_id_from_path, parse_notion_html, parse_notion_html_page, parse_notion_zip};

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Stable diagnostic codes emitted by the Notion pipeline.
///
/// Every code is `MIX_DATABASE_NOTION_*` so single-database and workspace
/// consumers share one stable vocabulary. Do not rename emitted strings without
/// updating `docs/dev/server/databases-import-export.md` and i18n keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum NotionDiagnosticCode {
  /// Notion construct has no Myoxus equivalent and is retained only through
  /// its structured diagnostic and any explicitly safe readable fallback.
  Unsupported,
  /// Notion construct was downgraded to a less-fidelity Myoxus equivalent
  /// (e.g. Notion `verification` becomes Myoxus `text`).
  PropertyDowngraded,
  /// Notion page mention link was dropped because the referenced page is
  /// not part of the import payload.
  DroppedPageMention,
  /// Notion page emoji / cover image was dropped (Myoxus does not store
  /// page iconography on Database rows).
  DroppedPageIconography,
  /// Notion page permissions were dropped.
  DroppedPagePermissions,
  /// Notion verification status was dropped.
  DroppedVerificationStatus,
  /// Notion inline / sub-page database was dropped because this bounded
  /// importer materializes only top-level Databases.
  DroppedInlineDatabase,
  /// Notion ZIP archive could not be opened or read.
  ZipParseFailed,
  /// Notion HTML page could not be parsed.
  HtmlParseFailed,
  /// Notion HTML page was syntactically valid but contained no recognizable
  /// database table (caller passed unrelated HTML).
  HtmlInvalid,
  /// Notion relation column was downgraded to a text column because the
  /// referenced database is not part of the same import payload.
  RelationDegraded,
  /// Notion rollup column was downgraded to a text column because the
  /// referenced relation is not part of the same import payload.
  RollupDegraded,
  /// Notion formula column was downgraded to a text column because Myoxus
  /// does not run Notion's formula language.
  FormulaDegraded,
  /// Notion people / user column was downgraded to a text column with the
  /// display names because user identities do not transfer between
  /// workspaces.
  PeopleDegraded,
  /// Notion files column reference could not be matched to a file inside
  /// the upload payload (the file is referenced but not included).
  MissingFile,
  /// Notion select / status option names collided after trimming; the
  /// second one was renamed to keep the import honest.
  DuplicateOptionName,
  /// Notion page title was empty after trimming; the row was given a
  /// fallback title (the page slug, or the row position).
  EmptyTitleFallback,
  /// Notion synced block content could not be expanded because the
  /// source block is not part of the import.
  DroppedSyncedBlock,
  /// Notion DateTime cell value could not be parsed as a date, date-time
  /// or timezone-bearing instant; the cell fell back to a per-row
  /// diagnostic and the field downgraded to `Text` if every cell failed.
  DateTimeInvalid,
  /// Notion same-database relation referenced a row id that could not be
  /// resolved inside the imported payload; the cell fell back to
  /// readable text and the value was not imported as a relation link.
  RelationTargetUnresolved,
  /// Notion view metadata (Board / Gallery / Calendar / Timeline) had no
  /// enough source metadata to be mapped to a Myoxus view config;
  /// the view was created as a Table and the loss was surfaced.
  ViewUnsupported,
  /// Notion template-like structure was detected but could not be
  /// represented as a Myoxus row template because required field defaults
  /// were missing or ambiguous.
  TemplateUnsupported,
  /// Notion People column referenced an identity that does not match any
  /// active workspace member; the cell value preserves the Notion display
  /// text instead of inventing a workspace user.
  PeopleUnmatched,
  /// Notion People column matched more than one workspace member for the
  /// same display identity; the cell value preserves the display text
  /// and the ambiguous match is surfaced for the user to resolve.
  PeopleAmbiguous,
  /// Notion People column resolved to a single active workspace member;
  /// the cell was updated to a `Users` cell value and the matched
  /// display name / handle is recorded alongside the row id.
  PeopleMatched,
  /// Notion relation property did not target a database that is part of
  /// the imported payload; the field is downgraded to `Text` and the
  /// readable target name is preserved.
  RelationCrossDatabase,
  /// Notion Files asset entry could not be validated (unsafe path,
  /// oversize entry, oversize cumulative bytes, unsupported MIME or
  /// malformed metadata). The cell preserves the original path and the
  /// reason for rejection is surfaced.
  AssetRejected,
  /// Notion Files asset entry was missing from the uploaded payload even
  /// though the row reference it. The cell preserves the original path
  /// and a workspace blob must be uploaded separately to resolve it.
  AssetMissing,
  /// Notion rollup column was successfully mapped to a real Myoxus
  /// Rollup over a same-database relation. This is informational; the
  /// rollup field is created, the source relation is preserved and the
  /// aggregate is recorded.
  RollupImported,
  /// Notion ZIP asset was successfully handed to the workspace blob
  /// store under a stable workspace-scoped key. The cell value's
  /// `blob_key` is rewritten to point at the new blob.
  AssetMaterialized,
  /// A Database Row had no unambiguous Page entry in the source archive and
  /// therefore remains documentless.
  PageBodyMissing,
  /// More than one archive entry resolved to the Row's normalized Page id.
  PageBodyAmbiguous,
  /// A Page-body construct could not be represented by the bounded converter.
  PageBodyUnsupported,
}

impl NotionDiagnosticCode {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::Unsupported => "MIX_DATABASE_NOTION_UNSUPPORTED",
      Self::PropertyDowngraded => "MIX_DATABASE_NOTION_PROPERTY_DOWNGRADED",
      Self::DroppedPageMention => "MIX_DATABASE_NOTION_DROPPED_PAGE_MENTION",
      Self::DroppedPageIconography => "MIX_DATABASE_NOTION_DROPPED_PAGE_ICONOGRAPHY",
      Self::DroppedPagePermissions => "MIX_DATABASE_NOTION_DROPPED_PAGE_PERMISSIONS",
      Self::DroppedVerificationStatus => "MIX_DATABASE_NOTION_DROPPED_VERIFICATION_STATUS",
      Self::DroppedInlineDatabase => "MIX_DATABASE_NOTION_DROPPED_INLINE_DATABASE",
      Self::ZipParseFailed => "MIX_DATABASE_NOTION_ZIP_PARSE_FAILED",
      Self::HtmlParseFailed => "MIX_DATABASE_NOTION_HTML_PARSE_FAILED",
      Self::HtmlInvalid => "MIX_DATABASE_NOTION_HTML_INVALID",
      Self::RelationDegraded => "MIX_DATABASE_NOTION_RELATION_DEGRADED",
      Self::RollupDegraded => "MIX_DATABASE_NOTION_ROLLUP_DEGRADED",
      Self::FormulaDegraded => "MIX_DATABASE_NOTION_FORMULA_DEGRADED",
      Self::PeopleDegraded => "MIX_DATABASE_NOTION_PEOPLE_DEGRADED",
      Self::DuplicateOptionName => "MIX_DATABASE_NOTION_DUPLICATE_OPTION_NAME",
      Self::EmptyTitleFallback => "MIX_DATABASE_NOTION_EMPTY_TITLE_FALLBACK",
      Self::DroppedSyncedBlock => "MIX_DATABASE_NOTION_DROPPED_SYNCED_BLOCK",
      Self::MissingFile => "MIX_DATABASE_NOTION_MISSING_FILE",
      Self::DateTimeInvalid => "MIX_DATABASE_NOTION_DATETIME_INVALID",
      Self::RelationTargetUnresolved => "MIX_DATABASE_NOTION_RELATION_TARGET_UNRESOLVED",
      Self::ViewUnsupported => "MIX_DATABASE_NOTION_VIEW_UNSUPPORTED",
      Self::TemplateUnsupported => "MIX_DATABASE_NOTION_TEMPLATE_UNSUPPORTED",
      Self::PeopleUnmatched => "MIX_DATABASE_NOTION_PEOPLE_UNMATCHED",
      Self::PeopleAmbiguous => "MIX_DATABASE_NOTION_PEOPLE_AMBIGUOUS",
      Self::PeopleMatched => "MIX_DATABASE_NOTION_PEOPLE_MATCHED",
      Self::RelationCrossDatabase => "MIX_DATABASE_NOTION_RELATION_CROSS_DATABASE",
      Self::AssetRejected => "MIX_DATABASE_NOTION_ASSET_REJECTED",
      Self::AssetMissing => "MIX_DATABASE_NOTION_ASSET_MISSING",
      Self::RollupImported => "MIX_DATABASE_NOTION_ROLLUP_IMPORTED",
      Self::AssetMaterialized => "MIX_DATABASE_NOTION_ASSET_MATERIALIZED",
      Self::PageBodyMissing => "MIX_DATABASE_NOTION_PAGE_BODY_MISSING",
      Self::PageBodyAmbiguous => "MIX_DATABASE_NOTION_PAGE_BODY_AMBIGUOUS",
      Self::PageBodyUnsupported => "MIX_DATABASE_NOTION_PAGE_BODY_UNSUPPORTED",
    }
  }
}

impl std::fmt::Display for NotionDiagnosticCode {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str(self.as_str())
  }
}

/// Severity bucket so consumers can render the matching tone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotionDiagnosticSeverity {
  Info,
  Warning,
  Error,
}

impl NotionDiagnosticSeverity {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::Info => "info",
      Self::Warning => "warning",
      Self::Error => "error",
    }
  }
}

/// A single Notion import diagnostic carrying a JSON-Path-style locator,
/// stable code, and human-readable message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotionDiagnostic {
  pub code: String,
  pub severity: NotionDiagnosticSeverity,
  pub path: String,
  pub message: String,
}

impl NotionDiagnostic {
  pub fn new(
    code: NotionDiagnosticCode,
    severity: NotionDiagnosticSeverity,
    path: impl Into<String>,
    message: impl Into<String>,
  ) -> Self {
    Self {
      code: code.as_str().to_string(),
      severity,
      path: path.into(),
      message: message.into(),
    }
  }
}

/// Page body payload attached to a Notion database row or standalone page.
///
/// HTML exports populate `html_fragment` (`markdown: None`); Markdown+CSV
/// exports populate `markdown: Some(...)` so row bodies convert directly
/// through [`yjs::markdown`] without a lossy HTML intermediate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotionPageBody {
  /// Original bounded archive entry path used for diagnostics and relative assets.
  pub entry_path: String,
  /// Sanitized HTML body subtree without scripts, styles, or Database chrome.
  pub html_fragment: String,
  /// Optional raw Markdown source for Markdown+CSV Notion row bodies.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub markdown: Option<String>,
}

impl NotionPageBody {
  pub fn html(entry_path: impl Into<String>, html_fragment: impl Into<String>) -> Self {
    Self {
      entry_path: entry_path.into(),
      html_fragment: html_fragment.into(),
      markdown: None,
    }
  }

  pub fn markdown(entry_path: impl Into<String>, markdown: impl Into<String>) -> Self {
    Self {
      entry_path: entry_path.into(),
      html_fragment: String::new(),
      markdown: Some(markdown.into()),
    }
  }
}

/// A single Notion page that is also a row in a Notion database.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotionRow {
  /// Stable id derived from the Notion page id. Used for cross-references
  /// and for the local-id in downstream projection.
  pub page_id: String,
  /// Title of the page (the row title in Notion).
  pub title: String,
  /// Notion page icon (emoji or external URL).
  pub icon: Option<String>,
  /// Notion page cover URL.
  pub cover_url: Option<String>,
  /// Present only when an archive Page entry matched this Row unambiguously.
  #[serde(default)]
  pub page_body: Option<NotionPageBody>,
  /// Properties aligned with the owning [`NotionDocument::properties`] schema.
  pub properties: Vec<NotionProperty>,
}

impl NotionRow {
  pub fn property(&self, name: &str) -> Option<&NotionProperty> {
    self.properties.iter().find(|property| property.name == name)
  }
}

/// One column/cell in a Notion database.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotionProperty {
  pub name: String,
  pub kind: NotionPropertyKind,
  /// Original raw text value (useful for diagnostics and text fallbacks).
  pub raw_text: Option<String>,
  /// Inline formatting captured from Notion HTML/CSV for rich-text properties.
  pub rich_text: Vec<NotionRichTextInline>,
  /// True when source formatting was readable but outside the canonical cell schema.
  pub rich_text_lossy: bool,
  /// For `Select` / `MultiSelect` / `Status`, the option names.
  pub select_options: Vec<String>,
  /// For `Date` / `DateTime`, the start / end ISO-8601 strings.
  pub date_start: Option<String>,
  pub date_end: Option<String>,
  /// For `Number`, the parsed finite number.
  pub number: Option<f64>,
  /// For `Checkbox`.
  pub checkbox: Option<bool>,
  /// For `Relation`, the referenced Notion page ids.
  pub relation_targets: Vec<String>,
  /// For `Rollup`, the aggregate hint Notion reported.
  pub rollup_aggregate: Option<String>,
  /// For `Files` / `FilesV2`, the asset paths inside the archive (or URLs).
  pub file_paths: Vec<String>,
  /// For `Url` / `Email` / `Phone`, the parsed value.
  pub url: Option<String>,
  pub email: Option<String>,
  pub phone: Option<String>,
  /// For `People`, the Notion user display names / handles.
  pub people: Vec<String>,
  /// Explicit tag list when carried separately from `select_options`.
  pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NotionRichTextInline {
  Text {
    text: String,
    marks: Vec<NotionRichTextMark>,
  },
  HardBreak,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NotionRichTextMark {
  Bold,
  Italic,
  Strike,
  Code,
  Link { href: String },
}

impl NotionProperty {
  pub fn text(name: impl Into<String>, raw: impl Into<String>) -> Self {
    Self {
      name: name.into(),
      kind: NotionPropertyKind::RichText,
      raw_text: Some(raw.into()),
      rich_text: Vec::new(),
      rich_text_lossy: false,
      select_options: Vec::new(),
      date_start: None,
      date_end: None,
      number: None,
      checkbox: None,
      relation_targets: Vec::new(),
      rollup_aggregate: None,
      file_paths: Vec::new(),
      url: None,
      email: None,
      phone: None,
      people: Vec::new(),
      tags: Vec::new(),
    }
  }

  pub fn title(name: impl Into<String>, raw: impl Into<String>) -> Self {
    Self {
      name: name.into(),
      kind: NotionPropertyKind::Title,
      raw_text: Some(raw.into()),
      rich_text: Vec::new(),
      rich_text_lossy: false,
      select_options: Vec::new(),
      date_start: None,
      date_end: None,
      number: None,
      checkbox: None,
      relation_targets: Vec::new(),
      rollup_aggregate: None,
      file_paths: Vec::new(),
      url: None,
      email: None,
      phone: None,
      people: Vec::new(),
      tags: Vec::new(),
    }
  }

  pub fn with_kind(mut self, kind: NotionPropertyKind) -> Self {
    self.kind = kind;
    self
  }
}

/// Notion property kinds recognized by the HTML and CSV parsers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotionPropertyKind {
  Title,
  RichText,
  Number,
  Checkbox,
  Select,
  MultiSelect,
  Status,
  Date,
  DateTime,
  Url,
  Email,
  Phone,
  People,
  Files,
  Relation,
  Rollup,
  Formula,
  Verification,
  CreatedTime,
  CreatedBy,
  LastEditedTime,
  LastEditedBy,
}

/// A parsed Notion database: columns, rows, and optional page bodies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotionDocument {
  /// Stable Notion database id.
  pub database_id: String,
  /// Database title.
  pub title: String,
  /// Optional database description.
  pub description: Option<String>,
  /// Properties (columns) in Notion order.
  pub properties: Vec<NotionProperty>,
  /// Rows of the database in source order.
  pub rows: Vec<NotionRow>,
}

impl NotionDocument {
  pub fn title_property(&self) -> Option<&NotionProperty> {
    self
      .properties
      .iter()
      .find(|property| property.kind == NotionPropertyKind::Title)
  }
}

/// Output from single-buffer HTML/ZIP parsing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotionParseResult {
  pub databases: Vec<NotionDocument>,
  pub diagnostics: Vec<NotionDiagnostic>,
  pub source: NotionSource,
  pub assets: BTreeMap<String, Vec<u8>>,
}

/// Input flavor recorded for traceability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotionSource {
  Zip,
  Html,
  Csv,
}

impl NotionSource {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::Zip => "notion-zip",
      Self::Html => "notion-html",
      Self::Csv => "notion-csv",
    }
  }
}

/// True when a Notion cell path refers to the same file as an archive entry path.
///
/// Matches by full equality first, then trailing path-segment suffix overlap so
/// `lamp.png` matches `assets/lamp.png` without colliding on partial basenames
/// such as `amp.png`.
pub fn matches_asset_path(cell_path: &str, archive_path: &str) -> bool {
  if cell_path.is_empty() || archive_path.is_empty() {
    return false;
  }
  if cell_path == archive_path {
    return true;
  }
  let cell_tail = cell_path.trim_start_matches('/');
  let arc_tail = archive_path.trim_start_matches('/');
  suffix_matches_boundary(cell_tail, arc_tail) || suffix_matches_boundary(arc_tail, cell_tail)
}

fn suffix_matches_boundary(longer: &str, shorter: &str) -> bool {
  if longer == shorter {
    return true;
  }
  let Some(prefix) = longer.strip_suffix(shorter) else {
    return false;
  };
  prefix.ends_with('/')
}

/// Return `true` when `href` starts with Myoxus's internal portable snapshot
/// URI prefixes (`myoxus-snapshot-document:` / `myoxus-snapshot-asset:`), which
/// untrusted Notion source content must never forge.
pub fn is_reserved_snapshot_uri(href: &str) -> bool {
  let lower = href.trim().to_ascii_lowercase();
  lower.starts_with("myoxus-snapshot-document:") || lower.starts_with("myoxus-snapshot-asset:")
}

/// Return `true` when `href` is an explicit external link using an allowed safe
/// scheme (`http:`, `https:`, `mailto:`) and contains no ASCII control
/// characters or backslashes.
pub fn is_safe_external_href(href: &str) -> bool {
  let trimmed = href.trim();
  if trimmed.is_empty() || trimmed.chars().any(char::is_control) || trimmed.contains('\\') {
    return false;
  }
  let lower = trimmed.to_ascii_lowercase();
  lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")
}

/// Return `true` when `href` is either a safe external URL (`http://`,
/// `https://`, `mailto:`), a fragment (`#...`), or a scheme-free relative path
/// free of protocol-relative prefixes (`//...`), control characters, and
/// backslashes.
///
/// Rejects `javascript:`, `vbscript:`, `data:`, `file:`, authority-less
/// `http:foo`, protocol-relative `//evil.example`, forged `myoxus-snapshot-*`
/// URIs, and control-character obfuscated schemes (`java\tscript:`).
pub fn is_safe_link_href(href: &str) -> bool {
  let trimmed = href.trim();
  if trimmed.is_empty()
    || trimmed.starts_with("//")
    || trimmed.chars().any(char::is_control)
    || trimmed.contains('\\')
    || is_reserved_snapshot_uri(trimmed)
  {
    return false;
  }
  if trimmed.starts_with('#') {
    return true;
  }
  let first = trimmed.split(['/', '?', '#']).next().unwrap_or_default();
  if first.contains(':') {
    return is_safe_external_href(trimmed);
  }
  true
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn matches_asset_path_checks_segment_boundaries() {
    assert!(matches_asset_path("lamp.png", "lamp.png"));
    assert!(matches_asset_path("lamp.png", "assets/lamp.png"));
    assert!(matches_asset_path("assets/lamp.png", "lamp.png"));
    assert!(matches_asset_path("img/lamp.png", "Notion Export/assets/img/lamp.png"));
    assert!(!matches_asset_path("amp.png", "assets/lamp.png"));
    assert!(!matches_asset_path("", "lamp.png"));
  }

  #[test]
  fn safe_link_href_blocks_dangerous_and_obfuscated_schemes() {
    assert!(is_safe_link_href("https://example.test/docs"));
    assert!(is_safe_link_href("http://example.test"));
    assert!(is_safe_link_href("mailto:team@example.test"));
    assert!(is_safe_link_href("#section-1"));
    assert!(is_safe_link_href("Folder/Page%201111.html"));

    assert!(!is_safe_link_href("javascript:alert(1)"));
    assert!(!is_safe_link_href("  JaVaScRiPt:alert(1)"));
    assert!(!is_safe_link_href("java\tscript:alert(1)"));
    assert!(!is_safe_link_href("java\nscript:alert(1)"));
    assert!(!is_safe_link_href("vbscript:msgbox(1)"));
    assert!(!is_safe_link_href("data:text/html,<script>alert(1)</script>"));
    assert!(!is_safe_link_href("file:///etc/passwd"));
    assert!(!is_safe_link_href("//evil.example/phish"));
    assert!(!is_safe_link_href("http:alert(1)"));
    assert!(!is_safe_link_href("https:foo"));
    assert!(!is_safe_link_href("myoxus-snapshot-document:evil"));
    assert!(!is_safe_link_href("myoxus-snapshot-asset:evil"));
    assert!(!is_safe_link_href(""));
  }
}
