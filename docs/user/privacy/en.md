<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Privacy & data control (English)

[Documentation](../../README.md) / [User guides](../README.md) / [Privacy overview](./README.md)

**Languages:** **English** · [Deutsch](./de.md) · [Français](./fr.md) · [Español](./es.md) · [Italiano](./it.md)

> [!IMPORTANT]
> **Zero data processing by the Myoxus project.**
> The Myoxus open-source project and the publishers of the official Myoxus
> plugins for **Google Antigravity** and **OpenAI Codex** do **not** operate a
> hosted cloud service, central relay, user directory, telemetry backend, or
> token broker. **We never receive, store, inspect, or process any personal
> data, credentials, workspaces, or documents** from your Myoxus installation or
> from your use of our plugins. Every Myoxus instance is operated independently
> by its own administrator, who is the sole data controller under the GDPR.

## 1. Scope of this notice

This notice explains how Myoxus and its official plugins handle data, and who
is responsible under the GDPR (Regulation (EU) 2016/679) for:

- the self-hosted **Myoxus** software (Rust server, Browser Web, Admin, and
  desktop clients, licensed under `AGPL-3.0-or-later`), and
- the official **Myoxus agent plugins** for **Google Antigravity** and **OpenAI
  Codex** (connecting over Model Context Protocol / Streamable HTTP with OAuth
  2.0).

Because Myoxus is self-hosted software rather than a central SaaS platform,
this notice **does not replace** the mandatory privacy notice of the operator
who runs your specific Myoxus server.

## 2. Roles and responsibilities under the GDPR

