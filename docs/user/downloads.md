# Downloads and release channels

[Documentation](../README.md) / [User guides](./README.md) · [Deutsch](./de/downloads.md)

**[Myoxus releases on GitHub →](https://github.com/superions/myoxus/releases)**

GitHub is the public entry point for Myoxus source, release downloads,
checksums, SBOMs, and installation instructions.

<details>
<summary>On this page</summary>

- [Choose your installation](#choose-your-installation)
- [Read the selected release](#read-the-selected-release)
- [Channels and updates](#channels-and-updates)
- [macOS installation and updates](#macos-installation-and-updates)
- [Windows installation and updates](#windows-installation-and-updates)
- [Linux installation and updates](#linux-installation-and-updates)
- [AI agent plugins](#ai-agent-plugins)

</details>

## Choose your installation

| Distribution                                    | Download and instructions                                                                                                                                        | Current status                                                                                                                      |
| ----------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| **Server, Browser Web and Admin in containers** | [GitHub Releases](https://github.com/superions/myoxus/releases) · [Docker Compose installation](../ops/deployment/docker.md#deploy-published-myoxus-images)      | GitHub Releases list each published Server/Web/Admin set with exact GHCR image digests, checksums, SBOMs, and corresponding source. |
| **Native Linux server — DEB/APT**               | [GitHub Releases](https://github.com/superions/myoxus/releases) · [Server package status](../ops/getting-started/installation-decision.md#distribution-packages) | Published for Linux x86_64; follow the selected server release's version and installation instructions.                             |
| **Native Linux server — RPM**                   | [GitHub Releases](https://github.com/superions/myoxus/releases) · [Server package status](../ops/getting-started/installation-decision.md#distribution-packages) | Published for Linux x86_64; follow the selected server release's version and installation instructions.                             |
| **macOS desktop client**                        | [GitHub Releases](https://github.com/superions/myoxus/releases) (`macos-client-v*`) · [macOS installation](#macos-installation-and-updates)                      | Intel (`x64`) and Apple Silicon (`arm64`) ad-hoc signed DMG/ZIP; external Homebrew Cask updates from GitHub.                        |
| **Windows desktop client**                      | [GitHub Releases](https://github.com/superions/myoxus/releases) (`windows-client-v*`) · [Windows installation](#windows-installation-and-updates)                | Unsigned `x64` NSIS installer (automatic Stable GitHub updates) and portable ZIP.                                                   |
| **Linux desktop client**                        | [GitHub Releases](https://github.com/superions/myoxus/releases) (`linux-client-v*`) · [Linux installation](#linux-installation-and-updates)                      | Native `x64` DEB/RPM (automatic Stable GitHub updates) and sandboxed Flatpak (externally managed).                                  |
| **AI agent plugins (Antigravity & Codex)**      | [GitHub Releases](https://github.com/superions/myoxus/releases) · [Plugin installation](#ai-agent-plugins)                                                       | Packaged as reproducible ZIPs with `.sha256` sidecars alongside self-hosting server releases.                                       |
| **Application source**                          | [Browse the source](https://github.com/superions/myoxus) · [Build from source](../../CONTRIBUTING.md)                                                            | Published for Server, Web/Admin, Electron and Virgultum.                                                                            |

Container and native package installations are both distribution targets for
the same server. Desktop DEB/RPM files install the Electron client, not the
server. Only the formats, architectures and distribution versions named in an
actual release are available. Mobile packages are outside the current release scope.

## Read the selected release

The release identifies its source, exact assets, checksums and installation
requirements. Full self-hosting releases include the Server/Web/Admin image
references, native DEB/RPM server packages, AI agent plugins, corresponding
source, and legal/SBOM material. Follow its linked
[installation guide](../ops/getting-started/installation.md) and use a matching
set of server and frontend versions.

Published native server releases include DEB and RPM files and one legal/provenance
bundle containing the original SBOMs and notices. **GITHUB-SHA256SUMS** covers
the packages and bundle. Source downloads come from the release's public Git
commit. Follow the
[native package installation](../ops/getting-started/installation.md#native-server-packages).
The [manual Linux source installation](../ops/deployment/systemd/README.md)
remains available.

## Channels and updates

**Stable** releases (`X.Y.Z`) are the standard production release channel.
SemVer prereleases (`X.Y.Z-rc.N`, `X.Y.Z-beta.N`) and **Beta** desktop builds
are marked as prereleases and remain isolated from Stable. **Internal** does
not promise a public download. An empty channel has no downloadable artifact
or update manifest.

Browser Web and Admin update with the installation operated by your administrator.
Desktop updates follow the selected platform, package format and channel:

- **Stable** native Linux DEB/RPM and Windows NSIS builds check public
  [GitHub Releases](https://github.com/superions/myoxus/releases) automatically
  and verify package digests (`SHA-512`) before installing an update.
- **macOS** (Homebrew Cask or direct DMG/ZIP), **Linux Flatpak**, and **Windows
  portable ZIP** builds are externally managed or portable and do not run an
  in-app updater.
- **Beta** and **Internal** desktop builds use their dedicated prerelease feed
  and remain isolated from the Stable channel.

Myoxus desktop builds are Open Source packages without paid Apple Developer ID
signing/notarization or Windows Authenticode certificates. Always verify the
package checksum against `GITHUB-SHA256SUMS` from the same GitHub release
before approving the first-start prompt on macOS or Windows.

If your server administrator upgrades the Myoxus server to a release that
recommends a newer Desktop version (`minDesktopVersion`), the Desktop app shows
a non-blocking upgrade banner while keeping your existing profiles, sessions,
and local workspaces intact.

See [release information](../ops/release/README.md) for source correspondence,
checksums and update preparation.

## macOS installation and updates

Published macOS desktop releases on
[GitHub Releases](https://github.com/superions/myoxus/releases) (tagged
`macos-client-v*`) provide the Intel (`x64`) and Apple Silicon (`arm64`) DMG
and ZIP files (`myoxus-<version>-stable-macos-<arch>.{dmg,zip}`).
The applications are **ad-hoc signed** without Apple Developer ID signing or
notarization.

### Recommended: install and update via Homebrew Cask

For an installation managed by Homebrew, use the published
[Myoxus Cask](https://github.com/superions/myoxus/blob/main/Casks/myoxus.rb):

```bash
brew tap superions/myoxus https://github.com/superions/myoxus.git
brew install --cask superions/myoxus/myoxus
brew upgrade --cask superions/myoxus/myoxus
```

The Cask selects the matching architecture (`arm64` or `x64`) and verifies its
exact SHA-256 against the published GitHub DMG before installation. Updates are
external (`brew upgrade --cask`); the application does not run Homebrew or offer
a native macOS updater. Check the selected release notes before an upgrade.

### Direct DMG/ZIP installation and checksum verification

If you prefer a direct download instead of Homebrew, download the matching
`arm64` (Apple Silicon) or `x64` (Intel) DMG or ZIP together with
`GITHUB-SHA256SUMS` from the same `macos-client-v*` release, then verify its
digest before opening it:

```bash
grep -F "myoxus-<version>-stable-macos-<arch>.dmg" GITHUB-SHA256SUMS | shasum -a 256 -c
```

(Substitute `.zip` when verifying the ZIP archive.)

Mount the DMG (or unpack the ZIP) and drag `Myoxus.app` into `/Applications`.

### First start on macOS (Gatekeeper approval)

Because Open Source macOS builds are ad-hoc signed rather than notarized,
macOS Gatekeeper blocks the first launch until you approve this specific
application bundle. **Keep Gatekeeper enabled** — never disable system-wide
Gatekeeper protection.

1. Open `/Applications` and double-click **Myoxus** once. When macOS displays
   the unverified-developer dialog, click **Done** or **Cancel** (do not choose
   **Move to Trash**).
2. Open **System Settings → Privacy & Security** and scroll to the **Security**
   section.
3. Next to the message stating that `"Myoxus"` was blocked, click **Open
   Anyway**.
4. Authenticate with Touch ID or your macOS password, then click **Open** in
   the confirmation dialog.

Future launches of that installed version open normally without repeating these
steps. After upgrading to a newer macOS bundle, repeat this one-time approval.

### Switching from direct DMG/ZIP to Homebrew and macOS cookie storage

If Myoxus was installed directly from a DMG/ZIP, an explicit
`brew install --cask --adopt superions/myoxus/myoxus` handover works only when
that application exactly matches the Cask. For a different installed version,
quit Myoxus and remove only the old application bundle before installing the
Cask. Preserve application profiles, local documents, sessions, configured
servers and recordings; do not use `--zap`.

The first upgrade to this macOS cookie-storage policy requires one normal
Myoxus sign-in. Later restarts retain the session without repeated Keychain
requests. Cookies are stored without additional cookie encryption in a private
profile restricted to the macOS user; processes running as the same user remain
inside that access boundary. Recording/transcription acceptance remains separate
and is not claimed by this package release.

## Windows installation and updates

Published Windows desktop releases on
[GitHub Releases](https://github.com/superions/myoxus/releases) (tagged
`windows-client-v*`) provide `x64` packages in two formats:

- **NSIS installer (`myoxus-<version>-stable-windows-x64.exe`):** Recommended
  for everyday use. Installs shortcuts and enables automatic Stable updates from
  GitHub Releases (with SHA-512 verification). Uninstalling removes only program
  files and registration while preserving user profiles and local documents.
- **Portable ZIP (`myoxus-<version>-stable-windows-x64.zip`):** Extract to any
  writable folder and launch `Myoxus.exe` without running an installer. Portable
  builds do not use the in-app updater; upgrade manually by replacing the
  extracted folder (your profile data under `%APPDATA%` is preserved).

Regular Windows Open Source packages are **unsigned** (no paid Authenticode
certificate).

### Verify the SHA-256 checksum on Windows

Download both the package and `GITHUB-SHA256SUMS` from the same
`windows-client-v*` release into the same folder, then verify the SHA-256 digest
in PowerShell before launching anything:

```powershell
(Get-FileHash .\myoxus-<version>-stable-windows-x64.exe -Algorithm SHA256).Hash.ToLower()
Select-String -Path .\GITHUB-SHA256SUMS -SimpleMatch "myoxus-<version>-stable-windows-x64.exe"
```

Confirm that both 64-character hex digests match identically (substitute `.zip`
when verifying the portable archive).

### First start on Windows (SmartScreen approval)

Because the package is unsigned, Microsoft Defender SmartScreen may show a
**"Windows protected your PC"** prompt on first launch. **Keep SmartScreen
enabled** and approve only after confirming the SHA-256 digest above:

1. Run the verified installer (or `Myoxus.exe` from the unpacked ZIP).
2. In the SmartScreen prompt, click **More info**.
3. Confirm the **App** filename matches the file you verified, then click
   **Run anyway**.

## Linux installation and updates

Published Linux desktop releases on
[GitHub Releases](https://github.com/superions/myoxus/releases) (tagged
`linux-client-v*`) provide `x86_64` (`x64`) client packages in three formats:
`.deb`, `.rpm`, and `.flatpak`. These install the **Electron desktop client**,
not the Myoxus server.

### Verify the SHA-256 checksum on Linux

Download your chosen package together with `GITHUB-SHA256SUMS` from the same
`linux-client-v*` release into one directory and verify the digest:

```bash
sha256sum --ignore-missing -c GITHUB-SHA256SUMS
```

Confirm the command reports `OK` for your downloaded file before installing.

### Debian and Ubuntu (`.deb` — automatic Stable updates)

```bash
sudo apt install ./myoxus-<version>-stable-linux-x64.deb
```

Installed Stable `.deb` packages check public GitHub Releases automatically and
verify SHA-512 digests before applying updates.

### Fedora and RHEL-compatible distributions (`.rpm` — automatic Stable updates)

```bash
sudo dnf install ./myoxus-<version>-stable-linux-x64.rpm
```

Installed Stable `.rpm` packages check public GitHub Releases automatically and
verify SHA-512 digests before applying updates.

### Flatpak (`.flatpak` — externally managed)

```bash
flatpak install --user ./myoxus-<version>-stable-linux-x64.flatpak
flatpak run org.myoxus.desktop
```

Flatpak builds run inside the Flatpak sandbox and are externally managed; the
in-app updater is intentionally disabled. Upgrade by installing a newer
`.flatpak` bundle through Flatpak — your profile, configured servers, and local
documents are preserved.

## AI agent plugins

Self-hosting GitHub releases include two downloadable plugin archives together
with their `.sha256` checksum files (also listed in `GITHUB-SHA256SUMS`):

- `myoxus-antigravity-plugin-<version>.zip` (+ `.sha256`) for Google Antigravity
- `myoxus-codex-plugin-<version>.zip` (+ `.sha256`) for OpenAI Codex desktop

Both plugins connect directly from your machine to your own Myoxus server over
OAuth 2.0 MCP. No central relay or publisher service sits in between; see the
[privacy information](./privacy/README.md) and the
[2-minute MCP AI-client connect guide](../ops/integrations/mcp/README.md) for
Antigravity, Codex, Claude Code, Claude Desktop, VS Code / GitHub Copilot, and
Cursor setup recipes.

### Server and client prerequisites

- **Myoxus server:** **0.42.9 or newer** served over HTTPS, with `mcp.enabled`
  and `mcp.oauth.enabled` enabled by your server administrator.
- **Antigravity:** Antigravity desktop with the `agy` CLI available on your
  machine.
- **Codex:** Codex desktop with local execution enabled and the local `codex`
  CLI installed (`codex mcp add` / `codex mcp login`).

### Install in Antigravity from a release ZIP

Download `myoxus-antigravity-plugin-<version>.zip` and its `.sha256` sidecar
from the selected GitHub release, verify the checksum, unpack the archive into
a local directory, and install from that unpacked directory:

```bash
sha256sum -c myoxus-antigravity-plugin-<version>.zip.sha256
unzip myoxus-antigravity-plugin-<version>.zip -d myoxus-antigravity-plugin
agy plugin install ./myoxus-antigravity-plugin
```

On macOS, use `shasum -a 256 -c myoxus-antigravity-plugin-<version>.zip.sha256`
if `sha256sum` is not installed. When Antigravity prompts for `MYOXUS_HOST`,
enter your server hostname without `https://` or a trailing slash (for example,
`myoxus.example.com`).

### Install in Codex desktop from a release ZIP

Download `myoxus-codex-plugin-<version>.zip` and its `.sha256` sidecar from the
selected GitHub release, verify the checksum, and unpack the archive into your
local Codex plugins directory. Start a chat with the plugin enabled so the
bundled setup skill guides `codex mcp add` and OAuth sign-in against your
Myoxus server.
