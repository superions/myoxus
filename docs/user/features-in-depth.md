<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Myoxus features in depth

[Documentation](../README.md) / [User guides](./README.md) · [Deutsch](./de/features-in-depth.md)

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

| Source or destination                                                                      | Myoxus route                                                                                                                                                                                                                                                                                                 | What to inspect                                                                                 |
| ------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------- |
| Markdown                                                                                   | Document files and supported ZIP collections                                                                                                                                                                                                                                                                 | Links, assets and syntax-specific conversions                                                   |
| HTML / Word & Office (`.docx`, `.doc`, `.odt`, `.fodt`, `.rtf`, `.dotx`, `.docm`, `.pptx`) | Native collaborative **Text documents** (`.docx`/`.docm`/`.dotx` packages in WordCraft Studio, plus `.doc`/`.odt`/`.fodt`/`.rtf` conversion on import with ephemeral password unlock), presentation import/export (`.pptx`), and Page export to Word (`.docx`), OpenDocument Text (`.odt`) and HTML          | Preservation boundaries below; legacy `.doc`/`.odt`/`.fodt`/`.rtf` convert to `.docx` on import |
| Obsidian vault                                                                             | Explicit vault ZIP import; compatible vault ZIP export                                                                                                                                                                                                                                                       | Preview diagnostics and `myoxus-export-report.json`                                             |
| Open Knowledge Format (OKF v0.3)                                                           | Structured knowledge-bundle export and import (`index.md`, `x-myoxus-*` frontmatter, subfolder hierarchies, and lossless assets)                                                                                                                                                                             | Validation diagnostics (`E*`/`W*`/`I*`) and preserved overview prose                            |
| Notion workspace ZIP                                                                       | Full server-side HTML or Markdown & CSV workspace import into a new workspace with folders, rich pages, multiple embedded databases (including cross-database relations), and assets ([migration guide](../ops/data/backup-and-restore.md#notion-workspace-import))                                          | Preview counts, downgraded formulas/rollups, and omitted permissions/comments                   |
| Confluence space ZIP                                                                       | Full server-side HTML or XML space import into a new workspace with page tree, space homepage overview, standard macros (`code`, `mermaid`, callouts, `expand`, `toc`, `status`, task lists), tables, labels, and attachments ([migration guide](../ops/data/backup-and-restore.md#confluence-space-import)) | Preview diagnostics for third-party macros, cross-space links, and omitted history/comments     |
| Notion single-database export                                                              | Supported CSV/HTML/ZIP single-database import into an existing workspace                                                                                                                                                                                                                                     | Field mapping, relations and unsupported content                                                |
| Existing AFFiNE workspace export                                                           | Supported legacy SQLite / snapshot ZIP importer                                                                                                                                                                                                                                                              | Accepted format and conversion diagnostics                                                      |
| Tabular data                                                                               | CSV and Myoxus database JSON                                                                                                                                                                                                                                                                                 | CSV losses versus structured snapshot content                                                   |
| Mermaid & BPMN diagrams                                                                    | `.mmd` and `.bpmn` import; `.mmd`, `.bpmn` and `.svg` export from Diagram Studios and the BPMN editor                                                                                                                                                                                                        | Family maturity labels and exact XML / source-first preservation                                |

### Text Documents (WordCraft Studio) and honest preservation boundaries

Server-backed workspaces support native collaborative **Text documents**
(`.docx`, `.docm`, `.dotx`, `.dotm`) alongside flowing Pages, edited in
**WordCraft Studio** with a two-row Word ribbon, contextual right-click menus,
real-time cursors, styles, tables (merged and nested), images, shapes, text
boxes, content controls, equations, fields, bookmarks, footnotes/endnotes,
headers/footers, anchored comments (`Commenter` workspace role / `Can comment`
share permission), Track Changes (4 markup views + Accepting/Rejecting), live
Edit ↔ Print Preview, `Cmd/Ctrl + P` high-DPI Print, and PDF / `.docx` export.

Myoxus prioritizes **trustworthy package preservation and transparent
boundaries** over claiming 100% Microsoft Word desktop parity:

- **Byte-for-byte preservation before edit:** **Original uploaded file** always
  preserves the exact uploaded `.docx`, `.docm`, `.dotx` or `.dotm` bytes even
  after later edits. Downloading the current file of an unmodified upload is
  also byte-for-byte identical when no embedded Word comments or Myoxus comments
  exist; once comments are present, the current download overlays live Myoxus
  comments onto the package. Legacy `.doc`, `.odt`, `.fodt` and `.rtf` files
  convert cleanly to `.docx` on import with a visible conversion banner.
- **Preserved intact across edits (read-only on canvas, round-tripped on
  export):** Embedded SmartArt, OOXML charts, grouped drawings, OLE objects
  (`word/embeddings/*`), custom XML parts, themes, mail-merge settings (broken
  or unusable external mail-merge links fail closed on export until you
  explicitly choose to discard them), and VBA macro parts (preserved in
  `.docm`/`.dotm` when explicitly admitted by the server MIME allowlist —
  macros are **never executed**).
- **Document protection & digital signatures:** Digitally signed,
  write-protected, read-only and forms-restricted documents open safely
  read-only with clear protection notices; comments-only documents keep the
  document body read-only while still permitting anchored comments, and
  formatting-only protection displays a clear formatting-restriction notice and
  preserves the OOXML formatting-protection flag on `.docx` export. Editors can
  click **Unlock** to remove password-protected editing restrictions in place (when permitted) or use
  **Edit copy** to create an editable derivative (digital signatures are
  stripped on the derivative copy so no invalid signature is ever emitted).
  Documents enforcing **Track Changes** remain editable while locking revision
  recording on and disabling Accept/Reject until unlocked.
- **Fonts & layout convergence:** Myoxus uses its centrally managed
  **server-owned font catalog** (bundled static weights, approved Google Fonts
  and administrator-uploaded custom fonts, with zero host OS font scanning) to
  align Edit Canvas, server-rendered Print Preview, `Cmd/Ctrl + P` Print and
  PDF export; proprietary workstation fonts not installed on the server stay
  tagged as **Imported** in the font picker (preserved in `.docx` XML) and
  render with the closest available server font (administrators can upload
  metric-compatible custom fonts when exact workstation metrics are required).
- **Public Share & export isolation:** Published Text documents serve
  anonymous read-only paginated views and **PDF** download only — comments,
  tracked changes and the source `.docx` package are never exposed over public
  links. Active and historical package revisions stay isolated in dedicated
  package storage and are protected from automatic storage cleanup via revision
  pinning.

For day-to-day workflows, see
[Writing, reading and organizing knowledge](./writing-and-organizing.md#text-documents-wordcraft-studio).

### Spreadsheets, live `/calc` tables, presentations and batch export

Myoxus includes native server-backed **Workbooks** (`.xlsx` import/export with
localized EN/DE/FR/ES formula entry, cell formatting, conditional formatting,
sorting/filtering, freeze panes and a transparent **Calculation and results**
inspector), embedded **`/calc` calculation tables** on Pages (recalculated on
the server with paginated PDF output and opt-in frozen public values), and a
two-row **Presentation Studio** with five theme-adaptive 16:9 templates,
slide transitions (including **Morph**), speaker notes and `.pptx`/PDF export.

For step-by-step instructions and exact Excel/PowerPoint fidelity boundaries,
see [Spreadsheets and presentations](./spreadsheets-and-presentations.md). For
selecting up to 100 documents for ZIP batch export (**Export selection**), see
[Collaboration, sharing and publishing](./collaboration-and-publishing.md#single-document-and-batch-exports);
for full Notion, Confluence, Obsidian, Office and OKF import checklists, see
[Migrating and importing](./migrating-and-importing.md).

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