| Party                                    | GDPR role                                                | What data they handle                                                                                                                                                                                                 |
| ---------------------------------------- | -------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Myoxus project & plugin publishers**   | **Neither controller nor processor**                     | **None.** No central servers, no analytics sent to the project, no credential relay, no access to any self-hosted installation.                                                                                       |
| **Operator of your Myoxus instance**     | **Sole Data Controller** (Art. 4(7) GDPR)                | User accounts, authentication sessions, workspaces, documents, attachments, OAuth grants, server logs, optional instance-local telemetry (stored only on the operator's database, never sent to Myoxus), and backups. |
| **Your selected AI model / client host** | **Independent third party** (own privacy policy & terms) | Prompts and any Myoxus document content or metadata that you actively retrieve into an AI session via Antigravity, Codex, or another client.                                                                          |

### Why Myoxus is neither controller nor processor

Under Art. 4(7) and Art. 28 of Regulation (EU) 2016/679 (GDPR), a controller
determines the purposes and means of processing personal data, and a processor
processes personal data on a controller's behalf. The Myoxus project supplies
source code, container images, client binaries, and plugin packages that run
only on infrastructure controlled by the operator and the user's own device. No
operational traffic is routed to the Myoxus project, and the Myoxus project
conducts no profiling or automated decision-making (Art. 22 GDPR).

## 3. Data handling by official Myoxus plugins (Antigravity & Codex)

When you install and use the official Myoxus plugin in **Google Antigravity** or
**OpenAI Codex**, your client talks directly to your server:

- **Direct HTTPS transport:** Your local AI client connects directly to your
  configured self-hosted server (`https://<your-host>/mcp`) with TLS
  certificate verification enabled. No Myoxus-operated proxy, gateway, or
  central directory sits in between.
- **No bundled local server or hidden helper:** Neither plugin ships a local
  background server or external data-collection script.
- **Instance-local OAuth 2.0 authentication:** Sign-in and consent happen
  exclusively on your own Myoxus server using OAuth 2.0 with `S256` PKCE,
  RFC 8707 `resource` binding, and Client ID Metadata Documents (CIMD). The
  plugins never ask for passwords, session cookies, or manual API keys in chat.
- **Data minimization and least privilege (Art. 5(1)(c), Art. 25 GDPR):**
  - Default OAuth access is **read-only** (`read:workspaces`, `read:docs`).
  - Creating or editing documents (`write:docs`) requires your explicit consent.
  - Administrative scopes (user or organization management) are excluded from
    MCP OAuth.
  - Every MCP tool call enforces your live Myoxus workspace and document access
    controls on the server.
- **Where credentials are stored:**
  - **On your device:** Your host client (Antigravity or Codex) stores the
    resulting OAuth access/refresh tokens locally in its own credential store.
  - **On your Myoxus instance:** Your instance stores hashed single-use
    authorization codes (5-minute lifetime), hashed short-lived access tokens
    (1-hour lifetime), grant metadata (verified client label, granted scopes,
    and absolute 30-day grant expiry), and hashed rotating refresh tokens linked
    to your user account (`api_keys`). Raw secrets are never stored in plain
    text or written to application logs.
- **Transfer to your AI model provider & international transfers (Art. 44–49 GDPR):**
  Direct transport between your client and your Myoxus server means the Myoxus
  project never sees your content and never initiates a third-country data
  transfer. However, any document titles, excerpts, metadata, or full text that
  your AI client reads during a conversation are transmitted by that client to
  the AI model provider you selected (for example Google or OpenAI) under that
  provider's privacy policy, data-processing agreements, and international
  transfer safeguards. Verify that your organization approves your chosen AI
  provider before connecting sensitive workspaces.

## 4. Instant revocation and user control (Art. 7(3) GDPR)

You remain in control of every connected AI client at all times:

1. **Server-side disconnect (immediate effect):** Open
   `https://<your-host>/api/auth/mcp/oauth/connections` on your Myoxus instance
   and click **Disconnect** next to the client. Both access and refresh tokens
   are invalidated immediately (this page remains reachable even if your
   administrator later disables `mcp.oauth.enabled`).
2. **Client-side sign-out:** Use **Sign out** in Antigravity or
   `codex mcp logout myoxus` / `codex mcp remove myoxus` in Codex to remove
   locally cached tokens.
3. **Administrator kill switch:** Your instance administrator can disable
   `mcp.oauth.enabled` or `mcp.enabled` live in Myoxus Admin (**AI → MCP**)
   without restarting the server, immediately blocking all OAuth MCP calls.

## 5. Your rights under the GDPR

Under the GDPR (Regulation (EU) 2016/679), data subjects generally have the
following rights regarding their personal data:

- **Right of access** (Art. 15 GDPR)
- **Right to rectification** (Art. 16 GDPR)
- **Right to erasure** (Art. 17 GDPR)
- **Right to restriction of processing** (Art. 18 GDPR)
- **Right to data portability** (Art. 20 GDPR)
- **Right to object** (Art. 21 GDPR)
- **Right to withdraw consent at any time** without affecting the lawfulness of
  prior processing (Art. 7(3) GDPR)
- **Right to lodge a complaint with a supervisory authority** (Art. 77 GDPR)

**Who to contact:** Because the Myoxus project holds no user data and has no
technical access to self-hosted installations, please direct all data-subject
requests (access, export, correction, deletion, objection, or questions about
legal basis and retention) **directly to the operator of your Myoxus
instance**. For data processed within your AI chat service, contact your
selected AI client/model provider.

## 6. Accessing public documentation and releases on GitHub

When you browse this documentation, inspect source code, or download releases
hosted on GitHub (`https://github.com/superions/myoxus`), GitHub processes
standard web access metadata (such as IP address and request headers) as an
independent service under GitHub's own privacy statement. No Myoxus-operated
server is involved.

## 7. Technical documentation for instance operators

If you operate a Myoxus server and need to fulfill GDPR requests, configure
telemetry opt-out, manage retention, or review the complete server data map,
consult the [Privacy operations guide](../../ops/security/privacy.md).

---

_Note: This document explains how data flows in Myoxus and its official plugins
and who is responsible under the GDPR. It is not individual legal advice and
does not substitute for the instance-specific privacy notice required from each
Myoxus operator under Art. 13/14 GDPR._
