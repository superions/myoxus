<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Collaboration, sharing and publishing

[Documentation](../README.md) / [User guides](./README.md) · [Deutsch](./de/collaboration-and-publishing.md)

Edit together in real time, discuss changes with anchored comments, govern
documents with metadata and review schedules, control internal permissions vs.
revocable public HTML pages, compare historical versions, and produce archival
**Typst PDF/A-2u** publications.

| Section                                                                                          | What it covers                                                                                 |
| ------------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------- |
| [Real-time collaboration and sync safety](#real-time-collaboration-and-sync-safety)              | Live presence, cursors, sync indicators and offline edit protection                            |
| [Comments, mentions and resolving threads](#comments-mentions-and-resolving-threads)             | Anchored discussions, `@mentions`, attachments and filters                                     |
| [Document Info, metadata and formal reviews](#document-info-metadata-and-formal-reviews)         | `Information`/`Edit`/`Review & approval`/`System` tabs, formal reviews and recurring schedules |
| [Internal sharing vs. public HTML reading pages](#internal-sharing-vs-public-html-reading-pages) | Member roles, 3-level public opt-in, revocation and `Classification` rules                     |
| [Version history, diffing and Trash](#version-history-diffing-and-trash)                         | Named/pinned versions, `Changes to current`, restore safety and Trash                          |
| [Typst PDF export](#typst-pdf-export)                                                            | All 7 bundled templates, `PDF/A-2u` default, compliance profiles and options                   |
| [Single-document and batch exports](#single-document-and-batch-exports)                          | Word, ODT, PowerPoint, HTML, Markdown, Snapshot and `Export selection` (up to 100 docs)        |

## Real-time collaboration and sync safety

Myoxus synchronizes document edits live over WebSockets using Yjs CRDTs:

- **Live presence:** Open **Active people** in the right sidebar to see who is
  viewing or editing the current document or database; remote cursors and
  selections appear directly on Page and Edgeless views.
- **Sync status awareness:** Both the workspace-wide connection banner and the
  bottom **Document status bar** show exact state: `Synced`, `Saving`,
  `Connecting…`, `Reconnecting…`, `Offline`, `Pending offline edits`, `Sync
paused`, or `Session expired`.
- **No lost work on disconnect or session expiry:** Unsynced edits stay safely
  cached in browser IndexedDB across reconnects. If `Session expired` appears,
  Myoxus keeps your document open — click **Sign in** in the banner to
  re-authenticate and flush pending edits automatically. **Never clear browser
  storage while edits are pending.**

## Comments, mentions and resolving threads

Select text (or an element) and open **Comments** in the right sidebar:

- **Rich threads:** Format replies with bold, italic, underline, strikethrough,
  inline code or links, type `@` to mention workspace members (triggering
  notifications), and attach **up to 10 files or images** per comment. Press
  `Enter` to send, `Shift + Enter` for a newline, or `Escape` to cancel.
- **Navigate & share threads:** Click any thread card to jump to its anchor in
  the document (switching Page/Edgeless automatically if needed), or choose
  **Copy link** for a direct deep link to that thread.
- **Resolve & reopen:** Resolving a completed discussion marks the thread
  strictly **read-only** (reopen it first to add further replies). Filter the
  panel with **Show resolved**, **Only my replies**, and **Only current mode**.

## Document Info, metadata and formal reviews

Click **Document Info** in the document header to inspect and maintain
server-owned governance metadata and formal review cycles:

- **`Information` tab** _(default)_: Calm read-only summary of creation/update
  attribution and key governance fields.
- **`Edit` tab:** Maintain canonical fields configured by your administrator
  (**Status** with policy-checked transitions, **Document type**, **Version**,
  **Classification**, **Document number**, **Language**, **Responsible**,
  **Audience**, **Review due at**, **Valid from**, **Valid until**, and
  **Retention policy**), view validation issues, and manage document **Aliases**
  (searchable alternate titles) and imported properties.
- **`Review & approval` tab:** View the active formal review, request a new
  review directly, configure automatic recurring review planning (lead time
  `1–90` days, renewal cycle, optional `Valid until` renewal, reviewer override,
  target task database, and automation defaults), and browse chronological
  review history with direct links to pinned approved versions. A concise
  read-only review summary card also appears in the right sidebar's **Document
  info** panel.
- **`System` tab:** Presentation settings (primary mode, page width, Edgeless
  theme, template state, journal date, integration source) and technical IDs.

> **Policy enforcement:** Global administrators and workspace admins control
> which attributes are visible, required, or block PDF export. Personal
> document-header chip settings can only hide chips — they never override
> operator policy.

### Formal document review workflow

Use formal document reviews when a document needs a traceable approval decision
instead of an informal comment:

- **Requesting a review:** Open the document header **`…` menu → Request
  review** (or **Document Info → Review & approval → Request review**). The
  2-step dialog runs live pre-flight checks (confirming the selected reviewer
  can read the document and decide on the task, highlighting missing required
  metadata or unresolved comments), suggests a reviewer and deadline presets
  (`+3` / `+7` / `+14` days or custom), accepts an optional reviewer note, and
  lets you toggle automatic status transitions, pinned approval versioning, and
  optional handover task creation before confirmation.
- **Reviewing and deciding:** While a review is active, an inline **Document
  Review Banner** appears above the document and the linked review task in
  **Tasks** displays the formal decision card inline. The assigned reviewer can
  **Approve** (with an optional approval note) or **Request changes** (with a
  concrete reason that feeds directly into the author's revision task). Checking
  off or reassigning a formal review task in **Tasks** triggers a confirmation
  guard so you do not accidentally invalidate a pending review instead of
  recording a formal decision.
- **Inspecting changes and 1-click re-submission:** Reviewers can open **View
  changes since last round** straight from the banner or task card to compare
  the review-start snapshot against the current document. If the document is
  edited mid-review, the banner flags the invalidated review with a **View
  changes** diff link and a **1-click resubmit** action; after addressing
  requested changes, authors can likewise start the next review round in one
  click.
- **Automatic recurring reviews:** Enable **Automatic review planning** in
  **Document Info → Review & approval** to launch formal reviews automatically
  before `Review due at` / `Valid until` and—when a renewal cycle is
  configured—automatically advance the next review due date upon approval.
- **Workspace Review Hub & notifications:** Open **Tasks → Document reviews**
  for a dedicated workspace overview filtered by role (**Assigned to me**,
  **Requested by me**, **All** for managers/admins), lifecycle state, and
  search, alongside subtle **Review** badges on formal review tasks in List and
  Kanban views. Dedicated review notifications (requested, 48h/24h reminders,
  approved, changes requested, and attention required) appear in the
  Notification Bell, **Inbox**, and **Home** with direct links to the document
  or review hub.

## Internal sharing vs. public HTML reading pages

Open the **Share** button in the document header (displays a **Lock** when
private or a **Globe** when publicly shared):

```mermaid
flowchart TD
  Doc["Document in Workspace"] --> Internal["Internal Share\nWorkspace role + explicit member grants\nRequires login & permission"]
  Doc --> PublicCheck{"All 3 opt-ins active?\n1. Server enabled\n2. Workspace sharing enabled\n3. Public workspace enabled\n& Classification != Restricted"}
  PublicCheck -- Yes --> Public["Public HTML Reading Page\nAnonymous read-only HTML\nRevocable immediately at origin"]
  PublicCheck -- No --> Blocked["Private Only\nPublish button disabled"]
```

### Internal collaboration (`Share` tab)

- **Workspace members (`General access`):** Set default access for workspace
  members to **Can manage**, **Can edit**, **Can read**, or **No access**
  (workspace owners and admins always retain management access).
- **Specific collaborators:** Grant individual members **Can manage**, **Can
  edit**, **Can comment** _(permits anchored comments without editing body
  content)_, or **Can read** roles, remove explicit grants, or transfer document
  ownership when authorized. _(Workspace membership also provides a dedicated
  **Commenter** role.)_
- **Copy internal link:** Copies a private workspace URL (or link to **Page**,
  **Edgeless**, or **selected block** via the split button or
  `Cmd/Ctrl + Shift + C`). Copying a link never grants permission — recipients
  still need access.

### Public HTML reading pages (`Anyone with the link` / Globe menu)

Public publishing serves lightweight, **anonymous, read-only HTML** directly
from the Rust server using the workspace's runtime theme (no collaborative
editor bundle loaded):

- **Actions (requires `Doc_Publish`):** **Publish as page**, **Publish as
  edgeless**, **Copy public URL**, and **Revoke public link**. On **Text
  documents**, publishing exposes an anonymous read-only paginated web view
  with **PDF** download only (no Edgeless view; comments, tracked changes and
  the source `.docx` package are never exposed).
- **3-level opt-in required:** Publishing works only when (1) the server enables
  public publishing, (2) Workspace Settings enables **Workspace page sharing**,
  and (3) **Public workspace** is enabled. Disabling workspace sharing suspends
  public delivery (`404 Not Found`) without erasing per-document settings.
- **Immediate revocation:** Revoking a public link takes effect immediately at
  the origin (previously downloaded copies or exported PDFs are independent
  files and cannot be recalled).
- **Important distinction on `Classification`:** Setting a document's
  `Classification` metadata to **`Public` does NOT publish the page** — it is
  only a governance label. Conversely, setting **`Classification: Restricted`
  actively blocks public sharing**.

## Version history, diffing and Trash

### Inspect, compare and restore versions

Open **Document menu → View history version** (or **Versions** in the right
sidebar → **All states**):

- **Named & pinned versions:** Click **Save state** in the Versions sidebar to
  capture a named version (waits for server sync first). Pinning a version
  protects it from automatic retention pruning. Workspace settings can also
  capture automatic versions on **Publish**, **PDF export** (`Latest`), or
  **Daily**.
- **`Historical preview` vs. `Changes to current`:** Inspect the exact stored
  snapshot or compare text additions (green) and deletions (red strikethrough)
  against the current saved document. _(Note: **No detected text changes** does
  not prove formatting, image or canvas equality.)_
- **Safe restore (`Doc_Restore`):** Restoring always saves the pre-restore
  document as an unnamed **recovery snapshot** first and leaves business
  metadata (status, classification, deadlines, owner) unchanged.

### Trash

Choose **Move to trash** in the document menu to hide a document safely without
destroying it (also removes it from public HTML delivery). Open **Trash** in the
left sidebar to **Restore** a document (re-add removed folder links manually if
needed) or **Delete permanently** (irreversible).

## Typst PDF export

Open **Document menu → Export → Export to PDF** (or **Share → Export**). Myoxus
typesets print-ready PDFs on the server with **Typst 0.15.1** (synchronous for
≤ 80 blocks; queued with live progress and a **Cancel** button for larger
documents).

### All 7 bundled system templates

| Template                                 | Best for                            | Defaults & special features                                                                                                                                          |
| ---------------------------------------- | ----------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Default** (`default`)                  | Clean everyday prints               | Neutral header, page-number footer, 29 languages                                                                                                                     |
| **Report** (`report`)                    | Formal business & technical reports | Cover page, auto TOC, confidentiality watermark (`Internal` / `Confidential` / `Restricted`), `subtitle`, `executive_summary`, `author`, `report_date`, 29 languages |
| **Letter** (`letter` / `Brief`)          | DIN-5008 Form B letters             | German default (`de`), custom margins, DIN fold & punch marks in portrait, 29 languages                                                                              |
| **Documentation** (`myoxus-doc`)         | Manuals & specifications            | Cover page, auto TOC (≥ 2 headings), brand-and-page footer, 4 languages (`en`/`de`/`fr`/`es`)                                                                        |
| **Clean** (`presentation-clean`)         | Minimal 16:9 slide PDFs             | Spacious slide layout, cover on, `Continued` overflow slides (`H1` section, `H2` slide)                                                                              |
| **Focus** (`presentation-focus`)         | Structured slide decks              | Section hierarchy and progress footer (`16:9`)                                                                                                                       |
| **Navigator** (`presentation-navigator`) | Conference & training decks         | Compact top navigation bar (`16:9`)                                                                                                                                  |

_(Administrators control which templates are assigned to each workspace and can
upload custom Typst templates and fonts.)_

### Export options, compliance & history

- **Primary controls:** **Color variant** (`Colour`, `Grayscale`, or `Accent
highlights` — always printed in light document branding regardless of UI dark
  mode), **Paper size** (`A4`, `Letter`, `A3`, `A5`, or `16:9`), and
  **Orientation** (`Portrait` / `Landscape`).
- **Advanced options:** **Document version** (`Latest` or any named version),
  **Language / Locale** (controls labels & regional formatting without
  translating body text), **Image quality** (`low`, `med`, `high`, `lossless`),
  **Compliance profile** (**`PDF/A-2u` default**, `PDF 1.7 (Tagged)`,
  `PDF/A-1b`, `PDF/A-2b`, `PDF/A-3b`, `PDF/UA-1`), **Table of contents**
  (`Off` / `Automatic` / `Always`), **Footer style**, **Page numbering**,
  **Cover page**, **Confidentiality label**, and typed template fields.
- **Rich content fidelity:** Footnotes render at the page foot, endnotes at the
  document end, native LaTeX equations typeset via MiTeX/Typst, embedded
  `/calc` tables render visible formatted values across paginated column bands,
  and large Edgeless canvases show a downscale preflight dialog first.
- **PDF Export History (right sidebar):** Track status, page count, locale and
  errors, **Redownload** completed PDFs, or **Re-export** with pre-filled
  options. Required metadata marked as export-blocking prevents PDF generation
  until filled.

## Single-document and batch exports

### Single-document export menu (`Export`)

- **Page mode:** **Typst PDF**, **Word (`.docx`)** _(online)_, **OpenDocument
  Text (`.odt`)** _(online)_, **HTML** _(standalone reading copy)_,
  **Markdown**, **PNG**, **Snapshot (`.zip`)**, and **Print**.
- **Text documents (WordCraft Studio):** Header **Download document** menu (and
  `… → Export`) offers **Current file (`.docx`/`.docm`/`.dotx`/`.dotm`)**,
  **Original uploaded file**, **Download as PDF** _(WordCraft layout PDF)_ and
  **Print** (`Cmd/Ctrl + P`); Version History also supports **Download this
  version**.
- **Edgeless / Presentations:** **PowerPoint (`.pptx`)** _(requires ≥ 1 slide
  frame, online)_, **Typst PDF**, **HTML**, **Markdown**, and **Snapshot**.
- **Diagrams:** `.mmd`, Mermaid Markdown, `.svg`, `.png` (BPMN: `.bpmn`,
  `.svg`).
- **Workbooks & Databases:** Export directly from their own toolbars
  (**Current `.xlsx` / Original XLSX**; **CSV / JSON v4 Snapshot**).

### Multi-document batch export (`Export selection`)

In **All content**, select **1 to 100 documents** via checkboxes and open the
header menu → **Export selection**:

- Choose the Page output format: **Word (`.docx`)**, **PDF** _(uses the
  workspace's default Typst template)_, or **Markdown**.
- Selected **Text documents** export as current `.docx` or WordCraft layout
  **PDF** (**Text document format** is offered directly when only Text documents
  are selected; no Markdown option). If any selected Text document contains
  external mail-merge links, batch export fails closed (`HTTP 409`) — export
  that document individually to confirm removing those links.
- Selected **Workbooks** export automatically as current `.xlsx`; selected
  framed **Presentations** export automatically as `.pptx`.
- Downloads one atomic ZIP (up to **256 MiB**). Whenever conversions emit
  diagnostics, a **`conversion-warnings.json`** file is included at the archive
  root. Export databases separately from **Databases**.

## Related guides

- Spreadsheet & presentation export limits: [Spreadsheets and presentations](./spreadsheets-and-presentations.md)
- Importing & migrating content: [Migrating and importing](./migrating-and-importing.md)
- Troubleshooting PDF errors & disabled Publish: [FAQ and troubleshooting](./faq-and-troubleshooting.md)
- Operator guides: [Public publishing](../ops/data/public-publishing.md) · [PDF templates](../ops/data/pdf-export-templates.md) · [Metadata & versioning](../ops/administration/document-metadata-versioning.md)
