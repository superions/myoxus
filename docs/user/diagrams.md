<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Diagrams and visual studios

[Documentation](../README.md) / [User guides](./README.md) · [Deutsch](./de/diagrams.md)

Create architecture maps, process flows, data models, software diagrams and
mindmaps directly inside your Myoxus workspace. Diagrams live as first-class
collaborative documents alongside your pages and databases, stay synchronized
with standard Mermaid or BPMN source, and adapt automatically to your
workspace's light and dark theme.

| Section                                                                                  | What it covers                                                                                           |
| ---------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| [Start a new diagram](#start-a-new-diagram)                                              | The Diagrams catalog, blank-canvas start, optional templates and `.mmd`/`.bpmn` import                   |
| [Working in a Diagram Studio](#working-in-a-diagram-studio)                              | The unified two-row ribbon, contextual inspector, live Mermaid source and exports                        |
| [Production Mermaid Diagram Studios](#production-mermaid-diagram-studios)                | Complete capability reference for all 22 production Mermaid studios (11 canvas + 5 structured + 6 chart) |
| [BPMN 2.0 process editor](#bpmn-20-process-editor)                                       | Full-screen BPMN 2.0 modeller, docked palette, templates, XML fidelity and previews                      |
| [Alpha families and source-first dialects](#alpha-families-and-source-first-dialects)    | Clear maturity labels for the 7 remaining source-first Mermaid dialects                                  |
| [Diagrams inside pages, sharing and history](#diagrams-inside-pages-sharing-and-history) | Inline page blocks, Page/Edgeless switching, collaboration, publishing and PDFs                          |

## Start a new diagram

Open **Diagrams** from the workspace sidebar to browse the catalog and reopen
recently edited diagrams.

- **Clean blank canvas by default:** All 23 production diagram editors start
  empty so you can author immediately without deleting placeholder nodes or
  sample entries first.
- **Optional managed diagram templates:** When you want a realistic starting
  point, open **Diagram templates** in the **Diagrams** header, switch to the
  **Diagrams** tab in **Templates**, open **Templates** inside any Mermaid
  studio (all 11 canvas studios, all 11 structured/chart studios, and inline
  Page Mermaid blocks) or the BPMN 2.0 editor, or browse **Diagram templates**
  from the Edgeless canvas dock menu (automatically grouped by category when
  more than 12 templates are available). Shipped starter bundles provide **41
  curated templates** (36 Mermaid templates across all 22 visual families plus
  5 BPMN 2.0 process templates), filterable by search, _Starter_/_Advanced_
  complexity, and _Processes_, _Software_, _Planning_ or _Data_ categories.
  Administrators can update or add custom organization bundles at runtime
  without restarting Myoxus. In offline local Electron workspaces, server-managed
  template triggers stay hidden cleanly.
- **Category filters and search:** Use **Popular** for the 14 most-used
  production diagram editors (**BPMN**, all 11 canvas Diagram Studios, **Gantt**
  and **Timeline**—100% production-ready without Alpha badges), or switch to
  **All**, **Processes**, **Software**, **Planning** or **Data** to browse all
  30 diagram types (including **Kanban**, **User Journey**, **Packet** and all
  six interactive chart studios).
- **Import existing files:** Open the import menu in **All content** to import
  standard Mermaid source files (`.mmd`) or BPMN 2.0 XML files (`.bpmn`)
  directly into your workspace.

> **Diagram documents are ordinary workspace documents.** Every diagram you
> create from the catalog appears in **All content**, supports folders, tags,
> collections, comments, permissions and version history, and opens directly on
> the full-page Edgeless canvas.

## Working in a Diagram Studio

The eleven vector-canvas Mermaid diagram families open in a unified, docked
**Diagram Studio** ribbon above the Edgeless canvas, the five structured
Mermaid families (**Gantt**, **Timeline**, **Kanban**, **User Journey** and
**Packet**) open in dedicated, source-backed interactive workbenches (schedules,
boards, journey maps and bit-field grids), and the six interactive chart
studios (**Pie**, **Quadrant**, **Radar**, **Sankey**, **XY Chart** and
**Treemap**) open in dedicated, source-backed chart editors with inline data
tables and appearance popovers directly on both Page and Edgeless.
Canvas drawing tools stay out of the way while every family-specific creation
and editing action remains immediately reachable.

```mermaid
flowchart LR
  Catalog["Diagrams catalog"] -->|"Clean blank canvas"| Studio["Two-row Diagram Studio"]
  Templates["Managed diagram templates"] -->|"Curated starter"| Studio
  Studio -->|"Row 1: Create, connect, layout"| Source["Standard Mermaid source"]
  Studio -->|"Row 2: Edit selected element"| Source
  Source -->|"Atomic undo/redo & live sync"| Canvas["Native vector canvas"]
  Source -->|"Export"| Output[".mmd source or .svg vector"]
```

### Row 1: create, connect, organize and export

- **Grouped creation galleries:** Shapes, participants, services, C4 elements,
  states or class stereotypes are organized into compact dropdown galleries
  instead of cluttering the toolbar with individual buttons.
- **Connectors and relations:** Dedicated connection builders let you link two
  elements with family-appropriate semantics (arrows, ports, message styles,
  crow's-foot cardinalities, UML relationships or state transitions) with
  sensible defaults and quick pickers.
- **Structure and layout:** Change diagram orientation (for example top-down or
  left-right), group elements into subgraphs, boundaries or namespaces, toggle
  options such as sequence `autonumber`, or apply automatic layout / tree
  rebalancing on demand without silently overriding manual positioning.
- **Right-pinned workspace tools:** Every studio pins four utilities on the
  right side of Row 1 so they never scroll out of view:
  - **Templates:** Browse and apply a managed diagram template for the active
    diagram family (blank canvases apply immediately in one undoable step;
    diagrams with existing content ask for confirmation before replacing).
  - **Mermaid source:** Inspect or edit the live Mermaid source directly in a
    resizable popover and apply changes straight back to the canvas.
  - **Export:** Download the diagram as portable Mermaid source (`.mmd`) or as a
    crisp themed vector graphic (`.svg`).
  - **Fit:** Center and fit the full diagram into the active canvas viewport.

### Row 2: contextual inspector for the active selection

Selecting a node, connector, boundary, participant or fragment populates Row 2
with focused controls for that exact object—such as renaming labels, switching
shapes or stereotypes, managing entity attributes or class members, changing
relationship cardinalities or line styles, reordering mindmap siblings,
duplicating elements and deleting selections. When a diagram is still blank,
Row 2 displays a short hint guiding you to add your first element or load a
template.

### Source-authoritative editing and atomic undo

Mermaid source is the single source of truth behind every Diagram Studio. Each
toolbar action, direct canvas drag or source edit commits in a single undoable
step: **Undo** and **Redo** restore both the Mermaid syntax and the visual
layout together. Because the stored syntax remains standard Mermaid, you can
copy or export `.mmd` files into Git repositories, pull requests or external
Mermaid tooling at any time.

## Production Mermaid Diagram Studios

All 22 Mermaid diagram families below are verified production studios and appear
without an Alpha or Beta warning badge in the catalog.

### Two-row canvas Diagram Studios (11 families)

These eleven diagram families carry full, two-row docked visual Diagram Studios
on the Edgeless canvas with native vector elements, contextual Row 2 inspectors,
live Mermaid source editing and `.mmd`/`.svg` export.

| Diagram studio          | Mermaid syntax                                                         | Primary authoring capabilities                                                                                                                                                                                                                                                                                                         | Curated starter templates                                                                                                                      |
| ----------------------- | ---------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| **Flowchart**           | `flowchart`, `flowchart-elk`                                           | Grouped shape galleries (Process & flow, Decisions & control, Data & storage, Documents & notes), styled connectors & arrowheads, subgraphs, direction (`TD`/`LR`/`BT`/`RL`), alignment, ELK auto-layout, fill/stroke colors                                                                                                           | Approval Workflow, Enterprise Approval & Compliance, Production Incident Response, E-Commerce Order Fulfillment, CI/CD Canary Release Pipeline |
| **Sequence**            | `sequenceDiagram`                                                      | Participants & actors (Participant, Actor, Database, Queue, Collections, Boundary, Control, Entity), 10 message styles (sync, async, reply, dotted, cross, bidirectional, create, destroy), control fragments (`alt`, `opt`, `loop`, `par`, `critical`, `break`), notes, `box`/`rect` groups, `autonumber`                             | OAuth / OIDC Sign-In Flow, Async Webhook Delivery & Retry                                                                                      |
| **Architecture**        | `architecture-beta`                                                    | Cloud and infrastructure services with semantic icons (Cloud, Database, Disk, Internet, Server), junctions, nested service groups, directional `L`/`R`/`T`/`B` port connections, alignment, auto-layout                                                                                                                                | Cloud Web Platform, Multi-Region HA Microservices                                                                                              |
| **C4**                  | `C4Context`, `C4Container`, `C4Component`, `C4Dynamic`, `C4Deployment` | C4 diagram level selector, people & systems (Person, External Person, System, External System, System DB, System Queue), containers & components, boundaries (Enterprise, System, Container, Deployment Node), typed relationships (`Rel`, `BiRel`, directional variants) with technology labels                                       | C4 Web Platform Containers, C4 Enterprise System Context                                                                                       |
| **Entity Relationship** | `erDiagram`                                                            | Entities, inline attribute editor (`PK`/`FK`/`UK` keys, data types, comments), crow's-foot cardinality relationships (identifying and non-identifying), grouping subgraphs, layout direction, auto-layout                                                                                                                              | SaaS Workspace Data Model, E-Commerce Orders & Inventory Schema                                                                                |
| **Mindmap**             | `mindmap`                                                              | Root, child and sibling topic creation, 7 Mermaid node shapes (Default, Square, Rounded, Circle, Bang, Cloud, Hexagon), sibling move up/down, branch duplication, balanced tree rebalance                                                                                                                                              | Product Launch Plan, Architecture Decision Exploration                                                                                         |
| **State**               | `stateDiagram-v2`, `stateDiagram`                                      | States, composite states, parallel concurrency regions, `[*]` start/end terminals, choice/fork/join pseudostates, labeled transitions, attached notes, layout direction, auto-layout                                                                                                                                                   | Order Lifecycle State Machine, Document Review & Publishing                                                                                    |
| **Class**               | `classDiagram`, `classDiagram-v2`                                      | Classes & stereotypes (`class`, `«interface»`, `«abstract»`, `«service»`, `«enumeration»`), fields & methods with visibility (`+`/`-`/`#`/`~`) and classifiers (`*`/`$`), UML relationships (inheritance, realization, composition, aggregation, association, dependency, link), namespaces, notes, direction                          | Service & Repository Pattern, Domain-Driven Aggregate Model                                                                                    |
| **Requirement**         | `requirementDiagram`                                                   | Grouped requirement types (`requirement`, functional, interface, performance, physical, design constraint) and design elements, metadata inspector (`id`, `text`, `risk`, `verifymethod`, `type`, `docref`), 7 SysML relations (`satisfies`, `verifies`, `refines`, `traces`, `contains`, `copies`, `derives`), direction, auto-layout | Auth & Compliance Traceability                                                                                                                 |
| **Block**               | `block-beta`                                                           | Grouped block shape gallery (rectangle, rounded, stadium, database, diamond, hexagon, circle, double circle, subroutine, block arrow), composite block groups, grid spacers, root and group column counts, column span controls, directional connections with arrow styles and labels                                                  | Layered Architecture Blocks, Data Processing Pipeline                                                                                          |
| **Git Graph**           | `gitGraph`                                                             | Commits with ID, tag and type (`NORMAL`, `REVERSE`, `HIGHLIGHT`), branch creation and switching (`checkout`) with active-branch indicator, merges with optional ID and tag, cherry-pick commits across branches, orientation (`LR`/`TB`/`BT`)                                                                                          | Feature Branch & Release Flow, Hotfix & Mainline Integration                                                                                   |

### Dedicated structured visual studios (5 families)

These five Mermaid families provide specialized interactive editors backed by
lossless live Mermaid source, clean blank starts, curated starter templates,
comments, appearance/accessibility settings, atomic undo/redo, and seamless
Light and Dark Mode operation across both Page and Edgeless views.

| Visual studio    | Mermaid syntax | Primary authoring capabilities                                                                                                                                                                                                                                 | Curated starter templates                            |
| ---------------- | -------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------- |
| **Gantt**        | `gantt`        | Sections, tasks, milestones and vertical markers; direct bar drag/resize, dependency linking (`after`/`until`), task schedule & click-binding inspector, calendar/excludes & axis/tick settings, locale-aware date formatting, responsive time-scale switching | Product Release Schedule, Platform Migration Roadmap |
| **Timeline**     | `timeline`     | Sections, periods and events with instant 1-click inline creation, direct drag-and-drop & keyboard reordering, period spacing and fit-to-width controls, comments, appearance & accessibility popovers                                                         | Annual Product Roadmap                               |
| **Kanban**       | `kanban`       | Columns and cards with inline editing, drag-and-drop and keyboard reordering, card metadata popover (icon, assignee, ticket link with configurable base URL, priority, column move), comments, appearance & raw data view, `.mmd` export                       | Sprint Delivery Board                                |
| **User Journey** | `journey`      | Sections and scored steps (1–5 interactive score curve and quick score selector), actor tags with actor highlighting, inline editing, drag-and-drop reordering across sections, comments, appearance/accessibility & `.mmd` export                             | New Customer Onboarding Journey                      |
| **Packet**       | `packet`       | Bit-field rows with direct boundary drag resizing, add/split/merge/delete field popovers with bit-range impact previews, configurable bits-per-row and bit display options, comments, accessibility metadata & `.mmd` export                                   | TCP Protocol Header Layout                           |

### Interactive chart studios (6 families)

These six Mermaid data-visualization families provide dedicated, source-backed
interactive chart editors with clean blank starts, curated starter templates in
the _Data_ category, inline tabular data editors, pinned-footer appearance
popovers, comments, `.mmd` export in both Page and Edgeless views, locale-aware
number formatting, atomic undo/redo, and adaptive Light and Dark Mode palettes.

| Chart studio | Mermaid syntax            | Primary authoring capabilities                                                                                                                                                                                                                   | Curated starter template          |
| ------------ | ------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | --------------------------------- |
| **Pie**      | `pie`                     | Slices with popover and inline data-table editing (add/edit/delete/reorder), `showData`, title and legend/appearance settings, locale-aware numbers, comments, accessibility metadata & `.mmd` export                                            | Cloud Cost Breakdown              |
| **Quadrant** | `quadrantChart`           | Plotted points with inline popover editing, four quadrant labels, X/Y axis labels and label-format settings, inline data table, appearance & accessibility popovers, comments & `.mmd` export                                                    | Feature Impact vs. Effort Matrix  |
| **Radar**    | `radar-beta`              | Axes and multi-series curves, direct vertex popover editing, inline data table, graticule/ticks/min/max/legend/curve appearance & config popovers, comments, accessibility metadata & `.mmd` export                                              | Architecture Quality Dimensions   |
| **Sankey**   | `sankey`, `sankey-beta`   | Nodes and weighted directed links with node/link popovers and interactive connect overlay, inline data table, node alignment & link-color modes (including custom color), comments & `.mmd` export                                               | Lead-to-Revenue Conversion Funnel |
| **XY Chart** | `xychart`, `xychart-beta` | Combined bar and line series, vertical/horizontal orientation, categorical or numeric X-axis & Y-axis range/title popovers, direct point/plot/category editing, inline data table, appearance & accessibility popovers, comments & `.mmd` export | Monthly Revenue & Growth Trend    |
| **Treemap**  | `treemap`, `treemap-beta` | Nested sections and weighted leaves with breadcrumb drill-down, label/value popovers, add/move/delete overlays, style class (`classDef`) editor, inline data table, appearance & accessibility popovers, comments & `.mmd` export                | Budget Allocation Breakdown       |

## BPMN 2.0 process editor

**BPMN** is a production-ready BPMN 2.0 process modeller built directly into
Myoxus. New BPMN diagrams start on a clean blank canvas and open straight into
the full-screen process editor.

- **Docked, searchable element palette:** Browse **Events** (start,
  intermediate catch, intermediate throw, end), **Tasks** (generic, user,
  manual, service, business rule, script, send, receive), **Gateways** (XOR,
  AND, OR, event-based, complex), **Containers** (call activity, subprocess,
  ad-hoc subprocess, transaction, event subprocess, lanes) and **Data and
  annotations** (data object, data object reference, data input/output, data
  store, group, text annotation). Search elements in real time, click once to
  place on the canvas (with `Esc` to cancel), or drag and drop directly.
- **Fast on-canvas modeling:** Select any element to append connected follow-up
  elements via **Next element**, morph event/task/gateway/subprocess types with
  labeled shortcuts (`Type`), inspect or adjust element details via the
  quick-info button, and route sequence flows, associations or data
  associations with grid snapping and alignment guides.
- **Properties, definitions and process data:** Open the docked **Properties**
  panel to edit element names, documentation, gateway markers, condition
  expressions, loop/multi-instance rules, resource roles and I/O sets. Manage
  process-wide **Data properties** and **Definitions** (resources, data types,
  messages, signals, escalations and errors) from **Process data** in the
  palette.
- **Optional managed BPMN 2.0 templates:** While new BPMN diagrams always start
  blank, open **Diagram templates** in the editor toolbar (or in **Diagrams** /
  **Templates → Diagrams**) to browse and apply server-managed BPMN 2.0
  workflows—including **Request & Approval Workflow**, **Service Request with
  Timer Escalation**, **Cross-Functional Lane Workflow**, **Order-to-Cash
  Enterprise Process**, and **IT Change & Release Governance**, plus any custom
  bundles published by your administrator—with fresh element IDs and single-step
  undo.
- **Exact BPMN 2.0 XML preservation and exports:** Import standalone `.bpmn`
  files from **All content** or inside the editor (**Import**), and export the
  exact saved `.bpmn` source, the current working `.bpmn` model or a themed
  vector `.svg` at any time. Safe BPMN files outside the editable profile remain
  preserved and downloadable verbatim instead of being rewritten. Myoxus models
  and documents standard BPMN processes; it does not execute or deploy
  workflows.
- **Clean passive preview card:** When you close the editor, your BPMN diagram
  renders inside a framed preview card on both Page and Edgeless views (adapting
  automatically to light and dark themes) with inline title editing, sync status,
  one-click `.bpmn` download and **Edit** (or double-click on the diagram) to
  reopen the editor.

## Alpha families and source-first dialects

Myoxus labels maturity honestly in the **Diagrams** catalog so you always know
what level of visual editing to expect. **BPMN** and all 22 production Mermaid
studios above appear without an Alpha or Beta badge—meaning every diagram type
with a visual editor in Myoxus is production-ready (including 100% of the
**Popular** tab and 6 of 7 entries in **Data**). Only the remaining 7
source-first Mermaid dialects stay labeled **Alpha**:

- **Source-first Mermaid dialects (7 types):** **Swimlanes**,
  **Event Modeling**, **TreeView**, **Wardley**, **Cynefin**, **Ishikawa** and
  **Venn** carry both **Alpha** and **Source-first diagram** badges. Author
  these types directly in Mermaid syntax and preview them in View mode.

If a Mermaid block contains syntax that a family's visual editor cannot modify
without losing information, Myoxus preserves the source untouched in
source-first mode instead of rewriting or discarding unsupported lines.

## Diagrams inside pages, sharing and history

- **Embed diagrams in prose pages:** While editing a regular Page document, open
  the slash menu (`/`) and browse **Diagrams**—or type `/bpmn`, `/flowchart`,
  `/mindmap` or `/requirement` directly—to insert an inline BPMN or Mermaid
  block alongside headings, tables and prose. Inline Mermaid blocks provide View,
  Visual and Source modes plus independent block zoom (`Auto` or `10%–150%`);
  inline BPMN blocks display a framed preview card that opens the full-screen
  BPMN editor on demand.
- **Switch between Page and Edgeless:** Top-level diagrams created on the
  Edgeless canvas remain readable and editable when viewing the document in Page
  mode without leaking unrelated canvas frames or shapes.
- **Light and Dark Mode:** Diagram canvases, studios, popovers and rendered
  vector elements inherit your active workspace color scheme automatically.
- **Collaboration, history and publication:** Diagrams participate in live
  multi-user collaboration, document version history, comments and workspace
  access controls. See the [handbook](./handbook/index.md),
  [features in depth](./features-in-depth.md),
  [public publishing](../ops/data/public-publishing.md) and
  [PDF templates](../ops/data/pdf-export-templates.md) for reading and export
  options.
