// SPDX-License-Identifier: AGPL-3.0-or-later
//! Public static publishing, site shell, Pagefind, social cards, and preview configuration.

use serde::{Deserialize, Serialize};

use super::jobs_worker::default_true;

pub(super) fn default_public_static_export_root() -> String {
  "/var/lib/myoxus/public".to_string()
}

pub(super) fn default_public_static_retention_releases() -> usize {
  5
}

pub(super) fn default_public_html_cache_ttl_seconds() -> u64 {
  300
}

pub(super) fn default_public_asset_cache_max_age_seconds() -> u64 {
  31_536_000
}

pub(super) fn default_public_site_shell_max_toc_depth() -> u8 {
  3
}

pub(super) fn default_pagefind_binary() -> String {
  "pagefind".to_string()
}

/// Visual and navigation controls for public HTML pages.
///
/// These switches only control the anonymous publishing renderer. They do not
/// grant access; access remains governed by `docs.public_mode`,
/// `workspaces.public`, and the public ACL service.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct PublicPublishingSiteShellConfig {
  /// Render a public breadcrumb trail above document content.
  #[serde(default = "default_true")]
  pub breadcrumbs_enabled: bool,
  /// Render a table of contents derived from public document headings.
  #[serde(default = "default_true")]
  pub toc_enabled: bool,
  /// Maximum heading depth included in the public table of contents.
  #[serde(default = "default_public_site_shell_max_toc_depth")]
  pub max_toc_depth: u8,
  /// Render previous/next document navigation when route context provides adjacent pages.
  #[serde(default = "default_true")]
  pub previous_next_enabled: bool,
  /// Add copy controls for public code blocks.
  #[serde(default = "default_true")]
  pub code_copy_enabled: bool,
  /// Apply server-side syntax highlighting to public code blocks.
  #[serde(default = "default_true")]
  pub syntax_highlighting_enabled: bool,
  /// Reserved for public search surfaces; dynamic public pages currently render without Pagefind.
  #[serde(default = "default_true")]
  pub search_enabled: bool,
}

impl Default for PublicPublishingSiteShellConfig {
  fn default() -> Self {
    Self {
      breadcrumbs_enabled: true,
      toc_enabled: true,
      max_toc_depth: default_public_site_shell_max_toc_depth(),
      previous_next_enabled: true,
      code_copy_enabled: true,
      syntax_highlighting_enabled: true,
      search_enabled: true,
    }
  }
}

/// Pagefind integration retained for the legacy CLI HTML snapshot utility.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct PublicPublishingPagefindConfig {
  /// Run Pagefind after CLI snapshot generation.
  #[serde(default = "default_true")]
  pub enabled: bool,
  /// Executable name or absolute path used by the CLI snapshot command.
  #[serde(default = "default_pagefind_binary")]
  pub binary: String,
}

impl Default for PublicPublishingPagefindConfig {
  fn default() -> Self {
    Self {
      enabled: true,
      binary: default_pagefind_binary(),
    }
  }
}

/// Server-rendered Open Graph image generation for public documents.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct PublicPublishingSocialCardsConfig {
  /// Generate and expose deterministic PNG social cards for public documents.
  #[serde(default = "default_true")]
  pub enabled: bool,
}

impl Default for PublicPublishingSocialCardsConfig {
  fn default() -> Self {
    Self { enabled: true }
  }
}

/// Operational configuration for anonymous public publishing.
///
/// The boolean flags and cache settings control delivery and renderer
/// behaviour only. They deliberately do not encode per-document permissions:
/// `docs.public_mode` and `workspaces.public` remain the authoritative
/// publishing metadata.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct PublicPublishingConfig {
  /// Master switch for anonymous public API routes.
  #[serde(default = "default_true")]
  pub enabled: bool,
  /// Serve `/public/{workspace_id}` and `/public/{workspace_id}/{doc_id}` from the API.
  #[serde(default = "default_true")]
  pub dynamic_routes_enabled: bool,
  /// Root directory for the legacy CLI HTML snapshot utility.
  #[serde(default = "default_public_static_export_root")]
  pub static_export_root: String,
  /// Number of completed CLI HTML snapshots retained by cleanup jobs.
  #[serde(default = "default_public_static_retention_releases")]
  pub static_retention_releases: usize,
  /// Cache TTL for public HTML responses in dynamic mode.
  #[serde(default = "default_public_html_cache_ttl_seconds")]
  pub html_cache_ttl_seconds: u64,
  /// Long-lived cache max-age for content-hashed public assets.
  #[serde(default = "default_public_asset_cache_max_age_seconds")]
  pub asset_cache_max_age_seconds: u64,
  /// Default robots behaviour for public pages until document-specific SEO exists.
  #[serde(default)]
  pub default_noindex: bool,
  /// Public page shell and renderer feature controls.
  #[serde(default)]
  pub site_shell: PublicPublishingSiteShellConfig,
  /// Static Pagefind search generation.
  #[serde(default)]
  pub pagefind: PublicPublishingPagefindConfig,
  /// Social card generation and delivery.
  #[serde(default)]
  pub social_cards: PublicPublishingSocialCardsConfig,
}

