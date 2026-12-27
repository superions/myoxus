// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Pure theme-projection helpers and bounded in-memory LRU cache for `"theme-adaptive"`
//! presentation template bundles.
//!
//! Shared between HTTP/GraphQL API handlers (`api/src/handlers/presentation_theme.rs`) and
//! the MCP / application presentation owner (`application/src/pptx/service.rs`) without
//! introducing any `api` or `infrastructure` dependency into `myoxus-application`.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use myoxus_domain::template_registry::TemplateRevision;
use uuid::Uuid;

use crate::auth::AuthError;
use crate::pptx::retheme::{
  RethemedPresentationBundle, ThemePaletteInput, manifest_json_is_theme_adaptive, retheme_presentation_bundle,
};
use crate::template_registry::bundle::TemplateBundleZipLimits;

/// Maximum number of re-themed presentation bundles retained in the process-wide LRU cache.
pub const RETHEMED_CACHE_CAPACITY: usize = 64;

/// Cache key pairing an immutable template revision ID with the SHA-256 digest of the active
/// workspace/server branding palette and fonts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RethemedBundleCacheKey {
  pub revision_id: Uuid,
  pub theme_digest: String,
}

impl RethemedBundleCacheKey {
  pub fn new(revision_id: Uuid, palette: &ThemePaletteInput) -> Self {
    Self {
      revision_id,
      theme_digest: palette.digest(),
    }
  }
}

/// Thread-safe bounded LRU cache for dynamically re-themed presentation bundles.
pub struct RethemedBundleCache {
  capacity: usize,
  entries: Mutex<VecDeque<(RethemedBundleCacheKey, Arc<RethemedPresentationBundle>)>>,
}

impl RethemedBundleCache {
  pub fn new(capacity: usize) -> Self {
    let cap = capacity.max(1);
    Self {
      capacity: cap,
      entries: Mutex::new(VecDeque::with_capacity(cap)),
    }
  }

  /// Looks up a cached bundle, promoting it to most-recently-used on hit.
  pub fn get(&self, key: &RethemedBundleCacheKey) -> Option<Arc<RethemedPresentationBundle>> {
    let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
    let pos = guard.iter().position(|(k, _)| k == key)?;
    let entry = guard.remove(pos)?;
    let value = Arc::clone(&entry.1);
    guard.push_front(entry);
    Some(value)
  }

  /// Inserts or refreshes a cached bundle, evicting the least-recently-used entry when full.
  pub fn insert(&self, key: RethemedBundleCacheKey, value: Arc<RethemedPresentationBundle>) {
    let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = guard.iter().position(|(k, _)| k == &key) {
      guard.remove(pos);
    }
    while guard.len() >= self.capacity {
      guard.pop_back();
    }
    guard.push_front((key, value));
  }

  #[cfg(test)]
  pub fn len(&self) -> usize {
    self.entries.lock().unwrap_or_else(|e| e.into_inner()).len()
  }

  #[cfg(test)]
  pub fn is_empty(&self) -> bool {
    self.len() == 0
  }
}

static SHARED_RETHEMED_CACHE: OnceLock<RethemedBundleCache> = OnceLock::new();

/// Process-wide bounded LRU cache shared by REST, GraphQL, and MCP presentation consumers.
pub fn shared_rethemed_bundle_cache() -> &'static RethemedBundleCache {
  SHARED_RETHEMED_CACHE.get_or_init(|| RethemedBundleCache::new(RETHEMED_CACHE_CAPACITY))
}

/// Converts raw branding light/dark color maps and optional typography font pairs into a pure
/// [`ThemePaletteInput`].
pub fn palette_from_theme_tokens(
  light: Option<&BTreeMap<String, String>>,
  dark: Option<&BTreeMap<String, String>>,
  heading_font: Option<&str>,
  body_font: Option<&str>,
) -> ThemePaletteInput {
  ThemePaletteInput::from_token_maps(light, dark, heading_font, body_font)
}

/// Returns whether a stored [`TemplateRevision`] opts into dynamic server-theme projection.
pub fn revision_is_theme_adaptive(revision: &TemplateRevision) -> bool {
  manifest_json_is_theme_adaptive(revision.manifest.as_ref())
}

/// Computes the 12-hex-character short theme digest used in cache-busting preview query parameters.
pub fn short_theme_digest(palette: &ThemePaletteInput) -> String {
  let full = palette.digest();
  full.chars().take(12).collect()
}

