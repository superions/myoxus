<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Getting started with Myoxus

[Documentation](../README.md) / [User guides](./README.md) · [Deutsch](./de/getting-started.md)

Get productive in your first 15 minutes with Myoxus. This guide walks through
signing in, choosing or creating a workspace, exploring a prebuilt showcase
with **Explore Myoxus**, navigating the interface, and personalizing your
appearance and language.

| Section                                                                     | What it covers                                                                             |
| --------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| [Sign in to your Myoxus server](#sign-in-to-your-myoxus-server)             | Password, Magic Link, Passkeys, 2FA, OIDC/OAuth and SAML 2.0 sign-in                       |
| [Personal and shared workspaces](#personal-and-shared-workspaces)           | How workspaces isolate content and how starter templates work (`Explore Myoxus`)           |
| [Navigate the interface](#navigate-the-interface)                           | Left sidebar, workspace views, single-open accordion sections and right-sidebar panels     |
| [Create your first content](#create-your-first-content)                     | Creating pages, text documents, spreadsheets, presentations, diagrams, databases and tasks |
| [Search and switch fast](#search-and-switch-fast)                           | Quick Search (`Cmd/Ctrl + K`), Command Palette and Favorites                               |
| [Personalize appearance and language](#personalize-appearance-and-language) | Light/Dark/System mode, personal workspace theme and interface language                    |

## Sign in to your Myoxus server

Open the Myoxus address provided by your organization (or your self-hosted
URL). Your operator configures which authentication methods are active:

| Method                      | How it works                                                                                                                                                                                   |
| --------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Email & Password**        | Enter your email address, then your password. If your account has two-factor authentication enabled, enter a 6-digit authenticator code, a recovery code, or verify with a registered Passkey. |
| **Magic Link / Email Code** | Available when your account has no password or when you choose **Sign in with magic link** (requires server email delivery). Enter the 6-digit code or open the link from your inbox.          |
| **Passkeys (WebAuthn)**     | Choose **Sign in with Passkey** for passwordless biometric or hardware-key login (also usable as a second factor during MFA).                                                                  |
| **OIDC / OAuth SSO**        | Choose **Continue with Google**, **GitHub**, **Apple**, or your organization's OpenID Connect provider (such as Authentik or Keycloak).                                                        |
| **SAML 2.0 SSO**            | Choose your organization's SAML button (labeled by your operator or **SAML SSO**) to sign in through your identity provider.                                                                   |

> **Browser Web vs. Desktop App:** Browser Web always connects directly to your
> Myoxus server and does not create local offline-only workspaces. If you use
> the Electron desktop app, you can connect to one or more servers and
> optionally keep separate local workspaces on your device. See
> [Web and rich clients](./web-and-rich-clients.md).

## Personal and shared workspaces

Every account receives a private **Personal workspace** automatically. Alongside
it, you can join or create **Shared workspaces** for teams, departments,
projects or topics. Documents, folders, tags, collections and databases belong
to their workspace — switching workspaces in the top-left **Workspace switcher**
shows that workspace's content.

### Create a workspace and try `Explore Myoxus`

Open the workspace name at the top of the left sidebar and choose **New
Workspace** (when allowed by your operator). Under **Starter content**, choose
how to begin:

| Starter option                  | Best for                            | What it provisions                                                                                                                                                                                                                                                                    |
| ------------------------------- | ----------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Empty workspace** _(default)_ | Clean start with zero clutter       | Workspace root and built-in **Workspace Tasks** container ready for tasks                                                                                                                                                                                                             |
| **Explore Myoxus**              | Seeing Myoxus in action immediately | Interactive **Product Launch Tracker** database (Table, Kanban, Calendar, Gantt) with 6 sample items, **Welcome & Capabilities Guide**, **Visual Diagrams** (Mermaid Studio + BPMN 2.0), and a **Quarterly Review** ready for Typst PDF/A-2u export — each toggleable before creation |
| **Personal Knowledge**          | Individual notes and research       | Knowledge home, research note and optional **Research Index** database                                                                                                                                                                                                                |
| **Team Wiki**                   | Shared team documentation           | Team Wiki home, procedure template and decision record template                                                                                                                                                                                                                       |

You can also launch **Explore Myoxus** directly from **Workspace Home** at any
time without leaving your current workspace.

## Navigate the interface

```mermaid
flowchart LR
  Left["Left Sidebar\nWorkspace switcher, New doc,\nHome, All content, Views,\nFavorites, Library, Folders, Tags"]
  Center["Main Workbench\nActive document, overview,\ndatabase, tasks, diagram\nor workbook"]
  Right["Right Context Rail\nStructure, Links, Tags,\nLocal graph, Info, History,\nPDF exports, Comments, AI chat"]
  Left --> Center --> Right
```

### Left sidebar

1. **Top utility bar:** Brand mark, **Quick search** magnifying glass,
   **Notifications** bell (opens your feed and links to the persistent **Inbox**),
   and the sidebar collapse toggle (`Cmd/Ctrl + /`).
2. **Pinned creation & overview:**
   - **Workspace switcher:** Lists personal workspaces first, then shared
     workspaces alphabetically, plus **New Workspace**, **Import Workspace**,
     **Invite members** and **Workspace settings**.
   - **New doc** menu button: Click **New doc** to create a **Page**,
     **Text document**, **Spreadsheet**, **Presentation**, **Diagram**,
     **Edgeless** canvas or choose a **Template**.
   - **Home:** Personalized workspace entry point with recent items, tasks and
     notifications.
   - **All content:** Unified explorer across all workspace documents with
     **List**, **Grid**, **Masonry** and **Document Graph** views.
3. **Workspace views:** **Journals**, **Databases**, **Tasks** and **Diagrams**.
4. **Collapsible sections (single-open accordion):** Opening one section
   automatically collapses the others so the sidebar stays focused:
   - **Favorites** _(shown once you star an item)_
   - **Library** (**Collections**, **Tags**, **Templates** and saved filters)
   - **Folders** _(open by default; supports manual drag-and-drop ordering)_
   - **Tag explorer** _(shown once tags exist; nests `/`-separated tags)_
5. **Footer:** **Trash** (also a drag-and-drop target) and your **Account**
   menu (Account Settings, Download Desktop App, Admin Console for admins, and
   Sign Out).

### Right context rail

Click the framed panel icons or open **Document actions → Tools** to toggle
contextual right-sidebar panels. Available panels adapt to what is open:

- **Documents:** **Structure** (outline), **Links & references**, **Tags**,
  **Local graph**, **Information**, **Journal** & **Agenda**, **Version
  history** (or daily **Activity** on journals), **PDF exports**, **Comments**,
  **AI chat** _(when enabled by your operator)_, **Analytics** and **Active
  people**.
- **Text documents (WordCraft Studio):** **Structure** (live outline),
  **Tags**, **Information**, **Styles**, **Find & Replace**, **Comments** and
  **Reviewing** (Track Changes).
- **Edgeless & Presentations:** **Frames** (slide thumbnails, ordering, speaker
  notes and transitions) replaces **Structure**.
- **Workbooks:** **Tags** and **Information**.
- **Databases:** Shared database panel for properties, filters, sorting,
  grouping, views, fields, row templates, automations and activity.

> **Tip:** Clicking the arrow beside a panel heading collapses it; clicking `×`
> closes the panel from the rail without deleting any content.

## Create your first content

| What you want to create                  | Fastest path                                                                           |
| ---------------------------------------- | -------------------------------------------------------------------------------------- |
| Flowing document (**Page**)              | Click **New doc** in the left sidebar → **Page**                                       |
| Native **Text document** (`.docx`)       | Click **New doc** in the left sidebar → **Text document** _(server-backed workspaces)_ |
| Freeform visual board (**Edgeless**)     | Click **New doc** → **Edgeless**, or press `Alt/Option + S` inside a page              |
| **Spreadsheet** (Workbook)               | Click **New doc** → **Spreadsheet** _(server-backed workspaces)_                       |
| **Presentation** slide deck              | Click **New doc** → **Presentation**                                                   |
| **Diagram** (Mermaid Studio or BPMN 2.0) | Open **Diagrams** in the left sidebar or **New doc** → **Diagram**                     |
| **Database** or **Project**              | Open **Databases** → **New database** (or **New project**)                             |
| **Task**                                 | Open **Tasks** → **New task**, or type `/new task` inside any page                     |

## Search and switch fast

- **Quick Search (`Cmd/Ctrl + K`):** Jump to any document, folder, tag,
  database or recent item by title or content. (Under the **Obsidian-compatible**
  keymap preset, Quick Search is `Cmd/Ctrl + O`.)
- **Command Palette (`Cmd/Ctrl + Shift + P`):** Run navigation, layout, export
  and editor commands directly from the keyboard (prefix `>` in Quick Search;
  `Cmd/Ctrl + P` in the Obsidian-compatible preset).
- **Full-text search results (`Cmd/Ctrl + Shift + F`):** Open the dedicated
  search results view to filter across the workspace.
- **Favorites:** Click the star icon in any document header to pin it to
  **Favorites** in the left sidebar.

## Personalize appearance and language

Open your avatar at the bottom-left → **Account Settings**:

- **Appearance → Color mode:** Switch between **System**, **Light** and
  **Dark**. Your preference persists on the server and stays synchronized
  between Browser Web and Admin.
- **Appearance → Personal workspace theme:** While in your canonical **Personal
  workspace**, keep the server default or choose any of the 16 built-in city
  themes (shared workspaces use the theme assigned by your administrator).
- **Language & Region:** Switch the interface between **English**, **Deutsch**,
  **Français** and **Español**, and choose your timezone, date format and
  12/24-hour clock.
- **Keyboard shortcuts:** Switch between **Myoxus default** and
  **Obsidian-compatible** presets or customize individual shortcuts.

## Related guides

- Next step: [Writing, reading and organizing](./writing-and-organizing.md)
- Structured data & projects: [Databases, projects and tasks](./databases-and-tasks.md)
- Importing existing knowledge: [Migrating and importing](./migrating-and-importing.md)
- Security & integrations: [Account, security and integrations](./account-and-integrations.md)
