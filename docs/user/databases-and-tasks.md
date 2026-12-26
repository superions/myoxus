<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Databases, projects and tasks

[Documentation](../README.md) / [User guides](./README.md) · [Deutsch](./de/databases-and-tasks.md)

Turn recurring information, inventories, research catalogs and team projects
into server-backed **Databases** with typed fields, multiple saved views,
filters, relations, rollups, formulas, automations and workspace-wide **Tasks**.

> **Server-backed feature:** Databases and Tasks run authoritatively in
> PostgreSQL on your Myoxus server. They are available in server-backed
> workspaces (Browser Web and connected Electron desktop clients) and require
> online connectivity — they are not available in offline local workspaces.

| Section                                                                     | What it covers                                                                      |
| --------------------------------------------------------------------------- | ----------------------------------------------------------------------------------- |
| [Create a database or project](#create-a-database-or-project)               | Blank databases, starter templates, project presets and embedding on pages          |
| [All 29 typed field kinds](#all-29-typed-field-kinds)                       | Text, numeric, date/reminders, status, shared tags, relations, rollups and formulas |
| [All 8 database views](#all-8-database-views)                               | Table, Kanban, List, Gallery, Calendar, Timeline, Gantt and Progress                |
| [Saved views vs. personal overrides](#saved-views-vs-personal-overrides)    | Filters, multi-level sorting, grouping, Side Peek row details and row templates     |
| [Projects and Workspace Tasks](#projects-and-workspace-tasks)               | Workspace Tasks cockpit, subtasks, blockers, recurring tasks and Move to Project    |
| [Reminders and workspace automations](#reminders-and-workspace-automations) | Per-user DateTime reminders and server-run automation rules                         |
| [Import and export databases](#import-and-export-databases)                 | CSV wizard, lossless JSON v4 snapshots and Notion single-database imports           |

## Create a database or project

Open **Databases** in the left sidebar and choose **New database** (or open the
dropdown for **New project**):

- **Generic database templates:** Start from **Blank** or curated templates
  including **Simple Task List**, **Content Calendar**, **CRM / Contacts**,
  **Inventory / Assets**, **Research / Knowledge Index**, and **Product Launch
  Tracker** (with optional sample rows).
- **Project starter presets:** Choose **Simple Project** _(default — phases,
  progress and calendar)_, **Product Roadmap** _(releases, owners, dependencies,
  effort and cost)_, or **Bug / Issue Tracker** _(triage, acceptance criteria
  and linked docs)_.
- **Embed inside any Page:** Type `/new table`, `/new project` or `/embed
existing database` inside a Page document to work with live database views
  right alongside narrative prose.

## All 29 typed field kinds

A Database supports up to 100 typed fields by default. Fields belong to the
Database schema — switching views shows different projections of the same
records without duplicating data.

| Category                    | Field types                                                           | Key behavior                                                                                                                                                                                                                                                                                                                             |
| --------------------------- | --------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Core & Text**             | **Title**, **Text** _(single or multiline)_, **Rich text**            | Bold, italic, strike, inline code and safe links in Rich text                                                                                                                                                                                                                                                                            |
| **Numbers & Time**          | **Number**, **Percent**, **Currency**, **Duration**                   | ISO-4217 currency (default `EUR`, per-cell override); Duration stored in minutes (displayed as Minutes/Hours/Days)                                                                                                                                                                                                                       |
| **Status & Classification** | **Status**, **Select**, **Multi-select**, **Tags**, **Checkbox**      | **Status** defines semantic workflow groups (`Not started`, `Active`, `Complete`, optional `Archived`); **Tags** connects directly to the shared Workspace Tag Catalog                                                                                                                                                                   |
| **Dates & Files**           | **Date**, **Date & Time**, **Files**, **Unique ID**                   | **Date & Time** supports start/end ranges, all-day and **up to 5 personal reminders/cell**; **Unique ID** allocates sequential prefixed IDs (`TASK-001`) on the server                                                                                                                                                                   |
| **People & Links**          | **User**, **Users**, **Document Link**, **URL**, **Email**, **Phone** | **Document Link** references workspace documents and appears in the Document Graph                                                                                                                                                                                                                                                       |
| **Relational & Computed**   | **Relation**, **Rollup**, **Formula**                                 | **Relation** links rows within the same or another same-workspace database (optional reciprocal field); **Rollup** computes `count`, `count_values`, `sum`, `average`, `min`, `max`, `earliest`, `latest`, `checked_percent`, `unchecked_percent`, `unique_values`; **Formula** evaluates server-side expressions returning typed values |
| **System Metadata**         | **Created time**, **Created by**, **Updated time**, **Updated by**    | Read-only server-maintained audit fields                                                                                                                                                                                                                                                                                                 |

## All 8 database views

Add up to 25 saved views per Database via the view tabs above the records:

| View         | Best for                       | Highlights                                                                                                                                                |
| ------------ | ------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Table**    | Fast data entry & bulk review  | Resizable columns, inline cell editing, search fields, primary group & subgroup                                                                           |
| **Kanban**   | Workflow pipelines & triage    | Grouped by `Status` or `Select`, drag-and-drop & keyboard card moves, optional Files cover image, 3 densities                                             |
| **List**     | Compact scannable overviews    | Compact/default/comfortable density with optional field labels and grouping                                                                               |
| **Gallery**  | Visual catalogs & media boards | Compact/default/large card grids with optional `Files` cover previews                                                                                     |
| **Calendar** | Deadlines, publishing & events | Day / Week / Month / Year calendar driven by a Date or Date & Time field (supports multi-day ranges)                                                      |
| **Timeline** | Roadmaps & schedules           | Start + optional end date, zoom (`day` to `year`), date grouping, inline drag/resize                                                                      |
| **Gantt**    | Dependent project plans        | Pinned metadata table, same-database **Relation dependency arrows**, grouping, zoom and inline move/resize _(never silently auto-reschedules dependents)_ |
| **Progress** | Executive project tracking     | Server-computed totals (completed, incomplete, blocked, overdue, average progress) with grouped drill-down rows                                           |

## Saved views vs. personal overrides

Myoxus separates **Shared saved views** from **Personal view overrides**:

- **Shared view:** Stores the view's name, icon, kind, visible columns,
  default filter tree, sorting, grouping and layout for everyone.
- **Personal view state (`For me`):** Every user — including read-only Viewers
  — can type search queries, test temporary filters or sorting, resize columns
  or collapse groups without disrupting teammates.
- Click **Reset** to discard your temporary overrides, or — if you have edit
  rights — click **Save to view** to promote your sort/filter adjustments into
  the shared view.

### Filtering, sorting, row details and row templates

- **Server-side SQL queries:** Build nested `AND` / `OR` filter trees tailored
  to each field type (semantic status groups, relative date presets, current
  user, tags, relations, numeric ranges), apply up to 3 ordered sort rules, and
  group/subgroup rows.
- **Side Peek & attached Content Document:** Click any row title to open the
  **Side Peek** detail drawer with all fields, Comments/Activity, subtasks &
  blockers, and an optional attached rich **Content Document** (ordinary
  workspace page — deleting the row leaves the document intact).
- **Row Templates:** Attach managed templates from the Template Registry (with
  one optional default template per Database) so newly created rows start with
  consistent body structure.

## Projects and Workspace Tasks

Every server workspace automatically provisions one built-in **Workspace
Tasks** container (for quick tasks without a dedicated project) alongside any
number of **Project** databases (supporting **Task**, **Phase** and
**Milestone** row kinds and all 7 default project views).

### Workspace Tasks cockpit

Open **Tasks** in the left sidebar (or preview **My Tasks** on **Home**) to
manage tasks across **Workspace Tasks** and every active Project in one place:

- **Views:** Switch between **List** and **Kanban** (drag-and-drop or keyboard
  moves across native status columns).
- **Scopes:** **Mine**, **All**, or **Following** (follow/unfollow any task to
  track updates).
- **Filters & sorting:** Filter by Lifecycle (**Open**, **All**, **Closed**,
  **Trash**), Due preset (**Overdue**, **Today**, **Next 7 days**,
  **Unscheduled**), **Destination** (Workspace Tasks or specific Project),
  **Assignee**, **Status group** and **Blocked only**; sort by Due date,
  Priority, Project, or Priority + Project.
- **Subtasks & Blockers:** Nest subtasks under parent tasks inside a Project
  (with live completion progress) and link same-Project **Blocked by / Blocks**
  prerequisites (with automatic cycle prevention).
- **Move to Project:** Promote standalone tasks from **Workspace Tasks** into a
  Project via a previewed atomic move modal without losing identity or attached
  content documents.

### Recurring tasks

Open any task's detail panel and choose **Repeat** to configure a recurring
series:

- Set frequency, interval, weekdays/relative units, and either **schedule-based**
  or **completion-based** recurrence.
- Define the template title, description, assignees and destination, preview
  upcoming dates, and pause, resume, skip the next occurrence or end the series
  at any time.
- Open **Manage repetitions** to review all active recurring series across the
  workspace.

## Reminders and workspace automations

- **Personal Date & Time reminders:** Click the bell icon on any Date & Time
  cell configured with reminders to add up to **5 personal reminders per cell**
  (localized presets or custom lead times up to 1 year). Reminders deliver to
  your **Inbox** and cancel automatically if a task is completed, archived or
  trashed.
- **Workspace Automations:** Open the right-sidebar Database Context Card →
  **Automations** to build durable server-executed rules:
  - **4 triggers:** Row created, Row updated, Relation changed, Status/Select
    changed.
  - **4 actions:** Create row, Update cell, Create linked document, Notify
    webhook (HMAC-signed outbound HTTP delivery with automatic retry).

## Import and export databases

Open **Databases** → header menu (`☰`):

| Format                                  | Direction                                                  | Best for & boundaries                                                                                                                                                                                                                                                                              |
| --------------------------------------- | ---------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **CSV**                                 | Import (6-step wizard) & Export                            | Simple tabular exchange. Auto-detects dialect, maps columns & saves reusable **Mapping templates** (default max 5 MiB / 10,000 rows / 100 cols). Export supports Database, View or up to 500 selected rows in Machine or Localized format.                                                         |
| **Myoxus JSON Snapshot (v4)**           | Import (`CREATE` / `REPLACE` / `MERGE` + Dry run) & Export | Lossless database backup/transfer preserving schema, fields, relations, views, row templates and portable row content documents (`UniqueId` conflict strategies: `ABORT`, `RENAME`, `OVERWRITE`).                                                                                                  |
| **Notion Single-Database (HTML / ZIP)** | Import (max 64 MiB)                                        | Bringing one exported Notion database with linked row pages and media into an existing workspace. Cross-database relations, rollups and formulas downgrade to `Text` — use [Import workspace → Notion workspace](./migrating-and-importing.md#notion-workspace-zip) for multi-database workspaces. |

## Related guides

- Full migration guide (Notion, Confluence, Obsidian, CSV): [Migrating and importing](./migrating-and-importing.md)
- Spreadsheets & live `/calc` tables: [Spreadsheets and presentations](./spreadsheets-and-presentations.md)
- Operator limits & configuration: [Databases operations guide](../ops/data/databases/README.md)
