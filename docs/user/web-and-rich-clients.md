<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Web and rich clients

[Documentation](../README.md) / [User guides](./README.md) · [Deutsch](./de/web-and-rich-clients.md)

**Choose Browser Web for direct access to your server workspace; choose the
Electron rich client when desktop integration and limited offline work matter.**
Both use the same authoritative server for shared product capabilities.

Self-hosting starts with Server, Browser Web and Admin. Desktop releases
are independent per platform; [downloads](./downloads.md) lists published
platforms, SHA-256 verification commands, first-start approval steps, and update
routes for macOS (Homebrew Cask & DMG/ZIP), Windows (NSIS & portable ZIP), and
Linux (DEB, RPM & Flatpak).

| Question                                         | Browser Web                                    | Electron desktop rich client                                                             |
| ------------------------------------------------ | ---------------------------------------------- | ---------------------------------------------------------------------------------------- |
| How do I start?                                  | Open the served Web application                | Install an available release package or build the desktop client                         |
| Where do shared data and rules live?             | On your Myoxus server                          | On the same Myoxus server for server-backed workspaces                                   |
| Where can I keep local document work?            | Server workspaces accessed through the browser | Native local workspaces and the desktop document store                                   |
| Can I work offline?                              | Server connection required                     | Limited: local content and available cached document content                             |
| How do I use shared databases?                   | Through the server                             | Through the same server                                                                  |
| What about publishing, PDFs and integrations?    | Require the server and any configured provider | The same requirement applies                                                             |
| How does it integrate with the operating system? | Browser capabilities and downloads             | Desktop windows/tabs, menus, file dialogs, native storage and configured OS integrations |
| How are updates delivered?                       | Operator updates the served frontend           | Installed package/update source; availability follows release notes                      |
| What is the current focus?                       | Desktop browser use                            | Electron desktop; mobile clients are outside the current release scope                   |

![Browser Web and the Electron rich client share one Rust server; Electron adds native integration and limited offline work](../assets/user/client-model.svg)

<details>
<summary>On this page</summary>

