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

- In `crates/calc/src/{recalc,recalc/pass_host,eval}.rs`, share the
  recalculation deadline, work and spill budgets across the pass. Report
  evaluated cells and unverifiable inputs to the caller. Allow per-session
  random seeds for explicit recalculation. Expose the dirty
  closure, follow spill followers and support explicit calculation without
  changing manual mode. Cap intermediate arrays at one Excel column in
  the evaluator and `crates/functions/src/util.rs`.
- In `crates/calc/src/eval/{call,reference_fns}.rs`, flag uncertain
  date coercions, negative XNPV rates and lookup
  modes for the caller. Excel can resolve these inputs from the original
  formulas. Return a reference error when INDEX selects a nonexistent
  area of a single array, matching its reference path.
- In `crates/calc/src/recalc/graph.rs`, allow a session to bind extra
  precedents for dynamic nodes against one immutable sheet layout. This
  keeps an independent edit from refreshing saved volatile values and
  their dependents. Full recalculation is unaffected.
- Expose the cell formula encoder, dynamic array metadata template and
  Craft string escaping in `crates/xlsx/src/{lib,write}.rs`. The server
  can splice a changed cell without regenerating the rest of its sheet.
  Both paths use the same reference and implicit intersection rules.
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
- In `crates/formula/src/{input,parser}.rs` allow the host to supply the
  function aliases for decimal-comma locales. Keep GridCraft’s tokenizer,
  scoped LET/LAMBDA binding rules, array separators and printer in one path.
- Trim `crates/engine` file and print registrations, PDF equation drawing,
  chart SVG, paper layout, CSV and JSON file conversion. Retain the header
  and footer code conversions from `cmd/print/header_footer.rs`. Keep
  `io::XLSX_FUNCTIONS`, clipboard and in-memory image helpers. Path reads
  fail unconditionally. Remove unused file state, file-specific control
  and filter conversions and related imports. Omit upstream app-level
  engine, macro and file-format tests tied to removed paths. Stash tests
  reopen XLSX directly.
- In `crates/engine/src/{lib,cmd}.rs`, a disposable structural command
  can defer automatic calculation and control synchronization. The adapter
  checks the reference changes before invoking the bounded calculation path.
- Re-export the worksheet writer’s existing pixel conversions for targeted
  size changes in `crates/xlsx/src/lib.rs`.
- In `crates/engine/src/cmd/sheet/tabs.rs` check that a visible sheet
  survives deletion, including when removing a hidden sheet.
- The Myoxus adapter accepts no raw engine commands. The upstream engine
  includes automation code in its session implementation. Importing an
  XLSX never executes a command or starts a session.
- In `crates/model/src/password.rs`, construct the derived salt array directly
  via `std::array::from_fn` instead of mutating a zero-initialized buffer, and
  separate inline `#[cfg(test)]` modules in `crates/model/src/password.rs` and
  `crates/engine/src/cmd/review.rs` into sibling `*_test.rs` files via
  `#[path = "..."]`. In `crates/xlsx/src/{write.rs,passthrough/write.rs}`,
  index preserved `xl/media/image*` deduplication hashes in `Out::preserved_part`
  so worksheet/workbook XML parts do not flow through the media deduplication
  hasher.