/// Operator-owned resource and lifecycle policy for Page preview generation.
///
/// Request-scoped fields are re-resolved from the live configuration snapshot.
/// Semaphore and cache construction fields are intentionally restart-bound in
/// the canonical registry and are captured when API state is built.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct PreviewConfig {
  pub max_input_bytes: usize,
  pub max_source_blocks: usize,
  pub max_projected_blocks: usize,
  pub max_text_chars: usize,
  pub max_depth: usize,
  pub max_table_rows: usize,
  pub max_table_columns: usize,
  pub max_visuals: usize,
  pub max_media_bytes: usize,
  pub max_font_bytes: usize,
  pub max_decoded_image_pixels: u64,
  pub max_svg_input_bytes: usize,
  pub max_mermaid_source_bytes: usize,
  pub max_mermaid_elements: usize,
  pub max_outlined_paths: usize,
  pub max_output_svg_bytes: usize,
  pub max_png_pixels: u64,
  pub max_active_global_renders: usize,
  pub max_active_renders_per_actor: usize,
  pub max_in_flight_requests: usize,
  pub output_cache_max_bytes: u64,
  pub output_cache_max_entries: u64,
  pub output_cache_ttl_seconds: u64,
  pub prepared_font_cache_max_bytes: u64,
  pub prepared_font_cache_max_entries: u64,
  pub prepared_font_cache_ttl_seconds: u64,
  pub request_timeout_ms: u64,
  pub render_timeout_ms: u64,
  pub failure_expiry_seconds: u64,
  pub retry_count: u32,
}

impl Default for PreviewConfig {
  fn default() -> Self {
    Self {
      max_input_bytes: 16_777_216,
      max_source_blocks: 10_000,
      max_projected_blocks: 30,
      max_text_chars: 4_000,
      max_depth: 32,
      max_table_rows: 4,
      max_table_columns: 4,
      max_visuals: 1,
      max_media_bytes: 4_194_304,
      max_font_bytes: 33_554_432,
      max_decoded_image_pixels: 16_777_216,
      max_svg_input_bytes: 2_097_152,
      max_mermaid_source_bytes: 262_144,
      max_mermaid_elements: 1_000,
      max_outlined_paths: 100_000,
      max_output_svg_bytes: 4_194_304,
      max_png_pixels: 256_000,
      max_active_global_renders: 8,
      max_active_renders_per_actor: 2,
      max_in_flight_requests: 32,
      output_cache_max_bytes: 134_217_728,
      output_cache_max_entries: 1_000,
      output_cache_ttl_seconds: 300,
      prepared_font_cache_max_bytes: 67_108_864,
      prepared_font_cache_max_entries: 8,
      prepared_font_cache_ttl_seconds: 3_600,
      request_timeout_ms: 5_000,
      render_timeout_ms: 3_000,
      failure_expiry_seconds: 5,
      retry_count: 1,
    }
  }
}

impl Default for PublicPublishingConfig {
  fn default() -> Self {
    Self {
      enabled: true,
      dynamic_routes_enabled: true,
      static_export_root: default_public_static_export_root(),
      static_retention_releases: default_public_static_retention_releases(),
      html_cache_ttl_seconds: default_public_html_cache_ttl_seconds(),
      asset_cache_max_age_seconds: default_public_asset_cache_max_age_seconds(),
      default_noindex: false,
      site_shell: PublicPublishingSiteShellConfig::default(),
      pagefind: PublicPublishingPagefindConfig::default(),
      social_cards: PublicPublishingSocialCardsConfig::default(),
    }
  }
}
