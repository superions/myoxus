<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Spreadsheets and presentations

[Documentation](../README.md) / [User guides](./README.md) · [Deutsch](./de/spreadsheets-and-presentations.md)

Work with native server-backed **Spreadsheets (Workbooks)**, embed live
**`/calc` calculation tables** right inside Pages, and author slide decks in
the **Presentation Studio** with theme-adaptive templates, transitions and
PowerPoint (`.pptx`) / PDF export. For native collaborative **Text documents**
(`.docx` / WordCraft Studio), see
[Writing, reading and organizing knowledge](./writing-and-organizing.md#text-documents-wordcraft-studio).

| Section                                                                                                   | What it covers                                                                          |
| --------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------- |
| [Create and edit spreadsheets (Workbooks)](#create-and-edit-spreadsheets-workbooks)                       | Creating, importing `.xlsx`, formulas, localized syntax (EN/DE/FR/ES) and formatting    |
| [Data tools, sheets and Calculation inspector](#data-tools-sheets-and-calculation-inspector)              | Conditional formatting, Sort/Filter, Find & Replace, Freeze panes and `Requires Excel`  |
| [Embed live `/calc` calculation tables on Pages](#embed-live-calc-calculation-tables-on-pages)            | Creating/linking ranges, inline editing, history, PDF and public-page boundaries        |
| [Honest Excel (`.xlsx`) fidelity boundaries](#honest-excel-xlsx-fidelity-boundaries)                      | What downloads byte-for-byte unchanged and what stays preserved for Excel               |
| [Create and design slide decks (Presentation Studio)](#create-and-design-slide-decks-presentation-studio) | 5 theme-adaptive 16:9 templates, 7 slide layouts, two-row studio ribbon and transitions |
| [Present slides and export to PowerPoint or PDF](#present-slides-and-export-to-powerpoint-or-pdf)         | Slideshow playback, speaker notes, PPTX import/export limits and Typst slide PDFs       |

## Create and edit spreadsheets (Workbooks)

Spreadsheets run on the server and are available in server-backed workspaces
(requires permission to create documents):

- **Create blank:** Open the arrow beside **New doc** in the left sidebar →
  **Spreadsheet**.
- **Import `.xlsx`:** Open **All content** → menu → **Import → Excel** (up to
  32 MiB), or drag an `.xlsx` file onto any Page to preview saved values
  (`A1:J20` across up to 4 visible sheets) and click **Import as spreadsheet**
  whenever you want full formula editing.

### Formulas, fill handle and localized function names

- Start any formula with `=` (or start with `'` to store literal text). Click
  or drag across cells — including across sheet tabs — to insert references at
  the caret; prefix with `$` (for example `=A1*$B$1`) to lock a column or row.
- Drag a cell's bottom-right **fill handle** to fill down or across, use
  **Copy / Paste** (automatically adjusting relative references) or **Paste as
  values**, or drag over numbers and click **AutoSum (`Σ`)**.
- **Localized formula syntax (EN, DE, FR, ES):** Formulas are stored canonically
  inside `.xlsx` while displaying and accepting your interface language's
  function names and separators (`,` and `.` in English; `;` and `,` in German,
  French and Spanish):

| English   | Deutsch      | Français     | Español    | Example (EN / DE)                                         |
| --------- | ------------ | ------------ | ---------- | --------------------------------------------------------- |
| `SUM`     | `SUMME`      | `SOMME`      | `SUMA`     | `=SUM(A1:A5,1.5)` / `=SUMME(A1:A5;1,5)`                   |
| `AVERAGE` | `MITTELWERT` | `MOYENNE`    | `PROMEDIO` | `=AVERAGE(B2:B10)` / `=MITTELWERT(B2:B10)`                |
| `IF`      | `WENN`       | `SI`         | `SI`       | `=IF(A1>0,"Yes","No")` / `=WENN(A1>0;"Ja";"Nein")`        |
| `VLOOKUP` | `SVERWEIS`   | `RECHERCHEV` | `BUSCARV`  | `=VLOOKUP(A2,D:E,2,FALSE)` / `=SVERWEIS(A2;D:E;2;FALSCH)` |
| `PMT`     | `RMZ`        | `VPM`        | `PAGO`     | Financial payment calculation                             |

_(Localized variants also cover `COUNT`, `ROUND`, `SUMIF`, `SUMIFS`, `COUNTIF`,
`IFERROR`, `AND`, `OR`, `TODAY`, `DATE`, `DAY`, `MONTH`, `YEAR`, `TRUE`/`FALSE`,
plus `MIN`, `MAX` and `ABS`.)_

### Formatting and keyboard editing

- **Commit / cancel:** `Enter` saves and moves down, `Tab` saves and moves
  right, `Escape` discards the edit. Outside editing, `Tab` leaves the grid;
  `Shift + F10` opens the grid context menu.
- **Formatting (up to 16,384 cells per selection):** Font family (8 presets +
  default), size (8–48 pt), **Bold (`Cmd/Ctrl + B`)**, **Italic (`Cmd/Ctrl +
I`)**, **Underline (`Cmd/Ctrl + U`)**, Strikethrough, 16 text & fill colors,
  9 border presets, horizontal/vertical alignment, **Wrap text**, **Merge &
  center**, **Format Painter** (double-click to lock), and number formats
  (`General`, `Number`, `Comma`, `Percentage`, `Date`, Currency `EUR €` /
  `USD $` / `GBP £`, plus decimal +/-). Selecting cells with differing styles
  shows **Mixed** and updates only the property you change, leaving custom Excel
  formats intact.

## Data tools, sheets and Calculation inspector

- **Conditional formatting:** Highlight rules (`Greater than`, `Less than`,
  `Equal to`, `Not equal to`, `Between`, `Text contains`, `Duplicate values`),
  3 **Color scales**, and **Data bars**.
- **Sort & Filter:** Quick A–Z / Z–A, **Custom Sort** (up to 3 levels, headers
  and case sensitivity), and **AutoFilter** per-column dropdowns.
- **Find & Replace:** Match case (`Aa`), whole cell (`=`), look inside formulas
  (`fx`), current sheet vs. entire workbook scope, Replace / Replace All.
- **View & structure:** **Freeze panes** (active cell, top row, first column),
  view-local **Gridlines** and **Row/column headers** toggles, right-click row,
  column or sheet tabs to insert, rename, move or delete (with broken-reference
  impact warnings).
- **Calculation and results inspector:** Open beside the sheet tabs to trigger
  **Recalculate** and jump directly to cells grouped as **Formula preserved · No
  saved result**, **Formula preserved · Last saved value**, **No saved result**,
  **Saved result**, or **Object position**. Formulas marked **Requires Excel to
  recalculate** preserve both formula and cached value without fabricating zero.
- **History, conflicts & download:** Built-in **Version history** (preview &
  download historical revisions), safe **Reload → Reapply / Discard** conflict
  recovery if changed elsewhere, and download of either **Current version
  (`.xlsx`)** or the byte-for-byte **Original XLSX**.

## Embed live `/calc` calculation tables on Pages

Type **`/calc`** on any editable Page in a server-backed workspace (non-template):

- **New calculation** _(default)_: Creates a fresh backing workbook inside the
  Page's folder and embeds a live editable grid.
- **Choose spreadsheet:** Link a range from an existing same-workspace workbook
  via named range, Excel table, drag selection or address (such as `B14:H28`).
- **Live page interaction:** Edit cells directly on the Page (when you have edit
  rights on both the Page and workbook), resize height (`96–640 px`), toggle
  per-block **Gridlines** and **Headers**, and undo Page-block layout changes
  independently of cell edits.
- **History, PDF & Public pages:**
  - Page version history pins the exact workbook revision and range; restoring a
    Page restores the link without modifying the workbook.
  - **Typst PDF export** prints visible formatted values (auto-splitting wide
    ranges into paginated column bands) and re-checks workbook read access on
    download.
  - **Public HTML pages** display a neutral placeholder unless you **both**
    enable **Include frozen values in public page** on the block **and**
    independently publish the backing workbook. Formulas, hidden rows/columns
    and internal IDs are always stripped from PDF and public HTML outputs.

## Honest Excel (`.xlsx`) fidelity boundaries

Myoxus prioritizes **trustworthy `.xlsx` preservation and everyday editing**
over claiming 100% Microsoft Excel parity:

- **Preserved intact:** Unmodified workbooks download byte-for-byte unchanged.
  Edited exports preserve untouched formulas, structured tables, print areas,
  custom properties, rich data (`xl/richData/*`), workbook extension lists
  (`extLst`) and linked form-control parts (`xl/ctrlProps/*`) outside edited
  cells.
- **Marked `Requires Excel to recalculate` (formula & cache preserved):**
  Unknown Excel add-ins, external/web functions (`WEBSERVICE`, `IMAGE`, `RTD`,
  `STOCKHISTORY`), full-column blank-key `XLOOKUP` matches, negative-rate `XNPV`
  and specialist `WORKDAY`/`WORKDAY.INTL` edge cases.
- **Refused safely unchanged:** Legacy CSE array formulas (`{=...}` without
  dynamic-array metadata), edits to dynamic spill follower cells, and row/column
  inserts/deletes that would desynchronize linked form controls or unsupported
  sheet objects.
- **Not supported:** Macro execution (`.xlsm`), password-encrypted workbooks and
  legacy binary Excel formats (`.xls`, `.xlsb`).

## Create and design slide decks (Presentation Studio)

Open the arrow beside **New doc** in the left sidebar → **Presentation** to
create a collaborative slide deck on the Edgeless canvas.

### Theme-adaptive templates & slide layouts

In server-backed workspaces, new decks start with **`Myoxus Clean 16:9`** tinted
automatically to your workspace's theme. Five built-in theme-adaptive 16:9
templates are available via **Deck Design** (`Myoxus Clean`, `Myoxus Executive`,
`Myoxus Bold Brand`, `Myoxus Midnight`, `Myoxus Split Studio`), each providing
**7 Slide Layouts** (`Title Slide`, `Section Header`, `Title & Content`, `Two
Columns`, `Media & Text`, `Table`, `Blank`), plus `16:9`, `4:3` and custom
aspect ratios.

### Two-row Presentation Studio ribbon

Whenever a Presentation document is open, a dedicated two-row studio ribbon
docks above the canvas:

- **Row 1 (Primary):** Undo/Redo, **Format Painter**, slide counter, **Add
  slide** (from any layout), Duplicate/Delete slide, **Deck Design**, **Slide
  background**, **Insert Studio** (**Text box**, **Quick Shapes** [Rectangle,
  Rounded Rectangle, Ellipse, Triangle, Diamond], **Connectors** [Arrow, Line],
  interactive 6×6 **Table picker**, **Image** — plus any Edgeless Note, Mermaid
  or BPMN diagram), **Slides/Frames sidebar**, **Speaker Notes**, **Export
  PowerPoint (`.pptx`)**, and **Present** (**from start** or **from current
  slide**).
- **Row 2 (Typography, Lists, Style & Arrange):** Font family & size
  (10–128 pt), text emphasis & colors, **14 list styles** (8 bullet glyphs + 6
  numbering styles + checklists), horizontal & vertical alignment, fill/border
  strokes (1–8 pt, solid/dashed, connector curves & arrowheads), layer ordering,
  align & distribute, **Rotate 90°**, **Group/Ungroup**, and **Lock/Unlock**.

### Slide transitions (including Morph)

Open the right-sidebar **Frames** panel to reorder slides, hide slides, write
**Speaker Notes**, and assign **7 transition types**: `None`, `Fade`, `Push`,
`Wipe`, `Zoom`, `Pan`, and **`Morph`** (smoothly animates matching objects
across consecutive slides) with direction and duration (`0–5000 ms`).

## Present slides and export to PowerPoint or PDF

### Slideshow playback

Click **Present** to enter **Focus Mode** and fullscreen automatically:

- Navigate with **`ArrowLeft` / `ArrowRight`** (hidden slides skip
  automatically) and press **`Esc`** to close overlays or exit presentation mode.
- The bottom floating playback bar provides slide navigation, a scrollable
  **Speaker Notes** overlay, live **Frame order** jump/reorder, **Fullscreen**,
  and **Playback settings** (**Fill screen** vs. Fit, **Dark background**,
  **Hide toolbar**).

### PowerPoint (`.pptx`) import, export and Typst PDF slides

| Workflow                                                                                                                               | What transfers cleanly                                                                                                                                                                                                                                                     | Honest boundaries & warnings                                                                                                                                                                                                                                            |
| -------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Import `.pptx` / `.potx` / `.ppsx` / `.ppt`** _(All content → Import, or drop onto a Page; max 100 MiB; also accepts `.pot`/`.pps`)_ | Slides, aspect ratio, backgrounds, formatted text/lists/links, native tables, shapes, connectors, groups, images (including vector SVG), speaker notes and slide transitions                                                                                               | **Password-protected PowerPoint files are not supported** (remove password first). Build/entrance element animations are omitted (`element_animations_omitted`); charts, SmartArt, 3D and complex vector shapes rasterize cleanly to 2× transparent WebP with warnings. |
| **Export `.pptx`** _(Ribbon or Export menu; requires Edgeless mode with ≥ 1 slide frame)_                                              | Native PowerPoint slides, text, shapes, connectors, tables, images, speaker notes and transitions (also included automatically in **Export selection** ZIPs)                                                                                                               | LaTeX equations export as monospace text boxes (`latex_exported_as_text`); Mermaid/BPMN blocks export as title+source placeholders (`diagram_exported_as_placeholder`); embedded note tables flatten.                                                                   |
| **Export to PDF**                                                                                                                      | **Presentation Studio decks** export via `Export → PDF`. In addition, ordinary **Page** documents can be exported as **Typst 16:9 slide PDFs** using 3 bundled templates (`Clean`, `Focus`, `Navigator`) where `H1` creates section slides and `H2` starts regular slides. | See [Collaboration, sharing and publishing](./collaboration-and-publishing.md#typst-pdf-export) for all Typst PDF options.                                                                                                                                              |

## Related guides

- Native collaborative Text documents (`.docx` / WordCraft Studio): [Writing, reading and organizing knowledge](./writing-and-organizing.md#text-documents-wordcraft-studio)
- Diagrams inside pages & slides: [Diagrams and visual studios](./diagrams.md)
- Importing Office, Notion, Confluence & Obsidian: [Migrating and importing](./migrating-and-importing.md)
- Typst PDF export & batch selection exports: [Collaboration, sharing and publishing](./collaboration-and-publishing.md)
