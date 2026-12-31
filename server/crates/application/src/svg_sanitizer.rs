// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared untrusted-SVG sanitizer for server uploads and imports.
//!
//! Used uniformly across app/server branding (`handlers/branding.rs`), document
//! brand logos (`graphql/pdf_workspace.rs`, `cli/src/pdf.rs`), Office vector
//! normalization (`docx/vector_media.rs`), and template previews
//! (`template_registry/bundle.rs`), and designed for reuse by Phase 3
//! workspace imports.
//!
//! Hand-crafted SVGs can carry XSS vectors (`<script>`, `on*` event handlers,
//! `<foreignObject>` HTML, `javascript:` / nested `data:image/svg+xml` /
//! `data:text/html` URIs), local file reads, or XML/CSS/geometry DoS bombs.
//! We refuse to store user-supplied SVG as-is.
//!
//! The sanitization strategy is **bounded AST round-trip via [`usvg`]**: parse
//! the input into the typed `usvg::Tree` model with strict complexity caps and
//! re-serialize via `serialize_usvg_tree_with_viewbox`. `usvg` only retains
//! presentation geometry and styling — scripts, event handlers, foreignObject,
//! and vendor extensions cannot survive serialization.
//!
//! Non-data image references are explicitly disabled through
//! [`usvg::ImageHrefResolver`]: `resources_dir = None` alone does not prevent
//! `usvg` from reading local filesystem paths. A cached bundled `Inter`
//! `fontdb` is loaded so text-bearing brand logos and diagrams outline `<text>`
//! into safe `<path>` geometry rather than turning blank.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use thiserror::Error;
use usvg::{Options, WriteOptions};

pub(crate) const BUNDLED_INTER_REGULAR: &[u8] = include_bytes!("../../../static/fonts/inter-word-400.ttf");
pub(crate) const BUNDLED_INTER_BOLD: &[u8] = include_bytes!("../../../static/fonts/inter-word-700.ttf");

fn bundled_svg_fontdb() -> &'static Arc<usvg::fontdb::Database> {
  static FONTDB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
  FONTDB.get_or_init(|| {
    let mut db = usvg::fontdb::Database::new();
    db.load_font_data(BUNDLED_INTER_REGULAR.to_vec());
    db.load_font_data(BUNDLED_INTER_BOLD.to_vec());
    db.set_sans_serif_family("Inter");
    db.set_serif_family("Inter");
    db.set_monospace_family("Inter");
    db.set_cursive_family("Inter");
    db.set_fantasy_family("Inter");
    Arc::new(db)
  })
}

pub const MAX_SVG_INPUT_BYTES: usize = 8 * 1024 * 1024;
const MAX_SVG_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const MAX_EMBEDDED_RASTERS: usize = 32;
const MAX_EMBEDDED_RASTER_PIXELS: u64 = 16_777_216;
const MAX_SVG_USE_TAGS: usize = 512;
const MAX_SVG_ELEMENTS: usize = 100_000;
const MAX_RENDERED_NODES: usize = 100_000;
const MAX_EXPANDED_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
const MAX_RENDERED_PATH_VERBS: usize = 500_000;

/// Output of a successful sanitization.
#[derive(Debug, Clone)]
pub struct SanitizedSvg {
  /// The cleaned SVG bytes, ready to write to the blob store. Always valid
  /// UTF-8 because [`Tree::to_string`] returns `String`.
  pub bytes: Vec<u8>,
}

/// Errors returned by [`sanitize_svg`].
#[derive(Debug, Error)]
pub enum SvgSanitizeError {
  /// The input is empty.
  #[error("svg payload is empty")]
  Empty,
  /// usvg refused to parse the input.
  #[error("svg parse failed: {0}")]
  Parse(String),
  /// Input is not valid UTF-8 or gzipped UTF-8.
  #[error("svg is not valid utf-8")]
  NotUtf8,
}

