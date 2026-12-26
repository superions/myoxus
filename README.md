<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

<div align="center">
  <img src="./client/branding/artwork/docs-hero.webp" alt="The Myoxus dormouse among documents, folders, and a database" width="240">
  <img src="./assets/branding/myoxus_text.svg" alt="Myoxus" width="184">

  <p><strong>Your knowledge. Your projects. Your infrastructure.</strong></p>
  <p>Collaborative documents, visual diagram studios, server-backed databases, Office Hub, Typst PDF/A-2u, Git Sync, and MCP AI integrations in one self-hosted Rust workspace.</p>
  <p><strong>100% AGPL-3.0-or-later · Zero paywalls · Single Rust server · Production Self-Hosted</strong></p>

  <p>
    <a href="#2-minute-quickstart">2-Minute Quickstart</a> ·
    <a href="#whats-inside-myoxus">Features</a> ·
    <a href="#how-myoxus-compares">Comparison</a> ·
    <a href="./docs/ops/integrations/mcp/README.md">MCP &amp; AI Clients</a> ·
    <a href="./docs/user/README.md">User Guide</a> ·
    <a href="./CONTRIBUTING.md">Contribute</a>
  </p>
</div>

Myoxus is a self-hosted collaborative knowledge and project workspace powered by
a single Rust server (`myoxus-api`), PostgreSQL, and Valkey/Redis. Every feature
— SSO/OIDC, organizations, audit logs, databases, visual diagram studios,
Typst PDF/A-2u publishing, bidirectional Git Sync, and authenticated MCP tools —
ships in the open-source distribution with zero per-seat fees and zero
enterprise paywalls.

## 2-Minute Quickstart

Run Myoxus on **any Linux host, VM, or homelab (2–4 GiB RAM)** with Docker
Compose using published `ghcr.io/superions` images — no repository clone, no
Rust toolchain, and no Node.js build required.

```bash
mkdir -p myoxus && cd myoxus

# 1. Pick a published release tag from GitHub Releases (without a leading "v")
export MYOXUS_VERSION="<release-tag>"

# 2. Extract the repo-free Quickstart script from the non-runnable Web OCI artifact
docker pull "ghcr.io/superions/myoxus-web-frontend:${MYOXUS_VERSION}"
cid="$(docker create "ghcr.io/superions/myoxus-web-frontend:${MYOXUS_VERSION}" /__myoxus_static_artifact_only__)"
docker cp "${cid}:/myoxus-artifact/deployment/quickstart-selfhost.sh" ./quickstart-selfhost.sh
docker rm "${cid}" >/dev/null
chmod +x quickstart-selfhost.sh

# 3. Bootstrap secrets, static assets, templates, and start on http://localhost:3010
#    Use --profile small (2–4 GiB homelab/VPS) or --profile standard (4 vCPU / 16 GiB)
./quickstart-selfhost.sh --version "${MYOXUS_VERSION}" --profile small
```

1. **Create the first administrator** at `http://localhost:3010/adminfrontend/setup`
   and finish the guided configuration wizard.
2. **Click `Open Myoxus`** to enter Browser Web at `http://localhost:3010`.
3. **Start blank or explore immediately:** personal workspaces start empty by
   default; open **Explore Myoxus** from Workspace Home or **New workspace** to
   materialize a curated showcase with rich documents, Mermaid & BPMN 2.0
   diagrams, a multi-view Database (Table, Kanban, Calendar, Gantt), and a
   Typst PDF/A-2u report.

Re-run `./quickstart-selfhost.sh --upgrade --version <new-tag>` to upgrade while
preserving existing secrets, database volumes, and `runtime-config/local.yaml`,
or `./quickstart-selfhost.sh --check` to inspect stack health.

- **Runtime stack:** PostgreSQL 18 (`pg18`, PostgreSQL 16+ supported with
  `pgvector`), Valkey 9 (Redis 8+ compatible), Nginx static delivery, and the
  Rust API container.
