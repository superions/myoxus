<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Account, security and integrations

[Documentation](../README.md) / [User guides](./README.md) · [Deutsch](./de/account-and-integrations.md)

Protect your account with two-factor authentication, Passkeys and session
management; tailor themes, language and notifications to your workflow; and
connect **Git Sync**, **CalDAV / Google Calendar**, the optional **AI
Assistant**, and **MCP AI clients**.

| Section                                                                                         | What it covers                                                                            |
| ----------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| [Account profile, 2FA, Passkeys and sessions](#account-profile-2fa-passkeys-and-sessions)       | TOTP authenticator + 10 recovery codes, WebAuthn Passkeys and active-session revocation   |
| [Appearance, language, editor and notifications](#appearance-language-editor-and-notifications) | Light/Dark/System sync, 16 city themes, EN/DE/FR/ES, hover preview and Inbox              |
| [Git Sync for workspace teams](#git-sync-for-workspace-teams)                                   | Bidirectional Markdown/Office/folder sync and server-guided conflict resolution           |
| [Calendar sync (CalDAV and Google Calendar)](#calendar-sync-caldav-and-google-calendar)         | Linking external calendars, 15-minute sync, reminders and writeback                       |
| [AI Assistant and Workspace Chat](#ai-assistant-and-workspace-chat)                             | Strict 4-gate opt-in, chat context, inline actions and provider transparency              |
| [MCP and AI agent access](#mcp-and-ai-agent-access)                                             | OAuth 2.0 and personal scoped API keys for Antigravity, Codex, Claude, Cursor and VS Code |
| [Accessibility and reading comfort](#accessibility-and-reading-comfort)                         | WCAG 2.1 AA, keyboard navigation, Focus mode and Reading view                             |

## Account profile, 2FA, Passkeys and sessions

Open your avatar at the bottom-left → **Account Settings → Account**:

- **Profile & credentials:** Update display name (up to 64 characters) and
  avatar (`gif`, `jpeg`, `png`, `svg`), verify or change email _(requires server
  SMTP)_, or change your password _(revokes all active sessions immediately)_.
- **Delete account (Danger Zone):** Permanently deletes your account, sessions,
  API keys and sole-owner workspaces (shared workspaces remain with surviving
  members). Requires typing your exact email address to confirm.

### Two-factor authentication (TOTP MFA)

Under **Account → Security**:

1. Click **Set up** to display a **client-locally generated QR code** (never
   sent to external QR services) plus a manual Base32 secret.
2. Scan with any standard TOTP authenticator app (6-digit, 30-second RFC 6238
   codes) and enter the current code to confirm.
3. Save your **10 single-use recovery codes** immediately (**Copy** or download
   `myoxus-recovery-codes.txt` — shown strictly once).

- **Managing MFA:** Regenerating recovery codes or disabling MFA requires
  verifying a current TOTP or recovery code. If your operator enforces MFA by
  policy, a **Required by policy** badge appears.
- **SSO & lockout:** SAML 2.0 and OIDC logins rely on your identity provider's
  MFA and do not double-prompt for local TOTP. If you lose both your
  authenticator and all recovery codes, ask your Myoxus operator to reset MFA.

### Passkeys (WebAuthn / FIDO2)

Under **Account → Security → Passkeys**, enter an optional device label and
click **Add passkey** to register Touch ID, Windows Hello or a hardware
security key. Registered Passkeys work for **passwordless sign-in** and as a
**second factor** during password login, display their last-used timestamp, and
can be renamed or removed individually.

### Active sessions self-service

The **Active sessions** table lists every active sign-in with **Device /
User-Agent** (marking **Current**), **IP address**, **Created at** and
**Expires at**. Click **Revoke** on any individual device or **Revoke other
sessions** to terminate all other sessions immediately — cookies invalidate and
live WebSockets disconnect across every server node right away.

## Appearance, language, editor and notifications

- **Color mode (`Settings → Appearance`):** Choose **System**, **Light** or
  **Dark**. Persists on the server and stays synchronized across Browser Web
  and Admin.
- **Personal workspace theme:** While inside your canonical **Personal
  workspace**, either inherit the server default or choose any of the **16
  built-in city themes** (`Stuttgart`, `Hamburg`, `Reykjavík`, `Zürich`,
  `Hannover`, `Bremen`, `Wien`, `Lyon`, `Berlin`, `Helsinki`, `Milano`,
  `Porto`, `Lisboa`, `Bordeaux`, `Habana`, `Sevilla`). Shared workspaces use
  the theme configured by administrators.
- **Language & Region (`Settings → Language & Region`):** Switch interface
  language between **English (`EN`)**, **Deutsch (`DE`)**, **Français (`FR`)**
  and **Español (`ES`)**, pick a default language for newly created documents,
  choose your IANA timezone, date format (`Automatic`, `DD.MM.YYYY`,
  `MM/DD/YYYY`, `YYYY-MM-DD`) and 12/24-hour clock.
- **Editor preferences (`Settings → Editor`):** Adjust reading text scale,
  default new-document mode (`Page`, `Edgeless`, `Ask me every time`),
  **Document hover preview** (`Always on hover`, `Hold Cmd/Ctrl`, or `Off`),
  optional personal **AI** switch, and Edgeless styling defaults.
- **Notifications & persistent Inbox:** Under **Settings → Notifications**,
  configure in-app alerts for newly created documents and _(when server SMTP is
  enabled)_ email notifications for **Mentions**, **Invitations** and
  **Comments**. Open the top-left bell icon → **Inbox** for a searchable,
  persistent feed filterable by **Unread / All** and **All**, **Comments**,
  **Document changes**, **Invites**, **Mentions**, and **Reminders**.

## Git Sync for workspace teams

Workspace administrators can connect a workspace to a Git repository under
**Workspace Settings → Integrations → Git Sync**:

- **Connection & triggers:** Configure HTTPS/SSH remote URL, branch (default
  `main`), content path (default `content/`), credentials (HTTPS Personal Access
  Token recommended, HTTPS password, or SSH key), direction (**Bidirectional**,
  **Push**, or **Pull**), and trigger (**Manual**, **Polling**, **Webhook**,
  **On new version**, or administrator-managed **Cron**).
- **What synchronizes:** Nested Organizer folder hierarchies, Markdown (`.md`)
  with YAML frontmatter (GFM tables, tasks, Mermaid fences, footnotes,
  links), Office documents (`.docx`/`.odt`, optionally `.pptx` or Attachment
  Pages), standalone files (as Attachment Pages with inline PDF viewer or raw
  file bindings), and referenced assets.
- **Conflict resolution:** Open **Conflicts** to inspect side-by-side snippets
  and choose from the server-authorized actions: **Keep Myoxus**, **Keep Git**,
  **Apply manual merge** _(Markdown text conflicts only, with `Copy Myoxus` and
  `Copy Git` helpers)_, or **Dismiss**.

See [Git Sync operations guide](../ops/integrations/git-sync.md) for webhook
and policy configuration.

## Calendar sync (CalDAV and Google Calendar)

Configure calendars under **Account Settings → Journal**:

1. Click **Link account** to connect **Google Calendar** (browser OAuth) or a
   **CalDAV** server using an administrator-configured provider preset
   (username + password/app-password over HTTPS).
2. Optional privacy opt-in: enable **Share free/busy times for meeting
   scheduling** per linked account if other members of your workspaces should
   see anonymized busy time windows from that linked account's synced calendars
   during meeting scheduling. Sharing is **off by default** and never exposes
   event titles, locations, descriptions, or attendee details.
3. Choose which external calendars appear in the current workspace and click
   **Save**.
4. External events sync automatically on the server polling interval (default
   **15 minutes**; external events are read-only in Myoxus).
5. Create native workspace events with multiple **In-App** or **Email
   reminders**, participants (all workspace members, selected members, or
   external email guests), location or meeting link, iCalendar invitations and
   color-coded tags. Optionally choose a **Writeback calendar** under
   **Workspace Calendar Defaults** to push native workspace events back to an
   external calendar safely (ETag conflicts fail cleanly instead of overwriting
   newer remote edits).

### Meeting Scheduling Assistant & automated protocols

Plan meetings together with prefilled meeting protocols directly from the
**Calendar / Agenda** right sidebar (**Schedule meeting**), **Workspace Home**
(**Today** card and **Quick actions** `+` menu), the **Command Palette**
(`Cmd+K` / `Ctrl+K` → **Schedule meeting…**), or the document editor via the
`/meeting` slash command:

1. **Schedule & availability:** Pick participants, duration, optional
   recurrence, and reminders while comparing live availability on the desktop
   timeline. Members with shared external calendars appear only as anonymized
   **Busy** blocks; 1-click free slot suggestions retime the meeting without
   conflicts.
2. **Protocol & confirmation:** Choose a meeting template, edit the default
   document title (`Protocol for <Name> <Date>`), and pick a target folder. For
   recurring series, choose automatic advance protocol creation (default **1
   week before each occurrence**, with in-app notifications when ready), one
   shared series protocol, or first occurrence only.
3. **Editing & bidirectional links:** Clicking any event in the **Agenda**
   sidebar, **Workspace Home**, or an embedded live event card opens the full
   event editor with participants, location, reminders, availability check,
   1-click **Open protocol** / **Create protocol from template…**, and
   recurring advance-protocol scheduling.

See [Calendar synchronization](../ops/integrations/calendar.md) for operator
provider setup.

## AI Assistant and Workspace Chat

AI features in Myoxus are strictly opt-in and appear **only when all 4 gates
are enabled**: (1) server AI enabled by operator, (2) workspace AI switch on,
(3) your account has `Workspace_Copilot` permission, and (4) your personal
**Settings → Editor → Enable AI** switch is enabled.

When active, you can use:

- **Workspace Chat** (right-sidebar **AI chat**, floating AI button or Chat
  view): Multi-turn conversations with document/workspace context chips, model
  selector, **Reasoning** toggle _(when supported by the model)_, and **Search
  workspace** toggle. Chat preferences explicitly disclose provider/tool-calling
  and semantic-search availability.
- **Inline Editor AI actions:**
  - _Review:_ Summarize, Explain, Find action items, Explain image, Generate
    caption.
  - _Edit:_ Improve writing, Fix grammar/spelling, Create headings, Make
    longer/shorter, **Translate** (11 languages), **Change tone**
    (Professional, Informal, Friendly, Critical, Humorous).
  - _Draft & Code:_ Continue writing, Write outline/article/post, Brainstorm,
    Mindmap, Create slides, Explain code, Check code error, and **Ask AI**.

See [AI configuration](../ops/integrations/ai.md) for self-hosted/local and
cloud provider setup.

## MCP and AI agent access

When your operator enables the native **Model Context Protocol (`/mcp`)**
endpoint (`https://<your-host>/mcp`), you can connect AI coding and knowledge
clients directly to Myoxus:

- **One-click OAuth 2.0 clients:** **Google Antigravity** (`myoxus` plugin),
  **OpenAI Codex**, **Claude Code** and **Claude Desktop** connect through
  standard browser OAuth 2.0 consent (requires HTTPS).
- **Personal Bearer API keys:** Open **Workspace Settings → Integrations → MCP
  Server** to create a personal API key (used by **Cursor**, **VS Code / GitHub
  Copilot** or any Streamable HTTP MCP client). Choose from **16 granular
  scopes** (defaulting to read-only `read:workspaces` and `read:docs`). The
  secret is displayed **once** — copy the configuration immediately or revoke
  and regenerate if lost.

> **Important security boundary:** An MCP API key belongs to **your user
> account**, not to a single workspace (a name such as `mcp:<workspace_id>` is
> a label only). Every MCP tool call enforces **both** the key's granted scopes
> **and** your live workspace and document permissions on the server.

See the [2-minute MCP setup guide](../ops/integrations/mcp/README.md) for exact
client snippets.

## Accessibility and reading comfort

- **WCAG 2.1 AA contrast & themes:** All 16 built-in themes and derived hover
  states meet ≥ 4.5:1 text contrast across Light and Dark modes.
- **Full keyboard support:** Modal focus return, Escape dismissal, ARIA
  landmarks and customizable keymaps (**Settings → Keyboard shortcuts**).
- **Distraction-free modes:** Combine **Reading mode** (`Cmd/Ctrl + Shift + E`)
  and **Focus mode** (`Cmd/Ctrl + Shift + \`) for calm, clutter-free reading
  and writing.

## Related guides

- First-time sign-in & workspace basics: [Getting started](./getting-started.md)
- Shortcuts & Reading view: [Writing, reading and organizing](./writing-and-organizing.md)
- Troubleshooting disabled AI, sessions or MCP: [FAQ and troubleshooting](./faq-and-troubleshooting.md)