/// Sanitize an SVG payload for safe storage and serving.
///
/// Round-trips through usvg's SVG parser, which silently strips:
///
/// - `<script>` blocks (not part of the renderer's tree model)
/// - `on*` event handler attributes (not in the SVG style/presentation grammar)
/// - `<foreignObject>` HTML-content (treated as opaque, dropped on output)
/// - custom XML namespaces
///
/// Embedded image data remains supported. Non-data image references are
/// dropped without resolving local files or external URLs.
pub fn sanitize_svg(input: &[u8]) -> Result<SanitizedSvg, SvgSanitizeError> {
  if input.is_empty() {
    return Err(SvgSanitizeError::Empty);
  }
  if input.len() > MAX_SVG_INPUT_BYTES || input.starts_with(&[0x1f, 0x8b]) {
    return Err(SvgSanitizeError::Parse(
      "svg exceeds input size limit or is compressed".into(),
    ));
  }
  let text = std::str::from_utf8(input).map_err(|_| SvgSanitizeError::NotUtf8)?;
  let lower = text.to_ascii_lowercase();
  if lower.matches('<').count() > MAX_SVG_ELEMENTS
    || lower
      .matches("<use")
      .count()
      .saturating_add(lower.matches(":use").count())
      > MAX_SVG_USE_TAGS
  {
    return Err(SvgSanitizeError::Parse("svg exceeds complexity limit".into()));
  }

  let rejected = Arc::new(AtomicBool::new(false));
  let reject_data = Arc::clone(&rejected);
  let embedded_count = AtomicUsize::new(0);
  let embedded_pixels = AtomicU64::new(0);

  let opt = Options {
    resources_dir: None,
    font_family: "Inter".to_string(),
    fontdb: Arc::clone(bundled_svg_fontdb()),
    image_href_resolver: usvg::ImageHrefResolver {
      resolve_string: Box::new(|_, _| None),
      resolve_data: Box::new(move |mime, data, options| {
        let valid = embedded_count.fetch_add(1, Ordering::Relaxed) < MAX_EMBEDDED_RASTERS
          && myoxus_public_render::preview::validate_embedded_raster_data(
            mime,
            data.as_slice(),
            MAX_SVG_INPUT_BYTES,
            MAX_EMBEDDED_RASTER_PIXELS,
          )
          .is_some_and(|px| {
            embedded_pixels.fetch_add(px, Ordering::Relaxed).saturating_add(px) <= MAX_EMBEDDED_RASTER_PIXELS
          });
        if !valid {
          reject_data.store(true, Ordering::Relaxed);
          return None;
        }
        usvg::ImageHrefResolver::default_data_resolver()(mime, data, options)
      }),
    },
    ..Options::default()
  };
  let tree = myoxus_public_render::preview::parse_bounded_svg_tree(
    input,
    &opt,
    MAX_SVG_ELEMENTS,
    MAX_RENDERED_NODES,
    MAX_EXPANDED_PAYLOAD_BYTES,
  )
  .map_err(|msg| SvgSanitizeError::Parse(msg.into()))?;
  if rejected.load(Ordering::Relaxed) {
    return Err(SvgSanitizeError::Parse(
      "embedded svg data exceeds decoding limits".into(),
    ));
  }
  myoxus_public_render::preview::verify_bounded_usvg_tree(&tree, MAX_RENDERED_NODES, MAX_RENDERED_PATH_VERBS)
    .map_err(|msg| SvgSanitizeError::Parse(msg.into()))?;

  let serialized = myoxus_public_render::preview::serialize_usvg_tree_with_viewbox(&tree, &WriteOptions::default());
  if serialized.len() > MAX_SVG_OUTPUT_BYTES {
    return Err(SvgSanitizeError::Parse("sanitized svg exceeds output limit".into()));
  }
  Ok(SanitizedSvg {
    bytes: serialized.into_bytes(),
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  const PLAIN_SVG: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10"/></svg>"#;

  const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGOQtwr6DwAC0gGrM85SdAAAAABJRU5ErkJggg==";

  #[test]
  fn blocks_existing_absolute_and_relative_image_files() {
    use base64::Engine as _;
    let directory = tempfile::Builder::new()
      .prefix("svg-sanitizer-")
      .tempdir_in(".")
      .unwrap();
    let path = directory.path().join("private.png");
    std::fs::write(&path, base64::engine::general_purpose::STANDARD.decode(PNG).unwrap()).unwrap();
    for href in [path.canonicalize().unwrap(), path.clone()] {
      for attribute in ["href", "xlink:href"] {
        let svg = format!(
          r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10"><image {attribute}="{}" width="10" height="10"/></svg>"#,
          href.display()
        );
        let unrestricted = usvg::Tree::from_data(svg.as_bytes(), &Options::default()).unwrap();
        assert!(
          unrestricted.to_string(&WriteOptions::default()).contains(PNG),
          "fixture must exercise a readable local image"
        );
        let output = sanitize_svg(svg.as_bytes()).unwrap();
        let output = std::str::from_utf8(&output.bytes).unwrap();
        assert!(!output.contains("<image"), "local image must not be embedded: {output}");
        assert!(!output.contains(PNG));
      }
    }
  }

  #[test]
  fn preserves_embedded_image_data() {
    let svg = format!(
      r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image href="data:image/png;base64,{PNG}" width="10" height="10"/></svg>"#
    );
    let output = sanitize_svg(svg.as_bytes()).unwrap();
    let output = std::str::from_utf8(&output.bytes).unwrap();
    assert!(output.contains("<image"));
    assert!(
      output.contains(r#"viewBox="0 0 10 10""#),
      "sanitized SVG must retain explicit viewBox for proportional scaling: {output}"
    );
    assert!(output.contains(PNG), "embedded bytes must survive the round-trip");
  }

  #[test]
  fn rejects_empty_input() {
    assert!(matches!(sanitize_svg(b""), Err(SvgSanitizeError::Empty)));
  }

  /// Sanitization must round-trip a benign SVG to a still-benign SVG that
  /// preserves at least one rendering primitive. usvg normalises
  /// `<rect>` / `<circle>` / `<line>` into `<path>` elements during the
  /// AST round-trip — that's by-design (usvg's tree model only carries
  /// the renderer-relevant geometry, not the original element zoo) and
  /// must NOT count as data loss for the sanitization contract. We
  /// therefore accept any of the three primitives the input might map
  /// to, which keeps the test stable across usvg upgrades that tighten
  /// or loosen the path-conversion threshold.
  ///
  /// Mirrors the assertion in `pdf_brand_admin_test::inv_gql08_upload_logo_sanitizes_svg`
  /// so a future usvg version that changes one would surface in both.
  #[test]
  fn round_trips_safe_svg() {
    let out = sanitize_svg(PLAIN_SVG).expect("sanitize plain SVG");
    let s = std::str::from_utf8(&out.bytes).unwrap();
    assert!(s.contains("<svg"), "must produce an svg root: {s}");
    assert!(
      s.contains("<path") || s.contains("<rect") || s.contains("<circle"),
      "must preserve at least one rendering primitive (path/rect/circle) \
       after the usvg AST round-trip: {s}"
    );
  }

  #[test]
  fn outlines_text_bearing_and_minimal_brand_logo_svgs() {
    let wordmark = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 32"><text x="4" y="24" font-size="18" font-weight="700">Myoxus</text></svg>"#;
    let outlined = sanitize_svg(wordmark).expect("text-bearing brand logo must sanitize");
    let outlined_str = std::str::from_utf8(&outlined.bytes).unwrap();
    assert!(
      outlined_str.contains(r#"viewBox="0 0 120 32""#),
      "wordmark viewBox must survive: {outlined_str}"
    );
    assert!(
      outlined_str.contains("<path"),
      "wordmark text must be outlined into vector paths rather than silently stripped: {outlined_str}"
    );
    assert!(
      !outlined_str.contains("<text"),
      "outlined wordmark must not emit raw <text> elements: {outlined_str}"
    );

    let minimal = br#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10"/></svg>"#;
    let minimal_out = sanitize_svg(minimal).expect("minimal brand logo without viewBox must sanitize");
    let minimal_str = std::str::from_utf8(&minimal_out.bytes).unwrap();
    assert!(minimal_str.contains("<svg"), "must emit <svg> root: {minimal_str}");
    assert!(
      minimal_str.contains("<path") || minimal_str.contains("<rect"),
      "minimal brand logo geometry must survive: {minimal_str}"
    );

    // Unknown font-family and italic style still fall back cleanly to bundled Inter.
    let styled_wordmark = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 140 32"><text x="4" y="24" font-family="UninstalledBrandFont" font-style="italic" font-size="18">Acme</text></svg>"#;
    let styled_out = sanitize_svg(styled_wordmark).expect("unknown-font italic wordmark must sanitize");
    let styled_str = std::str::from_utf8(&styled_out.bytes).unwrap();
    assert!(
      styled_str.contains("<path"),
      "unknown-font italic wordmark must outline via fallback fontdb: {styled_str}"
    );
  }

  #[test]
  fn blocks_pre_parse_text_oom_and_quadratic_text_length_and_text_path_bombs() {
    // 1. Oversized single `<text>` must fail closed before usvg outlines glyphs.
    let huge_text = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><text x="0" y="20">{}</text></svg>"##,
      "@".repeat(50_000)
    );
    assert!(
      sanitize_svg(huge_text.as_bytes()).is_err(),
      "50k-char <text> must fail closed pre-parse"
    );

    // 2. Tiny `<use>` DAG multiplying a `<text>` node into millions of glyphs must fail closed pre-parse.
    let mut use_text_bomb =
      String::from(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><defs><text id="t0">"##);
    use_text_bomb.push_str(&"@".repeat(4_000));
    use_text_bomb.push_str(r##"</text><g id="t1">"##);
    for _ in 0..10 {
      use_text_bomb.push_str(r##"<use href="#t0"/>"##);
    }
    use_text_bomb.push_str(r##"</g><g id="t2">"##);
    for _ in 0..10 {
      use_text_bomb.push_str(r##"<use href="#t1"/>"##);
    }
    use_text_bomb.push_str(r##"</g></defs><use href="#t2"/></svg>"##);
    assert!(
      sanitize_svg(use_text_bomb.as_bytes()).is_err(),
      "<use>-multiplied <text> DAG must fail closed pre-parse"
    );

    // 3. Long `textLength` payload (quadratic O(N^2) in usvg apply_length_adjust) and extreme `textLength` value.
    let long_text_length = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><text x="0" y="20" textLength="100">{}</text></svg>"##,
      "a".repeat(2_048)
    );
    assert!(
      sanitize_svg(long_text_length.as_bytes()).is_err(),
      "long textLength payload must fail closed pre-parse"
    );

    let extreme_text_length = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><text x="0" y="20" textLength="1e38" lengthAdjust="spacingAndGlyphs">Hi</text></svg>"##;
    assert!(
      sanitize_svg(extreme_text_length).is_err(),
      "extreme textLength value must fail closed pre-parse"
    );

    // 3b. Sibling `<tspan textLength="...">` merging into a single large TextChunk must fail closed.
    let mut sibling_tspans =
      String::from(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><text x="0" y="20">"##);
    let chunk = "a".repeat(512);
    for _ in 0..8 {
      sibling_tspans.push_str(&format!(r##"<tspan textLength="100">{chunk}</tspan>"##));
    }
    sibling_tspans.push_str("</text></svg>");
    assert!(
      sanitize_svg(sibling_tspans.as_bytes()).is_err(),
      "sibling <tspan textLength> merging beyond byte cap must fail closed pre-parse"
    );

    // 3c. Unit-amplified textLength (`em`/`%`/physical) and CSS/ancestor letter-spacing bombs must fail closed.
    let em_text_length = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><text font-size="10000" textLength="100000em" lengthAdjust="spacingAndGlyphs">X</text></svg>"##;
    assert!(
      sanitize_svg(em_text_length).is_err(),
      "em-amplified textLength must fail closed pre-parse"
    );
    let pct_text_length = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1000000 1000000"><text textLength="100000%" lengthAdjust="spacingAndGlyphs">X</text></svg>"##;
    assert!(
      sanitize_svg(pct_text_length).is_err(),
      "percent-amplified textLength must fail closed pre-parse"
    );
    let em_letter_spacing = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><text font-size="10000" style="letter-spacing: 1000000em !important">AB</text></svg>"##;
    assert!(
      sanitize_svg(em_letter_spacing).is_err(),
      "em-amplified CSS letter-spacing must fail closed pre-parse"
    );
    let ancestor_letter_spacing = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><defs><g style="letter-spacing: 1e38px"><text id="t">AB</text></g></defs><use href="#t"/></svg>"##;
    assert!(
      sanitize_svg(ancestor_letter_spacing).is_err(),
      "ancestor defs style letter-spacing bomb must fail closed pre-parse"
    );

    // 4. `<textPath>` quadratic (segments x chars) work bomb.
    let mut long_path = String::from("M0 0");
    for i in 1..=1_000 {
      long_path.push_str(&format!(" L{i} 10"));
    }
    let text_path_bomb = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1000 100"><defs><path id="p" d="{long_path}"/></defs><text><textPath href="#p">{}</textPath></text></svg>"##,
      "A".repeat(500)
    );
    assert!(
      sanitize_svg(text_path_bomb.as_bytes()).is_err(),
      "quadratic <textPath> segments*chars bomb must fail closed pre-parse"
    );
  }

  #[test]
  fn strips_script_block() {
    let dirty = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">
      <script>alert('xss')</script>
      <rect width="10" height="10"/>
    </svg>"#;
    let out = sanitize_svg(dirty).expect("sanitize must succeed");
    let s = std::str::from_utf8(&out.bytes).unwrap();
    assert!(!s.contains("script"), "script element must be stripped: {s}");
    assert!(!s.contains("alert"), "script body must be stripped: {s}");
  }

  #[test]
  fn strips_event_handlers() {
    let dirty = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">
      <rect width="10" height="10" onload="alert(1)" onclick="javascript:alert(1)"/>
    </svg>"#;
    let out = sanitize_svg(dirty).expect("sanitize must succeed");
    let s = std::str::from_utf8(&out.bytes).unwrap();
    assert!(!s.contains("onload"), "onload must be stripped: {s}");
    assert!(!s.contains("onclick"), "onclick must be stripped: {s}");
    assert!(!s.contains("alert"), "handler body must be stripped: {s}");
  }

  #[test]
  fn strips_javascript_xlink_href() {
    let dirty =
      br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 10 10">
      <a xlink:href="javascript:alert(1)"><rect width="10" height="10"/></a>
    </svg>"#;
    let out = sanitize_svg(dirty).expect("sanitize must succeed");
    let s = std::str::from_utf8(&out.bytes).unwrap();
    assert!(!s.contains("javascript:"), "javascript scheme must be dropped: {s}");
    assert!(!s.contains("alert"), "handler body must be stripped: {s}");
  }

  #[test]
  fn strips_foreign_object_html() {
    let dirty = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10">
      <foreignObject width="10" height="10">
        <body xmlns="http://www.w3.org/1999/xhtml"><script>alert('inside')</script></body>
      </foreignObject>
    </svg>"#;
    let out = sanitize_svg(dirty).expect("sanitize must succeed");
    let s = std::str::from_utf8(&out.bytes).unwrap();
    assert!(!s.contains("script"), "embedded script must be stripped: {s}");
    assert!(!s.contains("alert"), "embedded handler body must be stripped: {s}");
  }

  #[test]
  fn rejects_garbage() {
    let res = sanitize_svg(b"not-svg-at-all");
    assert!(res.is_err(), "garbage must not parse");
  }

  #[test]
  fn rejects_nested_svg_and_text_data_uris_svgz_and_use_bombs() {
    use base64::Engine;
    let nested_svg_b64 = base64::engine::general_purpose::STANDARD.encode(
      br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script><rect width="4" height="4"/></svg>"#,
    );
    let nested_svg = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20" fill="#123456"/><image href="data:image/svg+xml;base64,{nested_svg_b64}" width="10" height="10"/></svg>"##
    );
    assert!(
      sanitize_svg(nested_svg.as_bytes()).is_err(),
      "nested SVG data URI must be rejected fail-closed"
    );

    let nested_text = r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><image href="data:text/plain;base64,aGVsbG8=" width="10" height="10"/></svg>"##;
    assert!(
      sanitize_svg(nested_text.as_bytes()).is_err(),
      "text/plain data URI must be rejected fail-closed"
    );

    // Gzipped SVGZ is rejected fail-closed.
    assert!(sanitize_svg(&[0x1f, 0x8b, 0x08, 0x00, 0x00]).is_err());

    // Exponential `<use>` billion-laughs DAG is rejected before serialization.
    let mut bomb = String::from(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><rect id="r0" width="1" height="1"/>"##,
    );
    for lvl in 1..=7 {
      bomb.push_str(&format!(
        r##"<g id="r{lvl}">{}</g>"##,
        format!(r##"<use href="#r{}"/>"##, lvl - 1).repeat(10)
      ));
    }
    bomb.push_str(r##"</defs><use href="#r7"/></svg>"##);
    assert!(sanitize_svg(bomb.as_bytes()).is_err());
  }

  #[test]
  fn rejects_xml_dtd_entity_bombs_and_pattern_subroot_amplification_while_keeping_plain_doctype() {
    // Internal DTD entity expansion bomb must fail closed before XML expansion.
    let dtd_bomb = br#"<?xml version="1.0"?>
<!DOCTYPE svg [
  <!ENTITY a "1234567890">
  <!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;">
]>
<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><text>&b;</text></svg>"#;
    assert!(
      sanitize_svg(dtd_bomb).is_err(),
      "internal DTD entity subset must be rejected fail-closed"
    );

    // Subset-free W3C SVG DOCTYPE must continue to sanitize cleanly.
    let w3c_doctype = br##"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd">
<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="20" height="20" fill="#123456"/></svg>"##;
    assert!(
      sanitize_svg(w3c_doctype).is_ok(),
      "subset-free W3C DOCTYPE must be accepted"
    );

    // Payload-multiplying `<use>` DAG referencing a single large `<path>` must fail closed.
    let big_d = format!("M0 0 {}", "L1 1 ".repeat(15_000));
    let mut payload_amp =
      format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><path id="p0" d="{big_d}"/>"##);
    for lvl in 1..=3 {
      payload_amp.push_str(&format!(
        r##"<g id="p{lvl}">{}</g>"##,
        format!(r##"<use href="#p{}"/>"##, lvl - 1).repeat(5)
      ));
    }
    payload_amp.push_str(r##"</defs><use href="#p3"/></svg>"##);
    assert!(
      sanitize_svg(payload_amp.as_bytes()).is_err(),
      "payload-multiplying <use> DAG must be rejected before serialization"
    );

    // `<pattern>` subroot carrying a `<use>` node bomb must fail closed.
    let mut pattern_bomb = String::from(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><rect id="u0" width="1" height="1"/>"##,
    );
    for lvl in 1..=6 {
      pattern_bomb.push_str(&format!(
        r##"<g id="u{lvl}">{}</g>"##,
        format!(r##"<use href="#u{}"/>"##, lvl - 1).repeat(10)
      ));
    }
    pattern_bomb.push_str(
      r##"<pattern id="pat" width="10" height="10" patternUnits="userSpaceOnUse"><use href="#u6"/></pattern></defs><rect width="20" height="20" fill="url(#pat)"/></svg>"##,
    );
    assert!(
      sanitize_svg(pattern_bomb.as_bytes()).is_err(),
      "<pattern> subroot amplification must be rejected"
    );
  }

  #[test]
  fn rejects_marker_chains_duplicate_id_shadowing_defs_use_bombs_style_cloning_and_hostile_filters() {
    // 1. Chained `<marker>` / `marker-mid` vertex-multiplication bomb must fail closed.
    let mut marker_chain = String::from(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><marker id="m0"><rect width="1" height="1"/></marker>"##,
    );
    for k in 1..=6 {
      marker_chain.push_str(&format!(
        r##"<marker id="m{k}"><path d="M0 0 L1 1 L2 2 L3 3 L4 4 L5 5" marker-mid="url(#m{})"/></marker>"##,
        k - 1
      ));
    }
    marker_chain.push_str(r##"</defs><path d="M0 0 L1 1 L2 2 L3 3 L4 4 L5 5" marker-mid="url(#m6)"/></svg>"##);
    assert!(sanitize_svg(marker_chain.as_bytes()).is_err());

    // 2. Duplicate `id` decoy must not shadow a hostile `<mask>` target.
    let mut dup_id = String::from(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><rect id="m1" width="1" height="1"/><rect id="u0" width="1" height="1"/>"##,
    );
    for lvl in 1..=6 {
      dup_id.push_str(&format!(
        r##"<g id="u{lvl}">{}</g>"##,
        format!(r##"<use href="#u{}"/>"##, lvl - 1).repeat(10)
      ));
    }
    dup_id.push_str(
      r##"<mask id="m1"><use href="#u6"/></mask></defs><rect width="20" height="20" mask="url(#m1)"/></svg>"##,
    );
    assert!(sanitize_svg(dup_id.as_bytes()).is_err());

    // 3. Unreferenced `<defs>` `<use>` bomb must fail closed.
    let mut defs_bomb = String::from(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><g id="d0"><rect width="1" height="1"/></g>"##,
    );
    for lvl in 1..=6 {
      defs_bomb.push_str(&format!(
        r##"<g id="d{lvl}">{}</g>"##,
        format!(r##"<use href="#d{}"/>"##, lvl - 1).repeat(10)
      ));
    }
    defs_bomb.push_str(r##"</defs><rect width="10" height="10"/></svg>"##);
    assert!(sanitize_svg(defs_bomb.as_bytes()).is_err());

    // 4. Oversized `<style>` CSS attribute cloning (> 16 MiB fan-out and > 64 KiB CSS) must fail closed.
    let style_fanout = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><style>* {{ stroke-dasharray: {}; }}</style>{}</svg>"##,
      "1 ".repeat(25_000),
      r##"<rect width="1" height="1"/>"##.repeat(500)
    );
    assert!(sanitize_svg(style_fanout.as_bytes()).is_err());
    let oversized_style = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><style>* {{ stroke-dasharray: {}; }}</style><rect width="1" height="1"/></svg>"##,
      "1 ".repeat(35_000)
    );
    assert!(sanitize_svg(oversized_style.as_bytes()).is_err());

    // 5. `<tref>`, `<pattern href="#...">` amplification, and whitespace `url (#...)` must fail closed.
    let tref_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><g id="t">abc</g></defs><text><tref href="#t"/></text></svg>"##;
    assert!(sanitize_svg(tref_svg).is_err());

    let big_d = format!("M0 0 {}", "L1 1 ".repeat(15_000));
    let mut pat_href =
      format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><path id="p0" d="{big_d}"/>"##);
    for lvl in 1..=3 {
      pat_href.push_str(&format!(
        r##"<g id="p{lvl}">{}</g>"##,
        format!(r##"<use href="#p{}"/>"##, lvl - 1).repeat(5)
      ));
    }
    pat_href.push_str(
      r##"<pattern id="pat1" width="10" height="10" patternUnits="userSpaceOnUse"><use href="#p3"/></pattern><pattern id="pat2" href="#pat1"/></defs><rect width="20" height="20" fill="url (#pat2)"/></svg>"##,
    );
    assert!(sanitize_svg(pat_href.as_bytes()).is_err());

    // 6. Unbounded `resvg` filter primitives (`feTurbulence`, `feMorphology`, `feConvolveMatrix`) must fail closed.
    let turb = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><filter id="f"><feTurbulence type="turbulence" baseFrequency="0.05" numOctaves="1000000000"/></filter></defs><rect width="20" height="20" filter="url(#f)"/></svg>"##;
    assert!(sanitize_svg(turb).is_err());
    let morph = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><filter id="f"><feMorphology radius="1000"/></filter></defs><rect width="20" height="20" filter="url(#f)"/></svg>"##;
    assert!(sanitize_svg(morph).is_err());
    let conv = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><filter id="f"><feConvolveMatrix order="65536 65536" kernelMatrix="1"/></filter></defs><rect width="20" height="20" filter="url(#f)"/></svg>"##;
    assert!(sanitize_svg(conv).is_err());

    // 7. Quadratic `<style>` selector*declaration bomb and `<style>` `url(#...)` cycles must fail closed.
    let quad_style = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><style>{} {{ {} }}</style><rect width="1" height="1"/></svg>"##,
      vec!["a"; 100].join(","),
      "fill:red;".repeat(100)
    );
    assert!(sanitize_svg(quad_style.as_bytes()).is_err());
    let style_cycle = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><style>#c1{clip-path:url(#c2)}#c2{clip-path:url(#c3)}#c3{clip-path:url(#c1)}</style><defs><clipPath id="c1"><rect width="10" height="10"/></clipPath><clipPath id="c2"><rect width="10" height="10"/></clipPath><clipPath id="c3"><rect width="10" height="10"/></clipPath></defs><rect width="10" height="10" clip-path="url(#c1)"/></svg>"##;
    assert!(sanitize_svg(style_cycle).is_err());
    let style_nested_marker = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><style>path{marker-mid:url(#m)}</style><defs><marker id="m"><path d="M0 0 L1 1 L2 2"/></marker></defs><path d="M0 0 L1 1 L2 2"/></svg>"##;
    assert!(sanitize_svg(style_nested_marker).is_err());
    let style_filter_chain = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><style>rect{{filter:{}}}</style><rect width="10" height="10"/></svg>"##,
      "blur(1px) ".repeat(100)
    );
    assert!(sanitize_svg(style_filter_chain.as_bytes()).is_err());

    // 8. CSS comment masking `url(`, quoted FuncIRI `)` with id="a)b", foreign-namespace shadowing,
    //    malformed `order="65536+65536"`/`"65536x"`, compact `H1-1-1` marker bomb, ancestor `<use>`
    //    amplification, `mask="inherit"`, and CSS filter function chains must fail closed.
    let comment_bypass = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><marker id="m"><path d="M0 0 L1 1" style="/* url( */ marker-mid: url(#m)"/></marker></defs><path d="M0 0 L1 1" marker-mid="url(#m)"/></svg>"##;
    assert!(sanitize_svg(comment_bypass).is_err());
    let quoted_paren_cycle = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><marker id="a)b"><path d="M0 0 L1 1" marker-mid="url('#a)b')"/></marker></defs><path d="M0 0 L1 1" marker-mid="url('#a)b')"/></svg>"##;
    assert!(sanitize_svg(quoted_paren_cycle).is_err());
    let ns_shadow = br##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:x="urn:x" width="20" height="20"><defs><filter id="f"><feConvolveMatrix x:order="1" order="65536 65536" kernelMatrix="1"/></filter></defs><rect width="10" height="10" filter="url(#f)"/></svg>"##;
    assert!(sanitize_svg(ns_shadow).is_err());
    let glued_order = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><filter id="f"><feConvolveMatrix order="65536+65536" kernelMatrix="1"/></filter></defs><rect width="10" height="10" filter="url(#f)"/></svg>"##;
    assert!(sanitize_svg(glued_order).is_err());
    let suffix_order = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><filter id="f"><feConvolveMatrix order="65536x" kernelMatrix="1"/></filter></defs><rect width="10" height="10" filter="url(#f)"/></svg>"##;
    assert!(sanitize_svg(suffix_order).is_err());
    let compact_marker = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><marker id="m">{}</marker></defs><path d="M0 0H1{}" marker-mid="url(#m)"/></svg>"##,
      r##"<rect width="1" height="1"/>"##.repeat(50),
      "-1".repeat(2_000)
    );
    assert!(sanitize_svg(compact_marker.as_bytes()).is_err());
    let ancestor_use_marker = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><marker id="m">{}</marker><path id="p" d="M0 0H1{}"/></defs><g marker-mid="url(#m)"><use href="#p"/></g></svg>"##,
      r##"<rect width="1" height="1"/>"##.repeat(50),
      "-1".repeat(2_000)
    );
    assert!(sanitize_svg(ancestor_use_marker.as_bytes()).is_err());
    let mask_inherit = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><mask id="m"><rect width="20" height="20" fill="#fff"/></mask></defs><g mask="url(#m)"><rect width="10" height="10" mask="inherit"/></g></svg>"##;
    assert!(sanitize_svg(mask_inherit).is_err());
    let filter_chain = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><rect width="10" height="10" filter="{}"/></svg>"##,
      "blur(1px) ".repeat(100)
    );
    assert!(sanitize_svg(filter_chain.as_bytes()).is_err());

    // 9. Oversized `<pattern>` tile and scaled/out-of-bounds `resvg` filters must fail closed without panic/OOM.
    let huge_pattern = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><pattern id="p" width="100000" height="100000" patternUnits="userSpaceOnUse"><rect width="1" height="1"/></pattern></defs><rect width="20" height="20" fill="url(#p)"/></svg>"##;
    assert!(sanitize_svg(huge_pattern).is_err());
    let scaled_morph = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200"><defs><filter id="f"><feMorphology radius="5"/></filter></defs><g transform="scale(100)"><rect width="2" height="2" filter="url(#f)"/></g></svg>"##;
    assert!(sanitize_svg(scaled_morph).is_err());
    let lighting_oob = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><filter id="f" filterUnits="userSpaceOnUse" x="-500" y="-500" width="1000" height="1000"><feDiffuseLighting><feDistantLight azimuth="45" elevation="45"/></feDiffuseLighting></filter></defs><rect width="10" height="10" filter="url(#f)"/></svg>"##;
    let tree = myoxus_public_render::preview::parse_bounded_svg_tree(
      lighting_oob,
      &usvg::Options::default(),
      10_000,
      20_000,
      8 * 1024 * 1024,
    )
    .expect("parse lighting svg");
    assert!(
      myoxus_public_render::preview::verify_bounded_usvg_tree_for_render(&tree, 1.0, 100, 100, 20_000, 500_000)
        .is_err()
    );
  }

  #[test]
  fn rejects_cycle5_css_smuggling_redos_numeric_and_layer_bombs() {
    // A5-1: CSS quote desync in `<style>` and inline `style=""` must fail closed before `usvg`/`simplecss`.
    let style_quote_smuggle = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><style>@x{a:"}#c1{clip-path:url(#c2)}#c2{clip-path:url(#c3)}#c3{clip-path:url(#c1)}"}</style><defs><clipPath id="c1"><rect width="5" height="5"/></clipPath><clipPath id="c2"><rect width="5" height="5"/></clipPath><clipPath id="c3"><rect width="5" height="5"/></clipPath></defs><rect width="10" height="10" clip-path="url(#c1)"/></svg>"##;
    assert!(sanitize_svg(style_quote_smuggle).is_err());
    let inline_quote_smuggle = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><clipPath id="c1" style="x:f(');clip-path:url(#c2);y:(')"><rect width="5" height="5"/></clipPath><clipPath id="c2" style="x:f(');clip-path:url(#c3);y:(')"><rect width="5" height="5"/></clipPath><clipPath id="c3" style="x:f(');clip-path:url(#c1);y:(')"><rect width="5" height="5"/></clipPath></defs><rect width="10" height="10" clip-path="url(#c1)"/></svg>"##;
    assert!(sanitize_svg(inline_quote_smuggle).is_err());

    // A5-2: Top-level `;` in `<style>` selector list must not smuggle rules past `StyleRuleIndex`.
    let top_level_semi = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><style>#c1,;#z{clip-path:url(#c2)}#c2,;#z{clip-path:url(#c3)}#c3,;#z{clip-path:url(#c1)}</style><defs><clipPath id="c1"><rect width="5" height="5"/></clipPath><clipPath id="c2"><rect width="5" height="5"/></clipPath><clipPath id="c3"><rect width="5" height="5"/></clipPath></defs><rect width="10" height="10" clip-path="url(#c1)"/></svg>"##;
    assert!(sanitize_svg(top_level_semi).is_err());

    // A5-3: Combinator-heavy `<style>` selector ReDoS must fail closed immediately.
    let redos_selector = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><style>z {}{{fill:red}}</style>{}<rect width="1" height="1"/>{}</svg>"##,
      "g ".repeat(24),
      "<g>".repeat(48),
      "</g>".repeat(48)
    );
    assert!(sanitize_svg(redos_selector.as_bytes()).is_err());

    // A5-4: Huge elliptical arc radii and huge primitive dimensions must fail closed before `usvg` arc flattening.
    let huge_arc = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><path d="M0 0A1e70 1e70 0 1 1 1e60 0"/></svg>"##;
    assert!(sanitize_svg(huge_arc).is_err());
    let huge_circle = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><circle r="1e38"/></svg>"##;
    assert!(sanitize_svg(huge_circle).is_err());

    // A5-5: Ancestor-inherited `fill`/`marker-*` on `<defs>` or `<g>` wrapping `<pattern>`/`<marker>`.
    let ancestor_pattern_cycle = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs fill="url(#p2)"><pattern id="p1" width="4" height="4"><rect width="4" height="4"/></pattern><g fill="url(#p3)"><pattern id="p2" width="4" height="4"><rect width="4" height="4"/></pattern></g><g fill="url(#p1)"><pattern id="p3" width="4" height="4"><rect width="4" height="4"/></pattern></g></defs><rect width="20" height="20" fill="url(#p1)"/></svg>"##;
    assert!(sanitize_svg(ancestor_pattern_cycle).is_err());
    let ancestor_nested_marker = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><g marker-mid="url(#m2)"><marker id="m1" markerWidth="2" markerHeight="2"><path d="M0 0H1H2H3"/></marker></g><g marker-mid="url(#m3)"><marker id="m2" markerWidth="2" markerHeight="2"><path d="M0 0H1H2H3"/></marker></g><g marker-mid="url(#m1)"><marker id="m3" markerWidth="2" markerHeight="2"><path d="M0 0H1H2H3"/></marker></g></defs><path d="M0 0H1H2H3" marker-mid="url(#m1)"/></svg>"##;
    assert!(sanitize_svg(ancestor_nested_marker).is_err());

    // A5-6: `!important` must not bypass `inherit` rejection.
    let important_inherit = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><clipPath id="c1"><rect width="5" height="5"/></clipPath></defs><g clip-path="url(#c1)"><rect width="10" height="10" style="clip-path: inherit !important"/></g></svg>"##;
    assert!(sanitize_svg(important_inherit).is_err());

    // A5-7: Extreme filter / marker numeric attributes that previously triggered `usvg` `.unwrap()` panics.
    let inf_turbulence = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><filter id="f"><feTurbulence baseFrequency="1e100"/></filter></defs><rect width="10" height="10" filter="url(#f)"/></svg>"##;
    assert!(sanitize_svg(inf_turbulence).is_err());
    let inf_divisor = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><filter id="f"><feConvolveMatrix order="1" kernelMatrix="1" divisor="1e100"/></filter></defs><rect width="10" height="10" filter="url(#f)"/></svg>"##;
    assert!(sanitize_svg(inf_divisor).is_err());
    let obb_morph_inf = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><filter id="f" primitiveUnits="objectBoundingBox"><feMorphology radius="1"/></filter></defs><rect width="1e38" height="10" filter="url(#f)"/></svg>"##;
    assert!(sanitize_svg(obb_morph_inf).is_err());
    let marker_overflow = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><marker id="m" markerWidth="1e20" markerHeight="1e20"><rect width="1" height="1"/></marker></defs><path d="M0 0L10 10" stroke="#000" stroke-width="1e20" marker-start="url(#m)"/></svg>"##;
    assert!(sanitize_svg(marker_overflow).is_err());
    let marker_underflow = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><marker id="m" markerWidth="1e-25" markerHeight="1e-25"><rect width="1" height="1"/></marker></defs><path d="M0 0L10 10" stroke="#000" stroke-width="1e-25" marker-start="url(#m)"/></svg>"##;
    assert!(sanitize_svg(marker_underflow).is_err());

    // A5-8: Deep clipPath chain, retained filter primitives, and uncached pattern fanout must fail render budget.
    let mut deep_clip_defs = String::new();
    for i in 0..12 {
      if i == 0 {
        deep_clip_defs.push_str(r##"<clipPath id="c0"><rect width="100" height="100"/></clipPath>"##);
      } else {
        deep_clip_defs.push_str(&format!(
          r##"<clipPath id="c{i}" clip-path="url(#c{})"><rect width="100" height="100"/></clipPath>"##,
          i - 1
        ));
      }
    }
    let deep_clip = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{deep_clip_defs}</defs><rect width="100" height="100" clip-path="url(#c11)"/></svg>"##
    );
    assert!(sanitize_svg(deep_clip.as_bytes()).is_err());

    let retained_floods = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="800" height="800"><defs><filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="800" height="800">{}</filter></defs><rect width="800" height="800" filter="url(#f)"/></svg>"##,
      (0..40)
        .map(|i| format!(r##"<feFlood flood-color="#fff" result="r{i}"/>"##))
        .collect::<String>()
    );
    let retained_tree = myoxus_public_render::preview::parse_bounded_svg_tree(
      retained_floods.as_bytes(),
      &usvg::Options::default(),
      10_000,
      20_000,
      8 * 1024 * 1024,
    )
    .expect("parse retained floods svg");
    assert!(
      myoxus_public_render::preview::verify_bounded_usvg_tree_for_render(
        &retained_tree,
        1.0,
        800,
        800,
        20_000,
        8 * 1024 * 1024,
      )
      .is_err()
    );

    let pattern_fanout = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="1000"><defs><pattern id="p" width="500" height="500" patternUnits="userSpaceOnUse"><rect width="500" height="500" fill="#000"/></pattern></defs>{}</svg>"##,
      r##"<rect width="10" height="10" fill="url(#p)"/>"##.repeat(300)
    );
    let pattern_tree = myoxus_public_render::preview::parse_bounded_svg_tree(
      pattern_fanout.as_bytes(),
      &usvg::Options::default(),
      10_000,
      20_000,
      8 * 1024 * 1024,
    )
    .expect("parse pattern fanout svg");
    assert!(
      myoxus_public_render::preview::verify_bounded_usvg_tree_for_render(
        &pattern_tree,
        1.0,
        1000,
        1000,
        20_000,
        8 * 1024 * 1024,
      )
      .is_err()
    );
  }

  #[test]
  fn rejects_cycle6_star_hack_selector_recovery_bbox_transform_chaining_and_dash_bombs() {
    // A6-1: IE7 `*property` star-hack must fail closed in `<style>`, inline `style`, and ancestor `style`.
    let star_pattern_cycle = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs style="*fill: url(#p2)"><pattern id="p1" width="4" height="4"><rect width="4" height="4"/></pattern><g style="*fill: url(#p3)"><pattern id="p2" width="4" height="4"><rect width="4" height="4"/></pattern></g><g style="*fill: url(#p1)"><pattern id="p3" width="4" height="4"><rect width="4" height="4"/></pattern></g></defs><rect width="10" height="10" fill="url(#p1)"/></svg>"##;
    assert!(sanitize_svg(star_pattern_cycle).is_err());
    let star_stroke_panic = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><marker id="m" viewBox="0 0 1 1" markerWidth="100" markerHeight="100"><rect width="1" height="1"/></marker></defs><path d="M0 0L1 1" stroke="#000" style="*stroke-width: 1e38" marker-start="url(#m)"/></svg>"##;
    assert!(sanitize_svg(star_stroke_panic).is_err());

    // A6-2: `simplecss` selector recovery divergences (`@ ` + ReDoS, bare `/`, `@ ... , ;`).
    let at_space_redos = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>@ z {}{{fill:red}}</style>{}<rect width="1" height="1"/>{}</svg>"##,
      "g ".repeat(24),
      "<g>".repeat(48),
      "</g>".repeat(48)
    );
    assert!(sanitize_svg(at_space_redos.as_bytes()).is_err());
    let slash_selector_cycle = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>#c1/#absent{clip-path:url(#c2)}#c2/#absent{clip-path:url(#c3)}#c3/#absent{clip-path:url(#c1)}</style><defs><clipPath id="c1"><rect width="1" height="1"/></clipPath><clipPath id="c2"><rect width="1" height="1"/></clipPath><clipPath id="c3"><rect width="1" height="1"/></clipPath></defs><rect width="10" height="10" clip-path="url(#c1)"/></svg>"##;
    assert!(sanitize_svg(slash_selector_cycle).is_err());
    let at_comma_semi = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>@ #c1, ; #absent { clip-path: url(#c2) }</style><defs><clipPath id="c1"><rect width="1" height="1"/></clipPath><clipPath id="c2"><rect width="1" height="1"/></clipPath></defs><rect width="10" height="10" clip-path="url(#c1)"/></svg>"##;
    assert!(sanitize_svg(at_comma_semi).is_err());

    // A6-3: `NonZeroRect::bbox_transform` f32 ULP collapse must fail closed without panic.
    let ulp_mask = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><mask id="m" x="0" y="0" width="0.01" height="1"><rect width="1" height="1"/></mask></defs><rect x="1000000" y="0" width="1" height="1" mask="url(#m)"/></svg>"##;
    assert!(sanitize_svg(ulp_mask).is_err());
    let tiny_mask = br##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><defs><mask id="m" x="0" y="0" width="1e-6" height="1"><rect width="1" height="1"/></mask></defs><rect x="100" y="0" width="1" height="1" mask="url(#m)"/></svg>"##;
    assert!(sanitize_svg(tiny_mask).is_err());

    // A6-4: Chained `font-size` `em` amplification, subnormal `font-size`, and compound `transform="scale(...)"`.
    let em_chain = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{}<circle r="100em"/>{}</svg>"##,
      r##"<g font-size="1000000em">"##.repeat(6),
      "</g>".repeat(6)
    );
    assert!(sanitize_svg(em_chain.as_bytes()).is_err());
    let subnormal_font_marker = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10" font-size="1e-35"><defs><marker id="m" viewBox="0 0 1 1" markerWidth="1e-6" markerHeight="1e-6"><rect width="1" height="1"/></marker></defs><path d="M0 0L1 1" stroke="#000" stroke-width="1e-5em" marker-start="url(#m)"/></svg>"##;
    assert!(sanitize_svg(subnormal_font_marker).is_err());
    let compound_scale_morph = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><filter id="f" primitiveUnits="objectBoundingBox"><feMorphology radius="10"/></filter></defs><g filter="url(#f)"><rect width="100" height="100" transform="scale(1000000) scale(1000000) scale(1000000) scale(1000000) scale(1000000) scale(1000000)"/></g></svg>"##;
    assert!(sanitize_svg(compound_scale_morph).is_err());

    // A6-5: High-scale filtered group exceeding i32 bounds must fail closed without panic in `verify_bounded_usvg_tree_for_render`.
    let high_scale_filter = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><filter id="f"><feFlood/></filter></defs><g transform="scale(1000)"><rect x="5000" y="0" width="1" height="1" filter="url(#f)"/></g></svg>"##;
    let hs_tree = myoxus_public_render::preview::parse_bounded_svg_tree(
      high_scale_filter,
      &usvg::Options::default(),
      10_000,
      20_000,
      8 * 1024 * 1024,
    )
    .expect("parse moderate scale filter svg");
    assert!(
      myoxus_public_render::preview::verify_bounded_usvg_tree_for_render(&hs_tree, 1.0, 100, 100, 20_000, 500_000,)
        .is_err()
    );

    // A6-6: Cumulative stroke-dasharray DoS across lines must fail closed before `resvg::render`.
    let dash_bomb = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">{}</svg>"##,
      r##"<line x1="0" y1="0" x2="10000" y2="0" stroke="#000" stroke-width="2" stroke-dasharray="0.5 0.5"/>"##
        .repeat(10)
    );
    let dash_tree = myoxus_public_render::preview::parse_bounded_svg_tree(
      dash_bomb.as_bytes(),
      &usvg::Options::default(),
      10_000,
      20_000,
      8 * 1024 * 1024,
    )
    .expect("parse dash bomb svg");
    assert!(
      myoxus_public_render::preview::verify_bounded_usvg_tree_for_render(&dash_tree, 1.0, 100, 100, 20_000, 500_000,)
        .is_err()
    );
  }

  #[test]
  fn cycle7_blocks_at_dash_lang_nested_font_shorthand_dasharray_and_filter_offset_overflow() {
    // A7-1: `@- ` is not a valid `simplecss` ident and must not bypass `<style>` validation.
    let at_dash_cycle = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>@- #c1{clip-path:url(#c2)}@- #c2{clip-path:url(#c1)}</style><defs><clipPath id="c1"><rect width="1" height="1"/></clipPath><clipPath id="c2"><rect width="1" height="1"/></clipPath></defs><rect width="10" height="10" clip-path="url(#c1)"/></svg>"##;
    assert!(sanitize_svg(at_dash_cycle).is_err());

    // A7-2: Nested `(` or quotes inside `:lang(...)` and unquoted commas inside `[...]` must fail closed.
    let lang_nested = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>#absent:lang((a), #c1, (b)){clip-path:url(#c2)}#absent:lang((a), #c2, (b)){clip-path:url(#c1)}</style><defs><clipPath id="c1"><rect width="1" height="1"/></clipPath><clipPath id="c2"><rect width="1" height="1"/></clipPath></defs><rect width="10" height="10" clip-path="url(#c1)"/></svg>"##;
    assert!(sanitize_svg(lang_nested).is_err());
    let bracket_comma = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>#absent[a="x", #c1, b="y"]{clip-path:url(#c2)}</style><defs><clipPath id="c1"><rect width="1" height="1"/></clipPath><clipPath id="c2"><rect width="1" height="1"/></clipPath></defs><rect width="10" height="10" clip-path="url(#c1)"/></svg>"##;
    assert!(sanitize_svg(bracket_comma).is_err());

    // A7-3: CSS `font` shorthand, trailing-token truncation, relative `xx-large`, `<use>` chains, and `<style>` transform.
    let huge_font_shorthand = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><text style="font: 3e36px sans-serif">x</text></svg>"##;
    assert!(sanitize_svg(huge_font_shorthand).is_err());
    let truncated_font_size = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><text style="font-size: 3e36px !x">x</text></svg>"##;
    assert!(sanitize_svg(truncated_font_size).is_err());
    let truncated_inherit = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><g clip-path="url(#c)"><rect style="clip-path: inherit=x" width="5" height="5"/></g><defs><clipPath id="c"><rect width="5" height="5"/></clipPath></defs></svg>"##;
    assert!(sanitize_svg(truncated_inherit).is_err());
    let xxlarge_chain = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">{}<text>x</text>{}</svg>"##,
      r##"<g font-size="xx-large">"##.repeat(20),
      "</g>".repeat(20)
    );
    assert!(sanitize_svg(xxlarge_chain.as_bytes()).is_err());
    let use_font_chain = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><g id="u0" font-size="100em"><text>x</text></g><use id="u1" href="#u0" font-size="100em"/></defs><use href="#u1" font-size="100em"/></svg>"##;
    assert!(sanitize_svg(use_font_chain).is_err());
    let use_style_scale_chain = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><g id="s0" style="transform: scale(10)"><rect width="1" height="1"/></g><use id="s1" href="#s0" style="transform: scale(10)"/><use id="s2" href="#s1" style="transform: scale(10)"/><use id="s3" href="#s2" style="transform: scale(10)"/></defs><use href="#s3" style="transform: scale(10)"/></svg>"##;
    assert!(sanitize_svg(use_style_scale_chain).is_err());
    let style_transform_chain = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>g {{ transform: scale(10); }}</style>{}<rect width="1" height="1"/>{}</svg>"##,
      "<g>".repeat(5),
      "</g>".repeat(5)
    );
    assert!(sanitize_svg(style_transform_chain.as_bytes()).is_err());
    // Legitimate CSS `font` shorthand remains supported.
    let valid_font_shorthand = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="40"><text x="4" y="20" style="font: bold 14px/1.2 Inter, sans-serif">OK</text></svg>"##;
    assert!(sanitize_svg(valid_font_shorthand).is_ok());

    // A7-4: Oversized `stroke-dasharray` list fails closed before `usvg` parsing.
    let huge_dasharray = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10" stroke-dasharray="{}"><path d="M0 0L10 0" stroke="#000"/></svg>"##,
      "0 ".repeat(100)
    );
    assert!(sanitize_svg(huge_dasharray.as_bytes()).is_err());

    // A7-5: `feOffset` / `feDropShadow` scaled `dx`/`dy` overflow fails closed in `verify_bounded_usvg_tree_for_render`.
    let offset_overflow = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><filter id="f"><feOffset dx="1000000" dy="0"/></filter></defs><g transform="scale(5000)"><rect width="1" height="1" filter="url(#f)"/></g></svg>"##;
    let offset_tree = myoxus_public_render::preview::parse_bounded_svg_tree(
      offset_overflow,
      &usvg::Options::default(),
      10_000,
      20_000,
      8 * 1024 * 1024,
    )
    .expect("parse feOffset svg");
    assert!(
      myoxus_public_render::preview::verify_bounded_usvg_tree_for_render(&offset_tree, 1.0, 100, 100, 20_000, 500_000)
        .is_err()
    );
    let shadow_overflow = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><filter id="f"><feDropShadow dx="1000000" dy="0" stdDeviation="0"/></filter></defs><g transform="scale(5000)"><rect width="1" height="1" filter="url(#f)"/></g></svg>"##;
    let shadow_tree = myoxus_public_render::preview::parse_bounded_svg_tree(
      shadow_overflow,
      &usvg::Options::default(),
      10_000,
      20_000,
      8 * 1024 * 1024,
    )
    .expect("parse feDropShadow svg");
    assert!(
      myoxus_public_render::preview::verify_bounded_usvg_tree_for_render(&shadow_tree, 1.0, 100, 100, 20_000, 500_000)
        .is_err()
    );

    // Real Merman flowchart SVG must continue to pass bounded parsing and sanitization cleanly.
    use myoxus_pdf_export::mermaid::{MermaidExportRenderer, MermanSvgRenderer};
    let mermaid_svg = MermanSvgRenderer
      .render_svg("flowchart LR\n A[Start] --> B[Finish]", "diag-1")
      .expect("render flowchart");
    myoxus_public_render::preview::parse_bounded_svg_tree(
      mermaid_svg.as_bytes(),
      &usvg::Options::default(),
      100_000,
      20_000,
      8 * 1024 * 1024,
    )
    .expect("Merman flowchart SVG must pass parse_bounded_svg_tree");
  }

  #[test]
  fn cycle8_blocks_css_bang_star_smuggling_nested_svg_viewport_and_gif_frame_spoofs() {
    use base64::Engine as _;

    // A8-1: Semicolon-free `simplecss` declaration smuggling via `!`, `!important <next>`, or `*`
    // in `<style>` and inline `style=""` must fail closed, while legitimate `!important;` passes.
    let bang_smuggle_style = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>rect { a:1!font-size:1e38px; }</style><rect width="1" height="1"/></svg>"##;
    assert!(sanitize_svg(bang_smuggle_style).is_err());
    let important_smuggle = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>rect { fill:red !important font-size:1e38px; }</style><rect width="1" height="1"/></svg>"##;
    assert!(sanitize_svg(important_smuggle).is_err());
    let star_smuggle = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="1" height="1" style="a:1 *font-size:1e38px"/></svg>"##;
    assert!(sanitize_svg(star_smuggle).is_err());
    let inline_bang_smuggle = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="1" height="1" style="a:1!transform:scale(50000)"/></svg>"##;
    assert!(sanitize_svg(inline_bang_smuggle).is_err());
    let valid_important = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>rect { fill: #222 !important; }</style><rect width="10" height="10"/></svg>"##;
    assert!(sanitize_svg(valid_important).is_ok());

    // A8-2: Nested `<svg>` percentage viewport compounding, tiny `viewBox` scale amplification,
    // and `<use>` chains through `<symbol viewBox>` must fail closed before `usvg`.
    let nested_pct_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><svg width="1000000%" height="1000000%"><svg width="1000000%" height="1000000%"><ellipse rx="100%" ry="100%"/></svg></svg></svg>"##;
    assert!(sanitize_svg(nested_pct_svg).is_err());
    let tiny_viewbox_scale = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><svg viewBox="0 0 0.0001 0.0001" width="1000" height="1000"><rect width="1" height="1"/></svg></svg>"##;
    assert!(sanitize_svg(tiny_viewbox_scale).is_err());
    let sub_epsilon_vb = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1e-9 1e-9" width="10" height="10"><rect width="1" height="1"/></svg>"##;
    assert!(sanitize_svg(sub_epsilon_vb).is_err());
    let symbol_use_scale = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><symbol id="s1" viewBox="0 0 0.01 0.01"><rect width="1" height="1"/></symbol></defs><use href="#s1" width="1000" height="1000"/></svg>"##;
    assert!(sanitize_svg(symbol_use_scale).is_err());

    // A8-3: Spoofed GIF (1x1 Logical Screen Descriptor with 3500x3500 Image Descriptor),
    // MIME/magic mismatch, and repeated raster pattern decode amplification must fail closed.
    let mut spoof_gif = Vec::new();
    spoof_gif.extend_from_slice(b"GIF89a");
    spoof_gif.extend_from_slice(&1u16.to_le_bytes()); // screen width = 1
    spoof_gif.extend_from_slice(&1u16.to_le_bytes()); // screen height = 1
    spoof_gif.extend_from_slice(&[0x00, 0x00, 0x00]); // no GCT
    spoof_gif.push(0x2C); // Image Descriptor
    spoof_gif.extend_from_slice(&0u16.to_le_bytes()); // left
    spoof_gif.extend_from_slice(&0u16.to_le_bytes()); // top
    spoof_gif.extend_from_slice(&3500u16.to_le_bytes()); // frame width = 3500
    spoof_gif.extend_from_slice(&3500u16.to_le_bytes()); // frame height = 3500
    spoof_gif.push(0x00); // packed
    spoof_gif.extend_from_slice(&[0x02, 0x00, 0x3B]); // LZW min code size, empty subblock, trailer
    assert!(
      myoxus_public_render::preview::validate_embedded_raster_data("image/gif", &spoof_gif, 1024 * 1024, 16_000_000)
        .is_none()
    );
    let spoof_gif_b64 = base64::engine::general_purpose::STANDARD.encode(&spoof_gif);
    let spoof_gif_svg = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image width="10" height="10" href="data:image/gif;base64,{spoof_gif_b64}"/></svg>"##
    );
    assert!(sanitize_svg(spoof_gif_svg.as_bytes()).is_err());

    // MIME mismatch: valid 1x1 PNG labeled as image/gif must fail closed.
    let png_bytes = base64::engine::general_purpose::STANDARD.decode(PNG).unwrap();
    assert!(
      myoxus_public_render::preview::validate_embedded_raster_data("image/gif", &png_bytes, 1024 * 1024, 16_000_000)
        .is_none()
    );
    assert_eq!(
      myoxus_public_render::preview::validate_embedded_raster_data("image/png", &png_bytes, 1024 * 1024, 16_000_000),
      Some(1)
    );

    // Repeated raster `<image>` inside `<pattern>` referenced by many paths exceeds total raster pixel budget.
    let mut big_png = Vec::new();
    let img = image::RgbaImage::new(1000, 1000);
    img
      .write_to(&mut std::io::Cursor::new(&mut big_png), image::ImageFormat::Png)
      .unwrap();
    let big_png_b64 = base64::engine::general_purpose::STANDARD.encode(&big_png);
    let rects = r##"<rect width="10" height="10" fill="url(#p)"/>"##.repeat(70);
    let repeated_raster_svg = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><pattern id="p" width="10" height="10" patternUnits="userSpaceOnUse"><image width="10" height="10" href="data:image/png;base64,{big_png_b64}"/></pattern></defs>{rects}</svg>"##
    );
    assert!(sanitize_svg(repeated_raster_svg.as_bytes()).is_err());
  }

  #[test]
  fn cycle9_blocks_css_comment_desync_compact_viewbox_nested_clippath_and_important_em_bypasses() {
    // S9-1: CSS comments in `<style>` or inline `style=""` fail closed so `simplecss-0.2.2`
    // cannot desync across `/* } */`, `/* ; */`, or `/* ) */`.
    let comment_in_value = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>rect { fill: red /* } */ ; font-size: 1e38px; }</style><rect width="1" height="1"/></svg>"##;
    assert!(sanitize_svg(comment_in_value).is_err());
    let comment_in_inline = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="1" height="1" style="/* comment */ fill: red"/></svg>"##;
    assert!(sanitize_svg(comment_in_inline).is_err());

    // S9-2: Compact SVG viewBox grammar without whitespace separators must fail closed.
    let compact_sign_vb = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0+0+1e-9+1e-9" width="10" height="10"><rect width="1" height="1"/></svg>"##;
    assert!(sanitize_svg(compact_sign_vb).is_err());
    let compact_dot_vb = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 .000000001.000000001" width="10" height="10"><rect width="1" height="1"/></svg>"##;
    assert!(sanitize_svg(compact_dot_vb).is_err());

    // S9-3: Deeply nested `<g clip-path="url(#...)">` inside `<clipPath>` chains must hit
    // the cumulative clip/mask budget and fail closed.
    let mut nested_clips = String::from(r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>"##);
    nested_clips.push_str(r##"<clipPath id="c0"><rect width="100" height="100"/></clipPath>"##);
    for i in 1..=20 {
      nested_clips.push_str(&format!(
        r##"<clipPath id="c{i}"><g clip-path="url(#c{})"><rect width="100" height="100"/></g></clipPath>"##,
        i - 1
      ));
    }
    nested_clips.push_str(r##"</defs><rect width="100" height="100" clip-path="url(#c20)"/></svg>"##);
    assert!(sanitize_svg(nested_clips.as_bytes()).is_err());

    // S9-4: Duplicate `font-size` with `!important` + `em` sizing on nested `<svg>`/`<use>`
    // and duplicate `transform` declarations must fail closed.
    let important_em_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" style="font-size:100000px !important; font-size:1px"><svg width="1000em" height="1000em"><rect width="1" height="1"/></svg></svg>"##;
    assert!(sanitize_svg(important_em_svg).is_err());
    let important_transform_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><g style="transform:scale(200) !important; transform:scale(1)"><g style="transform:scale(200) !important; transform:scale(1)"><rect width="1" height="1"/></g></g></svg>"##;
    assert!(sanitize_svg(important_transform_svg).is_err());
  }

  #[test]
  fn cycle10_blocks_unicode_ws_paren_brace_desync_and_malicious_webp_headers() {
    use base64::Engine as _;
    // S10-1: Non-ASCII whitespace before `@` and `{` inside `(...)` must fail closed before `simplecss`.
    let nbsp_at_desync = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"><style>\u{00A0}@a { x: f({); } rect { font-size: 1e38px; }</style><rect width=\"1\" height=\"1\"/></svg>";
    assert!(sanitize_svg(nbsp_at_desync.as_bytes()).is_err());
    let paren_brace_desync = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>@media all { x: f({); } rect { font-size: 1e38px; }</style><rect width="1" height="1"/></svg>"##;
    assert!(sanitize_svg(paren_brace_desync).is_err());
    let at_media_valid = br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>@media all { rect { fill: #333; } }</style><rect width="1" height="1"/></svg>"##;
    assert!(sanitize_svg(at_media_valid).is_ok());

    // S10-2: VP8X 1x1 header paired with VP8 16383x16383 bitstream (384 MiB OOM in image-webp)
    // and ANMF 1x1 + ALPH + VP8 16x16 mismatch (yuv.rs panic) must fail closed.
    let mut oom_webp = Vec::new();
    oom_webp.extend_from_slice(b"RIFF");
    oom_webp.extend_from_slice(&40u32.to_le_bytes());
    oom_webp.extend_from_slice(b"WEBP");
    oom_webp.extend_from_slice(b"VP8X");
    oom_webp.extend_from_slice(&10u32.to_le_bytes());
    oom_webp.extend_from_slice(&[0u8; 10]); // canvas 1x1
    oom_webp.extend_from_slice(b"VP8 ");
    oom_webp.extend_from_slice(&10u32.to_le_bytes());
    oom_webp.extend_from_slice(&[0x00, 0x00, 0x00, 0x9D, 0x01, 0x2A]);
    oom_webp.extend_from_slice(&16383u16.to_le_bytes());
    oom_webp.extend_from_slice(&16383u16.to_le_bytes());
    assert!(myoxus_public_render::preview::validate_webp_dimensions(&oom_webp, 16_000_000).is_none());
    assert!(
      myoxus_public_render::preview::validate_embedded_raster_data("image/webp", &oom_webp, 1024 * 1024, 16_000_000)
        .is_none()
    );
    let oom_webp_svg = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image width="10" height="10" href="data:image/webp;base64,{}"/></svg>"##,
      base64::engine::general_purpose::STANDARD.encode(&oom_webp)
    );
    assert!(sanitize_svg(oom_webp_svg.as_bytes()).is_err());

    let mut panic_webp = Vec::new();
    let anmf_payload_len = 16u32 + (8 + 2) + (8 + 10);
    let riff_len = 4u32 + (8 + 10) + (8 + anmf_payload_len);
    panic_webp.extend_from_slice(b"RIFF");
    panic_webp.extend_from_slice(&riff_len.to_le_bytes());
    panic_webp.extend_from_slice(b"WEBP");
    panic_webp.extend_from_slice(b"VP8X");
    panic_webp.extend_from_slice(&10u32.to_le_bytes());
    panic_webp.extend_from_slice(&[0x12, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // anim+alpha, 1x1
    panic_webp.extend_from_slice(b"ANMF");
    panic_webp.extend_from_slice(&anmf_payload_len.to_le_bytes());
    panic_webp.extend_from_slice(&[0u8; 16]); // frame x=0,y=0,w=1,h=1
    panic_webp.extend_from_slice(b"ALPH");
    panic_webp.extend_from_slice(&2u32.to_le_bytes());
    panic_webp.extend_from_slice(&[0x00, 0xFF]);
    panic_webp.extend_from_slice(b"VP8 ");
    panic_webp.extend_from_slice(&10u32.to_le_bytes());
    panic_webp.extend_from_slice(&[0x00, 0x00, 0x00, 0x9D, 0x01, 0x2A]);
    panic_webp.extend_from_slice(&16u16.to_le_bytes());
    panic_webp.extend_from_slice(&16u16.to_le_bytes());
    assert!(myoxus_public_render::preview::validate_webp_dimensions(&panic_webp, 16_000_000).is_none());

    // Legitimate lossless WebP passes validation.
    let mut valid_webp = Vec::new();
    image::RgbaImage::new(2, 2)
      .write_to(&mut std::io::Cursor::new(&mut valid_webp), image::ImageFormat::WebP)
      .unwrap();
    assert_eq!(
      myoxus_public_render::preview::validate_webp_dimensions(&valid_webp, 16_000_000),
      Some((2, 2))
    );
  }

  #[test]
  fn cycle11_blocks_anmf_junk_subchunks_and_accepts_valid_webp() {
    use base64::Engine as _;

    // S11-1: ANMF with interleaved `JUNK` subchunk between `ALPH` and `VP8 ` must fail closed.
    let mut anmf_junk = Vec::new();
    let anmf_payload_len = 16u32 + (8 + 2) + (8 + 10) + (8 + 10);
    let riff_len = 4u32 + (8 + 10) + (8 + 6) + (8 + anmf_payload_len);
    anmf_junk.extend_from_slice(b"RIFF");
    anmf_junk.extend_from_slice(&riff_len.to_le_bytes());
    anmf_junk.extend_from_slice(b"WEBP");
    anmf_junk.extend_from_slice(b"VP8X");
    anmf_junk.extend_from_slice(&10u32.to_le_bytes());
    anmf_junk.extend_from_slice(&[0x12, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    anmf_junk.extend_from_slice(b"ANIM");
    anmf_junk.extend_from_slice(&6u32.to_le_bytes());
    anmf_junk.extend_from_slice(&[0u8; 6]);
    anmf_junk.extend_from_slice(b"ANMF");
    anmf_junk.extend_from_slice(&anmf_payload_len.to_le_bytes());
    anmf_junk.extend_from_slice(&[0u8; 16]);
    anmf_junk.extend_from_slice(b"ALPH");
    anmf_junk.extend_from_slice(&2u32.to_le_bytes());
    anmf_junk.extend_from_slice(&[0x00, 0xFF]);
    anmf_junk.extend_from_slice(b"JUNK");
    anmf_junk.extend_from_slice(&10u32.to_le_bytes());
    anmf_junk.extend_from_slice(&[0x00, 0x00, 0x00, 0x9D, 0x01, 0x2A]);
    anmf_junk.extend_from_slice(&16383u16.to_le_bytes());
    anmf_junk.extend_from_slice(&16383u16.to_le_bytes());
    anmf_junk.extend_from_slice(b"VP8 ");
    anmf_junk.extend_from_slice(&10u32.to_le_bytes());
    anmf_junk.extend_from_slice(&[0x00, 0x00, 0x00, 0x9D, 0x01, 0x2A]);
    anmf_junk.extend_from_slice(&1u16.to_le_bytes());
    anmf_junk.extend_from_slice(&1u16.to_le_bytes());
    assert!(myoxus_public_render::preview::validate_webp_dimensions(&anmf_junk, 16_000_000).is_none());
    let anmf_junk_svg = format!(
      r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image width="10" height="10" href="data:image/webp;base64,{}"/></svg>"##,
      base64::engine::general_purpose::STANDARD.encode(&anmf_junk)
    );
    assert!(sanitize_svg(anmf_junk_svg.as_bytes()).is_err());

    // Real multi-color 32x32 RGBA lossless WebP passes container validation cleanly.
    let mut complex_img = image::RgbaImage::new(32, 32);
    for (x, y, px) in complex_img.enumerate_pixels_mut() {
      *px = image::Rgba([
        ((x * 7 + y * 3) & 0xFF) as u8,
        ((x * 5 + y * 11) & 0xFF) as u8,
        ((x ^ y) * 8) as u8,
        if (x + y) % 3 == 0 { 128 } else { 255 },
      ]);
    }
    let mut complex_webp = Vec::new();
    complex_img
      .write_to(&mut std::io::Cursor::new(&mut complex_webp), image::ImageFormat::WebP)
      .unwrap();
    assert_eq!(
      myoxus_public_render::preview::validate_webp_dimensions(&complex_webp, 16_000_000),
      Some((32, 32))
    );
  }
}
