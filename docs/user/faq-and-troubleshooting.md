<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# FAQ and troubleshooting

[Documentation](../README.md) / [User guides](./README.md) · [Deutsch](./de/faq-and-troubleshooting.md)

Quick answers for everyday questions, sync and offline warnings, missing
documents, disabled controls, PDF and import diagnostics, and a safe checklist
for reporting bugs without leaking secrets.

| Section                                                                              | What it covers                                                          |
| ------------------------------------------------------------------------------------ | ----------------------------------------------------------------------- |
| [Browser Web vs. Electron Desktop](#browser-web-vs-electron-desktop)                 | Server-backed vs. local workspaces, offline limits and update banners   |
| [Connection, sync and session warnings](#connection-sync-and-session-warnings)       | Protecting pending offline edits, `Session expired` and asset errors    |
| [Why is my document missing?](#why-is-my-document-missing)                           | Six-point checklist (workspace, filters, permissions, Trash, indexing)  |
| [Why is an action disabled or greyed out?](#why-is-an-action-disabled-or-greyed-out) | Publish, Import, AI, Databases and Export mode requirements             |
| [PDF export and import errors](#pdf-export-and-import-errors)                        | Typst PDF error classes, blocked import previews and `cleanup_required` |
| [How to report a bug safely](#how-to-report-a-bug-safely)                            | Exact diagnostics to include and secrets to redact before sharing       |

## Browser Web vs. Electron Desktop

### Does Browser Web support local offline-only workspaces?

No. **Browser Web** is strictly server-backed and always works against your
Myoxus server (including server-delivered theme styles). If you need separate
local workspaces stored on your device or limited offline reading/editing of
synced server documents, install the **Electron desktop app** — see
[Web and rich clients](./web-and-rich-clients.md) and
[Downloads](./downloads.md).

### What works offline in the Electron desktop app?

Synced documents remain readable and editable locally while offline, and
changes sync back once reconnected. Features that require live server
execution — **real-time collaboration, server-backed Databases & Tasks, live
permission checks, full-text/semantic search, public HTML publishing, Typst PDF
export, Office/OKF/Workspace imports, and Git/Calendar/AI integrations** —
require an active server connection.

### Why did the Desktop app show an update banner or ask for a server URL?

- **Update banner:** Servers advertise a minimum recommended desktop version
  (`minDesktopVersion`). Older desktop builds display a calm, **non-blocking**
  banner without deleting your profiles, sessions or local data.
- **Empty server list on first launch:** Enter your server's exact `https://`
  origin directly (avoid redirect URLs). Switching release channels does not
  change or repair a server URL.

## Connection, sync and session warnings

| Status / Banner                             | What happened                                                  | What to do                                                                                                                                                      |
| ------------------------------------------- | -------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **`Offline`** / **`Pending offline edits`** | Network dropped while editing                                  | Keep the tab open; unsynced edits stay safely in browser IndexedDB. **Do not clear browser storage.** Wait until status returns to **`Synced`** before closing. |
| **`Reconnecting…`** / **`Sync paused`**     | Temporary network hiccup or server restart                     | Click **Reconnect** in the top banner or wait for automatic retry.                                                                                              |
| **`Session expired`**                       | Your login cookie expired or was revoked                       | Your open document remains mounted with pending edits preserved. Click **Sign in** in the banner to re-authenticate and auto-sync.                              |
| **Deferred UI asset / panel load error**    | Incomplete frontend rollout or proxy serving HTML for a script | Click **Retry** on the panel or reload once your operator finishes deployment — do **not** wipe browser storage.                                                |

> **Best practice:** Avoid keeping multiple tabs open on the same document when
> restoring versions, running imports or editing heavily during flaky network
> conditions.

## Why is my document missing?

Check these six causes in order before assuming data loss:

1. **Active workspace:** Verify the workspace switcher at the top-left (Personal
   vs. Shared workspaces are strictly isolated).
2. **Active filters or folder scope:** Open **All content** and clear active
   filters (Tags, Status, Document type, Review due date).
3. **Permissions:** The document's default role may be **No access**, or an
   External member only sees explicitly shared items.
4. **Trash:** Check **Trash** in the left sidebar — soft-deleted documents can
   be restored with one click.
5. **Search indexing delay:** Full-text and semantic indexing run
   asynchronously right after creation or import; open the document via **All
   content** or **Folders** while indexing finishes.
6. **Stale metadata chips:** Document metadata cache lives in tab memory —
   refresh the browser tab to pull fresh server state.

## Why is an action disabled or greyed out?

- **Publish (`Publish as page` / `Publish as edgeless`):** Requires **all** of:
  (1) `Doc_Publish` permission on the document, (2) server public publishing
  enabled, (3) Workspace **Enable workspace page sharing** AND **Public
  workspace** enabled, (4) document **Classification** is **not `Restricted`**,
  and (5) newly created document has finished initial server sync (`Synced`).
- **Import (Word/Office, PowerPoint, Excel, OKF bundle):** Disabled in offline
  or local Electron workspaces, or when missing `Workspace_CreateDoc` (and
  `Workspace_Properties_Update` for OKF folder placement). Macro-enabled
  `.docm`/`.dotm` uploads fail closed unless explicitly added to the server's
  MIME allowlist. Encrypted `.pptx`/`.xlsx`, `.xlsm` macros, legacy
  `.xls`/`.xlsb` and files above size limits (100 MiB Office/PPTX, 32 MiB XLSX,
  64 MiB single-DB Notion) are rejected.
- **Text documents (WordCraft Studio) unavailable or read-only:** Native Text
  documents require a server-backed workspace (Print Preview and downloads
  require an active server connection). If an opened Text document displays a
  protection banner (read-only, write-protected, forms, comments-only,
  formatting-only or digitally signed), click **Unlock** (when permitted, with
  password prompt if password-protected) or **Edit copy** to create an editable
  derivative.
- **AI / Workspace Chat missing or `Access denied`:** Any of the 4 required
  gates is off (server AI, workspace AI switch, `Workspace_Copilot` permission,
  or personal **Settings → Editor → Enable AI**).
- **Databases / Tasks unavailable:** Server-backed only (requires online
  connection in a server workspace and database permissions).
- **Specific Export format greyed out:**
  - **Word (`.docx`), ODT (`.odt`), PNG, Print:** Available in **Page mode**
    only (`.docx`/`.odt` require online server connection).
  - **PowerPoint (`.pptx`):** Available in **Edgeless mode** only and requires
    **at least one slide Frame** on the canvas (online server connection).
  - **Typst PDF / Text document PDF & batch export:** Workspace has no assigned
    PDF template, a required **Document Info** metadata field is missing and
    blocks PDF export, or a selected Text document contains external mail-merge
    links (batch **Export selection** fails closed with `HTTP 409` until you
    export that document individually and confirm discarding the links).

## PDF export and import errors

### Typst PDF export error classes

Click **Copy details** inside the PDF error notice to capture sanitized job
diagnostics. Common error classes:

| Error class                                          | Cause & recommended fix                                                                                                                           |
| ---------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------- |
| **`Forbidden`**                                      | Missing read permission or selected template not assigned to the workspace                                                                        |
| **`Throttled`**                                      | Workspace reached its concurrent active PDF job limit (default 3 active jobs) — wait for running exports to finish and retry                      |
| **`TooLarge`**                                       | Exceeded max input blocks (default 10,000) or page limit — split the document                                                                     |
| **`Timeout` / `RenderError`**                        | Malformed or unsupported LaTeX math (max 8 KiB/formula, 64 nesting levels, no custom macros/packages — error cites the formula) or template error |
| **`DecodeError`**                                    | Unsupported block structure or nested/cyclic footnote references                                                                                  |
| **`AssetError`**                                     | Missing or unreadable embedded image/blob                                                                                                         |
| **`PdfaValidationFailed` / `PdfuaValidationFailed`** | Output failed external veraPDF archival check — try **PDF 1.7 (Tagged)** if PDF/A is not required, or contact your operator                       |

### Blocked imports & `cleanup_required`

- **Workspace Import blocked in Preview:** Expand the blocking diagnostics
  (such as malformed YAML, case-colliding paths, broken/nested footnotes,
  disallowed MIME/SVG or archive depth > 1), fix the source archive, and
  re-upload. Blocking findings cannot be bypassed.
- **`cleanup_required` state:** Cleanup after a failed/cancelled workspace
  import did not finish automatically. Record the **Import ID** shown in the
  dialog and send it to your operator.
- **Conversion reports:** Always inspect **`conversion-warnings.json`** (batch
  Export selection), **`myoxus-export-report.json`** (Obsidian vault export),
  and collapsible **Conversion details** notices (Office/PPTX).

## How to report a bug safely

Contact your **instance operator** first for sign-in, invitations, permissions,
backups and server uptime. When filing a product bug report:

| Always include                                                                                                                                       | Always redact (NEVER share)                                                                                       |
| ---------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------- |
| Myoxus server version & client type/version (Browser + OS, or Electron version & package format)                                                     | Session cookies and `myoxus_csrf_token` headers                                                                   |
| Timestamp (with timezone) and exact reproduction steps                                                                                               | Personal MCP API keys (`myoxus_*`), OAuth/Bearer `Authorization` headers and client `.json` files with secrets    |
| Non-sensitive route path, workspace ID, PDF `jobId` + `errorClass` (**Copy details**), Workspace Import ID, or diagnostic codes (`MIX_*`, `E*`/`W*`) | Account passwords, Office unlock passwords, TOTP secrets, MFA recovery codes, password-reset or signed RSVP links |
| HTTP status code and failed URL path from browser DevTools                                                                                           | Git Sync PATs/SSH keys, CalDAV app passwords, AI provider API keys and private document/database content          |

## Related guides

- Getting started & clients: [Getting started](./getting-started.md) · [Web and rich clients](./web-and-rich-clients.md)
- Importing & migration checklists: [Migrating and importing](./migrating-and-importing.md)
- Publishing, history & Typst PDF: [Collaboration, sharing and publishing](./collaboration-and-publishing.md)
- Security, sessions & MCP: [Account, security and integrations](./account-and-integrations.md)
