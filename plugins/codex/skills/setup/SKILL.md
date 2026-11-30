---
name: setup
description: >-
  Connect, inspect, upgrade scopes for, disconnect, or switch the user's
  self-hosted Myoxus MCP server in Codex desktop using native Codex CLI OAuth
  (CIMD, S256 PKCE, and loopback callback) without touching unrelated settings.
---

<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Connect Codex Desktop to a Self-Hosted Myoxus Instance

Use this skill during onboarding or whenever the user wants to connect Codex
desktop to their self-hosted Myoxus server, upgrade from read-only to
`write:docs`, disconnect, or switch to a different Myoxus instance.

This workflow runs strictly on the user's local desktop machine and connects
directly to their chosen Myoxus HTTPS origin. Never contact a central relay,
never disable TLS verification, and never ask the user to paste passwords,
cookies, or API keys into chat.

## 1. Confirm prerequisites and inspect safe `myoxus` status

1. Verify that the Codex CLI is available on the user's machine:
   - Run `command -v codex`.
   - If `codex` is not installed or not on `PATH`, stop and guide the user to
     install or add Codex CLI to `PATH` before retrying. Do not install tools
     automatically or bundle wrapper scripts.
2. Inspect **only** the safe status of the named `myoxus` MCP entry:
   - Run `codex mcp get myoxus` (or `codex mcp list` if `myoxus` is not found)
     to observe only the configured endpoint URL and high-level auth mode.
   - **Never** read, print, or copy raw `~/.codex/config.toml`, raw HTTP
     headers, bearer environment variables, or OAuth token cache files.
   - Never inspect or modify unrelated MCP servers, project trust, sandbox
     settings, or global approval policies.
3. Handle any existing `myoxus` entry safely before changing anything:
   - If `myoxus` already points to a different origin, uses a manual bearer
     token (`bearer_token_env_var` / custom `Authorization` header), or uses a
     conflicting transport, **preserve the existing entry** and ask the user to
     explicitly confirm replacing it.
   - Existing bearer-token configuration must never silently override OAuth.
     Only after explicit confirmation, run `codex mcp logout myoxus` (if OAuth
     was active) and `codex mcp remove myoxus` before adding the clean OAuth
     endpoint.

## 2. Collect and validate the Myoxus HTTPS origin

1. Ask the user for their Myoxus server origin (for example,
   `https://myoxus.example.com`). Never guess hostnames or reuse a URL from an
   unrelated earlier chat without confirming it.
2. Normalize and validate the supplied URL strictly:
   - Require the `https://` scheme (reachable private/LAN/internal HTTPS
     origins are valid). Reject plain `http://` remote origins.
   - Reject any URL containing embedded credentials (`user:pass@`), a query
     string (`?...`), a fragment (`#...`), or an arbitrary path suffix (such as
     `/workspace/...` or `/adminfrontend`).
   - Strip at most a trailing `/` (or a trailing `/mcp` / `/mcp/` if the user
     pasted the MCP URL directly) and form the canonical Streamable HTTP
     endpoint: `https://<host>[:<port>]/mcp`.
3. Optionally verify local reachability and OAuth discovery directly from the
   user's machine (never through an external probe service, and always with
   strict TLS verification):
   - Probe `<origin>/.well-known/oauth-protected-resource/mcp` and
     `<origin>/.well-known/oauth-authorization-server` locally (for example,
     `curl -fsS <origin>/.well-known/oauth-protected-resource/mcp`).
   - Confirm that the server responds with JSON advertising `<origin>/mcp` and
     `"client_id_metadata_document_supported": true`.

## 3. Configure the `myoxus` MCP connection and OAuth scopes

1. Add the direct Streamable HTTP server using the native Codex CLI command:
   ```bash
   codex mcp add myoxus --url https://<host>[:<port>]/mcp
   ```
   - Do **not** pass `--bearer-token-env-var`, `--oauth-client-id`, or
     `--oauth-client-secret`; retain Codex's native CIMD, `S256` PKCE, and
     RFC 8252 loopback callback handling.
   - If `codex mcp add` automatically starts and completes OAuth browser login,
     do **not** immediately run `codex mcp login` a second time.
2. Run `codex mcp login` **only** when authentication has not completed yet or
   when the user explicitly requests a scope change:
   - **Default read-only access** (recommended default):
     ```bash
     codex mcp login myoxus --scopes read:workspaces,read:docs,offline_access
     ```
   - **Explicit write opt-in** (only when the user explicitly asks to create or
     edit documents in Myoxus):
     ```bash
     codex mcp login myoxus --scopes read:workspaces,read:docs,write:docs,offline_access
     ```
   - Remind the user to sign in on their own Myoxus server page in the browser,
     verify the displayed instance origin and client name, and approve consent.
3. Verify safe status with `codex mcp get myoxus` without printing secrets. If
   tools or newly granted write permissions do not appear immediately in the
   current thread, instruct the user to start a **new chat** or reload Codex so
   it refreshes the MCP tool catalog.

## 4. Disconnect, upgrade scopes, or switch instances

- **Revoke on the Myoxus server:** Direct the user to
  `<origin>/api/auth/mcp/oauth/connections` (available even when
  `mcp.oauth.enabled` is later disabled) and click **Disconnect** next to
  Codex.
- **Clear local Codex credentials:** Run `codex mcp logout myoxus`.
- **Switch to another Myoxus instance:** After explicit user confirmation, run
  `codex mcp logout myoxus`, then `codex mcp remove myoxus`, then add and
  authenticate the new canonical `https://<new-host>[:<port>]/mcp` endpoint so
  credentials from the previous instance are never sent to the replacement
  origin.

## 5. Recovery for common failures

Never claim success if any command fails, and never delete unrelated settings
during recovery:

- **Missing `codex` CLI:** Inform the user that Codex CLI must be installed and
  reachable on `PATH` for local desktop setup.
- **Unreachable origin / DNS / timeout:** Confirm the hostname, port, VPN or
  LAN connectivity from the local machine, and retry once reachable.
- **Invalid or untrusted TLS certificate:** Do not bypass TLS verification.
  Instruct the user to fix the server certificate or install their internal CA
  in the operating system trust store before retrying.
- **HTTP `404` on `/mcp` or `/.well-known/oauth-protected-resource/mcp`:**
  Explain that the Myoxus server administrator must enable both **MCP**
  (`mcp.enabled`) and **MCP OAuth 2.0** (`mcp.oauth.enabled`) under Admin
  (**AI → MCP**) and ensure their reverse proxy forwards
  `/.well-known/oauth-protected-resource/mcp`,
  `/.well-known/oauth-protected-resource`, and
  `/.well-known/oauth-authorization-server` to the Myoxus API.
- **Denied or cancelled browser consent:** Report clearly that no connection
  was established and offer to retry `codex mcp login myoxus --scopes ...` when
  ready.
- **Stale tool catalog after setup or write upgrade:** Instruct the user to
  start a fresh chat or reload Codex desktop so updated MCP tools and scopes
  take effect.