- **Deployment guides:** [Docker Compose & Quickstart](./docs/ops/deployment/docker.md),
  [Sizing & Small/Homelab profile](./docs/ops/deployment/sizing.md),
  [Docker Swarm](./docs/ops/deployment/swarm.md),
  [Native DEB/RPM packages](./docs/ops/getting-started/installation.md#native-server-packages),
  [Linux/systemd](./docs/ops/deployment/systemd/README.md), and
  [Downloads & Release Channels](./docs/user/downloads.md).
- **User guides (EN & DE):** [User guides overview](./docs/user/README.md) ·
  [Benutzerhandbuch & Anleitungen (Deutsch)](./docs/user/de/README.md) ·
  [Getting started](./docs/user/getting-started.md) ·
  [Migrating from Notion, Confluence & Obsidian](./docs/user/migrating-and-importing.md).
- **Handbooks:** [English handbook](./docs/user/handbook/index.md) ·
  [Deutsches Handbuch](./docs/user/handbook/de/index.md).

## What's inside Myoxus

### Collaborative documents, Office Hub & `/calc` live tables

![A collaborative Myoxus document with table of contents, callout, math equation, metadata, and folder navigation](./docs/assets/readme/collaborative-document.webp)

- **Rich block editor (Virgultum):** Real-time Yjs CRDT collaboration,
  headings, callouts, footnotes, KaTeX math, syntax-highlighted code, tables of
  contents, internal backlinks, document history/diff/restore, inline comments,
  folders, collections, tags, and full-text + semantic search.
- **Office Hub & live `/calc` tables:** Import and export Word/Office documents
  (`.docx`, `.doc`, `.odt`, `.fodt`, `.rtf`), PowerPoint slide decks (`.pptx`),
  and Excel spreadsheets (`.xlsx`) with formula/structure preservation, plus
  type `/calc` inside any page to embed live server-recalculated calculation
  tables.
- **Portable interchange:** Open Knowledge Format (**OKF v0.3**) bundle export
  and import, Obsidian-compatible vault ZIP import/export with diagnostics,
  Markdown/HTML, Notion CSV/HTML/ZIP, and legacy workspace migration.

### 22 Visual Diagram Studios + BPMN 2.0

![Myoxus Mermaid Visual Studio rendering a live editable architecture diagram inside a document](./docs/assets/readme/visual-diagrams-studio.webp)

- **22 production Mermaid Diagram Studios:** 11 vector-canvas studios
  (Flowchart, Sequence, Architecture, C4, ER, Mindmap, State, Class,
  Requirement, Block, Git Graph), 5 structured editors (Gantt, Timeline, Kanban,
  User Journey, Packet), and 6 interactive chart studios (Pie, Quadrant, Radar,
  Sankey, XY Chart, Treemap) with live bidirectional Mermaid source sync and
  `.mmd`/`.svg` export.
- **Production BPMN 2.0 editor:** Full-screen process modeling with searchable
  palette, quick-append, properties inspector, curated starter packs, and exact
  `.bpmn` XML preservation (documentation/modeling only; no workflow execution).
- **Transparent maturity labels:** Only the remaining 7 specialized Mermaid
  dialects are labeled **Alpha (Source-first)** in the catalog. See
  [Diagrams and visual studios](./docs/user/diagrams.md).

### Server-backed multi-view Databases & Tasks

![Myoxus Product Launch Tracker Database in Gantt view with dependency arrows, status grouping, area badges, and progress](./docs/assets/readme/database-workbench.webp)

- **PostgreSQL-authoritative records:** Typed fields (status, select, date,
  percent, currency, relations, rollups, formulas, people), filters, sorting,
  grouping, row templates, saved **Table, Kanban, Calendar, Timeline, and Gantt**
  views, cross-workspace Tasks, reminders, and recurring schedules.
- **Workspace automations & webhooks:** Durable server-owned workflows with
  HMAC-SHA256 signed outbound webhooks, delivery tracking, and idempotent retry.

### Typst PDF/A-2u publishing & public HTML

![Myoxus Export to PDF dialog with Typst preview, Colour and Grayscale modes, paper sizes, and Quarterly Review report](./docs/assets/readme/typst-pdf-export.webp)

- **Embedded Typst PDF/A-2u engine:** Generate archival-grade reports,
  documentation, DIN-5008 letters, and slide decks with centrally managed Typst
  templates, fonts, footnotes/endnotes, and dedicated document branding.
- **Revocable public HTML:** Publish selected pages as lightweight, server-rendered
  anonymous HTML without loading the collaborative editor.

### Central Admin, Bidirectional Git Sync & MCP AI Ecosystem

![Myoxus Admin Console displaying the central Template Registry, Organization, Security, Audit Log, PDF Export, AI, and Git Sync navigation](./docs/assets/readme/admin-governance.webp)

- **Bidirectional Git Sync:** Synchronize nested folder hierarchies, Markdown +
  YAML frontmatter, Office documents (`.docx`/`.odt`/`.pptx`), lossless
  Attachment Pages, and assets with Git repositories, backed by signed inbound
  webhooks and server-guided conflict resolution.
- **Full MCP Server (`/mcp`) & AI Agent Plugins:** Native Streamable HTTP
  endpoint supporting protocol revisions `2024-11-05`, `2025-06-18`, and
  `2025-11-25`, OAuth 2.0 (PKCE/CIMD) and scoped Bearer API keys (16 explicit
  scopes), structured JSON outputs, write idempotency, and ready-to-use setup
  for **Google Antigravity, Codex, Claude Code, Claude Desktop, VS Code /
  GitHub Copilot, and Cursor**. See the
  [MCP integration guide](./docs/ops/integrations/mcp/README.md).
- **Enterprise governance included:** Organizations and organizational units,
  RBAC, OIDC/OAuth SSO + group mapping, central versioned Template Registry,
  server-owned themes/typography, CalDAV/Google Calendar sync, and unified
  audit logs — all included in the open-source server.

## How Myoxus compares

| Capability | **Myoxus** | Notion | Confluence | Outline | BookStack | AFFiNE |
| --- | --- | --- | --- | --- | --- | --- |
| **License & paywalls** | **AGPL-3.0-or-later, zero feature paywalls** | Proprietary SaaS | Proprietary SaaS / Data Center | BSL 1.1 (source-available, enterprise tiers) | MIT (100% open source) | MIT + EE / paid tiers |
| **Self-hosting architecture** | **Single Rust server + PostgreSQL + Valkey (2–4 GiB homelab floor)** | Cloud-only | Data Center (enterprise JVM cluster) | Node.js + PostgreSQL + Redis + S3 | PHP/Laravel + MySQL | Node.js + Rust services + PostgreSQL + Redis |
| **Real-time collaboration** | **Yjs CRDT live editing** | Live collaborative editing | Live docs / collaborative editing | Live collaborative editing | Single-editor page drafts | Yjs CRDT live editing |
| **Multi-view Databases** | **PostgreSQL-backed (Table, Kanban, Calendar, Timeline, Gantt)** | Built-in multi-view databases | Built-in databases (tier-gated) | Not built in | Not built in | Client-synced table/kanban blocks |
| **Diagrams & Visual Canvas** | **Canvas + 22 Mermaid Studios + BPMN 2.0** | Code-block Mermaid embeds | Whiteboards (plan-limited) + marketplace apps | Code-block Mermaid embeds | Built-in Draw.io integration | Edgeless canvas |
| **Office Hub & Calc** | **`.docx`/`.odt`/`.pptx`/`.xlsx` + live `/calc` tables** | Basic import/export | File attachments + marketplace apps | Markdown / DOCX import | HTML / Markdown / PDF export | Basic Markdown / HTML export |
| **Print & PDF production** | **Embedded Typst PDF/A-2u + central templates & fonts** | Basic browser/PDF export | Basic PDF / Space export | Browser / Markdown / PDF export | wkhtmltopdf / DOMPDF export | Basic print / PDF export |
| **Bidirectional Git Sync & OKF** | **Built-in Git Sync + OKF v0.3 + Obsidian ZIP** | External integrations | Marketplace apps | No native Git sync | API / static export only | No native Git sync |
| **Native MCP + OAuth 2.0** | **Built-in `/mcp` server (OAuth 2.0 + scoped keys)** | Official MCP server (hosted) | Official MCP server (Cloud) | Community MCP servers | Community MCP servers | Experimental / external |
| **SSO, OUs & Audit Log** | **Included free (OIDC/OAuth, OUs, Audit Log)** | Enterprise plan | Enterprise / Access plans | Paid enterprise / self-host tiers | OIDC/SAML/LDAP included | Enterprise / team tiers |

<sub>Comparison checked December 2026 against public vendor documentation and
repositories. Trademarks belong to their respective owners; Myoxus has no
affiliation with or endorsement from them.</sub>

For a deeper look at migrating from traditional wikis (MediaWiki, DokuWiki,
Confluence), read [Why you should replace your wiki](./docs/user/why-you-should-replace-your-wiki.md)
and [Features in depth](./docs/user/features-in-depth.md).

## From one host to an enterprise cluster

| Stage | Topology | What scales |
| --- | --- | --- |
| **Homelab or personal VPS** | Single Linux host with `--profile small` (2–4 GiB RAM; ~232 MiB idle / ~708 MiB 2h-soak peak) | Single Rust API, local PostgreSQL 18, Valkey 9, and Nginx static delivery |
| **Growing team or department** | Standard single host (4 vCPUs, 16 GiB RAM) or split data host | Independent PostgreSQL, Valkey, and blob storage sizing with central Admin governance |
| **Private cloud / enterprise** | Multiple stateless `myoxus-api` instances behind a load balancer | Horizontal API capacity over shared PostgreSQL, Valkey Sentinel HA pub-sub (~1.22 GiB 2h-soak peak across 2 API nodes), and S3/shared storage |

![From one self-hosted system to multiple API containers with shared data services](./docs/ops/assets/deployment/scaling.svg)

See the [scaling guide](./docs/ops/deployment/scaling.md),
[multi-instance guide](./docs/ops/deployment/multi-instance.md), and
[operations manual](./docs/ops/README.md).

## Client scope, project status & contributing

- **Supported clients:** **Browser Web** (desktop) and **Admin Console**
  (desktop), plus independently distributed **Electron desktop packages**
  (Linux DEB/RPM/Flatpak, macOS DMG/ZIP, Windows) with limited offline support.
  Community OSS desktop builds are currently **unsigned**; see
  [Downloads](./docs/user/downloads.md) and
  [Web and rich clients](./docs/user/web-and-rich-clients.md) for platform
  installation steps.
- **Out of scope:** Mobile apps (iOS/Android) are outside the current release
  scope.
- **Release status:** Myoxus is an independent AGPL-3.0-or-later Open Source
  project developed by Daniel Scharf and contributors, built for production
  self-hosting with stable v1.x API/MCP contracts and append-only database
  migrations. Always back up PostgreSQL and blob storage before upgrading; see
  [SECURITY.md](./SECURITY.md) for the current-minor maintenance policy.
- **API & MCP contracts:** See the [API documentation](./docs/api/README.md)
  and [MCP guide](./docs/ops/integrations/mcp/README.md).
- **Contribute & feedback:** Start with [Contributing](./CONTRIBUTING.md),
  report bugs on [GitHub Issues](https://github.com/superions/myoxus/issues),
  or report vulnerabilities privately via [SECURITY.md](./SECURITY.md). Full
  documentation starts at [`docs/README.md`](./docs/README.md).

## License and acknowledgements

Myoxus is licensed under [AGPL-3.0-or-later](./LICENSE). Its independently
developed Rust server and Admin frontend work alongside browser, desktop, and
Virgultum editor components with retained MIT-licensed AFFiNE/BlockSuite roots.
Retained MIT files remain MIT, including our modifications. Independently new
Myoxus files are AGPL-3.0-or-later. Third-party components keep their own
licenses and attribution; see [source provenance and notices](./docs/provenance-inventory.md).

AFFiNE, BlockSuite, Notion, Confluence, Outline, BookStack, Obsidian, and other
third-party names identify origins, components, compared products, or
interchange formats. Their trademarks belong to their respective owners. Myoxus
is independent and has no affiliation with, sponsorship by, or endorsement from
those owners.
