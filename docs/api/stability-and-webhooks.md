<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# API, MCP & Webhook Stability and Deprecation Contract

[Documentation](../README.md) / [API](./README.md)

This document defines the canonical **v1.x** compatibility, deprecation, and
webhook wire contracts for the Myoxus server across GraphQL (`/graphql`),
Model Context Protocol (`/mcp`), outbound Workspace Automation webhooks, and
inbound Git Sync webhooks.

<details>
<summary>On this page</summary>

- [Versioning and Deprecation Policy](#versioning-and-deprecation-policy)
- [GraphQL API Stability Contract](#graphql-api-stability-contract)
- [MCP Server (`/mcp`) Stability Contract](#mcp-server-mcp-stability-contract)
- [Outbound Workspace Automation Webhooks](#outbound-workspace-automation-webhooks)
- [Inbound Git Sync Webhooks](#inbound-git-sync-webhooks)
- [Signature Verification Example](#signature-verification-example)

</details>

## Versioning and Deprecation Policy

Myoxus follows **Semantic Versioning (`MAJOR.MINOR.PATCH`)** for its v1.x public
API, MCP, and webhook contracts once v1.0 is released (and enforces these same
non-breaking rules against committed v1 baselines during pre-1.0 hardening):

- **Patch releases (`1.x.y`):** Bug fixes, security patches, and performance
  improvements with zero breaking wire changes.
- **Minor releases (`1.x.0`):** Backward-compatible additive changes only.
- **Major releases (`2.0.0`):** May remove previously deprecated fields, tools,
  or protocol revisions after a published deprecation window.

**Minimum deprecation window:** Any public GraphQL field, argument, enum value,
MCP tool, or webhook envelope field scheduled for removal must first be marked
deprecated (`@deprecated(reason: "...")` in GraphQL, or documented in release
notes and contract inventory for MCP/webhooks) for **at least one full minor
release cycle and at least 90 calendar days** before removal in a subsequent
major release. Urgent security fixes that close a vulnerability are documented
prominently in release notes with explicit migration instructions.

## GraphQL API Stability Contract

The compiled Rust server schema (`POST /graphql`, published in
[`docs/api/server/schema.graphql`](./server/schema.graphql)) is the single
source of truth for GraphQL operations, including the `admin { ... }` sub-root.

### Permitted additive changes in `v1.x`

Clients consuming Myoxus GraphQL must tolerate the following backward-compatible
additions in minor and patch releases:

- Adding new object, interface, union, enum, scalar, or input object types.
- Adding new fields to existing output types or interfaces.
- Adding new values to existing enums (clients should include a safe default
  branch when switching on enum values).
- Adding new optional arguments (nullable or with a default value) to existing
  fields.
- Adding new optional input fields (nullable or with a default value) to
  existing input object types.
- Narrowing an output field from nullable to non-null (`T` → `T!`) or widening
  an argument / input field from non-null to nullable (`T!` → `T`).
- Marking fields, arguments, input fields, or enum values `@deprecated`.

### Forbidden breaking changes in `v1.x`

Automated CI verification blocks the following breaking changes against the
committed v1 structural baseline:

- Removing a public type, output field, input field, argument, or enum value.
- Changing the named or list type of an existing field, argument, or input field.
- **Widening output field nullability (`T!` → `T`)**, which breaks clients
  assuming a guaranteed value.
- **Narrowing argument or input-field nullability (`T` → `T!`)** or adding a
  **new required non-null input field without a default value**, which breaks
  existing callers.

### Public contract vs. internal diagnostic fields

- **Public contract scope:** All non-introspection GraphQL types and operations
  exposed by `ApiQueryRoot`, `ApiMutationRoot`, and `AdminRoot` belong to the
  public contract unless explicitly classified as internal diagnostics.
- **Internal diagnostic scope:** Fields and types explicitly marked as
  point-in-time operational diagnostics (for example internal debug/runtime
  probes or historical compatibility stubs documented in
  [Server API](./server/README.md)) and built-in GraphQL introspection types
  (`__*`) are excluded from strict consumer payload stability guarantees.
- **Authorization and runtime validation:** Schema presence does not imply
  caller authorization or an enabled server feature; the Rust server enforces
  authentication, RBAC, workspace ACLs, and feature flags on every call.

## MCP Server (`/mcp`) Stability Contract

The server-hosted Streamable HTTP MCP endpoint (`/mcp`) follows a strict
machine-readable contract backed by `TOOL_REGISTRY` and documented in the
[MCP integration guide](../ops/integrations/mcp/README.md).

### Supported MCP protocol revisions

`/mcp` negotiates and verifies the following protocol revisions:

- `2024-11-05`
- `2025-06-18`
- `2025-11-25`

If a client proposes an unknown protocol revision, the server negotiates down
to the newest verified revision (`2025-11-25`).

### Tool, schema, and idempotency guarantees

- **Tool names:** Existing tool names in `TOOL_REGISTRY` are stable across
  `v1.x` and are never removed or renamed without a major-version deprecation
  cycle.
- **Input schemas:** Required input parameters on existing tools are never
  added and existing input parameter types are never narrowed in `v1.x`. New
  optional input parameters may be added in minor releases.
- **Output schemas (`structuredContent`):** Every tool declares its concrete
  JSON output schema and returns authoritative JSON in `structuredContent`
  alongside text content. Existing top-level properties in `outputSchema` are
  never removed in `v1.x`; additive properties may be introduced in minor
  releases.
- **Idempotency:** Write tools declaring `idempotentHint: true` require
  `idempotency_key` and guarantee replay safety scoped to `(API key, tool name,
canonical payload hash)`. Replaying the same key with a different payload
  returns `MIX_MCP_IDEMPOTENCY_CONFLICT` (JSON-RPC `-32010`); an in-flight
  duplicate returns retryable `MIX_MCP_IDEMPOTENCY_IN_PROGRESS`.
- **Pagination:** Opaque `nextCursor` values must be passed back unmodified.

### Canonical OAuth 2.0 & API-Key Scopes (16)

Myoxus defines exactly **16 canonical MCP scopes** (legacy `admin` is not a
wildcard or valid self-service scope). Existing tools never silently expand
their required scopes to lock out existing tokens in `v1.x`:

| Category       | Read scope            | Write scope          |
| -------------- | --------------------- | -------------------- |
| Workspaces     | `read:workspaces`     | `write:workspaces`   |
| Documents      | `read:docs`           | `write:docs`         |
| Databases      | `read:databases`      | `write:databases`    |
| Document Graph | `read:document_graph` | —                    |
| Templates      | `read:templates`      | —                    |
| Automations    | `read:automations`    | `write:automations`  |
| Calendar       | `read:calendar`       | `write:calendar`     |
| Organization   | `read:organization`   | `write:organization` |
| Users (Admin)  | `read:users`          | `write:users`        |

API keys and OAuth tokens are always bound to a user account (`user_id`), and
every tool call enforces **both** the token's granted scopes and the user's
current server/workspace/document ACLs.

## Outbound Workspace Automation Webhooks

Workspace Automation webhook actions deliver JSON HTTP `POST` requests directly
from the Myoxus server to operator- or workspace-configured HTTPS endpoints.

### JSON envelope (`WorkspaceAutomationWebhookPayload`)

Every outbound delivery sends a UTF-8 JSON object (`Content-Type: application/json`)
with camelCase keys prepared deterministically before dispatch admission:

```json
{
  "workspaceId": "00000000-0000-0000-0000-000000000000",
  "automationId": "00000000-0000-0000-0000-000000000001",
  "runId": "00000000-0000-0000-0000-000000000002",
  "actionId": "00000000-0000-0000-0000-000000000003",
  "triggerType": "database_row_created",
  "event": {}
}
```

| Field          | Type   | Guarantee                                                                  |
| -------------- | ------ | -------------------------------------------------------------------------- |
| `workspaceId`  | string | UUID of the owning workspace                                               |
| `automationId` | string | UUID of the Workspace Automation definition                                |
| `runId`        | string | UUID of the durable automation run                                         |
| `actionId`     | string | UUID of the concrete webhook action instance (matches `x-myoxus-delivery`) |
| `triggerType`  | string | Canonical trigger identifier that initiated the run                        |
| `event`        | object | Trigger-specific JSON event payload                                        |

### HTTP headers and HMAC-SHA256 signing

| Header               | Presence | Format / Meaning                                                                |
| -------------------- | -------- | ------------------------------------------------------------------------------- |
| `Content-Type`       | Always   | `application/json`                                                              |
| `x-myoxus-timestamp` | Always   | Unix epoch timestamp in seconds (ASCII integer, UTC)                            |
| `x-myoxus-delivery`  | Always   | Stable delivery identity equal to `payload.actionId` for receiver deduplication |
| `x-myoxus-signature` | Signed   | `sha256=<lowercase-hex>` HMAC-SHA256 when a signing secret is configured        |

The signing input is the exact concatenation:

```text
{x-myoxus-timestamp}.{raw_request_body_bytes}
```

That is, the ASCII Unix timestamp string, a single literal `.` byte (`0x2E`),
and the unmodified UTF-8 JSON request body bytes, keyed with the configured
shared secret using `HMAC-SHA256` and encoded as lowercase hex prefixed with
`sha256=`.

### Delivery, deduplication, and retry semantics

- **Single attempt per dispatch fence:** Each admitted runtime effect performs
  one HTTP `POST` with the configured request timeout (minimum 1 second).
- **Success:** Any HTTP `2xx` status commits the durable effect acknowledgement
  (`delivery_id`, `status`) atomically.
- **Retry and dead-letter:** Non-`2xx` responses and transport failures record
  a bounded, content-free error summary (never logging raw target URLs or
  payload bodies). The durable workflow runtime owns retry/backoff and
  dead-letter escalation. Retries reuse the same `actionId` /
  `x-myoxus-delivery` so receivers can deduplicate idempotently while generating
  a fresh `x-myoxus-timestamp` and `x-myoxus-signature` per attempt.
- **Recommended receiver replay window:** Reject deliveries whose
  `x-myoxus-timestamp` deviates by more than **300 seconds** from UTC now, and
  compare `x-myoxus-signature` in constant time.

## Inbound Git Sync Webhooks

Git hosting providers trigger repository synchronization by sending signed
HTTP `POST` requests to:

```text
POST /api/git-sync/webhook/{profile_id}
```

### Required and optional headers

| Header               | Required | Format / Behavior                                                                                         |
| -------------------- | -------- | --------------------------------------------------------------------------------------------------------- |
| `x-myoxus-timestamp` | Yes      | Unix epoch timestamp in seconds; rejected with `401` if outside `±300` seconds of server UTC time         |
| `x-myoxus-signature` | Yes      | `sha256=<lowercase-hex>` over `"{timestamp}.{raw_body}"` using `git_sync.webhook_secret`, constant-time   |
| `x-myoxus-delivery`  | No       | Delivery ID for deduplication (falls back to `x-github-delivery`, `x-gitlab-event-uuid`, or payload HMAC) |
| `x-myoxus-event`     | No       | Diagnostic event name (falls back to `x-github-event` or `x-gitlab-event`)                                |

### Payload limits, deduplication, and responses

- **Body size limit:** `2 MiB` (`2,097,152` bytes).
- **Branch matching:** The JSON body's `ref` field must match the profile's
  configured branch (`refs/heads/<branch>` or `<branch>`). Missing or
  non-matching refs are persisted for diagnostics and return `202 Accepted`
  with `{ "accepted": false, "queued": false, "runId": null, "reason": "..." }`.
- **Durable deduplication:** Deliveries are deduplicated per profile by
  `dedupe_key` (`x-myoxus-delivery` / provider delivery header, or
  `payload:<hmac>` when absent). Replaying a previously accepted delivery never
  creates a second sync run; if the original run is still `Pending` or
  `Running`, Myoxus idempotently ensures queue dispatch and returns
  `202 Accepted` with `"reason": "duplicate delivery"`.
- **Status codes:**
  - `202 Accepted` — Valid signature; inspect `accepted`, `queued`, `runId`, and `reason`.
  - `401 Unauthorized` — Missing/malformed timestamp, clock skew `> 300s`, or invalid signature.
  - `403 Forbidden` — Git Sync or inbound webhooks disabled by effective server policy.
  - `404 Not Found` — Profile does not exist or is disabled.
  - `409 Conflict` — Profile trigger mode is not set to `Webhook`.
  - `503 Service Unavailable` — Database, webhook secret, or job dispatcher unavailable.

## Signature Verification Example

The exact same signing algorithm applies to both outbound Workspace Automation
webhooks and inbound Git Sync webhooks:

```js
import { createHmac, timingSafeEqual } from "node:crypto";

export function verifyMyoxusWebhook({ secret, timestampHeader, signatureHeader, rawBody, maxSkewSeconds = 300 }) {
  const timestamp = Number.parseInt(timestampHeader ?? "", 10);
  if (!Number.isInteger(timestamp)) return false;
  const now = Math.floor(Date.now() / 1000);
  if (Math.abs(now - timestamp) > maxSkewSeconds) return false;

  const expectedHex = createHmac("sha256", secret).update(`${timestamp}.`).update(rawBody).digest("hex");
  const expected = Buffer.from(`sha256=${expectedHex}`, "utf8");
  const actual = Buffer.from(signatureHeader ?? "", "utf8");
  return expected.length === actual.length && timingSafeEqual(expected, actual);
}
```
