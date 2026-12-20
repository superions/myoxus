// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Server-side dynamic branding projection adapter for `"theme-adaptive"`
//! presentation template bundles (`myoxus-clean-16x9`, `myoxus-executive-16x9`,
//! `myoxus-midnight-16x9`, `myoxus-bold-brand-16x9`, `myoxus-split-studio-16x9`).
//!
//! Pure theme projection and bounded LRU caching live in
//! `myoxus_application::pptx::theme_projection`; this module adapts `ApiState`
//! branding profiles, storage reads, and approved font loading to that owner.

use std::sync::Arc;

use myoxus_application::pptx::theme_projection::{
  get_cached_rethemed_bundle, insert_cached_rethemed_bundle, palette_from_theme_tokens,
  revision_is_theme_adaptive as app_revision_is_theme_adaptive,
};
use myoxus_application::pptx::{RethemedPresentationBundle, ThemePaletteInput, retheme_presentation_bundle};
use myoxus_application::template_registry::bundle::TemplateBundleZipLimits;
use myoxus_domain::template_registry::TemplateRevision;
use myoxus_infrastructure::branding::ThemeProfileProjection;
use uuid::Uuid;

use crate::state::ApiState;

/// Converts a server [`ThemeProfileProjection`] into a pure [`ThemePaletteInput`].
pub(crate) fn palette_from_profile(profile: &ThemeProfileProjection) -> ThemePaletteInput {
  let heading_font = profile
    .theme
    .typography_styles
    .iter()
    .find(|style| style.style_key == "h1")
    .map(|style| style.font_family.as_str());
  let body_font = profile
    .theme
    .typography_styles
    .iter()
    .find(|style| style.style_key == "body")
    .map(|style| style.font_family.as_str());
  palette_from_theme_tokens(
    profile.theme.colors.get("light"),
    profile.theme.colors.get("dark"),
    heading_font,
    body_font,
  )
}

/// Loads the effective workspace (or global default) theme palette for adaptive presentation templates.
pub(crate) async fn load_effective_presentation_palette(
  state: &ApiState,
  workspace_id: Option<Uuid>,
) -> ThemePaletteInput {
  let Some(pool) = state.metrics_pool() else {
    return ThemePaletteInput::default();
  };
  match myoxus_infrastructure::branding::load_effective_theme_profile(&pool, workspace_id).await {
    Ok(profile) => palette_from_profile(&profile),
    Err(_) => match myoxus_infrastructure::branding::load_effective_theme_profile(&pool, None).await {
      Ok(global) => palette_from_profile(&global),
      Err(_) => ThemePaletteInput::default(),
    },
  }
}

/// Returns whether a stored [`TemplateRevision`] opts into dynamic server-theme projection.
pub(crate) fn revision_is_theme_adaptive(revision: &TemplateRevision) -> bool {
  app_revision_is_theme_adaptive(revision)
}

/// Resolves (and caches) a dynamically re-themed presentation bundle for a `"theme-adaptive"` revision.
pub(crate) async fn resolve_rethemed_presentation_bundle(
  state: &ApiState,
  revision: &TemplateRevision,
  slug: &str,
  workspace_id: Option<Uuid>,
  palette: &ThemePaletteInput,
  zip_limits: TemplateBundleZipLimits,
) -> Result<Arc<RethemedPresentationBundle>, ()> {
  if let Some(cached) = get_cached_rethemed_bundle(revision.id, palette) {
    return Ok(cached);
  }

  let bundle_key = revision.bundle_blob_id.as_deref().ok_or(())?;
  let blob = state.storage().read_blob(bundle_key).await.map_err(|_| ())?;
  let approved_fonts = match workspace_id {
    Some(ws) => super::docx::load_approved_pptx_font_profile(state, ws).await.1,
    None => super::docx::load_global_approved_pptx_fonts(state).await,
  };
  let slug_owned = slug.to_string();
  let palette_owned = palette.clone();
  let data = blob.data;
  let rethemed = tokio::task::spawn_blocking(move || {
    retheme_presentation_bundle(&data, &slug_owned, &palette_owned, &approved_fonts, zip_limits)
  })
  .await
  .map_err(|_| ())?
  .map_err(|_| ())?;

  let arc = Arc::new(rethemed);
  insert_cached_rethemed_bundle(revision.id, palette, Arc::clone(&arc));
  Ok(arc)
}
