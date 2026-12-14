// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Dynamic server-theme projection for `"theme-adaptive"` presentation template bundles.
//!
//! Shipped starter presentation templates in `server/templates/presentations/` author all slide
//! surfaces, typography, and chrome via OOXML PowerPoint theme scheme slots (`SchemeSlot::Lt1`,
//! `Dk1`, `Lt2`, `Dk2`, `Accent1`–`Accent6`) and carry the `"theme-adaptive"` tag in their
//! manifest. At serve time (GraphQL catalog metadata, WebP previews, layout payloads, and
//! `master.potx` export), this module derives WCAG-checked scheme colors and fonts from the
//! active workspace/server branding profile and re-materializes the bundle deterministically
//! without duplicating client-side templates or mutating immutable template revisions.

use std::collections::BTreeMap;
use std::sync::Arc;

use deckcraft_color::{Rgba, SchemeSlot};
use deckcraft_model::Shape;
use sha2::{Digest, Sha256};
use tracing::instrument;

use crate::auth::AuthError;
use crate::pptx::import::rgba_to_hex;
use crate::pptx::template_bundle::{
  PotxTemplateOverrides, extract_master_potx_from_bundle, normalize_potx_to_presentation_bundle_with_limits,
};
use crate::template_registry::bundle::{self, Manifest, PresentationThemeDescriptor, TemplateBundleZipLimits};

/// Manifest tag marking a presentation bundle eligible for dynamic server-theme projection.
pub const THEME_ADAPTIVE_TAG: &str = "theme-adaptive";

/// Mode-specific branding color tokens extracted from an effective server/workspace theme profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeModeColors {
  pub paper: Rgba,
  pub paper_deep: Rgba,
  pub ink: Rgba,
  pub ink_soft: Rgba,
  pub rule: Rgba,
  pub accent_primary: Rgba,
  pub accent_secondary: Rgba,
}

/// Complete light + dark branding palette and font family input for adaptive presentation templates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemePaletteInput {
  pub light: ThemeModeColors,
  pub dark: ThemeModeColors,
  pub heading_font: String,
  pub body_font: String,
}

impl Default for ThemePaletteInput {
  fn default() -> Self {
    Self {
      light: ThemeModeColors {
        paper: Rgba::rgb(0xFF, 0xFF, 0xFF),
        paper_deep: Rgba::rgb(0xF5, 0xF7, 0xFA),
        ink: Rgba::rgb(0x1F, 0x23, 0x30),
        ink_soft: Rgba::rgb(0x5B, 0x64, 0x72),
        rule: Rgba::rgb(0xE2, 0xE8, 0xF0),
        accent_primary: Rgba::rgb(0x1F, 0x3A, 0x52),
        accent_secondary: Rgba::rgb(0xD9, 0x77, 0x06),
      },
      dark: ThemeModeColors {
        paper: Rgba::rgb(0x0E, 0x13, 0x1D),
        paper_deep: Rgba::rgb(0x1A, 0x22, 0x30),
        ink: Rgba::rgb(0xF1, 0xF4, 0xF8),
        ink_soft: Rgba::rgb(0xA5, 0xB1, 0xC2),
        rule: Rgba::rgb(0x2D, 0x37, 0x48),
        accent_primary: Rgba::rgb(0x7F, 0xA6, 0xC8),
        accent_secondary: Rgba::rgb(0xF2, 0xD7, 0x5C),
      },
      heading_font: "Inter".to_string(),
      body_font: "Inter".to_string(),
    }
  }
}

