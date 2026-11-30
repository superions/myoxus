<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Myoxus Plugin for Google Antigravity

Connect Google Antigravity directly to your own self-hosted
[Myoxus](https://github.com/superions/myoxus) server over Streamable HTTP MCP
with OAuth 2.0 (`S256` PKCE + Client ID Metadata Document). No central relay,
shared credentials, or local helper process is used.

## Prerequisites on your Myoxus server

Before enabling this plugin, confirm on your self-hosted Myoxus instance:

1. Your server is reachable at a canonical HTTPS origin (`server.origin`), for
   example `https://myoxus.example.com`.
2. In Myoxus Admin (**AI → MCP**), both **MCP enabled** (`mcp.enabled`) and
   **MCP OAuth 2.0 enabled** (`mcp.oauth.enabled`) are turned on.
3. Your reverse proxy forwards `/.well-known/oauth-protected-resource/mcp`,
   `/.well-known/oauth-protected-resource`, and
   `/.well-known/oauth-authorization-server` alongside `/api/` and `/mcp`
   (already included in Myoxus's packaged Nginx configuration).

See the [Myoxus MCP integration guide](https://github.com/superions/myoxus/blob/main/docs/ops/integrations/mcp/README.md)
for full server setup details.

## Setup in Antigravity

1. Install the **Myoxus** plugin. Because it declares the required
   `MYOXUS_INSTANCE_URL` configuration variable, it starts disabled until you
   configure your server URL.
2. Enable the plugin and enter **`MYOXUS_INSTANCE_URL`**: the base HTTPS origin
   of your Myoxus server **without a trailing slash** (for example,
   `https://myoxus.example.com`).
3. When Antigravity connects to `${MYOXUS_INSTANCE_URL}/mcp`, complete sign-in
   and consent directly on your Myoxus instance in the browser.

## Permissions and write opt-in

- By default, Myoxus grants **read-only** access (`read:workspaces` and
  `read:docs`) so you can search and read documents safely.
- To allow creating or editing documents, check **Allow creating and editing
  documents (`write:docs`)** on your Myoxus consent screen before clicking
  **Allow**.
- Your normal Myoxus workspace and document permissions always remain enforced
  server-side.

## Disconnecting and revoking access

- **In Myoxus:** Open `<your-instance>/api/auth/mcp/oauth/connections` (available
  even if `mcp.oauth.enabled` is later disabled) and click **Disconnect** next
  to **Google Antigravity**. Access and refresh tokens are invalidated
  immediately.
- **In Antigravity:** Use the native **Sign out** control on the Myoxus MCP
  server to clear cached local tokens before re-authorizing (for example, when
  upgrading from read-only to `write:docs` or switching instances).

## Privacy and license

- Requests go directly between Antigravity and your configured Myoxus instance.
  Retrieved document content you use in chat is shared with your selected AI
  model provider according to your Antigravity settings. See the
  [Myoxus privacy documentation](https://github.com/superions/myoxus/blob/main/docs/ops/security/privacy.md).
- Licensed under [`AGPL-3.0-or-later`](./LICENSE)
  ([full text](https://github.com/superions/myoxus/blob/main/LICENSE)).