/// Looks up a dynamically re-themed presentation bundle in the shared bounded LRU cache.
pub fn get_cached_rethemed_bundle(
  revision_id: Uuid,
  palette: &ThemePaletteInput,
) -> Option<Arc<RethemedPresentationBundle>> {
  let key = RethemedBundleCacheKey::new(revision_id, palette);
  shared_rethemed_bundle_cache().get(&key)
}

/// Inserts a dynamically re-themed presentation bundle into the shared bounded LRU cache.
pub fn insert_cached_rethemed_bundle(
  revision_id: Uuid,
  palette: &ThemePaletteInput,
  bundle: Arc<RethemedPresentationBundle>,
) {
  let key = RethemedBundleCacheKey::new(revision_id, palette);
  shared_rethemed_bundle_cache().insert(key, bundle);
}

/// Resolves a dynamically re-themed presentation bundle from the shared bounded LRU cache or
/// performs deterministic blocking re-theming via [`retheme_presentation_bundle`] and caches it.
pub fn resolve_or_retheme_bundle_blocking(
  revision_id: Uuid,
  slug: &str,
  bundle_bytes: &[u8],
  palette: &ThemePaletteInput,
  approved_fonts: &[Vec<u8>],
  zip_limits: TemplateBundleZipLimits,
) -> Result<Arc<RethemedPresentationBundle>, AuthError> {
  if let Some(cached) = get_cached_rethemed_bundle(revision_id, palette) {
    return Ok(cached);
  }
  let rethemed = retheme_presentation_bundle(bundle_bytes, slug, palette, approved_fonts, zip_limits)?;
  let arc = Arc::new(rethemed);
  insert_cached_rethemed_bundle(revision_id, palette, Arc::clone(&arc));
  Ok(arc)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::template_registry::bundle::Manifest;

  fn dummy_bundle(slug: &str) -> Arc<RethemedPresentationBundle> {
    Arc::new(RethemedPresentationBundle {
      bundle_bytes: slug.as_bytes().to_vec(),
      master_potx_bytes: Vec::new(),
      manifest: Manifest {
        template_id: slug.to_string(),
        version: "1.0.0".to_string(),
        title: slug.to_string(),
        description: None,
        category: None,
        tags: vec!["theme-adaptive".to_string()],
        locale: Some("en".to_string()),
        kind: Some("presentation".to_string()),
        schema_version: None,
        min_server_version: None,
        checksum: None,
        preview_path: None,
        localized_contents: BTreeMap::new(),
        title_policy: None,
        purpose: None,
        localized_titles: BTreeMap::new(),
        localized_descriptions: BTreeMap::new(),
        locales: BTreeMap::new(),
        presentation: None,
        diagram: None,
      },
      cover_preview_webp: Vec::new(),
      layout_previews: BTreeMap::new(),
      layouts_zip: Vec::new(),
    })
  }

  #[test]
  fn lru_cache_evicts_least_recently_used_entry_and_promotes_hits() {
    let cache = RethemedBundleCache::new(2);
    let k1 = RethemedBundleCacheKey {
      revision_id: Uuid::new_v4(),
      theme_digest: "d1".into(),
    };
    let k2 = RethemedBundleCacheKey {
      revision_id: Uuid::new_v4(),
      theme_digest: "d2".into(),
    };
    let k3 = RethemedBundleCacheKey {
      revision_id: Uuid::new_v4(),
      theme_digest: "d3".into(),
    };

    cache.insert(k1.clone(), dummy_bundle("one"));
    cache.insert(k2.clone(), dummy_bundle("two"));
    // Promote k1 so k2 becomes least-recently-used.
    assert_eq!(cache.get(&k1).unwrap().manifest.template_id, "one");
    cache.insert(k3.clone(), dummy_bundle("three"));

    assert_eq!(cache.len(), 2);
    assert!(cache.get(&k1).is_some());
    assert!(cache.get(&k2).is_none());
    assert!(cache.get(&k3).is_some());
  }

  #[test]
  fn palette_from_theme_tokens_produces_stable_short_digest() {
    let light = BTreeMap::from([("accent-primary".into(), "#15803d".into())]);
    let p1 = palette_from_theme_tokens(Some(&light), None, Some("Inter"), Some("Inter"));
    let p2 = palette_from_theme_tokens(Some(&light), None, Some("Inter"), Some("Inter"));
    assert_eq!(p1, p2);
    assert_eq!(short_theme_digest(&p1).len(), 12);
    assert_eq!(short_theme_digest(&p1), short_theme_digest(&p2));
  }
}
