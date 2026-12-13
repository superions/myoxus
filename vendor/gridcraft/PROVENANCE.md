# GridCraft headless server subset

[GridCraft 0.20.0](https://github.com/storytold/gridcraft/tree/fc9fd456b70041e7beced6d295085b83349c3ea3)
is pinned at `fc9fd456b70041e7beced6d295085b83349c3ea3`.
The upstream `LICENSE-MIT`, `LICENSE-APACHE`, `NOTICE` and `ATTRIBUTION.md`
are included unchanged (MIT OR Apache-2.0). No branded assets or UI fonts
are bundled.

## Retained dependencies

The server uses the `engine` and `xlsx` libraries. They depend on `core`,
`model`, `formula`, `functions`, `calc`, `numfmt`, `chart` (chart commands)
and `math` (equation model and OMML). The root manifest retains those paths,
the corresponding external dependencies and upstream lint settings.
The server lockfile owns resolution. Apps, UI, MCP, PDF, sandbox binaries,
benchmarks, standalone test targets and packaging are excluded.

## Myoxus changes

- Replace the Craft-Libs Git edges at `8fa4db64a9bb943520259ea95331a303ba788f21`
  with paths into the [shared patched workspace](../craft-libs/PROVENANCE.md)
  at `ad10c35ae545f0fb816364381a1a8154012b2359`. Its `sheet` and `xlsx`
  crates are taken from that same revision. The latter writes differential
  style borders before protection in schema order. Use the server ZIP
  feature `deflate-flate2-zlib-rs`.
- Trim `crates/xlsx` to XLSX. Drop the format sniffer, encrypted inputs,
  CSV, ODS, XLS and XLSB adapters, their test helpers and the unused sheet
  name insertion path. Keep SpreadsheetML reading and writing together.
- In `crates/xlsx/src/sheet_read.rs`, retain cached array followers in the
  sparse spill map. The desktop reader discards these values in anticipation
  of a recalculation. A server read must display saved results before any
  calculation and keep them separate from user input.
- In `crates/xlsx/src/{lib,package,read,sheet_read,write}.rs`, share the
  server package and XML limits with the inspection pass. Reduce the caps
  for sheets, cells, shared strings, shared formulas and array expansion.
  Propagate a failed sheet read instead of synthesizing an empty sheet.
  Charge pending output parts before retaining their buffers and reject
  oversized candidates before compression.
- Trim `crates/engine` file and print registrations, PDF equation drawing,
  chart SVG, paper layout, CSV and JSON file conversion. Retain the header
  and footer code conversions from `cmd/print/header_footer.rs`. Keep
  `io::XLSX_FUNCTIONS`, clipboard and in-memory image helpers. Path reads
  fail unconditionally. Remove unused file state, file-specific control
  and filter conversions and related imports. Omit upstream app-level
  engine, macro and file-format tests tied to removed paths. Stash tests
  reopen XLSX directly.
- The Myoxus adapter accepts no raw engine commands. The upstream engine
  includes automation code in its session implementation. Importing an
  XLSX never executes a command or starts a session.
