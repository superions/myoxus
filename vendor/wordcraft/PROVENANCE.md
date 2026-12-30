# WordCraft codec provenance

Upstream release: `v0.20.1`.

Source: https://github.com/storytold/wordcraft at commit
`f2e6403b9cf5284ea13101187aa365842a438f8e`.

Upstream `v0.20.1` pairs with https://github.com/storytold/craft-libs at commit
`ad10c35ae545f0fb816364381a1a8154012b2359`, consolidated at `../craft-libs/`
(see `vendor/craft-libs/PROVENANCE.md`) and shared with `vendor/deckcraft`.

Retained crates:

- `crates/geom` (including the `image` feature backed directly by `image` 0.25),
  `crates/doc`, `crates/docx`, `crates/fonts`, `crates/layout`, `crates/render`,
  and `crates/pdf` from `storytold/wordcraft` (with upstream MIT/Apache-2.0
  licences, NOTICE and attribution preserved).

The root Cargo manifests are reduced to these retained headless crates and
exclude the WordCraft desktop/GUI application crates (`wordcraft`,
`wordcraft-ui`, `wordcraft-app`, `wordcraft-validate`), bundled desktop font
assets (`assets/fonts/*`), and unrelated media/image codec crates
(`craft-image-codecs`, `craft-tiff`).

Upstream `craft-zip` natively uses the `zip` 9 API; no custom ZIP filename patch
is required. `craft-libs/Cargo.toml` selects `zip = "9.8.2"` with the same
`deflate-flate2-zlib-rs` feature used by the server.

Retained local Myoxus patches:

1. **Full theme-font embedding** (`craft-wordmodel`, `craft-docx`,
   `wordcraft-doc`, `wordcraft-docx`): exposes `FontToEmbed` and `embed_fonts`
   using the existing embedded-part writer, including OOXML font obfuscation and
   `w:embedTrueTypeFonts` / `w:saveSubsetFonts` settings persistence. Font
   selection, validation and embedding permissions remain with the server
   adapter; no WordCraft font assets or layout code are included.
2. **Paired SVG/PNG pictures** (`craft-wordmodel`, `craft-docx`,
   `wordcraft-doc`, `wordcraft-docx`): retains optional SVG media beside each
   raster fallback (`svg_images` / `pair_svg`), reading and writing Office's
   standard `asvg:svgBlip` relationship while preserving upstream
   missing-picture diagnostics without fetching external content. The
   section-metadata roundtrip tests check the required ignorable namespace
   prefixes as a set, allowing the additional `asvg` prefix.
3. **Caller-bounded DOCX pre-bridge entrypoint** (`wordcraft-docx`): exposes
   `read_shared_with_limits` running `cfb_guard::check` and delegating to
   `craft_docx::read_with_limits` so Myoxus enforces per-part, total-package,
   XML-element, and block-count caps before running `from_shared_model`.
4. **Targeted upstream fidelity & diagnostic backports** (`crates/doc/src/styles.rs`,
   `crates/docx/Cargo.toml`, `crates/docx/src/lib.rs`): backports `storytold/wordcraft`
   `#6030` (`4cd731e69d`, `Normal Table` / `Table Grid` table style inheritance) and
   `a176c9c6b4` (logging `altChunk`, chart, and SmartArt conversion errors instead of
   silently dropping them).
5. **Headless `geom`, `fonts`, `layout`, `render`, and `pdf` alignment**
   (`crates/geom`, `crates/fonts`, `crates/render`, `crates/pdf`): wires
   `crates/geom`'s `image` feature (`picture.rs`) directly onto the workspace
   `image` 0.25 crate without `craft-image-codecs`/`craft-tiff`; strips
   bundled desktop fonts (`assets/fonts/*`) from `wordcraft-fonts` (`BUNDLED = &[]`
   with `epaint_default_fonts 0.37` `UBUNTU_LIGHT` fallback); drops
   `wordcraft-render`'s non-wasm `vello_cpu/multithreading` feature; and aligns
   onto the server lock's `vello_cpu 0.2`, `vello_common 0.2`, `skrifa 0.47`,
   `harfrust 0.13`, and `kurbo 0.13` versions.
