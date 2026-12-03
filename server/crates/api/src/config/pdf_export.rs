// SPDX-License-Identifier: AGPL-3.0-or-later
//! PDF export rendering limits, defaults, and Edgeless snapshot configuration.

use serde::{Deserialize, Serialize};

use myoxus_pdf_export::ir::{DEFAULT_BODY_FONT_SCALE, DEFAULT_HEADING_FONT_SCALE};

// ─── PDF Export ─────────────────────────────────────────────────────────────

/// Resource limits for the server-side PDF export pipeline.
///
/// Admission, IR, page and compiler limits have distinct owners. Compiler
/// address-space isolation bounds Typst execution; it does not reserve aggregate
/// container memory or bound API-side document materialization.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PdfExportLimitsConfig {
  /// Reject `exportPdf` mutation when the workspace already has this
  /// many `queued`/`running` jobs that started in the last hour.
  #[serde(default = "default_pdf_max_concurrent_per_workspace")]
  pub max_concurrent_per_workspace: u32,
  /// Maximum block count the IR builder will visit before erroring out.
  /// Caps both per-document complexity and the cost of an individual render.
  #[serde(default = "default_pdf_max_input_blocks")]
  pub max_input_blocks: u32,
  /// Maximum compiled-document page count.  Documents that compile to more
  /// pages than this are rejected after compilation, before PDF serialisation.
  #[serde(default = "default_pdf_max_pages")]
  pub max_pages: u32,
  /// Wall-clock timeout (seconds) for the synchronous Typst render phase.
  /// IR build runs separately and is bounded by `max_input_blocks`.
  #[serde(default = "default_pdf_render_timeout_seconds")]
  pub render_timeout_seconds: u64,
  /// Per-compiler address-space budget in MiB, enforced with hard RLIMIT_AS on
  /// Linux 64-bit before protocol input is decoded. Other platforms fail closed.
  /// This includes mappings/stacks/heap; it is not a resident-memory reservation.
  #[serde(default = "default_pdf_max_memory_mb")]
  pub max_memory_mb: u32,
}

pub(super) fn default_pdf_max_concurrent_per_workspace() -> u32 {
  3
}

pub(super) fn default_pdf_max_input_blocks() -> u32 {
  10_000
}

pub(super) fn default_pdf_max_pages() -> u32 {
  500
}

pub(super) fn default_pdf_render_timeout_seconds() -> u64 {
  120
}

pub(super) fn default_pdf_max_memory_mb() -> u32 {
  myoxus_pdf_export::execution::DEFAULT_MEMORY_MB
}

impl Default for PdfExportLimitsConfig {
  fn default() -> Self {
    Self {
      max_concurrent_per_workspace: default_pdf_max_concurrent_per_workspace(),
      max_input_blocks: default_pdf_max_input_blocks(),
      max_pages: default_pdf_max_pages(),
      render_timeout_seconds: default_pdf_render_timeout_seconds(),
      max_memory_mb: default_pdf_max_memory_mb(),
    }
  }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PdfExportConfig {
  /// Per-export resource limits.
  pub limits: PdfExportLimitsConfig,
  /// Maximum total size (megabytes) accepted for one uploaded PDF template
  /// bundle. Applies before manifest validation so oversized bundles never
  /// reach the blob store or Typst validator.
  #[serde(default = "default_pdf_max_template_size_mb")]
  pub max_template_size_mb: u32,
  /// Maximum size (megabytes) accepted for one uploaded font binary.
  #[serde(default = "default_pdf_max_font_size_mb")]
  pub max_font_size_mb: u32,
  /// Documents whose IR walk produces at most this many blocks are rendered
  /// synchronously inside the GraphQL mutation and returned with
  /// `status = done` and a usable `download_url` immediately. Larger
  /// documents fall through to the async Redis-queue path.
  ///
  /// Heuristic — ~16 blocks per A4 page at typical density, so a default of
  /// 80 corresponds to roughly a 5-page document (matches ADR §6: "<= 5
  /// Seiten Aequivalent"). Set to `0` to force every job onto the async
  /// queue (used in integration tests that assert queued semantics).
  #[serde(default = "default_pdf_sync_threshold_blocks")]
  pub sync_threshold_blocks: u32,
  /// Maximum size (megabytes) accepted for a single workspace brand logo
  /// upload (PNG or SVG). Exceeding the cap returns a sized error before
  /// the blob store is touched.
  #[serde(default = "default_pdf_max_brand_asset_size_mb")]
  pub max_brand_asset_size_mb: u32,
  /// Image DPI ceiling used by the server-side compression pipeline. This is
  /// intentionally global because templates should not be able to bypass the
  /// anti-DoS raster envelope.
  #[serde(default = "default_pdf_max_dpi")]
  pub max_dpi: u32,
  /// Legacy startup value retained for existing configuration files. PDF
  /// export locale fallback is owned by `i18n.default_locale`.
  #[serde(default = "default_pdf_default_locale")]
  pub default_locale: String,
  /// Server-level fallback when neither L3 input nor workspace brand defaults
  /// provide a page format.
  #[serde(default = "default_pdf_default_paper_size")]
  pub default_paper_size: String,
  /// Server-level fallback when the workspace has no ICC profile override.
  #[serde(default = "default_pdf_default_color_profile")]
  pub default_color_profile: String,
  /// Server-level fallback when neither the export request nor workspace
  /// settings provide an image-quality tier.
  #[serde(default = "default_pdf_default_image_quality")]
  pub default_image_quality: String,
  /// Global Web-CSS-pixel to PDF-point scale for heading typography.
  #[serde(default = "default_pdf_heading_font_scale")]
  pub heading_font_scale: f64,
  /// Global Web-CSS-pixel to PDF-point scale for body, mono and symbol text.
  #[serde(default = "default_pdf_body_font_scale")]
  pub body_font_scale: f64,
  /// Optional veraPDF REST base URL used for explicit PDF/A or PDF/UA validation after
  /// native renderer standards are applied. `None` disables the external gate;
  /// this keeps local stacks usable without the JVM validator container.
  #[serde(default)]
  pub verapdf_validator_url: Option<String>,
  /// Per-request timeout for the external veraPDF validator.
  #[serde(default = "default_pdf_verapdf_timeout_seconds")]
  pub verapdf_timeout_seconds: u64,
  /// Bounds for Edgeless canvas snapshots embedded into PDFs.
  #[serde(default)]
  pub edgeless_snapshot: PdfExportEdgelessSnapshotConfig,
}

pub(super) fn default_pdf_max_template_size_mb() -> u32 {
  32
}

pub(super) fn default_pdf_max_font_size_mb() -> u32 {
  16
}

pub(super) fn default_pdf_sync_threshold_blocks() -> u32 {
  80
}

pub(super) fn default_pdf_max_brand_asset_size_mb() -> u32 {
  8
}

pub(super) fn default_pdf_max_dpi() -> u32 {
  600
}

pub(super) fn default_pdf_default_locale() -> String {
  "en".to_string()
}

pub(super) fn default_pdf_default_paper_size() -> String {
  "A4".to_string()
}

pub(super) fn default_pdf_default_color_profile() -> String {
  "sRGB".to_string()
}

pub(super) fn default_pdf_default_image_quality() -> String {
  "high".to_string()
}

pub(super) fn default_pdf_heading_font_scale() -> f64 {
  DEFAULT_HEADING_FONT_SCALE
}

pub(super) fn default_pdf_body_font_scale() -> f64 {
  DEFAULT_BODY_FONT_SCALE
}

pub(super) fn default_pdf_verapdf_timeout_seconds() -> u64 {
  30
}

impl PdfExportConfig {
  /// Template bundle size cap converted to bytes (overflow-safe).
  pub fn max_template_bytes(&self) -> usize {
    (self.max_template_size_mb as usize).saturating_mul(1_048_576)
  }

