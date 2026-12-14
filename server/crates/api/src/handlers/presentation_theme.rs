// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Server-side dynamic branding projection and bounded in-memory cache for `"theme-adaptive"`
//! presentation template bundles (`myoxus-clean-16x9`, `myoxus-executive-16x9`,
//! `myoxus-midnight-16x9`, `myoxus-bold-brand-16x9`, `myoxus-split-studio-16x9`).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

use myoxus_application::pptx::{
  RethemedPresentationBundle, ThemePaletteInput, manifest_json_is_theme_adaptive, retheme_presentation_bundle,
};
use myoxus_application::template_registry::bundle::TemplateBundleZipLimits;
use myoxus_domain::template_registry::TemplateRevision;
use myoxus_infrastructure::branding::ThemeProfileProjection;
use uuid::Uuid;

use crate::state::ApiState;

const RETHEMED_CACHE_CAPACITY: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
struct CacheKey {
  revision_id: Uuid,
  theme_digest: String,
}

static RETHEMED_CACHE: OnceLock<Mutex<VecDeque<(CacheKey, Arc<RethemedPresentationBundle>)>>> = OnceLock::new();

fn cache_get(key: &CacheKey) -> Option<Arc<RethemedPresentationBundle>> {
  let mut guard = RETHEMED_CACHE
    .get_or_init(|| Mutex::new(VecDeque::with_capacity(RETHEMED_CACHE_CAPACITY)))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let pos = guard.iter().position(|(k, _)| k == key)?;
  let entry = guard.remove(pos)?;
  let value = Arc::clone(&entry.1);
  guard.push_front(entry);
  Some(value)
}

fn cache_insert(key: CacheKey, value: Arc<RethemedPresentationBundle>) {
  let mut guard = RETHEMED_CACHE
    .get_or_init(|| Mutex::new(VecDeque::with_capacity(RETHEMED_CACHE_CAPACITY)))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  if let Some(pos) = guard.iter().position(|(k, _)| k == &key) {
    guard.remove(pos);
  }
  while guard.len() >= RETHEMED_CACHE_CAPACITY {
    guard.pop_back();
  }
  guard.push_front((key, value));
}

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
  ThemePaletteInput::from_token_maps(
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
  manifest_json_is_theme_adaptive(revision.manifest.as_ref())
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
  let cache_key = CacheKey {
    revision_id: revision.id,
    theme_digest: palette.digest(),
  };
  if let Some(cached) = cache_get(&cache_key) {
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
  cache_insert(cache_key, Arc::clone(&arc));
  Ok(arc)
}
