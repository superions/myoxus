<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Diagrams and visual studios

[Documentation](../README.md) / [User guides](./README.md)

Create architecture maps, process flows, data models, software diagrams and
mindmaps directly inside your Myoxus workspace. Diagrams live as first-class
collaborative documents alongside your pages and databases, stay synchronized
with standard Mermaid or BPMN source, and adapt automatically to your
workspace's light and dark theme.

| Section                                                                                          | What it covers                                                                      |
| ------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------- |
| [Start a new diagram](#start-a-new-diagram)                                                      | The Diagrams catalog, blank-canvas start, Mermaid templates and `.mmd` import       |
| [Working in a Diagram Studio](#working-in-a-diagram-studio)                                      | The unified two-row ribbon, contextual inspector, live Mermaid source and exports   |
| [Production Mermaid Diagram Studios](#production-mermaid-diagram-studios)                        | Complete capability reference for all eight production-ready diagram studios        |
| [BPMN, Alpha families and source-first dialects](#bpmn-alpha-families-and-source-first-dialects) | Clear maturity labels for BPMN, Alpha visual editors and source-first Mermaid types |
| [Diagrams inside pages, sharing and history](#diagrams-inside-pages-sharing-and-history)         | Inline page blocks, Page/Edgeless switching, collaboration, publishing and PDFs     |

## Start a new diagram

Open **Diagrams** from the workspace sidebar to browse the catalog and reopen
recently edited diagrams.

- **Clean blank canvas by default:** Visual graph and modeling diagrams start
  empty so you can draw immediately without deleting placeholder nodes first.
- **Optional Mermaid templates:** When you want a realistic starting point, open
  **Mermaid templates** in the **Diagrams** header (or **Templates** inside any
  studio) and pick a curated example grouped by _Processes_, _Software_,
  _Planning_ and _Data_.
- **Category filters and search:** Use **Popular** for the eight production
  Diagram Studios alongside BPMN, Gantt and Timeline, or switch to **All**,
  **Processes**, **Software**, **Planning** or **Data** to browse all 30 diagram
  types.
- **Import existing files:** Open the import menu in **All content** to import
  standard Mermaid source files (`.mmd`) or BPMN 2.0 XML files (`.bpmn`)
  directly into your workspace.

> **Diagram documents are ordinary workspace documents.** Every diagram you
> create from the catalog appears in **All content**, supports folders, tags,
> collections, comments, permissions and version history, and opens directly on
> the full-page Edgeless canvas.

## Working in a Diagram Studio

All eight production Mermaid diagram families open in a unified, docked
**Diagram Studio** ribbon above the Edgeless canvas. Canvas drawing tools stay
out of the way while every family-specific creation and editing action remains
immediately reachable.

```mermaid
flowchart LR
  Catalog["Diagrams catalog"] -->|"Clean blank canvas"| Studio["Two-row Diagram Studio"]
  Templates["Optional template pack"] -->|"Curated starter"| Studio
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
  - **Templates:** Load a curated example for the active diagram family.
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

The eight diagram families below carry full, two-row visual Diagram Studios and
appear without an Alpha or Beta warning badge in the catalog.

| Diagram studio          | Mermaid syntax                                                         | Primary authoring capabilities                                                                                                                                                                                                                                                                                | Curated starter templates                          |
| ----------------------- | ---------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------- |
| **Flowchart**           | `flowchart`, `flowchart-elk`                                           | Grouped shape galleries (Process & Decisions, Input / Output, Loops & Control, Technical), styled connectors & arrowheads, subgraphs, direction (`TD`/`LR`/`BT`/`RL`), alignment, ELK auto-layout, fill/stroke colors                                                                                         | Approval workflow, Incident response, Basic flow   |
| **Sequence**            | `sequenceDiagram`                                                      | Participants & actors (Participant, Actor, Database, Queue, Collections, Boundary, Control, Entity), 10 message styles (sync, async, reply, dotted, cross, bidirectional, create, destroy), control fragments (`alt`, `opt`, `loop`, `par`, `critical`, `break`), notes, `box`/`rect` groups, `autonumber`    | OAuth login flow, Basic sequence                   |
| **Architecture**        | `architecture-beta`                                                    | Cloud and infrastructure services with semantic icons (Cloud, Database, Disk, Internet, Server), junctions, nested service groups, directional `L`/`R`/`T`/`B` port connections, alignment, auto-layout                                                                                                       | Cloud application architecture, Basic architecture |
| **C4**                  | `C4Context`, `C4Container`, `C4Component`, `C4Dynamic`, `C4Deployment` | C4 diagram level selector, people & systems (Person, External Person, System, External System, System DB, System Queue), containers & components, boundaries (Enterprise, System, Container, Deployment Node), typed relationships (`Rel`, `BiRel`, directional variants) with technology labels              | Web application containers, Basic C4 context       |
| **Entity Relationship** | `erDiagram`                                                            | Entities, inline attribute editor (`PK`/`FK`/`UK` keys, data types, comments), crow's-foot cardinality relationships (identifying and non-identifying), grouping subgraphs, layout direction                                                                                                                  | SaaS workspace schema, Basic ER diagram            |
| **Mindmap**             | `mindmap`                                                              | Root, child and sibling topic creation, 7 Mermaid node shapes (Default, Square, Rounded, Circle, Bang, Cloud, Hexagon), sibling move up/down, branch duplication, balanced tree rebalance                                                                                                                     | Product launch plan, Basic mindmap                 |
| **State**               | `stateDiagram-v2`, `stateDiagram`                                      | States, composite states, parallel concurrency regions, `[*]` start/end terminals, choice/fork/join pseudostates, labeled transitions, attached notes, layout direction                                                                                                                                       | Order lifecycle, Basic state machine               |
| **Class**               | `classDiagram`, `classDiagram-v2`                                      | Classes & stereotypes (`class`, `«interface»`, `«abstract»`, `«service»`, `«enumeration»`), fields & methods with visibility (`+`/`-`/`#`/`~`) and classifiers (`*`/`$`), UML relationships (inheritance, realization, composition, aggregation, association, dependency, link), namespaces, notes, direction | Repository pattern, Basic class diagram            |

## BPMN, Alpha families and source-first dialects

Myoxus labels maturity honestly in the **Diagrams** catalog so you always know
what level of visual editing to expect:

- **BPMN (dedicated process modeller):** BPMN 2.0 diagrams open in a dedicated
  full-screen BPMN process editor with exact XML preservation and standalone
  `.bpmn` file import. When closed, the diagram stays passive on the page or
  canvas until you reopen the editor. Myoxus edits standard BPMN models and does
  not execute or deploy workflows.
- **Alpha visual Mermaid families (14 types):** **Gantt**, **Timeline**,
  **Kanban**, **User Journey**, **Requirement**, **Git Graph**, **Packet**,
  **Block**, **Pie**, **Quadrant**, **Radar**, **Sankey**, **XY Chart** and
  **Treemap** remain labeled **Alpha** in the catalog. Each provides a dedicated
  visual or structured editor (for example a board surface for Kanban, schedule
  editors for Gantt and Timeline, or interactive charts for Pie, Quadrant,
  Radar, Sankey, XY Chart and Treemap) backed by live Mermaid source, without
  yet carrying the full two-row Edgeless Diagram Studio ribbon.
- **Source-first Mermaid dialects (7 types):** **Swimlanes**,
  **Event Modeling**, **TreeView**, **Wardley**, **Cynefin**, **Ishikawa** and
  **Venn** carry both **Alpha** and **Source-first diagram** badges. Author
  these types directly in Mermaid syntax and preview them in View mode.

If a Mermaid block contains syntax that a family's visual editor cannot modify
without losing information, Myoxus preserves the source untouched in
source-first mode instead of rewriting or discarding unsupported lines.

## Diagrams inside pages, sharing and history

- **Embed diagrams in prose pages:** While editing a regular Page document, open
  the slash menu (`/`) and browse **Diagrams**—or type `/flowchart`, `/mindmap`
  or `/requirement` directly—to insert an inline Mermaid block alongside
  headings, tables and prose. Inline page blocks provide View, Visual and Source
  modes plus independent block zoom (`Auto` or `10%–150%`).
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
