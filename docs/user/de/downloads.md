<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Downloads und Release-Kanäle

[Dokumentation](../../README.md) / [Benutzerdokumentation](./README.md) · [English](../downloads.md)

**[Myoxus-Releases auf GitHub →](https://github.com/superions/myoxus/releases)**

GitHub ist der öffentliche Einstiegspunkt für den Myoxus-Quellcode,
Release-Downloads, Prüfsummen, SBOMs und Installationsanleitungen.

<details>
<summary>Auf dieser Seite</summary>

- [Passende Installation wählen](#passende-installation-wählen)
- [Ausgewähltes Release lesen](#ausgewähltes-release-lesen)
- [Kanäle und Updates](#kanäle-und-updates)
- [Installation und Updates unter macOS](#installation-und-updates-unter-macos)
- [Installation und Updates unter Windows](#installation-und-updates-unter-windows)
- [Installation und Updates unter Linux](#installation-und-updates-unter-linux)
- [KI-Agenten-Plugins](#ki-agenten-plugins)

</details>

## Passende Installation wählen

| Distribution                                    | Download und Anleitung                                                                                                                                                            | Aktueller Stand                                                                                                                                                |
| ----------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Server, Browser-Web und Admin in Containern** | [GitHub Releases](https://github.com/superions/myoxus/releases) · [Docker-Compose-Installation (Englisch)](../../ops/deployment/docker.md#deploy-published-myoxus-images)         | GitHub Releases führen jedes veröffentlichte Server-/Web-/Admin-Container-Set mit exakten GHCR-Image-Digests, Prüfsummen, SBOMs und zugehörigem Quellcode auf. |
| **Nativer Linux-Server – DEB/APT**              | [GitHub Releases](https://github.com/superions/myoxus/releases) · [Status der Server-Pakete (Englisch)](../../ops/getting-started/installation-decision.md#distribution-packages) | Veröffentlicht für Linux `x86_64`; folge der Version und Installationsanleitung des jeweiligen Server-Releases.                                                |
| **Nativer Linux-Server – RPM**                  | [GitHub Releases](https://github.com/superions/myoxus/releases) · [Status der Server-Pakete (Englisch)](../../ops/getting-started/installation-decision.md#distribution-packages) | Veröffentlicht für Linux `x86_64`; folge der Version und Installationsanleitung des jeweiligen Server-Releases.                                                |
| **macOS-Desktop-Client**                        | [GitHub Releases](https://github.com/superions/myoxus/releases) (`macos-client-v*`) · [macOS-Installation](#installation-und-updates-unter-macos)                                 | Ad-hoc-signierte DMG-/ZIP-Pakete für Intel (`x64`) und Apple Silicon (`arm64`); externe Updates über Homebrew Cask von GitHub.                                 |
| **Windows-Desktop-Client**                      | [GitHub Releases](https://github.com/superions/myoxus/releases) (`windows-client-v*`) · [Windows-Installation](#installation-und-updates-unter-windows)                           | Unsignierter `x64`-NSIS-Installer (automatische Stable-Updates über GitHub) sowie portables ZIP-Archiv.                                                        |
| **Linux-Desktop-Client**                        | [GitHub Releases](https://github.com/superions/myoxus/releases) (`linux-client-v*`) · [Linux-Installation](#installation-und-updates-unter-linux)                                 | Natives `x64`-DEB/RPM (automatische Stable-Updates über GitHub) sowie Flatpak in einer Sandbox (extern verwaltet).                                             |
| **KI-Agenten-Plugins (Antigravity & Codex)**    | [GitHub Releases](https://github.com/superions/myoxus/releases) · [Plugin-Installation](#ki-agenten-plugins)                                                                      | Reproduzierbare ZIP-Archive mit `.sha256`-Prüfsummendateien begleitend zu den Self-Hosting-Server-Releases.                                                    |
| **Anwendungsquellcode**                         | [Quellcode ansehen](https://github.com/superions/myoxus) · [Aus Quellcode bauen (Englisch)](../../../CONTRIBUTING.md)                                                             | Veröffentlicht für Server, Web/Admin, Electron und Virgultum.                                                                                                  |

Container- und native Paketinstallationen sind beides Distributionswege für
denselben Server. Desktop-DEB-/RPM-Dateien installieren den Electron-Client,
nicht den Server. Verfügbar sind ausschließlich die Formate, Architekturen und
Distributionsversionen, die im jeweiligen Release ausdrücklich genannt sind.
Mobile Pakete gehören nicht zum aktuellen Release-Umfang.

## Ausgewähltes Release lesen

Jedes Release nennt seinen Quellcode-Stand, die exakten Artefakte, Prüfsummen
und Installationsvoraussetzungen. Vollständige Self-Hosting-Releases umfassen
die Server-/Web-/Admin-Image-Referenzen, native DEB-/RPM-Serverpakete,
KI-Agenten-Plugins, den zugehörigen Quellcode sowie Lizenz- und SBOM-Nachweise.
Folge der dort verlinkten
[Installationsanleitung (Englisch)](../../ops/getting-started/installation.md)
und setze stets zusammengehörende Server- und Frontend-Versionen ein.

Veröffentlichte native Server-Releases enthalten DEB- und RPM-Dateien sowie ein
Lizenz- und Herkunftspaket mit den originalen SBOMs und Hinweisen.
**GITHUB-SHA256SUMS** deckt die Pakete und dieses Begleitpaket ab.
Quellcode-Downloads stammen aus dem öffentlichen Git-Commit des Releases. Folge
der
[Installation nativer Server-Pakete (Englisch)](../../ops/getting-started/installation.md#native-server-packages).
Die
[manuelle Linux-Quellcode-Installation (Englisch)](../../ops/deployment/systemd/README.md)
bleibt weiterhin verfügbar.

## Kanäle und Updates

**Stable**-Releases (`X.Y.Z`) bilden den regulären Produktionskanal.
SemVer-Vorabversionen (`X.Y.Z-rc.N`, `X.Y.Z-beta.N`) sowie **Beta**-Desktop-Builds
sind als Vorabversionen gekennzeichnet und strikt von Stable getrennt.
**Internal** verspricht keinen öffentlichen Download. Ein leerer Kanal enthält
weder herunterladbare Artefakte noch ein Update-Manifest.

Browser-Web und Admin aktualisieren sich zusammen mit der von deiner
Administration betriebenen Installation. Desktop-Updates richten sich nach
Plattform, Paketformat und Kanal:

- **Stable**-Builds als natives Linux-DEB/RPM oder Windows-NSIS prüfen
  automatisch die öffentlichen
  [GitHub Releases](https://github.com/superions/myoxus/releases) und
  verifizieren vor dem Einspielen eines Updates die Paket-Prüfsumme (`SHA-512`).
- **macOS** (Homebrew Cask oder direktes DMG/ZIP), **Linux Flatpak** und
  **portables Windows-ZIP** sind extern verwaltet oder portabel und nutzen
  keinen integrierten App-Updater.
- **Beta**- und **Internal**-Desktop-Builds nutzen ihren eigenen
  Vorabversions-Feed und bleiben vom Stable-Kanal getrennt.

Myoxus-Desktop-Builds sind Open-Source-Pakete ohne kostenpflichtige
Apple-Developer-ID-Signatur bzw. -Notarisierung oder
Windows-Authenticode-Zertifikate. Prüfe vor der Freigabe beim ersten Start unter
macOS oder Windows stets die Paket-Prüfsumme anhand von `GITHUB-SHA256SUMS` aus
demselben GitHub-Release.

Aktualisiert deine Server-Administration den Myoxus-Server auf ein Release, das
eine neuere Desktop-Version empfiehlt (`minDesktopVersion`), zeigt die
Desktop-App ein nicht blockierendes Update-Banner an; deine vorhandenen Profile,
Sitzungen und lokalen Arbeitsbereiche bleiben unverändert erhalten.

Weitere Angaben zu Quellcode-Zuordnung, Prüfsummen und Update-Vorbereitung
enthält der Bereich
[Release-Informationen (Englisch)](../../ops/release/README.md).

## Installation und Updates unter macOS

Veröffentlichte macOS-Desktop-Releases auf
[GitHub Releases](https://github.com/superions/myoxus/releases) (Tag-Muster
`macos-client-v*`) stellen DMG- und ZIP-Dateien für Intel (`x64`) und Apple
Silicon (`arm64`) bereit (`myoxus-<version>-stable-macos-<arch>.{dmg,zip}`).
Die Anwendungen sind **ad-hoc-signiert** ohne Apple-Developer-ID-Signatur oder
Notarisierung.

### Empfohlen: Installation und Updates über Homebrew Cask

Für eine von Homebrew verwaltete Installation nutze den veröffentlichten
[Myoxus-Cask](https://github.com/superions/myoxus/blob/main/Casks/myoxus.rb):

```bash
brew tap superions/myoxus https://github.com/superions/myoxus.git
brew install --cask superions/myoxus/myoxus
brew upgrade --cask superions/myoxus/myoxus
```

Der Cask wählt automatisch die passende Architektur (`arm64` oder `x64`) und
prüft vor der Installation den exakten SHA-256-Wert gegen das veröffentlichte
GitHub-DMG. Updates erfolgen extern (`brew upgrade --cask`); die Anwendung
führt Homebrew nicht selbst aus und bietet keinen nativen macOS-Updater. Lies
vor einem Upgrade die Hinweise zum ausgewählten Release.

### Direkte DMG-/ZIP-Installation und Prüfsummenprüfung

Wenn du statt Homebrew einen direkten Download bevorzugst, lade das passende
DMG- oder ZIP-Archiv für `arm64` (Apple Silicon) oder `x64` (Intel) zusammen
mit `GITHUB-SHA256SUMS` aus demselben `macos-client-v*`-Release herunter und
prüfe die Prüfsumme vor dem Öffnen:

```bash
grep -F "myoxus-<version>-stable-macos-<arch>.dmg" GITHUB-SHA256SUMS | shasum -a 256 -c
```

(Ersetze `.dmg` durch `.zip`, wenn du das ZIP-Archiv prüfst.)

Binde das DMG ein (oder entpacke das ZIP) und ziehe `Myoxus.app` in den Ordner
`/Applications` (Programme).

### Erster Start unter macOS (Gatekeeper-Freigabe)

Da Open-Source-macOS-Builds ad-hoc-signiert statt notarisiert sind, blockiert
macOS Gatekeeper den allerersten Start, bis du genau dieses Anwendungs-Bundle
freigibst. **Lass Gatekeeper aktiviert** – deaktiviere niemals den systemweiten
Gatekeeper-Schutz.

1. Öffne `/Applications` (Programme) und doppelklicke einmal auf **Myoxus**.
   Wenn macOS den Hinweis auf nicht verifizierte Entwickler anzeigt, klicke auf
   **Fertig** oder **Abbrechen** (wähle nicht **In den Papierkorb legen**).
2. Öffne **Systemeinstellungen → Datenschutz & Sicherheit** und scrolle zum
   Abschnitt **Sicherheit**.
3. Klicke neben dem Hinweis, dass `"Myoxus"` blockiert wurde, auf **Dennoch
   öffnen**.
4. Bestätige mit Touch ID oder deinem macOS-Passwort und klicke im
   Bestätigungsdialog auf **Öffnen**.

Weitere Starts dieser installierten Version öffnen sich normal ohne erneute
Rückfrage. Nach einem Upgrade auf ein neueres macOS-Bundle wiederholst du diese
einmalige Freigabe.

### Wechsel von direktem DMG/ZIP zu Homebrew und Cookie-Speicherung unter macOS

War Myoxus zuvor direkt über DMG oder ZIP installiert, funktioniert eine
explizite Übernahme mit `brew install --cask --adopt superions/myoxus/myoxus`
nur dann, wenn die installierte Anwendung exakt mit dem Cask übereinstimmt.
Beende bei einer anderen installierten Version Myoxus und entferne nur das alte
Anwendungs-Bundle, bevor du den Cask installierst. Behalte Anwendungsprofile,
lokale Dokumente, Sitzungen, konfigurierte Server und Aufzeichnungen bei;
verwende **nicht** `--zap`.

Das erste Upgrade auf diese macOS-Cookie-Speicherrichtlinie erfordert einmalig
eine reguläre Anmeldung bei Myoxus. Nachfolgende Neustarts behalten die Sitzung
ohne wiederholte Schlüsselbund-Abfragen bei. Cookies werden ohne zusätzliche
Cookie-Verschlüsselung in einem privaten Profil gespeichert, das auf das
macOS-Benutzerkonto beschränkt ist; Prozesse desselben Benutzerkontos bewegen
sich innerhalb dieser Zugriffsgrenze. Die Abnahme für Aufnahme- und
Transkriptionsfunktionen bleibt davon getrennt und wird durch dieses
Paket-Release nicht beansprucht.

## Installation und Updates unter Windows

Veröffentlichte Windows-Desktop-Releases auf
[GitHub Releases](https://github.com/superions/myoxus/releases) (Tag-Muster
`windows-client-v*`) stellen `x64`-Pakete in zwei Formaten bereit:

- **NSIS-Installer (`myoxus-<version>-stable-windows-x64.exe`):** Empfohlen für
  den täglichen Einsatz. Richtet Verknüpfungen ein und aktiviert automatische
  Stable-Updates über GitHub Releases (mit SHA-512-Prüfung). Bei einer
  Deinstallation werden nur Programmdateien und Systemregistrierung entfernt;
  Benutzerprofile und lokale Dokumente bleiben erhalten.
- **Portables ZIP (`myoxus-<version>-stable-windows-x64.zip`):** In einen
  beliebigen beschreibbaren Ordner entpacken und `Myoxus.exe` ohne Installer
  starten. Portable Builds nutzen keinen integrierten Updater; aktualisiere sie
  manuell durch Ersetzen des entpackten Ordners (deine Profildaten unter
  `%APPDATA%` bleiben erhalten).

Reguläre Windows-Open-Source-Pakete sind **unsigniert** (kein kostenpflichtiges
Authenticode-Zertifikat).

### SHA-256-Prüfsumme unter Windows verifizieren

Lade sowohl das Paket als auch `GITHUB-SHA256SUMS` aus demselben
`windows-client-v*`-Release in denselben Ordner herunter und prüfe den
SHA-256-Hash in PowerShell, bevor du etwas startest:

```powershell
(Get-FileHash .\myoxus-<version>-stable-windows-x64.exe -Algorithm SHA256).Hash.ToLower()
Select-String -Path .\GITHUB-SHA256SUMS -SimpleMatch "myoxus-<version>-stable-windows-x64.exe"
```

Vergewissere dich, dass beide 64-stelligen Hex-Werte Zeichen für Zeichen
übereinstimmen (ersetze `.exe` durch `.zip`, wenn du das portable Archiv
prüfst).

### Erster Start unter Windows (SmartScreen-Freigabe)

Da das Paket unsigniert ist, zeigt Microsoft Defender SmartScreen beim ersten
Start möglicherweise die Meldung **„Der Computer wurde durch Windows
geschützt“** an. **Lass SmartScreen aktiviert** und gib die Datei erst frei,
nachdem du den SHA-256-Wert oben erfolgreich geprüft hast:

1. Starte den verifizierten Installer (oder `Myoxus.exe` aus dem entpackten
   ZIP).
2. Klicke im SmartScreen-Dialog auf **Weitere Informationen**.
3. Prüfe, ob der angezeigte **App**-Dateiname mit der verifizierten Datei
   übereinstimmt, und klicke dann auf **Trotzdem ausführen**.

## Installation und Updates unter Linux

Veröffentlichte Linux-Desktop-Releases auf
[GitHub Releases](https://github.com/superions/myoxus/releases) (Tag-Muster
`linux-client-v*`) stellen Client-Pakete für `x86_64` (`x64`) in drei Formaten
bereit: `.deb`, `.rpm` und `.flatpak`. Sie installieren den
**Electron-Desktop-Client**, nicht den Myoxus-Server.

### SHA-256-Prüfsumme unter Linux verifizieren

Lade das gewünschte Paket zusammen mit `GITHUB-SHA256SUMS` aus demselben
`linux-client-v*`-Release in ein Verzeichnis herunter und verifiziere den
Prüfwert:

```bash
sha256sum --ignore-missing -c GITHUB-SHA256SUMS
```

Prüfe vor der Installation, dass der Befehl für deine heruntergeladene Datei
`OK` meldet.

### Debian und Ubuntu (`.deb` – automatische Stable-Updates)

```bash
sudo apt install ./myoxus-<version>-stable-linux-x64.deb
```

Installierte Stable-`.deb`-Pakete prüfen öffentliche GitHub Releases automatisch
und verifizieren SHA-512-Prüfsummen, bevor Updates eingespielt werden.

### Fedora und RHEL-kompatible Distributionen (`.rpm` – automatische Stable-Updates)

```bash
sudo dnf install ./myoxus-<version>-stable-linux-x64.rpm
```

Installierte Stable-`.rpm`-Pakete prüfen öffentliche GitHub Releases automatisch
und verifizieren SHA-512-Prüfsummen, bevor Updates eingespielt werden.

### Flatpak (`.flatpak` – extern verwaltet)

```bash
flatpak install --user ./myoxus-<version>-stable-linux-x64.flatpak
flatpak run org.myoxus.desktop
```

Flatpak-Builds laufen in der Flatpak-Sandbox und werden extern verwaltet; der
integrierte App-Updater ist absichtlich deaktiviert. Aktualisiere Myoxus, indem
du ein neueres `.flatpak`-Paket über Flatpak installierst – dein Profil,
konfigurierte Server und lokale Dokumente bleiben erhalten.

## KI-Agenten-Plugins

Self-Hosting-Releases auf GitHub enthalten zwei herunterladbare Plugin-Archive
samt zugehöriger `.sha256`-Prüfsummendatei (zusätzlich in `GITHUB-SHA256SUMS`
aufgeführt):

- `myoxus-antigravity-plugin-<version>.zip` (+ `.sha256`) für Google Antigravity
- `myoxus-codex-plugin-<version>.zip` (+ `.sha256`) für OpenAI Codex Desktop

Beide Plugins verbinden sich direkt von deinem Rechner per OAuth-2.0-MCP mit
deinem eigenen Myoxus-Server. Es ist kein zentrales Relay und kein
Anbieter-Vermittlungsdienst zwischengeschaltet; siehe die
[Datenschutzhinweise (Deutsch)](../privacy/de.md) (weitere Sprachen in der
[Datenschutz-Übersicht](../privacy/README.md)) sowie die
[2-Minuten-Anleitung für MCP-KI-Clients (Englisch)](../../ops/integrations/mcp/README.md)
mit Einrichtungsanleitungen für Antigravity, Codex, Claude Code, Claude Desktop,
VS Code / GitHub Copilot und Cursor.

### Voraussetzungen für Server und Client

- **Myoxus-Server:** **0.42.9 oder neuer**, erreichbar über HTTPS, mit durch
  die Server-Administration aktivierten Optionen `mcp.enabled` und
  `mcp.oauth.enabled`.
- **Antigravity:** Antigravity Desktop mit lokal verfügbarer `agy`-CLI.
- **Codex:** Codex Desktop mit aktivierter lokaler Ausführung und installierter
  lokaler `codex`-CLI (`codex mcp add` / `codex mcp login`).

### Installation in Antigravity aus einem Release-ZIP

Lade `myoxus-antigravity-plugin-<version>.zip` und die zugehörige `.sha256`-Datei
aus dem ausgewählten GitHub-Release herunter, prüfe die Prüfsumme, entpacke das
Archiv in ein lokales Verzeichnis und installiere das Plugin aus diesem Ordner:

```bash
sha256sum -c myoxus-antigravity-plugin-<version>.zip.sha256
unzip myoxus-antigravity-plugin-<version>.zip -d myoxus-antigravity-plugin
agy plugin install ./myoxus-antigravity-plugin
```

Nutze unter macOS
`shasum -a 256 -c myoxus-antigravity-plugin-<version>.zip.sha256`, falls
`sha256sum` nicht installiert ist. Wenn Antigravity nach `MYOXUS_HOST` fragt,
gib den Hostnamen deines Servers ohne `https://` und ohne abschließenden
Schrägstrich ein (zum Beispiel `myoxus.example.com`).

### Installation in Codex Desktop aus einem Release-ZIP

Lade `myoxus-codex-plugin-<version>.zip` und die zugehörige `.sha256`-Datei aus
dem ausgewählten GitHub-Release herunter, prüfe die Prüfsumme und entpacke das
Archiv in dein lokales Codex-Plugin-Verzeichnis. Starte danach einen Chat mit
aktiviertem Plugin, sodass der mitgelieferte Einrichtungs-Skill dich durch
`codex mcp add` und die OAuth-Anmeldung an deinem Myoxus-Server führt.
