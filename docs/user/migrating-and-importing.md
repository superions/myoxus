<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Migrating and importing your knowledge

[Documentation](../README.md) / [User guides](./README.md) · [Deutsch](./de/migrating-and-importing.md)

Bring existing wikis, notes, spreadsheets, slide decks, diagrams and structured
knowledge bundles into Myoxus safely. Every server-backed importer previews
what will be created and reports honest conversion diagnostics before writing
to your workspace.

> **Keep your originals:** Always keep a copy of your original export archive
> until you have inspected the imported pages, links, databases and attachments
> in Myoxus.

| Section                                                                               | What it covers                                                                               |
| ------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------- |
| [Choose the right import entry point](#choose-the-right-import-entry-point)           | New workspace vs. current workspace vs. Databases route                                      |
| [Notion workspace ZIP](#notion-workspace-zip)                                         | Full multi-page and multi-database Notion migrations (HTML or Markdown & CSV)                |
| [Confluence space ZIP](#confluence-space-zip)                                         | Cloud, Server & Data Center XML or HTML space imports with macros and labels                 |
| [Obsidian vault ZIP and compatible export](#obsidian-vault-zip-and-compatible-export) | Full vault import, recovery attachments and Obsidian-compatible ZIP export                   |
| [Markdown, HTML, Office and E-Mail files](#markdown-html-office-and-e-mail-files)     | `.md`, Media ZIP, DOCX/ODT (Smart-Drop & password unlock), PowerPoint, Excel & `.eml`/`.msg` |
| [Open Knowledge Format (OKF v0.3) bundles](#open-knowledge-format-okf-v03-bundles)    | Structured knowledge bundles, export/import modes and `E*`/`W*`/`I*` validation              |
| [Diagrams, databases and legacy snapshots](#diagrams-databases-and-legacy-snapshots)  | `.mmd`, `.bpmn`, CSV, JSON v4, Notion single-DB and legacy AFFiNE/Myoxus archives            |
| [Post-import verification checklist](#post-import-verification-checklist)             | Five quick checks before retiring your old tool                                              |

## Choose the right import entry point

Myoxus separates **whole-workspace migrations** (which always create a new
isolated workspace with automatic rollback on failure) from **into-current-workspace
imports**:

| Source                                                                                             | Where to start                                                                                                                                                                                         | Result                                                                             |
| -------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------------------- |
| **Notion workspace (`.zip`)**                                                                      | Workspace switcher → **Import workspace → Notion workspace**                                                                                                                                           | Creates a **new** server workspace                                                 |
| **Confluence space (`.zip`)**                                                                      | Workspace switcher → **Import workspace → Confluence space**                                                                                                                                           | Creates a **new** server workspace                                                 |
| **Obsidian vault (`.zip`)**                                                                        | Workspace switcher → **Import workspace → Obsidian vault**                                                                                                                                             | Creates a **new** server workspace                                                 |
| **OKF v0.3 bundle (`.okf.zip` / `.zip` / `.tar.gz`)**                                              | **Import workspace → OKF bundle** _(new)_ OR **All content → Import → OKF bundle** _(current)_                                                                                                         | New workspace or target folder in current workspace                                |
| **Legacy workspace backup (`.myoxus` / `.affine` / `.db` / `.zip`)**                               | Workspace switcher → **Import workspace → Workspace backup**                                                                                                                                           | Creates a **new** server workspace                                                 |
| **DOCX/ODT, PowerPoint, Excel, E-Mail (`.eml`/`.msg`), Markdown, HTML, `.mmd`, `.bpmn`, Snapshot** | **All content** → menu → **Import**, **Page** `…` menu → **Import**, **Folder** context menu → **Import**, **drag-and-drop onto any folder** _(sidebar or Folder Overview)_, or drop onto an open Page | Adds documents into the **current** workspace (or directly into the target folder) |
| **CSV, Database JSON v4, Notion single-DB**                                                        | **Databases** → header menu (`☰`) → **Import**                                                                                                                                                        | Creates or merges a **Database** in the current workspace                          |

> **Workspace Import Wizard workflow:** Whole-workspace imports run a durable
> 3-step server job (**Upload** in 8 MiB chunks → **Preview** → **Apply**).
> Blocking issues keep **Apply** disabled; normalized or source-preserved items
> require an explicit confirmation checkbox. Closing and reopening the dialog
> reconnects to your active job; **Start over** cancels the server job cleanly.
> Default limits: 2 GiB upload, 8 GiB expanded, 100,000 docs, 250,000 assets,
> 24-hour staging retention.

## Notion workspace ZIP

### Steps

1. In Notion, open **Settings → Workspace → Export all workspace content** (or
   export a top-level page tree with **Include subpages**).
2. Choose **HTML** _(recommended for richest callouts, toggles, equations and
   embedded databases)_ or **Markdown & CSV**.
3. In Myoxus, open the Workspace switcher → **Import workspace → Notion
   workspace** and upload the `.zip` directly (Myoxus automatically unwraps
   Notion's outer `Export-*.zip` wrapper up to 1 nested ZIP layer).
4. Review counts (documents, databases, rows, assets) and preview diagnostics,
   then click **Apply**.

### What transfers vs. honest limits

- **Preserved:** Nested folder/page tree, rich page blocks (headings, lists,
  checklists, callouts, toggles, tables, code blocks, equations, images and
  attachments), rewritten internal page and database links, deduplicated assets
  (validated against server MIME policy and SVG sanitization), and **multiple
  embedded databases with two-pass cross-database relations** (including mutual
  `A ↔ B` links) plus People resolution against workspace members.
- **Not transferred (reported in Preview):** Notion workspace permissions and
  sharing rules, comments, revision history, live synced-block behavior, Notion
  formula/rollup evaluation and non-table custom view layouts. Always creates a
  **new** workspace (no merge into an existing workspace).

## Confluence space ZIP

### Steps

1. In Confluence (Cloud, Server or Data Center), open **Space settings → Export
   space** (or **Content tools → Export**).
2. Choose **XML** _(recommended: retains storage macros, space homepage
   metadata, global labels, blog posts and attachments)_ or **HTML**.
3. Open **Import workspace → Confluence space**, upload the `.zip`, inspect
   counts and diagnostics in **Preview**, and click **Apply**.

### What transfers vs. honest limits

- **Preserved:** Nested page hierarchy (Organizer folders), Space homepage
  bound as the workspace Overview document, active current-version Pages and
  BlogPosts, global labels mapped to workspace Tags, rewritten internal links,
  deduplicated attachments, and standard macros: `code` (verbatim with
  language), `mermaid`, `info`/`note`/`tip`/`warning`/`panel` callouts,
  foldable `expand` callouts, native `toc`, `status` badges, task lists,
  `view-file` attachments and bounded tables (valid rectangular
  `colspan`/`rowspan` merges preserved natively; oversized spans bounded with an
  informational note).
- **Not transferred (reported in Preview):** Historical page revisions,
  unpublished drafts, deleted pages, comments, space permissions, user
  directories and integration credentials. Third-party marketplace macros are
  not executed (readable inner text is preserved with an info notice);
  cross-space links convert to readable text.

## Obsidian vault ZIP and compatible export

### Importing an Obsidian vault

1. Compress the **contents** of your vault so notes and folders sit at the ZIP
   root (a single enclosing folder is kept as a real folder).
2. Open **Import workspace → Obsidian vault** and upload the `.zip`.
3. Inspect the Preview breakdown (**Native**, **Normalized**, **Source
   preserved**, **Blocking**), check the confirmation box if required, and click
   **Apply**.

- **Preserved:** Markdown notes, folders (including empty directories), YAML
  frontmatter properties, `aliases`, YAML `tags` (as workspace tags), wikilinks
  `[[Note]]` plus heading `[[Note#Heading]]` and block `[[Note#^anchor]]` links
  (surviving heading renames), highlights, Mermaid blocks, typed & foldable
  callouts (`+`/`-` default open/closed), `%% … %%` annotations, inline &
  display LaTeX math, live note/section/block embeds (`![[…]]`), GFM footnotes,
  and deduplicated images/attachments. `.obsidian`, trash and OS metadata are
  excluded automatically.
- **Honest limits:** Obsidian Canvas, Bases, Dataview/plugin execution, themes
  and live continuous sync are not supported. Rich blocks nested _inside_
  callouts (tables, images, Mermaid, display math, embeds) stay safely attached
  as **source-preserved recovery attachments** rather than editable blocks.
  Malformed YAML, case-colliding duplicate paths, or broken/nested footnote
  definitions block **Apply** until fixed.

### Exporting an Obsidian-compatible vault

Open **Workspace Settings → Storage → Export** to download
`<workspace>-obsidian.zip` (bounded to 10,000 docs, 10,000 blobs, 512 MiB
uncompressed). The ZIP includes notes, YAML properties/aliases, folders, links,
assets, **`myoxus-export-report.json`** (listing converted items and any
normalization such as endnotes normalized to footnotes), and any preserved
recovery sources under `.myoxus-recovery/sources.zip`. Vault exports are for
portable knowledge exchange, not disaster-recovery server backups.

## Markdown, HTML, Office and E-Mail files

Open **All content** → menu → **Import**, a **Page** `…` menu → **Import**, a
**Folder** context menu → **Import** _(imports directly into that folder)_, or
drag-and-drop onto a folder or open Cloud Page:

| Format                                                                                          | Max size & entry                                                                                              | Key behavior & limits                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| ----------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Markdown (`.md`) & Media ZIP (`.zip`)**                                                       | All content → **Import** (multi-file `.md` or `.zip`)                                                         | CommonMark + GFM tables/tasks/strikethrough, Mermaid fences and relative media. Inspect completion warnings for unsupported syntax.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| **HTML (`.html` / `.htm`)**                                                                     | All content → **Import** (multi-file)                                                                         | Best-effort conversion into native blocks (arbitrary raw HTML/scripts are stripped).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| **Office text documents (`.docx`, `.docm`, `.dotx`, `.dotm`, `.doc`, `.odt`, `.fodt`, `.rtf`)** | **100 MiB** — Import menu OR **Smart-Drop** onto an open Page                                                 | In **All content → Import**, choose **Text document (`.docx`, `.doc`, `.odt`, `.rtf`)** _(also accepts `.docm`, `.dotx`, `.dotm`, `.fodt`)_ to keep original Office formatting, styles, tables, headers/footers and sections (`.docm`/`.dotm` require explicit server MIME allowlisting; macros are never executed), or **Office as Myoxus page** to convert into native Myoxus blocks. Dragging onto an open Page defaults to **(1) Store as linked Text document** _(Recommended)_, plus **(4) Keep as file attachment** _(inline preview offers primary **Open as Text document** and secondary **Edit as Myoxus page**)_. For `.docx`, `.doc`, `.odt`, `.fodt` and `.rtf`, Smart-Drop also offers **(2) Insert editable content here** _(single Undo step)_ and **(3) Import as linked Myoxus page**. Password-protected `.docx`/`.docm`/`.dotx`/`.dotm`/`.doc`/`.odt` files prompt inline for an **ephemeral unlock password** (held in zeroized memory only, never stored or logged).                                                                                  |
| **PowerPoint (`.pptx`, `.potx`, `.ppsx`, `.ppt`, `.pot`, `.pps`)**                              | **100 MiB** — Import menu, **folder drop**, OR **Smart-Drop** onto a Page                                     | Imports editable slides, shapes, text, tables, speaker notes and transitions. **Password-protected PowerPoint files are not supported.** See [Spreadsheets and presentations](./spreadsheets-and-presentations.md#powerpoint-pptx-import-export-and-typst-pdf-slides).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| **Excel (`.xlsx`)**                                                                             | **32 MiB** — Import menu, **folder drop**, OR drop as Page attachment                                         | Converts into a native Workbook (or previews `A1:J20` in place when kept as attachment). Encrypted workbooks, `.xlsm` macros and `.xls`/`.xlsb` are not supported.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| **E-Mail (`.eml`, `.msg`)**                                                                     | **50 MiB** — Folder menu, **folder drop**, Page / All content menu, Import dialog, OR drop as Page attachment | Parses RFC 5322 `.eml` and Outlook `.msg` messages on the Myoxus server (up to 50 attachments and 3 nested forwarded message levels, max 16 nested messages) into an editable page tagged with the **E-Mail** document type (`Document type = E-Mail` for filtering and grouping in **All content**) and indexed for full-text search across sender, recipients, subject, body and attachment names. **Privacy by default:** external tracking pixels and remote images are blocked automatically (with a clear privacy notice), HTML/RTF is sanitized and converted into native blocks, and every extracted inline image and attachment is checked against the server's MIME policy (blocked attachments are skipped and listed in import diagnostics). **Lossless preservation:** the original `.eml`/`.msg` file always stays attached at the bottom of the page for download or audit. Dropping an `.eml`/`.msg` onto an existing page renders an inline & Peek reader with selectable text, attachment inventory, download, and one-click **Convert to editable page**. |

> **Online requirement:** Office, Excel, PowerPoint, E-Mail and OKF Bundle
> imports run on the Myoxus server and are disabled in offline or local Electron
> workspaces.

### Direct folder drag-and-drop (Finder / Explorer)

To import files straight into a specific folder without leaving your current
document, drag one or more supported files from Finder or Explorer onto:

- any **folder row** (or child item inside an expanded folder) in the left
  **Folders** sidebar, or
- an open **Folder Overview** (`/overview?folder=<id>`), where a centered drop
  overlay confirms the target folder even on long scrolled registers.

**Supported single-file formats:** Office text documents (`.docx`, `.docm`, `.dotx`,
`.dotm`, `.doc`, `.odt`, `.fodt`, `.rtf` → native Text document), Excel
(`.xlsx` → native Spreadsheet), PowerPoint (`.pptx`, `.potx`, `.ppsx`, `.ppt`,
`.pot`, `.pps` → native Presentation), E-Mails (`.eml`, `.msg` → editable
E-Mail page with lossless original attachment), Markdown (`.md`, `.markdown`),
HTML (`.html`, `.htm`), Mermaid (`.mmd`, `.mermaid`) and BPMN 2.0 (`.bpmn`).

**Key behavior and safeguards:**

- **No focus hijack:** Imports run sequentially without switching away from
  your open document. Myoxus expands the target folder in the sidebar, briefly
  highlights the newly created document(s) in both the sidebar and any open
  Folder Overview register, scrolls the first imported item into view, and
  reports single, multi-file or partial results.
- **Password-protected Office files:** If a dropped Office text document is
  encrypted, Myoxus opens the inline ephemeral password prompt and places and
  highlights the document in the target folder as soon as it is unlocked.
- **Editable Overview Introduction:** Dropping files directly onto an editable
  inline **Introduction** inside a Folder Overview continues to hand off to the
  document editor (attachments/Smart-Drop) without triggering a duplicate
  folder import.
- **Safe rejections:** OS directories, unsupported file types and drops on the
  workspace root are rejected cleanly with actionable feedback. Server-backed
  Office and E-Mail formats require an online server workspace (`CreateDoc` and
  `OrganizeUpdate` permissions); Markdown, HTML, Mermaid and BPMN also work in
  local Electron workspaces.

## Open Knowledge Format (OKF v0.3) bundles

Myoxus natively exports and imports **Open Knowledge Format (OKF v0.3)**
bundles (`.okf.zip`, `.zip`, `.tar.gz`, `.tgz`):

- **Export:** Available from **Workspace Settings → Storage → Export OKF
  bundle**, any folder menu, or a Folder Overview header. Preview shows concept,
  overview, asset and external-link counts plus validation status before
  downloading (blocked if any `E*` error is present).
- **Import into current workspace:** **All content → Import → OKF bundle**
  (atomic commit up to 2,000 docs / 512 MiB). Pick a target folder and either
  **New subfolder** _(default — wrapper folder overview receives root `index.md`
  prose)_ or **Direct** _(preserves any existing folder overview)_.
- **Import as new workspace:** **Import workspace → OKF bundle**.
- **Validation diagnostics:** **`E*` errors** (`E002`, `E004`–`E007`: missing
  root `okf_version: "0.3"`, frontmatter in subfolder `index.md` or `log.md`,
  malformed YAML) block transfer; **`W*` warnings** (`W101`–`W126`) flag broken
  links or incomplete fields; **`I*` info** notices highlight optional fields.
  Root `index.md` prose becomes the overview document while `log.md` is skipped
  during import.

## Diagrams, databases and legacy snapshots

- **Mermaid (`.mmd`, `.mermaid`) & BPMN 2.0 (`.bpmn`):** Import via **All
  content → Import** (multi-file) or drag directly into any folder. Exact
  source bytes/XML are preserved; see [Diagrams and visual studios](./diagrams.md).
- **CSV, Database JSON v4 & Notion Single-Database HTML/ZIP:** Open
  **Databases** → header menu → **Import**. See
  [Databases, projects and tasks](./databases-and-tasks.md#import-and-export-databases).
- **Legacy AFFiNE / Myoxus backups:** Use **Import workspace → Workspace
  backup** for full `.myoxus`/`.affine`/`.db`/`.zip` workspace backups (legacy
  editor databases are converted automatically into server-backed Databases), or
  **All content → Import → Snapshot** to bring exported snapshot ZIPs into an
  existing workspace.

## Post-import verification checklist

1. **Check Preview & Conversion reports:** Read any warnings in the Preview
   dialog, **Conversion details**, or `myoxus-export-report.json`.
2. **Spot-check structure:** Open **Folders** and **All content** to verify your
   hierarchy, folder overviews and tags.
3. **Click 2–3 internal links & attachments:** Confirm cross-page links open the
   expected target and embedded images/PDFs render cleanly.
4. **Verify Databases (Notion / JSON / CSV):** Check field types, relations and
   recreate any non-table views (Kanban, Calendar, Gantt) you need.
5. **Confirm permissions:** Remember that imports never copy external sharing
   rules — set member roles deliberately before inviting your team.

## Related guides

- Databases & single-DB imports: [Databases, projects and tasks](./databases-and-tasks.md)
- Excel & PowerPoint fidelity details: [Spreadsheets and presentations](./spreadsheets-and-presentations.md)
- Troubleshooting blocked imports: [FAQ and troubleshooting](./faq-and-troubleshooting.md)
- Operator backup & import limits: [Backup, restore and interchange](../ops/data/backup-and-restore.md)