  /// Font upload size cap converted to bytes (overflow-safe).
  pub fn max_font_bytes(&self) -> usize {
    (self.max_font_size_mb as usize).saturating_mul(1_048_576)
  }

  /// Brand-asset size cap converted to bytes (overflow-safe).
  pub fn max_brand_asset_bytes(&self) -> u64 {
    (self.max_brand_asset_size_mb as u64).saturating_mul(1_048_576)
  }

  /// Edgeless snapshot caps in the renderer's native unit type.
  pub fn edgeless_snapshot_limits(&self) -> myoxus_pdf_export::EdgelessSnapshotLimits {
    myoxus_pdf_export::EdgelessSnapshotLimits {
      max_canvas_dimension_px: self.edgeless_snapshot.max_dim_px,
      max_canvas_total_pixels: self.edgeless_snapshot.max_total_px,
      max_snapshot_size_bytes: self.edgeless_snapshot.max_size_mb.saturating_mul(1_048_576),
    }
  }
}

impl Default for PdfExportConfig {
  fn default() -> Self {
    Self {
      limits: PdfExportLimitsConfig::default(),
      max_template_size_mb: default_pdf_max_template_size_mb(),
      max_font_size_mb: default_pdf_max_font_size_mb(),
      sync_threshold_blocks: default_pdf_sync_threshold_blocks(),
      max_brand_asset_size_mb: default_pdf_max_brand_asset_size_mb(),
      max_dpi: default_pdf_max_dpi(),
      default_locale: default_pdf_default_locale(),
      default_paper_size: default_pdf_default_paper_size(),
      default_color_profile: default_pdf_default_color_profile(),
      default_image_quality: default_pdf_default_image_quality(),
      heading_font_scale: default_pdf_heading_font_scale(),
      body_font_scale: default_pdf_body_font_scale(),
      verapdf_validator_url: None,
      verapdf_timeout_seconds: default_pdf_verapdf_timeout_seconds(),
      edgeless_snapshot: PdfExportEdgelessSnapshotConfig::default(),
    }
  }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PdfExportEdgelessSnapshotConfig {
  /// Maximum width or height in pixels for one encoded canvas snapshot.
  pub max_dim_px: u32,
  /// Maximum total pixels (`width * height`) for one snapshot.
  pub max_total_px: u64,
  /// Maximum encoded PNG size in megabytes for one snapshot.
  pub max_size_mb: usize,
}

impl Default for PdfExportEdgelessSnapshotConfig {
  fn default() -> Self {
    Self {
      max_dim_px: myoxus_pdf_export::EdgelessSnapshotLimits::MAX_CANVAS_DIMENSION_PX,
      max_total_px: myoxus_pdf_export::EdgelessSnapshotLimits::MAX_CANVAS_TOTAL_PIXELS,
      max_size_mb: myoxus_pdf_export::EdgelessSnapshotLimits::MAX_SNAPSHOT_SIZE_BYTES / 1_048_576,
    }
  }
}
