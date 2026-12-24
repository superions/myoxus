<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Privacy operations

[Documentation](../../README.md) / [Operations](../README.md) / [Security operations](./README.md)

> [!IMPORTANT]
> **Looking for the Myoxus & plugin privacy notice?**
> The Myoxus project and plugin authors collect and process **zero** personal
> data or document content; every self-hosted instance is operated exclusively
> by its own administrator. Read the user- and plugin-facing GDPR notice in
> five languages on [Privacy and data control](../../user/privacy/README.md).

This guide maps current Myoxus controls to common privacy operations. It is a
technical inventory, not a certification or legal opinion. The operator is the
owner of legal basis, notices, data-processing agreements, retention, legal
holds, response deadlines, and the final scope of any data-subject request.
For the authoritative EU text, see
[Regulation (EU) 2016/679](https://eur-lex.europa.eu/eli/reg/2016/679/oj?locale=en).

<details>
<summary>On this page</summary>

- [Data inventory](#data-inventory)
- [Prepare a request](#prepare-a-request)
- [Access and portability](#access-and-portability)
- [Rectification](#rectification)
- [Erasure](#erasure)
- [Restriction, objection, and telemetry choice](#restriction-objection-and-telemetry-choice)
- [Security and incident response](#security-and-incident-response)
- [Operator checklist](#operator-checklist)

</details>

## Data inventory

| Store or channel                                      | Potential personal data                                                                   | Myoxus control                                                                                    |
| ----------------------------------------------------- | ----------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------- |
| `users`                                               | Name, e-mail address, locale, provider subject                                            | Admin UI and `myoxus-cli users`                                                                   |
| `sessions`, access tokens, API keys, MCP OAuth grants | Account link, user agent, IP/session metadata, CIMD client label/origin, credential state | Session/API-key/OAuth-grant revocation (`/api/auth/mcp/oauth/connections`) and account suspension |
| Workspaces, documents, history, blobs                 | User-authored content and attachments                                                     | Workspace UI, export, retention, deletion                                                         |
| Calendar accounts and events                          | Provider account data, encrypted credentials, titles and attendees                        | Account unlinking and calendar operations                                                         |
| `telemetry_events`                                    | User/client/session identifiers and scrubbed event JSON                                   | Telemetry export, purge, category and master switches                                             |
| `telemetry_daily`                                     | Aggregated daily counters without a `user_id` column                                      | Configured aggregate retention                                                                    |
| Audit records and application logs                    | Actor, target, request and diagnostic metadata                                            | Operator retention and access policy                                                              |
| Backups and external monitoring                       | Copies of any included data                                                               | Operator-owned encryption, retention and deletion process                                         |

Do not assume that logs are free of personal data merely because secrets and
raw payloads are prohibited. Treat logs, metrics labels, support bundles and
backups according to the fields actually collected in the deployed system.

### External MCP OAuth clients and AI providers

Instance-local MCP OAuth (for example via the official Google Antigravity and
OpenAI Codex plugins) connects the user's AI client **directly** to the configured self-hosted Myoxus instance
over HTTPS without a central Myoxus relay or shared token broker. Direct
transport means Myoxus does not route credentials or document payloads through a
third-party Myoxus service; however, any document titles, excerpts, metadata, or
structured content retrieved during an AI session are still transmitted by the
client to the user's selected AI model provider under that provider's own
privacy terms and data-processing controls. Operators should evaluate both
server-side MCP scope/ACL policy (default read-only, opt-in `write:docs`,
immediate revocation at `/api/auth/mcp/oauth/connections`) and their approved AI
provider list before enabling `mcp.oauth.enabled`.

## Prepare a request

1. Authenticate the requester through the operator's approved process.
2. Resolve the account with `myoxus-cli --json users get
<user-uuid-or-email>` and record the stable UUID without copying secrets.
3. Check legal holds, shared-workspace ownership and the rights of other users
   before exporting or deleting shared content.
4. Work from a protected destination with restricted permissions. Never write
   an export into the repository or application log.
5. Record the request, decision, commands, outputs and verification in the
   operator's case-management system, not in Myoxus source files.

The CLI examples below assume `MYOXUS__DATABASE__URL_FILE` points to the
owner-only database URL file for this installation. Set only that path in the
operator environment; never put the URL itself in an argument or shell
history.

## Access and portability

Use the consolidated Art. 15 CLI command to assemble one owner-only (`0700`
directory, `0600` files) archive with `manifest.json` and SHA-256 checksums
across profile, preferences, sessions, connected accounts, non-secret MFA and
Passkey metadata, workspace/OU memberships, notifications, authored document
and comment inventories, Copilot session inventory, calendar account metadata,
raw telemetry events, and scoped redacted audit references (excluding all
password hashes, MFA secrets, OAuth/calendar tokens, CSRF tokens, and raw
avatar keys):

```bash
export MYOXUS__DATABASE__URL_FILE=/protected/path/database-url
umask 077
myoxus-cli privacy export-user <user-uuid-or-email> --output /protected/path/dsar-export
```

Document bodies and binary attachments remain governed by workspace-level
permissions and should be exported separately through the normal workspace
export flow where in scope. Before delivery, verify the SHA-256 entries in
`manifest.json`, inspect for data belonging to other people, and transfer
through an approved secure channel. Remove the working directory according to
case policy after delivery.

## Rectification

Correct profile and document data through the normal authenticated UI or
domain-specific Admin operation. Telemetry events are immutable observations;
if retained telemetry must be removed, purge the user's telemetry and let new
events reflect the corrected product state. Do not edit event or audit rows
directly.

## Erasure

Before account deletion, confirm the request, legal holds, workspace ownership,
required transfers and the backup-retention effect. Capture the account UUID
and a pre-action inventory, then choose the narrowest supported action:

```bash
# Keep the account and remove its raw telemetry events.
myoxus-cli telemetry purge-user <user-uuid-or-email>

# Consolidated Art. 17 erasure: refuses while the user owns shared workspaces
# unless transferred first or `--transfer-shared-to-system` is explicitly passed;
# atomically anonymizes the retained display name (complying with
# `users_preserve_deleted_identity`), purges raw telemetry/credentials, and
# deletes any stored `avatars/<key>` object post-commit.
myoxus-cli privacy erase-user <user-uuid-or-email> --confirm \
  --anonymize-name "Deleted User" \
  [--transfer-shared-to-system]

# Standard administrative deletion (automatically transfers shared workspaces
# to the ownerless system principal).
myoxus-cli users delete <user-uuid-or-email> --confirm
```

Account deletion cascades user-linked raw telemetry rows. Daily telemetry is
aggregated and has no `user_id`, so it cannot be selected by user. Backups,
audit data and shared content have separate operator-owned retention and legal
boundaries; document these instead of promising immediate removal from every
copy.

After the action, verify that `myoxus-cli --json users get` no longer returns
an active account when deletion was selected, that `telemetry export-user`
returns no retained raw events, and that transferred workspaces remain usable.
Restore from backup only if the operation affected data outside the approved
scope; a restore reintroduces data and therefore requires a new privacy review.

## Restriction, objection, and telemetry choice

The Admin Telemetry page can disable ingestion globally or by category.
Clients can declare telemetry opt-out; accepted opt-out events are discarded
before persistence. `/api/telemetry/status` exposes the effective public
ingestion policy without revealing credentials.

Myoxus does not provide a universal per-user legal-restriction workflow. An
operator may suspend an account, purge raw telemetry or disable a category when
those actions match the approved decision, but must not equate a technical
switch with satisfaction of a legal request without review.

## Security and incident response

- Terminate production traffic with TLS and protect session cookies at the
  reverse proxy and public origin.
- Encrypt PostgreSQL, blob storage, backups and export destinations using the
  operator's platform controls; Myoxus does not claim transparent database
  encryption.
- Restrict database, storage, Admin and monitoring access and review their
  audit trails.
- Rotate exposed credentials through their owning mechanism and revoke active
  sessions with `myoxus-cli sessions revoke --all` when the incident scope
  requires it.
- Preserve the incident timeline and assess notification obligations under the
  applicable law. GDPR Article 33 uses a risk-based notification rule and a
  72-hour target where notification is required; the operator or counsel must
  make that determination.

Follow [Incident recovery](../runbooks/incident-recovery.md) for service
containment and [Backup and restore](../data/backup-and-restore.md) for
evidence-preserving recovery.

## Operator checklist

- [ ] Data inventory matches enabled providers, integrations and monitoring.
- [ ] Legal basis, notices, processors, recipients and retention are approved.
- [ ] Telemetry master/category switches and client opt-out were exercised.
- [ ] Account, telemetry and workspace exports were tested on synthetic data.
- [ ] Deletion was tested together with ownership transfer and restore policy.
- [ ] Audit, log, metric, backup and support-bundle retention is documented.
- [ ] Export destinations are encrypted, access-controlled and cleaned up.
- [ ] Incident contacts and applicable notification process are current.

Related technical owners:

- [Telemetry operations](../observability/telemetry.md)
- [Authentication and credential controls](./authentication.md)
- [Storage ownership](../data/storage.md)
- [Logging](../observability/logging.md)
