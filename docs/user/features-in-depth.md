<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Myoxus features in depth

[Documentation](../README.md) / [User guides](./README.md)

Myoxus connects personal knowledge, shared work and professional publication.
This guide explains how its features fit together and gives you concrete ways
to use them. The [handbook](./handbook/index.md) covers the interface step by
step; operator links provide configuration details where you need them.

Self-hosting centers on the Rust server with Browser Web and Admin; desktop
packages are distributed independently per platform. See
[downloads and release channels](./downloads.md) for published artifacts.

| Build your working context                                                                                                                                                                                             | Put it to use                                                     |
| ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------- |
| **Create** · [Workspaces](#workspaces-your-own-space-and-the-right-shared-contexts), [documents](#documents-from-a-note-to-a-shared-knowledge-base), [canvas and diagrams](#canvas-and-diagrams-think-beyond-the-page) | Keep private thinking and shared knowledge in the right places    |
| **Organize** · [Databases](#databases-turn-information-into-working-records), [collaboration](#collaboration-and-organization)                                                                                         | Turn information into records, views and shared activity          |
| **Govern** · [Enterprise standards](#enterprise-use-maintain-standards-centrally), [appearance](#appearance-clients-and-operation)                                                                                     | Maintain templates, access and organizational identity centrally  |
| **Deliver** · [HTML](#publishing-give-readers-a-real-html-page), [Typst PDF](#pdfs-typst-as-a-document-production-engine), [interchange](#import-and-export-bring-your-knowledge-along)                                | Reach readers online and hand over portable documents             |
| **Connect** · [Integrations](#integrations-and-automation), [clients](./web-and-rich-clients.md)                                                                                                                       | Bring Git, calendars, AI and desktop workflows into the workspace |

## Workspaces: your own space and the right shared contexts

**Workspaces are a core Myoxus feature.** Every user receives a personal
workspace automatically, private by default, for notes, ideas, drafts and
individual knowledge work. New workspaces default to **Empty Workspace** so
nothing is added unexpectedly; an optional **Explore Myoxus** starter workspace
is available on demand from Workspace Home or the Create Workspace dialog with
curated rich documents, Mermaid and BPMN 2.0 diagrams, a multi-view Database,
and a Typst PDF/A-2u report. Shared workspaces sit alongside that personal home
and bring the right people together around a department, a topic, a team or a
project.

The structure follows your work. A department can use several workspaces, a
project can have a dedicated workspace, and a portfolio of related projects can
share one. A person can participate in several shared workspaces while keeping
their personal knowledge in their own area. Each workspace brings together its
documents, databases, templates and membership context.

![A personal workspace beside shared workspaces for a department, project and cross-team topic](../assets/user/workspaces.svg)

| Workspace context    | Example                                               | What it gives you                                                    |
| -------------------- | ----------------------------------------------------- | -------------------------------------------------------------------- |
| Personal             | Notes, drafts and individual research                 | A private starting point automatically provided for every user       |
| Department or team   | Operations, HR or engineering                         | Shared knowledge and working records for the people maintaining them |
| Topic or community   | Architecture, quality standards or a specialist group | Collaboration across departmental boundaries                         |
| Project or portfolio | A single delivery effort or several related projects  | Documents, decisions and structured records grouped around the work  |

Organizations and organizational units provide the surrounding management
structure. A unit can own, manage or link multiple workspaces; memberships,
roles and server-owned permission checks govern participation. Central template
assignments and workspace appearance profiles let operators apply common
standards across these distinct working areas.

See [organizations and workspace management](../ops/administration/organization.md)
and [the wiki comparison](./why-you-should-replace-your-wiki.md#your-own-workspace-shared-spaces-for-shared-work).

## Documents: from a note to a shared knowledge base

The Virgultum editor supports rich documents with headings, lists, task content,
code, images, links and other structured blocks. Folders, collections and tags
help organize growing workspaces. Document links and supported embeds connect
related material without maintaining manually copied versions everywhere.

Comments keep discussion close to the work. Document history and restore
workflows help inspect earlier content; they complement operator backups.
Workspace navigation, search and recently edited documents provide entry points
when you return to a project.

Server-owned metadata and permissions keep the surrounding organization
consistent while the document content is edited collaboratively. Start with the
[handbook](./handbook/index.md) and
[document metadata/versioning](../ops/administration/document-metadata-versioning.md).

> **Building a knowledge base?** See [Why you should replace your wiki](./why-you-should-replace-your-wiki.md)
> for handbook, service-catalogue and project examples, plus a comparison with
> MediaWiki, DokuWiki and Confluence.

## Canvas and diagrams: think beyond the page

Canvas work provides a spatial way to arrange ideas and relationships alongside
documents. Eleven vector-canvas Mermaid families—**Flowchart**, **Sequence**,
**Architecture**, **C4**, **Entity Relationship**, **Mindmap**, **State**,
**Class**, **Requirement**, **Block** and **Git Graph**—provide
production-ready, two-row visual **Diagram Studios** on the Edgeless canvas,
while five structured Mermaid families—**Gantt**, **Timeline**, **Kanban**,
**User Journey** and **Packet**—provide dedicated production visual editors
(schedules, boards, journey curves and bit-field layouts), and six interactive
chart studios—**Pie**, **Quadrant**, **Radar**, **Sankey**, **XY Chart** and
**Treemap**—provide dedicated production chart editors with inline data tables
and appearance popovers across Page and Edgeless. New production diagrams start
clean and blank, with curated examples available on demand through **Mermaid
templates**, live bidirectional Mermaid source editing, atomic undo/redo, and
`.mmd`/`.svg` export.

**BPMN** provides a production-ready full-screen BPMN 2.0 process editor with a
docked searchable element palette, quick-append and type morphing, properties
and definitions inspectors, optional curated BPMN starter templates, `.bpmn`/`.svg`
export, standalone `.bpmn` import and exact XML preservation (modeling and
documentation only; Myoxus does not execute or deploy workflows). Only the
remaining 7 Mermaid diagram dialects stay honestly labeled **Alpha** in the
catalog, each carrying an additional **Source-first diagram** badge for direct
Mermaid syntax authoring.

See [Diagrams and visual studios](./diagrams.md) for the complete capability
matrix and workflow guide. The [handbook](./handbook/index.md) covers editor
navigation; the [publishing](../ops/data/public-publishing.md) and
[PDF](../ops/data/pdf-export-templates.md) guides describe the corresponding
reading outputs.

## Databases: turn information into working records

Myoxus databases give you server-backed records with typed fields, saved views,
filtering and grouping. Use them to
build project trackers, catalogues and research collections. Calendar, Gantt and
timeline views provide time-oriented perspectives. Activity and reminders help
connect stored information with the work that follows.

Database state lives in PostgreSQL and is accessed through the server API.
Queries, validation and access share the same managed server model across
Browser Web and desktop clients.

CSV import provides column mapping; supported Notion database exports offer
preview, mapping and diagnostics. CSV is useful for simple tabular interchange,
while Myoxus database JSON snapshots preserve more structured information.
Preview diagnostics identify conversions that need attention.
See [databases](../ops/data/databases/README.md),
[import/export](../ops/data/databases/import-export.md) and
[collaboration/recovery](../ops/data/databases/collaboration-and-recovery.md).

## Collaboration and organization

Live document collaboration lets participants work in the same context.
Workspaces, organizations, memberships and roles define the surrounding access
model. Notifications, comments, reminders and activity expose different kinds of
updates across shared workspaces.

The Admin frontend is the operator surface for system configuration and
administration. It is desktop-only. Central ownership lets Web, desktop and
authenticated automation use the same server capabilities instead of maintaining
independent permission rules.

See [organizations](../ops/administration/organization.md),
[administration](../ops/administration/README.md) and
[search](../ops/runbooks/search.md).

## Enterprise use: maintain standards centrally

An enterprise workspace needs a managed foundation for shared access, approved
document standards and dependable background services. Myoxus's client/server
model makes those responsibilities explicit: the server owns shared decisions,
and Admin provides the operator controls. Teams can use Browser Web and rich
clients against that same foundation.

### Central document templates

The **Template Registry** is the administrator-owned catalogue for reusable
document bundles. Operators import bundles, publish versioned revisions and
assign templates to workspaces. Assignments can follow a published revision or
pin a selected revision. Default policies can supply templates to new workspaces;
reconciliation makes update behavior explicit.

| Update mode              | What it does                                                    | Organizational use                                             |
| ------------------------ | --------------------------------------------------------------- | -------------------------------------------------------------- |
| Seed once                | Creates the initial content without managing subsequent updates | Initial guidance or a starting document                        |
| Managed until local edit | Applies managed updates until the source is locally edited      | Shared standards with an explicit local customization boundary |
| Manual update            | Reports updates and requires an explicit application action     | Controlled adoption of revised templates                       |

Workspace-owned templates remain available through **Library → Templates**.
They give teams their own reusable starting points alongside the central
catalogue. Operators configure the Registry for organization-wide distribution.
See [Template Registry](../ops/integrations/template-registry.md),
[document bundles](../ops/integrations/document-template-bundles.md) and
[template variables](../ops/integrations/template-variables.md).

### Shared document production and appearance

Central PDF templates, fonts and document branding let operators maintain report,
letter and documentation output independently of workstation settings.
Server-owned theme profiles, typography and application branding give Web,
Admin, rich clients and supported reading outputs a shared appearance contract.
Workspace profiles support scoped appearance while keeping the server as owner.

### Shared services for dependable workflows

Database validation, automations, reminders, Git and calendar synchronization,
public delivery and authenticated MCP operations use the server's capabilities.
Background services continue independently of open client sessions. Memberships,
roles and publication controls give operators a shared foundation for
organizational standards and reliable workflows. Configuration, maintenance and recovery are
covered in the [Operations manual](../ops/README.md). See also
[administration](../ops/administration/README.md),
[PDF production](../ops/data/pdf-export-templates.md) and
[appearance](../ops/administration/design.md).

## Publishing: give readers a real HTML page

Public publishing delivers anonymous, read-only HTML from the Rust server.
Readers open a dedicated page directly. The renderer turns document blocks
into semantic reading content,
including headings, tables, links and images, using the server-owned theme.

Operators control publication at workspace and document level and can revoke
public delivery at the origin. Choose the output that fits your audience:

| Output                   | Useful for                                | How it behaves                                                      |
| ------------------------ | ----------------------------------------- | ------------------------------------------------------------------- |
| Public HTML page         | Sharing a document with readers           | Served dynamically; current permissions and publication state apply |
| Document HTML download   | Taking a reading copy elsewhere           | A file captured at export time                                      |
| CLI public HTML snapshot | Operator-created offline reading material | A static snapshot, separate from live publication                   |

See [public publishing](../ops/data/public-publishing.md) for setup,
access boundaries and caching, and
[portable exports](../ops/data/backup-and-restore.md#portable-workspace-exports)
for interchange behavior.

## PDFs: Typst as a document-production engine

Myoxus renders PDFs on the server with **Typst**. Templates, page layout, fonts
and document branding form a complete typesetting pipeline for documentation,
reports, letters and presentations.

The bundled template catalogue includes a neutral default, report, DIN-5008
letter, documentation and presentation templates. Operators manage the PDF
template/font configuration. Separate document branding lets you give exported
material its own identity, independently of the application appearance.

Footnotes are typeset at the page foot; endnotes follow the body. The PDF guide
covers templates, mathematical content and output diagnostics.

See [PDF templates and fonts](../ops/data/pdf-export-templates.md) and
[appearance](../ops/administration/design.md).

## Import and export: bring your knowledge along

| Source or destination                                                    | Myoxus route                                                                                                                                                                                                                                                                                                 | What to inspect                                                                             |
| ------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------- |
| Markdown                                                                 | Document files and supported ZIP collections                                                                                                                                                                                                                                                                 | Links, assets and syntax-specific conversions                                               |
| HTML / Word & Office (`.docx`, `.doc`, `.odt`, `.fodt`, `.rtf`, `.pptx`) | Document and presentation import (including ephemeral password unlock, vector-preserving figures, and PowerPoint slide decks); Page export to Word (`.docx`) and OpenDocument Text (`.odt`), Edgeless presentation export to PowerPoint (`.pptx`), plus HTML reading export                                  | Structural and formatting differences                                                       |
| Obsidian vault                                                           | Explicit vault ZIP import; compatible vault ZIP export                                                                                                                                                                                                                                                       | Preview diagnostics and `myoxus-export-report.json`                                         |
| Open Knowledge Format (OKF v0.3)                                         | Structured knowledge-bundle export and import (`index.md`, `x-myoxus-*` frontmatter, subfolder hierarchies, and lossless assets)                                                                                                                                                                             | Validation diagnostics (`E*`/`W*`/`I*`) and preserved overview prose                        |
| Notion workspace ZIP                                                     | Full server-side HTML or Markdown & CSV workspace import into a new workspace with folders, rich pages, multiple embedded databases (including cross-database relations), and assets ([migration guide](../ops/data/backup-and-restore.md#notion-workspace-import))                                          | Preview counts, downgraded formulas/rollups, and omitted permissions/comments               |
| Confluence space ZIP                                                     | Full server-side HTML or XML space import into a new workspace with page tree, space homepage overview, standard macros (`code`, `mermaid`, callouts, `expand`, `toc`, `status`, task lists), tables, labels, and attachments ([migration guide](../ops/data/backup-and-restore.md#confluence-space-import)) | Preview diagnostics for third-party macros, cross-space links, and omitted history/comments |
| Notion single-database export                                            | Supported CSV/HTML/ZIP single-database import into an existing workspace                                                                                                                                                                                                                                     | Field mapping, relations and unsupported content                                            |
| Existing AFFiNE workspace export                                         | Supported legacy SQLite / snapshot ZIP importer                                                                                                                                                                                                                                                              | Accepted format and conversion diagnostics                                                  |
| Tabular data                                                             | CSV and Myoxus database JSON                                                                                                                                                                                                                                                                                 | CSV losses versus structured snapshot content                                               |
| Mermaid & BPMN diagrams                                                  | `.mmd` and `.bpmn` import; `.mmd`, `.bpmn` and `.svg` export from Diagram Studios and the BPMN editor                                                                                                                                                                                                        | Family maturity labels and exact XML / source-first preservation                            |

### Import a spreadsheet or download selected documents

In **All content**, open the menu next to the new document button. Under
**Import**, choose Excel or open the file dialog to drop an XLSX. Review the
sheet links and jump to a reported cell or object. A stored formula result
can be out of date. A missing result has no stored value. You can download
the original from the summary or the opened spreadsheet.

Drop or paste an XLSX file into a Page to keep it as an attachment.
Double-click the card to preview it or switch from **Card view** to
**Embed view** to inspect it in place. The preview shows saved values in
A1 through J20 on up to four visible sheets. To inspect formulas, choose
**Import as spreadsheet** and open the new document from the summary.
This requires permission to create documents. The attachment and its
download stay unchanged.

Select up to 100 documents with the checkboxes, then choose **Export selection**
in the same menu. Choose Word for editable Pages, PDF for the workspace’s
default print layout or Markdown for text and links. Markdown can omit layouts
and embedded content. The ZIP also includes selected spreadsheets as current
XLSX files and framed presentations as PPTX. Wait for edits to sync before
exporting. Check `conversion-warnings.json` if present. If a document cannot
be exported, adjust the selection or format and retry. Export databases
separately using their data export.

### Create and edit a spreadsheet

In **All content**, open the arrow beside **New doc** and choose **New spreadsheet**.
Start typing in A1. Click to select a cell, drag to select a rectangle, or
double-click to edit an existing value. Type `=A1*$B$1` to enter a formula
or start with an apostrophe to keep an entry as text.

For a calculation such as quantity times price, enter `=A2*B2` in C2.
Select C2 and drag its bottom-right handle down the column. Hold it near
the edge to scroll. Check the highlighted destination and release to fill,
or press Escape to cancel. A dollar sign fixes the following column or row.

Use **Copy** and **Paste** in the grid to adjust references within this
spreadsheet. **Paste as values** inserts the results. For text from another
application, separate columns with tabs and dates with hyphens as in
`2026-12-13`. Select a starting cell or a rectangle of the same size.
One undo reverses the entire paste or fill.

To total a column, drag over the numbers and choose **Sum**. Check the
highlighted range and the formula proposed in the empty cell below it.
Confirm to save. If that cell is occupied, choose a different range or enter
a formula in a free cell.

Start with `=` and choose a function. Click or drag over cells to insert a
reference at the caret. You can switch sheets while picking. The label above
the grid identifies the cell you are editing. Follow the argument hint for
your interface language, for example `=SUM(A1:A5,1.5)` in English or
`=SUMME(A1:A5;1,5)` in German.

Use the check mark to save or the cross to cancel. With suggestions open,
use the arrow keys and Enter to choose one or Escape to dismiss the list.
Otherwise Enter saves and moves down, Tab saves and moves right, and
Escape discards the draft. Outside editing, Tab
leaves the grid. **Clear contents** affects the whole selection. Undo and redo
apply to saved spreadsheet changes. Resolve an outstanding edit before navigating.

To change how a number is displayed, select the cells and open **Number
format** in the formula bar. Choose a number, percentage, date or currency.
For example, 0.19 displays as 19.00% with the percentage format. The saved
number and any formula stay the same. A currency symbol does not convert
the amount. Choose **General** to remove a number format.

Use the alignment menu or select bold, italic or underline. With the grid
focused, Ctrl+B, Ctrl+I and Ctrl+U also work (Command on macOS). In a
narrow pane, open **Cell formatting** for the remaining controls.
**Mixed** means the selection has different settings. Choosing one changes
only that property across the selection. Other settings, including custom
Excel formats, stay in place. Select a rectangle of up to 16,384 cells.
Undo and redo also apply to formatting.

Right-click a row or column header to insert or delete lines. Drag its edge
to resize. Shift+F10 opens the grid menu at the active cell. Right-click a
sheet tab to rename, move or delete it. Review affected sheets and broken
references before confirming a deletion. Cancel keeps the selection.

Open **Calculation and results** beside the sheet tabs. Pick a category
to jump to an example and inspect its formula and last saved value. A saved
value may be out of date. **Recalculate** updates supported results, including
manual calculations. **Requires Excel to recalculate** means Myoxus preserves
the formula and cannot verify its result. An unavailable value is not zero.

If the spreadsheet changed elsewhere, choose **Reload**. Your input stays
separate while the grid shows the latest saved data. Check the sheet and
select the destination cell again, even if its address looks familiar.
Choose **Reapply** to save there or **Discard** to keep the other change.
If saving is unconfirmed, **Retry** checks the original request.

**Save and download** finishes the current edit before requesting the
confirmed revision. If another change arrives first, review it and choose
the download again. **Original XLSX** always refers to the imported file.

Myoxus focuses on trustworthy XLSX preservation and everyday editing rather than
universal Excel parity. Unmodified spreadsheets download byte-for-byte unchanged,
and edited exports preserve untouched formulas, structured tables, print areas,
non-sequential sheet IDs, iteration settings, custom properties, rich data
(`xl/richData/*`), workbook extension lists (`extLst`) and linked form-control
parts (`xl/ctrlProps/*`) outside the changed cells. Specialist and engine-divergent
formulas—including unknown add-in or web/external functions (`WEBSERVICE`,
`IMAGE`, `RTD`, `STOCKHISTORY`), full-column blank-key `XLOOKUP` matches,
negative-rate `XNPV` calls, and `WORKDAY`/`WORKDAY.INTL` with boolean cell
references or negative fractional day offsets—keep their formulas intact,
preserve imported cached values across unrelated edits, and are marked **Requires
Excel to recalculate** when affected rather than guessing a value or presenting a
stale cache as current. Legacy CSE array formulas (`{=...}` without dynamic-array
metadata), dynamic spill follower cells, and structural row or column inserts or
deletes that would desynchronize linked form controls or unsupported sheet objects
are refused unchanged. Desktop roundtrip verification covers GridCraft Desktop
(`0.20.0`), which shares the underlying spreadsheet engine; opening and saving a
spreadsheet in GridCraft Desktop can drop unmodeled `xl/richData/*` or `extLst`
parts and automatically recalculates unknown Excel functions to `#NAME?` in
Automatic mode, while proprietary Microsoft Excel repair prompts and Excel-only
add-in evaluation are not covered by automated verification. Macro execution
(`.xlsm`), encrypted spreadsheets and legacy binary formats (`.xls`/`.xlsb`) are not
supported.

### Embed calculations on a Page (Calculation tables)

Type `/calc` on an editable Page to create a fresh calculating table in the
Page's folder (**New calculation**, default) or link a range from an existing
same-workspace spreadsheet (**Choose spreadsheet**). When linking an existing
spreadsheet, you can pick a named range or Excel table, drag-select cells, or
enter a range address directly (such as `B14:H28`). On the Page, you can resize
the embedded view, change its range, toggle **Gridlines** and **Row and column
headers** for the block (without changing the underlying `.xlsx` sheet view),
and edit cells directly when you have update rights on both the Page and the
spreadsheet. The full spreadsheet editor likewise includes a view-local
**Gridlines** toggle in the formula toolbar. Cell edits recalculate on the server
and converge live across all open views while keeping Page block undo and
spreadsheet cell undo separate.

Version history captures each calculation table's exact spreadsheet revision and
range selection at the time the Page state was saved, while restoring a Page
restores the live spreadsheet link without modifying the spreadsheet. PDF export
includes visible formatted values for spreadsheets you can read and re-checks
spreadsheet access on download; wide ranges split into paginated column bands
without clipping. Public pages keep embedded calculation tables as a neutral
placeholder unless you both explicitly enable **Include frozen values in public
page** on the block and independently publish the source spreadsheet—private
spreadsheets stay hidden and are never published automatically. Formulas, hidden
rows/columns, source keys and live endpoints are excluded from public HTML and
PDF output.

### Obsidian-compatible vault interchange

Vault import can preserve supported Markdown notes, folder structure, YAML
properties, aliases, tags, links and referenced assets. Supported content also
includes callouts, annotations, whole-document embeds and footnotes, with
documented conversion limits. Each deliberate import creates a new server-owned
workspace. Review the preview before applying it.

Workspace Settings exports supported current content as a vault ZIP; operators
can use the same server-owned projection through the CLI. The archive includes
an export report so you can review the transferred notes and assets together.

Vault interchange transfers content, properties and assets. The vault guide
details precise links, embed conversions, plugin-authored content and the
export report. Markdown normalizes endnote placement to footnotes on reimport;
native snapshots and Myoxus HTML preserve placement. Operators use a complete
server backup to protect permissions, history and configuration.

The canonical [vault interchange guide](../ops/data/backup-and-restore.md#obsidian-vault-interchange)
documents the exact boundaries. Obsidian is a third-party trademark; the name
identifies the compatible format. Myoxus has no affiliation with or endorsement
from its owner.

## Integrations and automation

**Git Sync** synchronizes workspace content with a Git repository in both
directions, including nested Organizer folder hierarchies, Markdown documents
with YAML frontmatter, editable Office documents (`.docx`/`.odt`, plus `.pptx`
presentations when enabled), lossless Attachment Pages for standalone files
(inline PDF viewer with full-text search, audio, video, inert text previews,
and binary cards), and Markdown-referenced assets. Server-wide file-handling
defaults and MIME policy can be inherited by workspaces with optional
per-workspace overrides, and conflicts surface with clear server-guided
resolution choices. See [Git Sync](../ops/integrations/git-sync.md).

**Calendars** connect external CalDAV and Google calendars with configured
synchronization and writeback. Operators manage providers, authentication and
schedules centrally. See
[calendar synchronization](../ops/integrations/calendar.md).

**Workspace automations** run server-owned workflows subject to configured
limits and permissions. **MCP** exposes authenticated server capabilities to AI
tools and integrations, including document publication operations, with the server’s current access
checks. See
[database/automation configuration](../ops/data/databases/README.md) and
[MCP](../ops/integrations/mcp/README.md).

**AI and Copilot** support configurable providers, streaming responses and
embeddings. Operators choose whether to enable AI and which endpoints process
requests, making provider choice part of your installation’s configuration.
These optional integrations depend on their provider and configured capabilities;
enabling them does not guarantee identical behavior across every third-party
provider/tool combination. See
[AI configuration](../ops/integrations/ai.md).

## Appearance, clients and operation

The global server-owned theme controls appearance, typography and branding
across the applicable clients and outputs. Document branding has its own scope.
Operators can configure themes and fonts through the shared system; Browser
Web requires the server theme projection.

Use Browser Web for direct access to a server workspace, or the Electron rich
client for desktop integration and limited native/offline capabilities. Package
instructions describe each actual platform release, signature state and update
route; desktop availability does not determine Server/Web/Admin availability.
Mobile payloads are outside the current release scope. Read [Web and rich clients](./web-and-rich-clients.md) and
[downloads](./downloads.md).

### Scale the installation with your organization

Start with one Linux host or VM (from a 2–4 GiB Small/Homelab profile to a
standard 16 GiB team host) and grow into dedicated data services and multiple
API containers in a private cloud. Shared PostgreSQL 18 (16+ supported),
Valkey 9 (Redis 8+ compatible), and blob storage preserve central templates,
branding and access across nodes.
The scaling guide covers topology, sizing estimates and platform-managed
availability. Its examples are planning inputs, not a guaranteed user capacity
or a high-availability claim for a single-host installation.

See [Scaling from self-hosting to a private cloud](../ops/deployment/scaling.md)
for the topology diagrams and operating requirements. Continue with the
[Operations manual](../ops/README.md),
[Deployment guide](../ops/deployment/README.md),
[Docker installation](../ops/deployment/docker.md),
[Linux VM / systemd installation](../ops/deployment/systemd/README.md) or
[Multi-instance operations](../ops/deployment/multi-instance.md).

Myoxus has no license fee or paid seat tiers. Operators manage infrastructure,
optional providers and coordinated PostgreSQL, blob and PDF-font backups. Start
with
[self-hosting](../ops/getting-started/README.md) and
[backup/restore](../ops/data/backup-and-restore.md).
