# DeckCraft headless codec & rasterizer provenance

Upstream release: `v0.20.0`  
Upstream repository: https://github.com/storytold/deckcraft  
Pinned commit: `e4647a53d26f4dc6aaf29d1a46b3f38b7e325ab3`  
SPDX license: `MIT OR Apache-2.0` (upstream `LICENSE-APACHE`, `LICENSE-MIT`, `NOTICE`, and `ATTRIBUTION.md` preserved in this directory).

## Retained Crates (Headless Server Subset)

- `crates/geom` (`deckcraft-geom`)
- `crates/color` (`deckcraft-color`)
- `crates/model` (`deckcraft-model`)
- `crates/anim` (`deckcraft-anim`)
- `crates/pptx` (`deckcraft-pptx`)
- `crates/fonts` (`deckcraft-fonts`)
- `crates/text` (`deckcraft-text`)
- `crates/render` (`deckcraft-render`, CPU-only `vello_cpu`)

Excluded: desktop GUI/editor crates (`ui-egui`, `engine`, `app`, `apps/`), standalone CLI/MCP binaries, GPU (`wgpu`/`winit`) crates, and bundled non-Myoxus font directories (`CRAFT_FONTS_DIR` is not used).

## Retained Local Myoxus Patches

1. **Direct shared `vendor/craft-libs` wiring** (`Cargo.toml`, `crates/fonts/Cargo.toml`, `crates/fonts/src/fontdb.rs`, `crates/text/Cargo.toml`, `crates/text/src/lib.rs`, `crates/pptx/Cargo.toml`): binds `craft-*` crates directly to `../craft-libs/crates/*` instead of the unvendored `craft` UI facade, using `craft-font-catalog` (`default-features = false`) and `craft-text` (`default-features = false`), and drops the unvendored `deckcraft-engine` dev-dependency from `crates/pptx/Cargo.toml`.
2. **Isolated headless `FontDb::global()`** (`crates/fonts/src/fontdb.rs`): initializes the process-global `FontDb` with `FontDb::with_font_dirs(Vec::new())` and `set_system_fallback(false)` so headless server rendering never scans host OS system font directories and strictly renders using Myoxus-approved server fonts (plus the compiled-in last-resort face).
3. **Shared `craft-libs@ad10c35a` `LegendEntry.deleted` compatibility** (`crates/pptx/src/convert.rs`): initializes `craft_drawingml::chart::LegendEntry.deleted` to `false` when bridging DeckCraft chart legend entries.
4. **Untrusted PPTX/POTX headless rasterizer DoS & OOM hardening** (`crates/render/src/{chart,geometry,images,metafile,paint,pathgrad,pattern,radar,renderer,table,warp}.rs`): guards anisotropic/degenerate transforms (`axis_scale_drawable`, `rect_drawable`) across strokes, tables, charts, text bodies, and missing-image placeholders; bounds all `with_dashes` call sites via `limit_dash_count` (dropping sub-pixel dashes and clamping stroke width/miter limit); pre-checks `QuadTo`/`CurveTo` subdivision counts in `pathgrad::polygons` before `kurbo::flatten`; enforces cumulative point and decoration budgets (`MAX_WARP_TOTAL_POINTS`, `MAX_DECO_PIECES`) and diagonal-scaled flattening tolerance in `warp::draw`; tightens chart rasterization caps (`MAX_CHART_CELLS = 100_000`, skipped `None` bars, strided category/data labels, capped legend/marker/pie/radar spoke counts, and thread-local `TILE_CACHE` `Arc<Pixmap>` reuse in `pattern::fill`); and coalesces identical consecutive metafile clip layers via `Arc::ptr_eq` with a cumulative `MAX_CLIP_PUSH_ELEMENTS = 1_000_000` push budget in `metafile::rasterize`.
5. **Targeted upstream rendering & PPTX fidelity backports** (`crates/render/src/chart.rs`, `crates/pptx/src/lib.rs`, `crates/pptx/tests/it/ole_vml.rs`, `crates/text/src/{symbol,tests}.rs`): backports `storytold/deckcraft` `#1524` (`eda6c9c700`, wrapping long chart titles cleanly above the plot area), `#2543` (`66276498ec` + `e0d910b94b`, preferring `[Content_Types].xml` declared content types for VML OLE previews with complete extension fallback), and `2a1e9a505a` (not rendering Symbol code `0x60` as a grave accent in fallback).
6. **Legacy binary PowerPoint (`.ppt`, `.pot`, `.pps`) import bridge & paired `asvg:svgBlip` preservation** (`Cargo.toml`, `crates/model/src/style.rs`, `crates/pptx/Cargo.toml`, `crates/pptx/src/{lib,convert}.rs`): wires server-hardened `craft-ppt-binary`, extends `is_encrypted` for binary PowerPoint, exposes `sniff_legacy_ppt`, `PptLimits`, `PptxError::{Encrypted, TooLarge}`, and `import_legacy_ppt_report_with_limits` converting legacy presentations through `convert::pres_from_craft` and `DeckDefaults`, and preserves `PictureFill.svg` across `deckcraft-model` ↔ `craft-pptx` for paired OOXML `asvg:svgBlip` vector round-trips.