- [Why Myoxus puts client ↔ server first](#why-myoxus-puts-client--server-first)
- [Browser Web: a direct path into the shared workspace](#browser-web-a-direct-path-into-the-shared-workspace)
- [Rich clients: the shared workspace with desktop capabilities](#rich-clients-the-shared-workspace-with-desktop-capabilities)
- [Server ↔ Desktop compatibility and support policy](#server--desktop-compatibility-and-support-policy)
- [One client model across deployment sizes](#one-client-model-across-deployment-sizes)
- [What “limited offline” actually means](#what-limited-offline-actually-means)
- [Mobile: contributions welcome](#mobile-contributions-welcome)

</details>

## Why Myoxus puts client ↔ server first

Myoxus deliberately puts authoritative shared data and business logic in its
mature Rust server. Browser Web, Electron and authenticated tools consume those
capabilities, giving every client access to the same managed foundation.

**The central advantage is governed enterprise use.** Shared permissions,
approved templates, organizational appearance and document production need a
common owner. Myoxus's server and Admin frontend make it possible to maintain
those standards centrally and apply them to Web and rich clients alike.

The Template Registry supports published revisions, workspace assignments,
revision pins and explicit update modes. Central Typst templates, fonts and
document branding maintain export standards independently of client machines.
Server-backed databases and background services share the same authoritative
rules. An organization can manage these capabilities without treating each
workstation as an independent product installation.

The client/server model concentrates shared rules in that mature Rust core,
while clients focus on interaction, editing and appropriate local storage. See
[enterprise capabilities](./features-in-depth.md#enterprise-use-maintain-standards-centrally)
and [Template Registry](../ops/integrations/template-registry.md).

| Concern                            | Myoxus approach and benefit                                    | Fully local-first approach                                         |
| ---------------------------------- | -------------------------------------------------------------- | ------------------------------------------------------------------ |
| **Enterprise governance**          | One Admin/server owner for shared access and standards         | Requires a shared governance service alongside device independence |
| **Templates and branding**         | Central revisions, assignments, fonts and output configuration | Needs a separate distribution and update strategy                  |
| **Shared records and permissions** | Common queries, validation and current access checks           | Needs replica reconciliation and disconnected-access policies      |
| **Background workflows**           | Jobs and integrations run independently of open clients        | Device-owned work depends on availability, or uses a service       |
| **Publishing and PDF**             | Shared templates, fonts and delivery pipeline                  | Local output can depend on device resources and version            |
| **Diagnosis and recovery**         | Central operational signals and authoritative backups          | State and recovery can span devices, queues and services           |
| **Connectivity**                   | Shared server services plus limited native offline work        | Local work continues through extended disconnection                |

This balance combines a mature shared server with collaborative editing and
native local storage. It reflects our engineering priorities: central governance,
stable shared rules and useful desktop capabilities.

The [deployment overview](../../README.md#from-one-host-to-an-enterprise-cluster)
shows how the same application can grow from a single-host installation to
separate data services and multiple application nodes.

## Browser Web: a direct path into the shared workspace

Browser Web opens workspaces directly on the selected Myoxus server. Workspace
identity, access and authoritative product state stay with the installation;
durable local workspace storage is provided by the rich client.

It is a convenient choice for shared machines or environments where installing
a desktop package is undesirable. The operator maintains the served frontend;
users receive its current version when loading the application.

If connectivity is interrupted, reconnect and confirm synchronization before
closing important work or continuing on another device. Browser Web uses server
workspaces; durable local workspace storage belongs to the rich client.

The [handbook](./handbook/index.md) explains normal document and workspace use.
The Admin frontend provides desktop administration for the same installation.

## Rich clients: the shared workspace with desktop capabilities

“Rich client” currently refers primarily to the Electron desktop application.
It brings the workspace into an installed application with desktop windows and
tabs, application menus, native file dialogs and local SQLite storage. Additional
OS capabilities and package installation are described in the
[published release instructions](./downloads.md) for your platform.

For a server-backed workspace, the desktop app remains a client of the same
server as Browser Web. Local storage helps the document engine and desktop
workflows; it does not transfer ownership of database business rules,
permissions or publication to the device.

Installation and update instructions belong to the selected platform release:

- **Unsigned / ad-hoc Open Source packaging:** Regular Windows packages are
  unsigned (no paid Authenticode certificate) and regular macOS packages are
  ad-hoc signed (no paid Apple Developer ID or notarization). Always verify
  downloads against `GITHUB-SHA256SUMS` and follow the platform first-start
  approval steps in [downloads](./downloads.md) while keeping Gatekeeper and
  SmartScreen enabled.
- **Update routes by format:** Stable Linux `.deb`/`.rpm` and Windows NSIS
  packages support automatic digest-verified updates from public GitHub
  Releases. macOS uses the external checksum-pinned Homebrew Cask (or direct
  DMG/ZIP replacement) with no native in-app updater; Linux Flatpak and Windows
  portable ZIP builds are also externally managed/portable. Follow
  [macOS installation and updates](./downloads.md#macos-installation-and-updates),
  [Windows installation and updates](./downloads.md#windows-installation-and-updates),
  or [Linux installation and updates](./downloads.md#linux-installation-and-updates).
- **Non-blocking Server ↔ Desktop compatibility notice:** A Myoxus server
  advertises its protocol-compatibility floor (`minDesktopVersion` and
  `minWebSocketProtocolVersion`, currently `"0.41.5"`) independently of the
  server release number via `GET /info` and GraphQL
  `serverConfig.clientCompatibility`. If your installed Electron client is older
  than `minDesktopVersion`, the Desktop shell displays a calm, non-blocking
  upgrade banner while keeping your profiles, sessions, and local documents
  intact. Newer Desktop clients also remain backward compatible with older
  `0.42.x` servers that omit the `clientCompatibility` field.

## Server ↔ Desktop compatibility and support policy

| Client / surface                                                     | Server line                                         | Expected behavior                                                                                                                              |
| :------------------------------------------------------------------- | :-------------------------------------------------- | :--------------------------------------------------------------------------------------------------------------------------------------------- |
| **Browser Web & Admin**                                              | Matching server release                             | Deployed together with the server by the operator; users receive the served version on load.                                                   |
| **Electron Desktop (`>= minDesktopVersion`, currently `>= 0.41.5`)** | `0.42.x` or `1.x`                                   | Fully compatible without upgrade prompts.                                                                                                      |
| **Electron Desktop (`< minDesktopVersion`)**                         | `0.42.x` or `1.x`                                   | Shows a non-blocking upgrade banner without removing profiles, sessions, or local work; Socket.IO sync enforces `minWebSocketProtocolVersion`. |
| **Newer Electron Desktop**                                           | Older `0.42.x` server without `clientCompatibility` | Connects normally with no compatibility banner.                                                                                                |

- **Maintenance window:** Myoxus is an independent Open Source project with no
  commercial SLA. Security and bugfix updates target the current minor release
  line (the active `v1.x` minor line); older minor lines are not backported.
  See [SECURITY.md](../../SECURITY.md) and
  [Release support & compatibility](../ops/release/README.md#support-window-and-server--desktop-compatibility).
- **Upgrading from `0.42.x` to `1.0.0`:** Self-hosters upgrading existing
  `0.42.x` servers keep all workspaces, documents, databases, and assets intact
  via the append-only baseline-`1000` migration chain; see the operator cutover
  rules in
  [Upgrading from 0.42.x to 1.0.0](../ops/runbooks/database-and-migrations.md#upgrading-from-042x-to-100).

## One client model across deployment sizes

Web and rich clients connect to the same logical Myoxus installation whether it
runs on one self-hosted system, Linux VMs or several API containers in a private
cloud. In a multi-instance deployment, clients use the common public origin;
the load balancer routes to application nodes sharing PostgreSQL 18 (16+
supported), Valkey 9 (Redis 8+ compatible), and blob storage. Adding nodes
preserves the central templates and access model and does not change the
clients' offline boundaries.

See the [scalability overview and diagrams](../ops/deployment/scaling.md),
[Operations manual](../ops/README.md),
[Deployment guide](../ops/deployment/README.md) and
[Multi-instance operations](../ops/deployment/multi-instance.md).

## What “limited offline” actually means

The rich client supports two local document contexts:

| Context                                 | Offline use                                                                              | Connection to the server                                                   |
| --------------------------------------- | ---------------------------------------------------------------------------------------- | -------------------------------------------------------------------------- |
| **Native local workspace**              | Device-local documents use their own storage lifecycle                                   | Local work is separate from a server workspace                             |
| **Server workspace with local storage** | Documents and assets already present on the device can support limited disconnected work | Reconnection synchronizes pending changes with the authoritative workspace |

Live collaboration, server-backed databases, current permission checks, search,
HTML publishing, Typst PDF production and background integrations use their
corresponding server services. Check the documents and assets needed before
working disconnected, then reconnect and confirm synchronization afterward.

**Your own network can keep working without public internet.** Clients can use a
reachable Myoxus server on the local network; configured external integrations
follow their providers’ availability.

Back up local-only work and follow the [backup and portable-export guide](../ops/data/backup-and-restore.md)
for server recovery and interchange.

## Mobile: contributions welcome

Mobile clients are **not currently a development focus**. The current release
focus is Browser Web and Electron desktop.

We welcome help from contributors interested in mobile implementation, platform
integration, accessibility and documentation. Start with
[Contributing](../../CONTRIBUTING.md) and agree on a concrete scope that fits the
server-owned product model.
