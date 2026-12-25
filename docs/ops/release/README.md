<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Release downloads and verification

[Documentation](../../README.md) / [Operations](../README.md)

**[Myoxus releases on GitHub →](https://github.com/superions/myoxus/releases)**

GitHub provides the public release downloads, source, checksums and installation
entry points. The [download overview](../../user/downloads.md) records which
container, native server and desktop distributions are actually available.
Stable releases (`X.Y.Z`) are production releases under the current-minor Open
Source maintenance policy below; SemVer prereleases (`-rc.*`, `-beta.*`) remain
marked as prereleases.

## Select a release

A self-hosting release identifies the matching Rust Server, Browser Web and
Admin images, including immutable OCI digests. Follow its
[container installation](../deployment/docker.md#deploy-published-myoxus-images)
using that set. Web/Admin images contain static files and the deployment bundle;
the operator's Nginx serves them.

Native server DEB/APT and RPM packages are a separate installation route for the
same application. Use only packages and distribution versions explicitly listed
in a published GitHub release. Desktop DEB/RPM packages install the Electron
client and cannot substitute for a server package.

Published desktop clients on
[GitHub Releases](https://github.com/superions/myoxus/releases) are released
independently per platform (`macos-client-v*`, `windows-client-v*`, and
`linux-client-v*`) and decoupled from server/container packages. Each platform
release supplies original build provenance, SBOMs, legal notices, and
`GITHUB-SHA256SUMS`:

- **macOS (`macos-client-v*`):** Intel (`x64`) and Apple Silicon (`arm64`)
  ad-hoc signed DMG/ZIP with an external checksum-pinned Homebrew Cask
  ([macOS installation and updates](../../user/downloads.md#macos-installation-and-updates)).
  No native macOS updater, Apple Developer ID signature, or notarization is
  claimed.
- **Windows (`windows-client-v*`):** Unsigned `x64` NSIS installer (automatic
  Stable updates from GitHub Releases) and portable ZIP
  ([Windows installation and updates](../../user/downloads.md#windows-installation-and-updates)).
- **Linux (`linux-client-v*`):** Native `x64` DEB/RPM (automatic Stable updates
  from GitHub Releases) and externally managed Flatpak
  ([Linux installation and updates](../../user/downloads.md#linux-installation-and-updates)).

Starting with the release that attaches agent plugin packaging to the `server-v`
release checkpoint, self-hosting GitHub releases also carry two reproducible
plugin archives and their checksum sidecars:

- `myoxus-antigravity-plugin-<version>.zip` and `.sha256`
- `myoxus-codex-plugin-<version>.zip` and `.sha256`

They are built directly from the tagged `server-v<version>` source revision
without coupling to Electron desktop builds and are covered by both their
individual `.sha256` files and `GITHUB-SHA256SUMS`. OAuth 2.0 MCP connections
require a Myoxus server running **0.42.9 or newer** over HTTPS with
`mcp.enabled` and `mcp.oauth.enabled` enabled. See
[AI agent plugins](../../user/downloads.md#ai-agent-plugins) for local-unpacked
Antigravity installation (`agy plugin install <unpacked-dir>`) and Codex
desktop/CLI prerequisites.

## Source, checksums and legal material

The release links its corresponding public source commit and source download,
and includes checksums, license and
notice material, SBOMs and source correspondence. Download assets from the
selected GitHub release and compare their SHA-256 values with its checksum file.
The exact build source remains identifiable even when the latest README or
installation documentation is updated independently.

The [provenance guide](./provenance.md) explains the relationship between build
revision, public source commit and source archive. The
[SBOM guide](./sbom.md) describes the dependency reports. These reports describe
the artifacts; they do not change the license of individual source files.

## Support window and Server ↔ Desktop compatibility

Myoxus follows a single-line Open Source maintenance policy documented in
[SECURITY.md](../../../SECURITY.md):

- **Supported release line:** Security fixes and bugfix updates target the
  current minor release line (the active `v1.x` minor line). Older minor lines
  do not receive backports; upgrade to the latest current-minor release before
  requesting or expecting fixes.
- **Cadence and SLA posture:** Maintenance releases are cut as needed
  (typically monthly), and security fixes are published ad hoc as soon as a
  verified fix is ready. Myoxus is an independent AGPL-3.0-or-later Open Source
  project with no commercial SLA or guaranteed response window.
- **Desktop and plugin cadence:** Desktop clients (`macos-client-v*`,
  `windows-client-v*`, `linux-client-v*`) follow the independent update and
  security process in [Electron patch cadence](./electron-update-cadence.md).
  Official agent plugins ship alongside each `server-v*` release.

Servers advertise an independent `clientCompatibility` contract
(`minDesktopVersion` and `minWebSocketProtocolVersion`, currently `"0.41.5"`)
through `GET /info` and GraphQL `serverConfig.clientCompatibility`. That
protocol floor is decoupled from `MYOXUS_SERVER_VERSION` and separate from
Browser Web's `ClientUpdateControlV1` maintenance plane:

| Client / surface                                                     | Server version                                      | Compatibility behavior                                                                                                                                                  |
| :------------------------------------------------------------------- | :-------------------------------------------------- | :---------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Browser Web & Admin**                                              | Matching `server-v*` release                        | Always deploy the Web and Admin frontend artifacts from the exact same release set (matching OCI digests or native package version).                                    |
| **Electron Desktop (`>= minDesktopVersion`, currently `>= 0.41.5`)** | `0.42.x` or `1.x` (same protocol floor)             | Full compatibility across REST, GraphQL, and Socket.IO sync; no upgrade banner shown.                                                                                   |
| **Electron Desktop (`< minDesktopVersion`)**                         | `0.42.x` or `1.x`                                   | Calm, non-blocking upgrade banner inside the Desktop shell. Profiles, sessions, and local documents stay intact; Socket.IO sync enforces `minWebSocketProtocolVersion`. |
| **Newer Electron Desktop (`0.42.x` / `1.x`)**                        | Older `0.42.x` server without `clientCompatibility` | Backward compatible; the compatibility banner stays silent when `clientCompatibility` is absent.                                                                        |

## Prepare an update

Read the selected release's supported upgrade path and installation requirements.
Record the current version and image/package identities, then create a complete
[backup](../data/backup-and-restore.md) before updating. Preserve operator
configuration, application-encryption keys, database data, blobs and PDF fonts.

**`0.42.x → 1.0.0` upgrade summary:** All `0.42.x` installations on the
baseline-`1000` migration chain upgrade in place without data loss. Pre-`1140`
(`1000..=1139`) installations require a brief maintenance-window cutover (stop
old replicas before starting `1.0.0`), while installations already at migration
`1140` may perform a guarded rolling drain provided no new `0.42.x` replicas
start after `1.0.0` migrates, config-gated `1.0.0` features stay disabled until
every replica runs `1.0.0`, and `1140` auth/import traffic and workers finish
draining before opening user traffic on `1.0.0`. Pre-baseline `0.41.4` / `0.41.5`
ledgers are rejected fail-closed and cannot upgrade directly.

Follow the upgrade instructions for the installed format:

- [Upgrading from 0.42.x to 1.0.0 (rolling vs. maintenance-window rules)](../runbooks/database-and-migrations.md#upgrading-from-042x-to-100).
- [Container upgrades](../deployment/docker.md#upgrade-procedure).
- Native server package instructions provided with an accepted DEB/RPM release.
- Desktop platform/package instructions provided with the selected desktop release.

The [Electron patch cadence](./electron-update-cadence.md) covers security and
dependency maintenance, packaging acceptance, channel update feeds, unsigned/ad-hoc
signing posture, and Server ↔ Desktop compatibility boundaries.

A new source snapshot or a documentation update does not make an older binary a
new release and does not require rebuilding unchanged binaries.
