<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Writing, reading and organizing knowledge

[Documentation](../README.md) / [User guides](./README.md) · [Deutsch](./de/writing-and-organizing.md)

Author rich structured documents in the Virgultum editor, switch smoothly
between focused reading and collaborative editing, organize growing workspaces
with Folders, Overviews, Collections, Tags and Daily Journals, and explore
connections visually through the Document Graph.

| Section                                                                                   | What it covers                                                                      |
| ----------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------- |
| [Authoring in the Virgultum editor](#authoring-in-the-virgultum-editor)                   | Blocks, Slash menu (`/`), Callouts, links, embeds, math, footnotes and tables       |
| [Text Documents](#text-documents)                                                         | Native `.docx` authoring, formatting ribbon, Comments, Track Changes, Print & PDF   |
| [Reading view, Focus mode and Find & Replace](#reading-view-focus-mode-and-find--replace) | Safe browsing, status bar metrics, page width, heading folding and Find & Replace   |
| [Organizing with Folders and Overviews](#organizing-with-folders-and-overviews)           | Nested folder links, manual sort and Folder Overview registers                      |
| [Collections, Tags and Daily Journals](#collections-tags-and-daily-journals)              | Manual + rule-based Collections, shared Tag catalog, hierarchical tags and Journals |
| [Document Graph](#document-graph)                                                         | Local Graph sidecard and Full Workspace Graph overview & filters                    |
| [Keyboard shortcuts and presets](#keyboard-shortcuts-and-presets)                         | `Myoxus default` vs. `Obsidian-compatible` presets and custom bindings              |

## Authoring in the Virgultum editor

Every document starts with a **Page title** followed by composable **blocks**
(paragraphs, headings, lists, callouts, tables, code, equations, images,
diagrams and embedded views). Type `/` on an empty line to open the **Slash
menu**, search by keyword, or press `Escape` to close it.

### Slash menu (`/`) block groups

| Category                           | Key blocks & actions                                                                                                                                                                                                                                                                                               |
| ---------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| **Basic**                          | Text, **Heading 1–3** and submenu **Heading 4–6**, Small heading (**Eyebrow**), **Quote**, **Divider**, **Code block** (syntax highlighting), **Inline equation** (KaTeX), **Annotation**, **Footnote** and **Endnote**                                                                                            |
| **Lists**                          | Bulleted list, Numbered list, **To-do list** (interactive checkboxes)                                                                                                                                                                                                                                              |
| **Callouts**                       | **13 semantic callout types** (top-level: Callout/Note, Info, Tip, Warning; submenu: Abstract, Todo, Success, Question, Failure, Danger, Bug, Example, Quote)                                                                                                                                                      |
| **Page & Links**                   | **New linked document**, **Link existing document** (also inline via `@` or `[[`)                                                                                                                                                                                                                                  |
| **Content & Media**                | **Table**, **Image**, **Bookmark**, **File attachment**, inline **PDF** viewer, **Embed / Iframe** (YouTube, GitHub/GitLab/Forgejo, Figma, Loom), **Event**, **Table of contents**, **Display equation** (KaTeX), **Calculation table** (`/calc`), **Page directory**, **Page report**, **Embed section or block** |
| **Diagrams**                       | **BPMN 2.0** process editor and **Mermaid** submenu (25 starter templates across 22 visual studios) — see [Diagrams and visual studios](./diagrams.md)                                                                                                                                                             |
| **Date**                           | **Today**, **Tomorrow**, **Yesterday** (`YYYY-MM-DD`) and **Now** (`HH:MM`)                                                                                                                                                                                                                                        |
| **Database** _(server workspaces)_ | **New task**, **Embed existing database**, **New table**, **New project**                                                                                                                                                                                                                                          |
| **Actions & AI**                   | Move up/down, Copy, Duplicate, Delete, **Document fields / Template variables**, **Insert building block**, and **Ask AI** _(when enabled)_                                                                                                                                                                        |

### Callouts, inline formatting and links

- **Customize Callouts:** Select a callout to choose from **3 visual
  appearances** (**Soft**, **Accent**, **Outline**), pick a background color or
  custom icon/emoji, add an editable title, and make the callout **foldable**
  with a default open or collapsed state.
- **Formatting & Markdown shortcuts:** Select text to open the floating
  formatting toolbar (Bold, Italic, Underline, Strikethrough, Inline code,
  Link, 8 text colors, 5 highlight colors, label tones). Standard Markdown
  prefixes work directly as you type: `# `–`###### `, `**bold**`, `*italic*`,
  `~~strike~~`, `` `code` ``, ` ``` ` + Space, and `***`.
- **Internal links & transclusions:** Type `@` or `[[` to link another document
  or block without duplicating its content. Use **Embed section or block** to
  transclude live synced content from another page. Internal links never grant
  extra access — recipients still need permission to read the target.
- **Footnotes, endnotes & annotations:** Footnotes typeset at the page foot in
  PDF exports; endnotes collect at the end of the body. **Annotations**
  (`%% … %%`) stay visible to editors while remaining hidden in public HTML and
  PDF outputs.
- **Page vs. Edgeless:** Press `Alt/Option + S` (or use the header toggle) to
  switch a document between flowing **Page** mode and a freeform **Edgeless**
  canvas without creating a separate copy.

## Text Documents

Alongside flowing Pages, server-backed workspaces support native collaborative
**Text documents** (`.docx`, `.docm`, `.dotx` and `.dotm` packages):

- **Create & import:** Click **New doc** in the left sidebar → **Text document**
  (blank A4/Letter paper canvas), pick a **Workspace Template** or click **New
  Text document from `.dotx`** in the Templates gallery (accepts `.dotx` and
  `.dotm`, including password-protected templates), or import `.docx`, `.docm`,
  `.dotx`, `.dotm`, `.doc`, `.odt`, `.fodt` and `.rtf` files (up to 100 MiB) via
  **All content → Import** (including its drag-and-drop zone), by dragging
  files directly from Finder/Explorer onto any folder in the left sidebar or
  onto an open Folder Overview, or by dropping a file onto an open cloud Page.
  Native OOXML imports keep their package intact
  and **Original uploaded file** always downloads the unmodified original bytes;
  legacy `.doc`, `.odt`, `.fodt` and `.rtf` files convert into native `.docx` on
  import, and `.docm`/`.dotm` uploads require explicit server MIME allowlisting
  (macros are never executed).
- **Modular two-row formatting ribbon, ruler & contextual right-click menus:** Format
  text, styles, lists, paragraphs, tab stops, tables (including cell merging,
  column/row resizing and nested tables), inline and floating images, shapes,
  text boxes, content controls, equations, fields, bookmarks, footnotes,
  endnotes, multi-section page layouts, headers, footers, watermarks and page
  borders across the **Home**, **Insert**, **Layout**, **Review** and **View**
  tabs plus contextual **Table**, **Image** and **Header & Footer** tabs.
  Right-clicking adapts to the element under the pointer: prose formatting and
  tabs on body text; row/column insert, merge/split, header row, column
  distribution, caption and delete actions inside tables; text wrap, rotation,
  flip, caption, link and delete actions on images and shapes; follow, edit and
  remove actions on hyperlinks; field code toggle and lock/unlock on fields; and
  direct **Accept** / **Reject** actions on tracked changes.
- **Real-time collaboration & protection:** Multiple editors can co-author the
  same Text document simultaneously with live remote cursors, version history
  (preview, diff, restore and **Download this version** for historical package
  revisions), and full OOXML protection awareness across all five edit
  restrictions (**Read-only**, **Comments-only**, **Tracked changes**, **Forms**
  and **Formatting-only**) plus **write-protected** and **digitally signed**
  packages, with in-place **Unlock** (including password prompt where permitted),
  **Edit copy**, and enforced Track Changes.
- **Anchored Comments & `Commenter` / `Can comment` permissions:** Select text
  and add anchored comments from the **Review** tab, context menu or
  right-sidebar **Comments** panel; reply in threads, resolve or reopen
  discussions, and invite reviewers with the workspace **Commenter** role or
  per-document **Can comment** share permission so they can comment without
  editing the document body. Imported `.docx` comments round-trip cleanly on
  `.docx` export.
- **Track Changes & Reviewing:** Enable **Track Changes** in the **Review**
  tab to record insertions, deletions, formatting changes and paragraph/table
  edits with author and timestamp. Switch between **All Markup**, **Simple
  Markup**, **No Markup** and read-only **Original**, jump through revisions
  in the right-sidebar **Reviewing** pane, and **Accept** or **Reject**
  individual or all changes.
- **View tab, live Outline, Print Preview & Print (`Cmd/Ctrl + P`):**
  - Toggle the **Ruler**, **Page guides**, **Field codes (`Shift + F9`)**,
    and **Show comments** (off by default for clean reading/printing), and zoom
    from `50%` to `200%` (plus **Fit width** in Print Preview).
  - The right-sidebar **Structure** (outline) stays live in sync as headings
    change in **Edit** mode and jumps directly to rendered pages in **Print
    Preview**.
  - Switch between **Edit** and **Print Preview** from the **View** tab to
    inspect exact paginated server-rendered pages matching your latest edits,
    active markup mode and **Show comments** setting.
  - Press **`Cmd/Ctrl + P`** (or click **Print** in the **View** tab or header
    **Download document** menu) to print exact high-DPI rendered pages directly
    in browsers and the Electron desktop app. The **Download document** menu
    (and `… → Export`) offers **Current file (`.docx`/`.docm`/`.dotx`/`.dotm`)**,
    **Original uploaded file**, **Download as PDF** and **Print**.
- **Public Share:** Publish a Text document from the **Share** menu to expose
  a read-only paginated web view with **PDF** download — comments, tracked
  changes and the source `.docx` package are never exposed on public links.

## Reading view, Focus mode and Find & Replace

### Reading view vs. Editing view

If you have edit rights on a Page document, toggle between **Editing mode** and
**Reading mode** from the document header button, the bottom status bar, or
`Cmd/Ctrl + Shift + E` (`Cmd/Ctrl + E` in the Obsidian-compatible preset):

- **Reading mode** turns the page read-only so you can follow links, copy
  snippets and scroll comfortably without accidental edits. Diagrams fit cleanly
  to the reading column without fighting nested scrollbars.
- Switching back to **Editing mode** immediately restores full block editing.
  Reading mode is a personal view state and never changes document permissions.

### Status bar, Page width, Focus mode & Heading folding

The bottom **Document status bar** on Page documents shows:

- Live **Sync status** indicator (`Synced`, `Saving`, `Offline`, `Pending
offline edits`, `Session expired`)
- **Word count**, **character count**, and **estimated reading time** (200 WPM)
- Clickable **Backlinks counter** (opens **Links & references** in the right
  sidebar)
- **Standard / Full width** toggle (global default in **Settings → Editor**)
- **Focus mode** toggle (`Cmd/Ctrl + Shift + \`) — hides both sidebars so the
  document fills the viewport; exiting restores your prior sidebar state

For long structured documents, open the **Structure** (outline) sidecard or run
**Fold all** / **Unfold all** from the Command Palette to collapse or expand
heading sections.

### Find & Replace

Press `Cmd/Ctrl + F` to open **Find** or `Cmd/Ctrl + Shift + H` (`Ctrl + H` on
Windows/Linux, `Cmd + Option + F` on macOS) for **Find & Replace** in the right
context panel. Any short single-line selection (up to 200 characters) pre-fills
the search field automatically. On **Text documents**, Find & Replace searches
across the document body as well as headers, footers, footnotes, endnotes and
text boxes (respecting **Original** and read-only protection modes). In
**Reading mode** or read-only documents, search works normally while replacement
controls stay safely disabled.

## Organizing with Folders and Overviews

Myoxus separates **storage** from **navigation** — one document can appear in
folders, collections, tags and favorites without being duplicated.

### Folders

Open **Folders** in the left sidebar to build nested hierarchies for documents,
databases and sub-items:

- Right-click the workspace root or any folder to create a **New folder**,
  **Subfolder**, **New doc**, or **Add docs** (links existing documents into
  the folder).
- **Direct OS file drag-and-drop into folders:** Drag one or more supported
  files directly from Finder or Explorer onto any folder in the sidebar (or
  onto an item inside an expanded folder) to import them straight into that
  folder — including Office text documents (`.docx`, `.docm`, `.dotx`, `.dotm`, `.doc`,
  `.odt`, `.fodt`, `.rtf`), Excel (`.xlsx`), PowerPoint (`.pptx`, `.potx`,
  `.ppsx`, `.ppt`, `.pot`, `.pps`), Markdown (`.md`, `.markdown`), HTML
  (`.html`, `.htm`), Mermaid (`.mmd`, `.mermaid`) and BPMN 2.0 (`.bpmn`).
  Myoxus never steals focus from your active document: it expands the target
  folder, highlights the newly imported document(s), scrolls the first entry
  into view, and shows concise progress and summary notices. OS directories and
  unsupported files are rejected cleanly; the workspace root row accepts
  internal folder organization only.
- **Manual drag-and-drop ordering** is the default sort mode alongside optional
  alphabetical/date sorting.
- **Links vs. deletion:** Removing an item from a folder removes only its
  folder placement — it does **not** delete the underlying document. Use **Move
  to trash** on the document itself to delete it.

### Workspace and Folder Overviews

Every workspace root and every folder supports a dedicated **Overview** page
combining editable introductory prose with a live **Register** (directory of
contained documents and subfolders):

- Configure the register to include nested subfolders, filter by **Tags** or
  **Document metadata**, pick visible columns (Title, Document type, Status,
  Version, Created by, Created at, Tags, Updated at) and choose default
  sorting.
- **Type-specific register icons:** Every document row displays its canonical
  type icon (Page, Text document, Spreadsheet, Presentation, Diagram, Edgeless,
  Daily Journal or custom icon) without opening the editor, and freshly
  imported documents are briefly highlighted right inside the register.
- **Drop files directly onto a Folder Overview:** Dragging supported files from
  Finder or Explorer onto an open Folder Overview displays a centered drop
  overlay (even when scrolled), imports files sequentially with a live progress
  banner, and refreshes the register automatically. Dropping onto an editable
  inline **Introduction** hands off directly to the document editor instead of
  importing into the folder twice.
- Folder overviews inherit workspace register defaults until customized.
- Overviews support **Public publishing** (for a workspace or folder landing
  page) and **OKF v0.3 bundle export/import** directly from their header menu.

## Collections, Tags and Daily Journals

### Collections (manual picks + dynamic rules)

Open **Library → Collections → New collection** to combine two complementary
ways of grouping documents:

1. **Docs tab:** Hand-pick specific documents to include.
2. **Rules tab:** Define live filter rules (such as tags, title or modification
   date) so matching documents join automatically while trashed items and empty
   journals stay excluded.

A live preview shows the combined result before you save. Collections never
modify or move their member documents.

### Workspace Tags and Tag Explorer

Myoxus maintains a single **Workspace Tag Catalog** (**Library → Tags**) shared
across **both Documents and Database `Tags` cells**:

- Assign tags to a document in the right-sidebar **Tags** panel, or manage
  names, descriptions and the **9 semantic color roles** (`red`, `magenta`,
  `orange`, `yellow`, `green`, `teal`, `blue`, `purple`, `grey`) in **Library →
  Tags**.
- **Hierarchical tags:** Include `/` in a tag name (for example
  `project/alpha` or `ops/runbook`) to group tags automatically into collapsible
  trees inside the left-sidebar **Tag explorer**.
- **Reversible archiving:** Archiving a tag hides it from new selections while
  keeping historical assignments visible and restorable. Only already-archived
  tags can be permanently deleted (removing remaining assignments).

### Daily Journals

Open **Journals** in the left sidebar or press **`Alt + D`** to jump straight
to today's journal (`YYYY-MM-DD`):

- Use the right-sidebar **Journal** calendar picker to browse any past or
  future day (paired with **Agenda** and daily **Activity** showing documents
  created or edited on that date).
- Select a **Journal template** in workspace settings so every newly created
  daily note starts with your preferred structure automatically.
- Configure calendar week numbers (CW/KW), first day of the week (`Monday` or
  `Sunday`) and external calendar accounts under **Settings → Journal**.

## Document Graph

Myoxus builds an authoritative server-backed **Document Graph** combining
document-to-document links and database-to-document references (unauthorized or
deleted targets appear as safe placeholders without leaking titles):

- **Local graph (right sidebar on any document):** Inspect direct neighbors
  centered on the open page, switch between **1 hop** and **2 hops** depth,
  filter by **Both directions**, **Incoming** or **Outgoing**, and jump
  directly into the full graph with **Open in full graph**.
- **Full workspace graph (`All content` → Graph view):** Explore workspace
  connections across documents and databases, search and jump to any node,
  switch between **Workspace overview** and **Focused neighborhood** (up to 3
  hops), toggle **Show unlinked documents**, color nodes by **Tag**, **Status**
  or **Document type**, switch **Auto / Dots / Cards** node display, and filter
  by **Tags**, **Status**, **Document type** or **Classification**. Selecting
  any node opens its connections in the right-sidebar **Document Graph
  Details** panel.

## Keyboard shortcuts and presets

Open **Account Settings → Keyboard shortcuts** to search commands, switch
keymap presets, or record custom overrides (automatic **Conflict** detection
flags overlapping bindings; personal overrides always win over the active
preset).

### Keymap preset differences

| Action                        | `Myoxus default`       | `Obsidian-compatible`                           |
| ----------------------------- | ---------------------- | ----------------------------------------------- |
| Quick Search / Quick Switcher | `Cmd/Ctrl + K`         | `Cmd/Ctrl + O`                                  |
| Command Palette (`>` mode)    | `Cmd/Ctrl + Shift + P` | `Cmd/Ctrl + P` _(prints inside Text documents)_ |
| Toggle Reading / Editing view | `Cmd/Ctrl + Shift + E` | `Cmd/Ctrl + E`                                  |
| Open Workspace Document Graph | _(unassigned)_         | `Cmd/Ctrl + G`                                  |
| Open Today's Journal          | `Alt + D`              | `Alt + D`                                       |
| Full-text Search Results      | `Cmd/Ctrl + Shift + F` | `Cmd/Ctrl + Shift + F`                          |

### Essential everyday shortcuts

| Category          | Action                                                         | Shortcut                                                                                            |
| ----------------- | -------------------------------------------------------------- | --------------------------------------------------------------------------------------------------- |
| **Navigation**    | Toggle left sidebar                                            | `Cmd/Ctrl + /`                                                                                      |
| **Navigation**    | Go back / Go forward                                           | `Cmd/Ctrl + [` / `Cmd/Ctrl + ]`                                                                     |
| **Navigation**    | Open Settings                                                  | `Cmd/Ctrl + ,`                                                                                      |
| **Navigation**    | Toggle Focus mode                                              | `Cmd/Ctrl + Shift + \`                                                                              |
| **Navigation**    | Switch Page ↔ Edgeless                                         | `Alt/Option + S`                                                                                    |
| **Navigation**    | Copy private link                                              | `Cmd/Ctrl + Shift + C`                                                                              |
| **Search**        | Find / Find & Replace                                          | `Cmd/Ctrl + F` / `Cmd/Ctrl + Shift + H` _(also `Ctrl + H` Win/Linux, `Cmd + Option + F` macOS)_     |
| **Editing**       | Undo / Redo                                                    | `Cmd/Ctrl + Z` / `Cmd + Shift + Z` _(macOS)_ or `Ctrl + Y` _(Win/Linux)_                            |
| **Editing**       | Bold / Italic / Underline / Strikethrough                      | `Cmd/Ctrl + B` / `I` / `U` / `Cmd/Ctrl + Shift + S`                                                 |
| **Editing**       | Inline code / Code block                                       | `Cmd/Ctrl + E` _(default preset)_ / `Cmd/Ctrl + Alt/Option + C`                                     |
| **Editing**       | Body text & Headings H1–H6                                     | `Cmd + Option + 0..6` _(macOS)_ / `Ctrl + Shift + 0..6` _(Win/Linux)_                               |
| **Editing**       | Indent / Outdent list                                          | `Tab` / `Shift + Tab`                                                                               |
| **Editing**       | Highlight selection                                            | `Cmd/Ctrl + Shift + M`                                                                              |
| **Text document** | Toggle field codes (Text document)                             | `Shift + F9`                                                                                        |
| **Text document** | Print Text document                                            | `Cmd/Ctrl + P` _(overrides Command Palette in the Obsidian preset while a Text document is active)_ |
| **Text document** | Next / previous table cell (appends row at end)                | `Tab` / `Shift + Tab`                                                                               |
| **Text document** | Follow link while editing / Cancel Format Painter or selection | `Cmd/Ctrl + Click` / `Escape`                                                                       |

## Related guides

- Structured records & tasks: [Databases, projects and tasks](./databases-and-tasks.md)
- Spreadsheets, `/calc` tables & slides: [Spreadsheets and presentations](./spreadsheets-and-presentations.md)
- Visual diagrams (Mermaid & BPMN 2.0): [Diagrams and visual studios](./diagrams.md)
- Sharing, history & Typst PDF export: [Collaboration, sharing and publishing](./collaboration-and-publishing.md)
