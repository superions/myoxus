// SPDX-License-Identifier: AGPL-3.0-or-later

pub mod capability_validator;
pub mod cleanup;
pub mod dispatch;
pub mod error;
pub mod font_validator;
pub mod icc_validator;
pub mod jobs;
pub mod link_validator;
pub mod locale;
pub mod render;
pub mod render_context;
pub mod service;
pub mod typed_inputs_validator;

/// Returns `true` when `manifest` declares a Typst engine compatible with the
/// server's embedded renderer. Shared by workspace GraphQL and MCP listings.
pub fn is_pdf_template_manifest_engine_compatible(manifest: &serde_json::Value) -> bool {
  myoxus_domain::pdf_template_manifest::check_manifest_json_engine_compatibility(
    manifest,
    myoxus_pdf_export::template_v2::TYPST_ENGINE_VERSION,
  )
  .is_ok()
}