impl ThemePaletteInput {
  /// Builds a [`ThemePaletteInput`] from the raw `light`/`dark` token maps and typography styles
  /// stored in the server branding subsystem, falling back deterministically for omitted tokens.
  pub fn from_token_maps(
    light: Option<&BTreeMap<String, String>>,
    dark: Option<&BTreeMap<String, String>>,
    heading_font: Option<&str>,
    body_font: Option<&str>,
  ) -> Self {
    let defaults = Self::default();
    let read_mode = |map: Option<&BTreeMap<String, String>>, fallback: &ThemeModeColors| -> ThemeModeColors {
      let pick = |key: &str, fb: Rgba| -> Rgba {
        map
          .and_then(|m| m.get(key))
          .and_then(|raw| parse_hex_rgba(raw))
          .unwrap_or(fb)
      };
      ThemeModeColors {
        paper: pick("paper", fallback.paper),
        paper_deep: pick("paper-deep", fallback.paper_deep),
        ink: pick("ink", fallback.ink),
        ink_soft: pick("ink-soft", fallback.ink_soft),
        rule: pick("rule", fallback.rule),
        accent_primary: pick("accent-primary", fallback.accent_primary),
        accent_secondary: pick("accent-secondary", fallback.accent_secondary),
      }
    };
    let clean_font = |raw: Option<&str>, fb: &str| -> String {
      raw
        .map(str::trim)
        .map(|s| s.trim_matches(|c| c == '"' || c == '\''))
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| fb.to_string())
    };
    Self {
      light: read_mode(light, &defaults.light),
      dark: read_mode(dark, &defaults.dark),
      heading_font: clean_font(heading_font, &defaults.heading_font),
      body_font: clean_font(body_font, &defaults.body_font),
    }
  }

  /// Deterministic hex SHA-256 digest of every color and font token, used for HTTP ETags,
  /// cache keys, and cache-busting preview query parameters.
  pub fn digest(&self) -> String {
    let mut h = Sha256::new();
    for c in [
      self.light.paper,
      self.light.paper_deep,
      self.light.ink,
      self.light.ink_soft,
      self.light.rule,
      self.light.accent_primary,
      self.light.accent_secondary,
      self.dark.paper,
      self.dark.paper_deep,
      self.dark.ink,
      self.dark.ink_soft,
      self.dark.rule,
      self.dark.accent_primary,
      self.dark.accent_secondary,
    ] {
      h.update([c.r, c.g, c.b, c.a]);
    }
    h.update(self.heading_font.as_bytes());
    h.update([0]);
    h.update(self.body_font.as_bytes());
    hex::encode(h.finalize())
  }
}

/// Complete 10-slot OOXML PowerPoint theme scheme derived for one adaptive presentation template.
///
/// Slot semantics shared by all shipped theme-adaptive `.potx` masters:
/// - `lt1`: primary content slide background
/// - `dk1`: primary content slide text ink
/// - `lt2`: soft card / tinted container background
/// - `dk2`: cover and section hero background
/// - `accent1`: primary brand accent chrome
/// - `accent2`: secondary brand accent highlight
/// - `accent3`: hairline dividers and subtle borders
/// - `accent4`: cover / section hero heading ink
/// - `accent5`: cover / section hero subtitle ink
/// - `accent6`: content muted / metadata / slide-number ink
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresentationSchemeColors {
  pub lt1: Rgba,
  pub dk1: Rgba,
  pub lt2: Rgba,
  pub dk2: Rgba,
  pub accent1: Rgba,
  pub accent2: Rgba,
  pub accent3: Rgba,
  pub accent4: Rgba,
  pub accent5: Rgba,
  pub accent6: Rgba,
}

impl PresentationSchemeColors {
  pub fn apply_to_theme(&self, theme: &mut deckcraft_model::Theme, heading_font: &str, body_font: &str) {
    theme.colors.set(SchemeSlot::Lt1, self.lt1);
    theme.colors.set(SchemeSlot::Dk1, self.dk1);
    theme.colors.set(SchemeSlot::Lt2, self.lt2);
    theme.colors.set(SchemeSlot::Dk2, self.dk2);
    theme.colors.set(SchemeSlot::Accent1, self.accent1);
    theme.colors.set(SchemeSlot::Accent2, self.accent2);
    theme.colors.set(SchemeSlot::Accent3, self.accent3);
    theme.colors.set(SchemeSlot::Accent4, self.accent4);
    theme.colors.set(SchemeSlot::Accent5, self.accent5);
    theme.colors.set(SchemeSlot::Accent6, self.accent6);
    if !heading_font.trim().is_empty() {
      theme.fonts.major.latin = heading_font.trim().into();
    }
    if !body_font.trim().is_empty() {
      theme.fonts.minor.latin = body_font.trim().into();
    }
  }
}

/// Output of dynamically re-theming a `"theme-adaptive"` presentation template bundle.
#[derive(Debug, Clone)]
pub struct RethemedPresentationBundle {
  pub bundle_bytes: Vec<u8>,
  pub master_potx_bytes: Vec<u8>,
  pub manifest: Manifest,
  pub cover_preview_webp: Vec<u8>,
  pub layout_previews: BTreeMap<String, Vec<u8>>,
  pub layouts_zip: Vec<u8>,
}

/// Checks whether a parsed or JSON template manifest declares dynamic server-theme adaptation.
pub fn manifest_is_theme_adaptive(manifest: &Manifest) -> bool {
  manifest
    .tags
    .iter()
    .any(|tag| tag.eq_ignore_ascii_case(THEME_ADAPTIVE_TAG))
}

/// Checks whether a stored JSON manifest value declares dynamic server-theme adaptation.
pub fn manifest_json_is_theme_adaptive(manifest: Option<&serde_json::Value>) -> bool {
  manifest
    .and_then(|m| m.get("tags"))
    .and_then(serde_json::Value::as_array)
    .is_some_and(|tags| {
      tags
        .iter()
        .filter_map(serde_json::Value::as_str)
        .any(|tag| tag.eq_ignore_ascii_case(THEME_ADAPTIVE_TAG))
    })
}

/// Parses `#RGB` or `#RRGGBB` (optionally `#RRGGBBAA`) into an opaque [`Rgba`].
pub fn parse_hex_rgba(raw: &str) -> Option<Rgba> {
  let s = raw.trim().strip_prefix('#')?;
  match s.len() {
    3 => {
      let r = u8::from_str_radix(&s[0..1], 16).ok()? * 17;
      let g = u8::from_str_radix(&s[1..2], 16).ok()? * 17;
      let b = u8::from_str_radix(&s[2..3], 16).ok()? * 17;
      Some(Rgba::rgb(r, g, b))
    }
    6 | 8 => {
      let r = u8::from_str_radix(&s[0..2], 16).ok()?;
      let g = u8::from_str_radix(&s[2..4], 16).ok()?;
      let b = u8::from_str_radix(&s[4..6], 16).ok()?;
      Some(Rgba::rgb(r, g, b))
    }
    _ => None,
  }
}

pub fn mix_rgba(base: Rgba, target: Rgba, weight: f64) -> Rgba {
  let w = weight.clamp(0.0, 1.0);
  let lerp = |a: u8, b: u8| -> u8 { ((a as f64) + ((b as f64) - (a as f64)) * w).round().clamp(0.0, 255.0) as u8 };
  Rgba::rgb(lerp(base.r, target.r), lerp(base.g, target.g), lerp(base.b, target.b))
}

fn relative_luminance(c: Rgba) -> f64 {
  let lin = |ch: u8| -> f64 {
    let s = (ch as f64) / 255.0;
    if s <= 0.03928 {
      s / 12.92
    } else {
      ((s + 0.055) / 1.055).powf(2.4)
    }
  };
  0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

pub fn contrast_ratio(a: Rgba, b: Rgba) -> f64 {
  let l1 = relative_luminance(a);
  let l2 = relative_luminance(b);
  let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
  (hi + 0.05) / (lo + 0.05)
}

pub fn pick_contrast_ink(bg: Rgba) -> Rgba {
  let light = Rgba::rgb(0xFF, 0xFF, 0xFF);
  let dark = Rgba::rgb(0x11, 0x16, 0x1F);
  if contrast_ratio(light, bg) >= contrast_ratio(dark, bg) {
    light
  } else {
    dark
  }
}

pub fn ensure_contrast(fg: Rgba, bg: Rgba, min_ratio: f64) -> Rgba {
  if contrast_ratio(fg, bg) >= min_ratio {
    return fg;
  }
  let target = if relative_luminance(bg) > 0.5 {
    Rgba::rgb(0x0F, 0x14, 0x1C)
  } else {
    Rgba::rgb(0xFF, 0xFF, 0xFF)
  };
  for step in 1..=10 {
    let candidate = mix_rgba(fg, target, (step as f64) / 10.0);
    if contrast_ratio(candidate, bg) >= min_ratio {
      return candidate;
    }
  }
  target
}

/// Computes the WCAG-checked 10-slot OOXML scheme palette for a shipped `"theme-adaptive"`
/// presentation template slug from the active server/workspace branding tokens.
pub fn resolve_adaptive_scheme(slug: &str, theme: &ThemePaletteInput) -> PresentationSchemeColors {
  let l = &theme.light;
  let d = &theme.dark;

  match slug {
    "myoxus-midnight-16x9" => {
      let lt1 = mix_rgba(d.paper, d.accent_primary, 0.08);
      let lt2 = mix_rgba(lt1, Rgba::WHITE, 0.07);
      let dk2 = mix_rgba(d.paper, d.accent_primary, 0.14);
      let dk1 = ensure_contrast(d.ink, lt1, 8.0);
      let accent1 = ensure_contrast(d.accent_primary, lt1, 3.2);
      let accent2 = ensure_contrast(d.accent_secondary, lt1, 3.2);
      let accent3 = mix_rgba(lt1, Rgba::WHITE, 0.16);
      let accent4 = ensure_contrast(d.ink, dk2, 8.5);
      let accent5 = ensure_contrast(mix_rgba(d.ink, dk2, 0.30), dk2, 4.5);
      let accent6 = ensure_contrast(mix_rgba(d.ink, lt1, 0.34), lt1, 4.5);
      PresentationSchemeColors {
        lt1,
        dk1,
        lt2,
        dk2,
        accent1,
        accent2,
        accent3,
        accent4,
        accent5,
        accent6,
      }
    }
    "myoxus-bold-brand-16x9" => {
      let lt1 = l.paper;
      let lt2 = mix_rgba(l.paper, l.accent_primary, 0.065);
      let dk2 = l.accent_primary;
      let dk1 = ensure_contrast(l.ink, lt1, 7.0);
      let accent1 = l.accent_primary;
      let accent2 = ensure_contrast(l.accent_secondary, dk2, 3.0);
      let accent3 = mix_rgba(l.rule, l.accent_primary, 0.22);
      let accent4 = pick_contrast_ink(dk2);
      let accent5 = ensure_contrast(mix_rgba(accent4, dk2, 0.22), dk2, 4.5);
      let accent6 = ensure_contrast(l.ink_soft, lt1, 4.5);
      PresentationSchemeColors {
        lt1,
        dk1,
        lt2,
        dk2,
        accent1,
        accent2,
        accent3,
        accent4,
        accent5,
        accent6,
      }
    }
    "myoxus-executive-16x9" => {
      let lt1 = mix_rgba(l.paper, l.paper_deep, 0.22);
      let lt2 = mix_rgba(l.paper, l.accent_primary, 0.06);
      let dk2 = mix_rgba(d.paper, l.accent_primary, 0.22);
      let dk1 = ensure_contrast(l.ink, lt1, 7.0);
      // Warm executive highlight: vivid against dark hero covers (`dk2`) and still grounded on light cards.
      let accent1 = ensure_contrast(l.accent_secondary, dk2, 4.0);
      let accent2 = l.accent_primary;
      let accent3 = l.rule;
      let accent4 = pick_contrast_ink(dk2);
      let accent5 = ensure_contrast(mix_rgba(accent4, dk2, 0.24), dk2, 4.5);
      let accent6 = ensure_contrast(l.ink_soft, lt1, 4.5);
      PresentationSchemeColors {
        lt1,
        dk1,
        lt2,
        dk2,
        accent1,
        accent2,
        accent3,
        accent4,
        accent5,
        accent6,
      }
    }
    "myoxus-split-studio-16x9" => {
      let lt1 = l.paper;
      let lt2 = mix_rgba(l.paper, l.accent_primary, 0.055);
      let dk2 = l.paper;
      let dk1 = ensure_contrast(l.ink, lt1, 7.0);
      let accent1 = l.accent_primary;
      let accent2 = ensure_contrast(l.accent_secondary, accent1, 3.0);
      let accent3 = mix_rgba(l.rule, l.accent_primary, 0.16);
      let accent4 = ensure_contrast(l.ink, dk2, 7.0);
      let accent5 = ensure_contrast(l.ink_soft, dk2, 4.5);
      let accent6 = ensure_contrast(l.ink_soft, lt1, 4.5);
      PresentationSchemeColors {
        lt1,
        dk1,
        lt2,
        dk2,
        accent1,
        accent2,
        accent3,
        accent4,
        accent5,
        accent6,
      }
    }
    // `myoxus-clean-16x9` and any future light theme-adaptive template.
    _ => {
      let lt1 = l.paper;
      let lt2 = mix_rgba(l.paper, l.accent_primary, 0.045);
      let dk2 = mix_rgba(l.paper, l.accent_primary, 0.03);
      let dk1 = ensure_contrast(l.ink, lt1, 7.0);
      let accent1 = l.accent_primary;
      let accent2 = l.accent_secondary;
      let accent3 = l.rule;
      let accent4 = ensure_contrast(l.ink, dk2, 7.0);
      let accent5 = ensure_contrast(l.ink_soft, dk2, 4.5);
      let accent6 = ensure_contrast(l.ink_soft, lt1, 4.5);
      PresentationSchemeColors {
        lt1,
        dk1,
        lt2,
        dk2,
        accent1,
        accent2,
        accent3,
        accent4,
        accent5,
        accent6,
      }
    }
  }
}

/// Projects live GraphQL theme metadata for an adaptive presentation template without touching disk.
pub fn project_theme_descriptor(slug: &str, theme: &ThemePaletteInput) -> PresentationThemeDescriptor {
  let scheme = resolve_adaptive_scheme(slug, theme);
  PresentationThemeDescriptor {
    primary_font: theme.body_font.clone(),
    heading_font: Some(theme.heading_font.clone()),
    background: rgba_to_hex(scheme.lt1),
    foreground: rgba_to_hex(scheme.dk1),
    accent: rgba_to_hex(scheme.accent1),
    palette: vec![
      rgba_to_hex(scheme.accent1),
      rgba_to_hex(scheme.accent2),
      rgba_to_hex(scheme.accent3),
      rgba_to_hex(scheme.dk2),
      rgba_to_hex(scheme.lt2),
      rgba_to_hex(scheme.accent4),
    ],
  }
}

fn retarget_shape_fonts(shapes: &mut [Shape], heading_font: &str, body_font: &str) {
  for shape in shapes {
    let Some(body) = shape.text.as_mut() else {
      continue;
    };
    let is_heading = shape.ph.as_ref().is_some_and(|ph| {
      matches!(
        ph.kind,
        deckcraft_model::PhType::Title | deckcraft_model::PhType::CtrTitle
      )
    });
    let target_font = if is_heading { heading_font } else { body_font };
    for para in &mut body.paragraphs {
      for run in &mut para.runs {
        if run.props.font.is_some() {
          run.props.font = Some(target_font.into());
        }
      }
    }
  }
}

/// Dynamically re-themes an immutable `"theme-adaptive"` presentation template bundle ZIP
/// against the effective workspace/server branding profile, regenerating `master.potx`,
/// `layouts.template.zip`, and crisp `vello_cpu` WebP thumbnails.
#[instrument(skip(bundle_bytes, theme, approved_fonts), fields(slug, byte_len = bundle_bytes.len()))]
pub fn retheme_presentation_bundle(
  bundle_bytes: &[u8],
  slug: &str,
  theme: &ThemePaletteInput,
  approved_fonts: &[Vec<u8>],
  zip_limits: TemplateBundleZipLimits,
) -> Result<RethemedPresentationBundle, AuthError> {
  let (orig_manifest, _layouts_zip) =
    bundle::extract_presentation_layouts_payload_from_bundle(bundle_bytes, zip_limits)
      .map_err(|err| AuthError::InvalidInput(format!("invalid presentation template bundle: {err}")))?;
  let master_potx = extract_master_potx_from_bundle(bundle_bytes, zip_limits)?
    .ok_or_else(|| AuthError::InvalidInput("presentation template bundle missing master.potx".into()))?;
  let (mut pres, _warnings, _unsupported) = deckcraft_pptx::import_report(&master_potx)
    .map_err(|_| AuthError::InvalidInput("failed to parse bundled master.potx".into()))?;

  let scheme = resolve_adaptive_scheme(slug, theme);
  for master_arc in &mut pres.masters {
    let master = Arc::make_mut(master_arc);
    scheme.apply_to_theme(&mut master.theme, &theme.heading_font, &theme.body_font);
    retarget_shape_fonts(&mut master.shapes, &theme.heading_font, &theme.body_font);
    for layout in &mut master.layouts {
      retarget_shape_fonts(&mut layout.shapes, &theme.heading_font, &theme.body_font);
    }
  }
  for slide_arc in &mut pres.slides {
    let slide = Arc::make_mut(slide_arc);
    retarget_shape_fonts(&mut slide.shapes, &theme.heading_font, &theme.body_font);
  }

  let rethemed_potx = deckcraft_pptx::export_as(&pres, "potx")
    .map_err(|err| AuthError::InvalidInput(format!("failed to export re-themed master.potx: {err}")))?;

  let default_transition = orig_manifest
    .presentation
    .as_ref()
    .and_then(|p| p.default_transition.clone());

  let overrides = PotxTemplateOverrides {
    template_id: Some(orig_manifest.template_id.clone()),
    version: Some(orig_manifest.version.clone()),
    title: Some(orig_manifest.title.clone()),
    description: orig_manifest.description.clone(),
    category: orig_manifest.category.clone(),
    tags: orig_manifest.tags.clone(),
    locale: orig_manifest.locale.clone(),
    localized_titles: orig_manifest.localized_titles.clone(),
    localized_descriptions: orig_manifest.localized_descriptions.clone(),
    default_transition,
  };

  let normalized = normalize_potx_to_presentation_bundle_with_limits(
    &rethemed_potx,
    &format!("{slug}.potx"),
    approved_fonts,
    &overrides,
    crate::pptx::template_bundle::MAX_POTX_UPLOAD_BYTES,
    zip_limits,
  )?;

  let parsed = bundle::parse_bundle_with_limits(&normalized.bundle_bytes, zip_limits)
    .map_err(|err| AuthError::InvalidInput(format!("failed to unpack re-themed presentation bundle: {err}")))?;
  let (_, layouts_zip) = bundle::extract_presentation_layouts_payload_from_bundle(&normalized.bundle_bytes, zip_limits)
    .map_err(|err| AuthError::InvalidInput(format!("failed to extract re-themed layouts: {err}")))?;
  let cover_preview_webp = parsed
    .preview_bytes
    .ok_or_else(|| AuthError::InvalidInput("re-themed bundle missing cover preview".into()))?;

  Ok(RethemedPresentationBundle {
    bundle_bytes: normalized.bundle_bytes,
    master_potx_bytes: rethemed_potx,
    manifest: normalized.manifest,
    cover_preview_webp,
    layout_previews: parsed.layout_previews,
    layouts_zip,
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn adaptive_schemes_maintain_wcag_aa_contrast_for_extreme_brand_colors() {
    let bright_yellow_brand = ThemePaletteInput::from_token_maps(
      Some(&BTreeMap::from([
        ("paper".into(), "#ffffff".into()),
        ("paper-deep".into(), "#f6f7f9".into()),
        ("ink".into(), "#1a1d24".into()),
        ("ink-soft".into(), "#555d6d".into()),
        ("rule".into(), "#dde3ec".into()),
        ("accent-primary".into(), "#fcdb00".into()),
        ("accent-secondary".into(), "#1f3a52".into()),
      ])),
      Some(&BTreeMap::from([
        ("paper".into(), "#090b10".into()),
        ("paper-deep".into(), "#151a24".into()),
        ("ink".into(), "#f0f2f7".into()),
        ("ink-soft".into(), "#9ba6b8".into()),
        ("rule".into(), "#2b3342".into()),
        ("accent-primary".into(), "#fcdb00".into()),
        ("accent-secondary".into(), "#7fa6c8".into()),
      ])),
      Some("Inter"),
      Some("Inter"),
    );

    for slug in [
      "myoxus-clean-16x9",
      "myoxus-executive-16x9",
      "myoxus-midnight-16x9",
      "myoxus-bold-brand-16x9",
      "myoxus-split-studio-16x9",
    ] {
      let s = resolve_adaptive_scheme(slug, &bright_yellow_brand);
      assert!(
        contrast_ratio(s.dk1, s.lt1) >= 4.5,
        "{slug}: content ink contrast too low"
      );
      assert!(
        contrast_ratio(s.accent4, s.dk2) >= 4.5,
        "{slug}: cover heading contrast too low"
      );
      assert!(
        contrast_ratio(s.accent5, s.dk2) >= 4.5,
        "{slug}: cover subtitle contrast too low"
      );
      assert!(
        contrast_ratio(s.accent6, s.lt1) >= 4.5,
        "{slug}: muted content contrast too low"
      );
    }
  }

  #[test]
  fn digest_changes_when_theme_colors_or_fonts_change() {
    let base = ThemePaletteInput::default();
    let mut changed_color = base.clone();
    changed_color.light.accent_primary = Rgba::rgb(0x16, 0xA3, 0x4A);
    assert_ne!(base.digest(), changed_color.digest());

    let mut changed_font = base.clone();
    changed_font.heading_font = "Source Sans 3".to_string();
    assert_ne!(base.digest(), changed_font.digest());
  }

  #[test]
  fn retheme_presentation_bundle_projects_live_brand_colors_into_shipped_starter_zips() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let emerald_theme = ThemePaletteInput::from_token_maps(
      Some(&BTreeMap::from([
        ("paper".into(), "#ffffff".into()),
        ("paper-deep".into(), "#f3f7f4".into()),
        ("ink".into(), "#14201a".into()),
        ("ink-soft".into(), "#4b5e54".into()),
        ("rule".into(), "#d7e3dc".into()),
        ("accent-primary".into(), "#15803d".into()),
        ("accent-secondary".into(), "#f59e0b".into()),
      ])),
      Some(&BTreeMap::from([
        ("paper".into(), "#0a120e".into()),
        ("paper-deep".into(), "#142019".into()),
        ("ink".into(), "#edf5f0".into()),
        ("ink-soft".into(), "#9ab0a3".into()),
        ("rule".into(), "#25382e".into()),
        ("accent-primary".into(), "#4ade80".into()),
        ("accent-secondary".into(), "#fbbf24".into()),
      ])),
      Some("Inter"),
      Some("Inter"),
    );

    for (slug, rel_path, expected_accent) in [
      (
        "myoxus-clean-16x9",
        "../../templates/presentations/myoxus-clean-16x9/1.0.3.zip",
        "#15803d",
      ),
      (
        "myoxus-bold-brand-16x9",
        "../../templates/presentations/myoxus-bold-brand-16x9/1.0.1.zip",
        "#15803d",
      ),
      (
        "myoxus-midnight-16x9",
        "../../templates/presentations/myoxus-midnight-16x9/1.0.1.zip",
        "#4ade80",
      ),
    ] {
      let bytes = std::fs::read(manifest_dir.join(rel_path)).expect("read shipped presentation zip");
      let rethemed = retheme_presentation_bundle(&bytes, slug, &emerald_theme, &[], TemplateBundleZipLimits::default())
        .expect("retheme presentation bundle");
      let pres = rethemed.manifest.presentation.as_ref().expect("presentation metadata");
      assert_eq!(pres.theme.accent.to_ascii_lowercase(), expected_accent, "{slug} accent");
      assert!(bundle::is_valid_webp(&rethemed.cover_preview_webp), "{slug} cover webp");
      assert_eq!(rethemed.layout_previews.len(), 7, "{slug} layout previews");
      assert!(deckcraft_pptx::sniff(&rethemed.master_potx_bytes), "{slug} master.potx");
    }
  }
}
