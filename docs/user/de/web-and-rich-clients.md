<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Web- und Rich-Clients

[Dokumentation](../../README.md) / [Benutzerdokumentation](./README.md) · [English](../web-and-rich-clients.md)

**Wähle Browser-Web für den unmittelbaren Zugriff auf deinen
Server-Arbeitsbereich; wähle den Electron-Rich-Client, wenn Desktop-Integration
und eingeschränktes Offline-Arbeiten wichtig sind.** Beide nutzen denselben
maßgeblichen Server für gemeinsame Produktfunktionen.

Der Selbstbetrieb startet mit Server, Browser-Web und Admin. Desktop-Releases
erscheinen unabhängig je Plattform; unter [Downloads](./downloads.md) findest du
veröffentlichte Plattformen, Befehle zur SHA-256-Prüfung, Schritte für die
Freigabe beim ersten Start sowie Update-Wege für macOS (Homebrew Cask &
DMG/ZIP), Windows (NSIS & portables ZIP) und Linux (DEB, RPM & Flatpak).

| Frage                                                  | Browser-Web                                              | Electron-Desktop-Rich-Client                                                                                     |
| ------------------------------------------------------ | -------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------- |
| Wie starte ich?                                        | Die bereitgestellte Web-Anwendung im Browser öffnen      | Ein verfügbares Release-Paket installieren oder den Desktop-Client selbst bauen                                  |
| Wo liegen gemeinsame Daten und Regeln?                 | Auf deinem Myoxus-Server                                 | Auf demselben Myoxus-Server für servergestützte Arbeitsbereiche                                                  |
| Wo kann ich lokale Dokumentarbeit speichern?           | Server-Arbeitsbereiche über den Browser                  | Native lokale Arbeitsbereiche und der Desktop-Dokumentspeicher                                                   |
| Kann ich offline arbeiten?                             | Serververbindung erforderlich                            | Eingeschränkt: lokale Inhalte und bereits lokal zwischengespeicherte Dokumentinhalte                             |
| Wie nutze ich gemeinsame Datenbanken?                  | Über den Server                                          | Über denselben Server                                                                                            |
| Was gilt für Veröffentlichung, PDFs und Integrationen? | Setzen den Server und ggf. konfigurierte Anbieter voraus | Es gilt dieselbe Voraussetzung                                                                                   |
| Wie erfolgt die Integration ins Betriebssystem?        | Browser-Funktionen und Downloads                         | Desktop-Fenster/-Tabs, Anwendungsmenüs, native Dateidialoge, nativer Speicher und konfigurierte OS-Integrationen |
| Wie kommen Updates an?                                 | Die Administration aktualisiert das Web-Frontend         | Über Paket-/Update-Quelle; Verfügbarkeit richtet sich nach den jeweiligen Release-Hinweisen                      |
| Wo liegt der aktuelle Schwerpunkt?                     | Nutzung im Desktop-Browser                               | Electron-Desktop; mobile Clients liegen außerhalb des aktuellen Release-Umfangs                                  |

![Browser-Web und der Electron-Rich-Client teilen sich einen Rust-Server; Electron ergänzt native Integration und eingeschränktes Offline-Arbeiten](../../assets/user/client-model.svg)

<details>
<summary>Auf dieser Seite</summary>

- [Warum Myoxus Client ↔ Server an erste Stelle setzt](#warum-myoxus-client--server-an-erste-stelle-setzt)
- [Browser-Web: der direkte Weg in den gemeinsamen Arbeitsbereich](#browser-web-der-direkte-weg-in-den-gemeinsamen-arbeitsbereich)
- [Rich Clients: der gemeinsame Arbeitsbereich mit Desktop-Funktionen](#rich-clients-der-gemeinsame-arbeitsbereich-mit-desktop-funktionen)
- [Server ↔ Desktop: Kompatibilität und Support-Richtlinie](#server--desktop-kompatibilität-und-support-richtlinie)
- [Ein Client-Modell für alle Betriebsgrößen](#ein-client-modell-für-alle-betriebsgrößen)
- [Was „eingeschränkt offline“ konkret bedeutet](#was-eingeschränkt-offline-konkret-bedeutet)
- [Mobile Clients: Beiträge willkommen](#mobile-clients-beiträge-willkommen)

</details>

## Warum Myoxus Client ↔ Server an erste Stelle setzt

Myoxus verankert maßgebliche gemeinsame Daten und Geschäftslogik bewusst in
seinem ausgereiften Rust-Server. Browser-Web, Electron und authentifizierte
Werkzeuge greifen auf dieselben Fähigkeiten zu, sodass jeder Client auf
derselben verwalteten Grundlage arbeitet.

**Der zentrale Vorteil ist der verlässlich gesteuerte Einsatz in Organisationen
und Unternehmen.** Gemeinsame Berechtigungen, freigegebene Vorlagen, ein
einheitliches Erscheinungsbild und professionelle Dokumentproduktion brauchen
eine gemeinsame Instanz. Server und Admin-Frontend von Myoxus ermöglichen es,
diese Standards zentral zu pflegen und gleichermaßen auf Web- und Rich-Clients
anzuwenden.

Die Vorlagen-Registry unterstützt veröffentlichte Revisionen,
Arbeitsbereichs-Zuweisungen, das Festpinnen von Revisionen sowie explizite
Update-Modi. Zentrale Typst-Vorlagen, Schriftarten und Dokument-Branding halten
Exportstandards unabhängig von einzelnen Endgeräten einheitlich. Serverseitige
Datenbanken und Hintergrunddienste teilen dieselben verbindlichen Regeln. Eine
Organisation kann all diese Fähigkeiten verwalten, ohne jeden Arbeitsplatz wie
eine eigenständige Produktinstallation betreuen zu müssen.

Das Client-Server-Modell bündelt gemeinsame Regeln in diesem ausgereiften
Rust-Kern, während sich die Clients auf Bedienung, Bearbeitung und sinnvolle
lokale Speicherung konzentrieren. Siehe
[Einsatz im Unternehmen](./features-in-depth.md#einsatz-im-unternehmen-standards-zentral-pflegen)
und [Vorlagen-Registry (Englisch)](../../ops/integrations/template-registry.md).

| Aspekt                              | Ansatz und Vorteil von Myoxus                                           | Vollständiger Local-First-Ansatz                                                     |
| ----------------------------------- | ----------------------------------------------------------------------- | ------------------------------------------------------------------------------------ |
| **Zentrale Steuerung (Governance)** | Eine Admin-/Server-Instanz für gemeinsame Zugriffsrechte und Standards  | Erfordert zusätzlich zur Geräteunabhängigkeit einen eigenen Governance-Dienst        |
| **Vorlagen und Branding**           | Zentrale Revisionen, Zuweisungen, Schriftarten und Ausgabekonfiguration | Benötigt eine gesonderte Verteilungs- und Update-Strategie                           |
| **Gemeinsame Datensätze & Rechte**  | Einheitliche Abfragen, Validierung und aktuelle Zugriffsprüfungen       | Erfordert Replikat-Abgleich und Regeln für getrennte Zugriffe                        |
| **Hintergrund-Abläufe**             | Jobs und Integrationen laufen unabhängig von geöffneten Clients         | Gerätegebundene Arbeit hängt von Verfügbarkeit ab oder braucht einen Dienst          |
| **Veröffentlichung und PDF**        | Gemeinsame Vorlagen, Schriftarten und Auslieferungs-Pipeline            | Lokale Ausgabe kann von Geräteressourcen und Programmversion abhängen                |
| **Diagnose und Wiederherstellung**  | Zentrale Betriebssignale und maßgebliche Backups                        | Zustand und Wiederherstellung verteilen sich über Geräte, Warteschlangen und Dienste |
| **Konnektivität**                   | Gemeinsame Serverdienste plus eingeschränktes natives Offline-Arbeiten  | Lokale Arbeit läuft auch über längere Offline-Phasen hinweg weiter                   |

Diese Balance verbindet einen ausgereiften gemeinsamen Server mit
kollaborativer Bearbeitung und nativer lokaler Speicherung. Sie spiegelt unsere
Architekturprioritäten wider: zentrale Steuerung, verlässliche gemeinsame Regeln
und praxisnahe Desktop-Funktionen.

Die [Deployment-Übersicht (Englisch)](../../../README.md#from-one-host-to-an-enterprise-cluster)
zeigt, wie dieselbe Anwendung von einer Einzelhost-Installation auf getrennte
Datendienste und mehrere Anwendungsknoten wächst.

## Browser-Web: der direkte Weg in den gemeinsamen Arbeitsbereich

Browser-Web öffnet Arbeitsbereiche direkt auf dem gewählten Myoxus-Server.
Identität, Zugriffsrechte und maßgeblicher Produktzustand bleiben bei der
Server-Installation; dauerhafter lokaler Arbeitsbereichsspeicher ist Sache des
Rich Clients.

Damit eignet sich Browser-Web besonders für gemeinsam genutzte Rechner oder
Umgebungen, in denen kein Desktop-Paket installiert werden soll. Die
Administration pflegt das bereitgestellte Frontend; beim Laden erhalten alle
Nutzenden automatisch den aktuellen Stand.

Wenn die Verbindung unterbrochen wird, verbinde dich erneut und prüfe vor dem
Schließen wichtiger Arbeit oder dem Wechsel auf ein anderes Gerät, ob alles
synchronisiert ist. Browser-Web arbeitet ausschließlich mit
Server-Arbeitsbereichen; dauerhafter lokaler Arbeitsbereichsspeicher gehört zum
Rich Client.

Das [Benutzerhandbuch](../handbook/de/index.md) erklärt den regulären Umgang mit
Dokumenten und Arbeitsbereichen. Das Admin-Frontend bietet die
Desktop-Administration für dieselbe Installation.

## Rich Clients: der gemeinsame Arbeitsbereich mit Desktop-Funktionen

„Rich Client“ bezeichnet derzeit vor allem die Electron-Desktop-Anwendung. Sie
bringt deinen Arbeitsbereich als installierte Anwendung auf den Rechner – mit
Desktop-Fenstern und -Tabs, Anwendungsmenüs, nativen Dateidialogen und lokalem
SQLite-Speicher. Weitere Betriebssystemfunktionen und Installationsschritte
beschreiben die [veröffentlichten Release-Hinweise](./downloads.md) für deine
Plattform.

Für einen servergestützten Arbeitsbereich bleibt die Desktop-App ein Client
desselben Servers wie Browser-Web. Lokaler Speicher unterstützt die
Dokument-Engine und Desktop-Abläufe; er verlagert keine
Datenbank-Geschäftslogik, Berechtigungen oder Veröffentlichungsrechte auf das
Endgerät.

Installations- und Update-Hinweise gelten jeweils für das ausgewählte
Plattform-Release:

- **Unsignierte bzw. ad-hoc-signierte Open-Source-Pakete:** Reguläre
  Windows-Pakete sind unsigniert (ohne kostenpflichtiges
  Authenticode-Zertifikat) und reguläre macOS-Pakete sind ad-hoc-signiert (ohne
  kostenpflichtige Apple Developer ID oder Notarisierung). Prüfe Downloads
  immer gegen `GITHUB-SHA256SUMS` und folge den plattformspezifischen
  Freigabeschritten beim ersten Start unter [Downloads](./downloads.md), während
  Gatekeeper und SmartScreen aktiviert bleiben.
- **Update-Wege je Format:** Stable-Pakete für Linux (`.deb`/`.rpm`) und
  Windows (NSIS) unterstützen automatische, prüfsummenverifizierte Updates über
  öffentliche GitHub Releases. macOS nutzt den externen, prüfsummengepinnten
  Homebrew Cask (oder direktes Ersetzen per DMG/ZIP) ohne nativen App-Updater;
  Linux Flatpak und das portable Windows-ZIP werden ebenfalls extern verwaltet
  bzw. manuell aktualisiert. Siehe
  [Installation und Updates unter macOS](./downloads.md#installation-und-updates-unter-macos),
  [Installation und Updates unter Windows](./downloads.md#installation-und-updates-unter-windows)
  oder
  [Installation und Updates unter Linux](./downloads.md#installation-und-updates-unter-linux).
- **Nicht blockierender Kompatibilitätshinweis (Server ↔ Desktop):** Ein
  Myoxus-Server veröffentlicht seine Protokoll-Mindestversion
  (`minDesktopVersion` und `minWebSocketProtocolVersion`, aktuell `"0.41.5"`)
  unabhängig von der Server-Release-Nummer über `GET /info` und das
  GraphQL-Feld `serverConfig.clientCompatibility`. Ist dein installierter
  Electron-Client älter als `minDesktopVersion`, blendet die Desktop-App ein
  ruhiges, nicht blockierendes Update-Banner ein und lässt Profile, Sitzungen
  sowie lokale Dokumente unangetastet. Neuere Desktop-Clients bleiben umgekehrt
  abwärtskompatibel zu älteren `0.42.x`-Servern, die das Feld
  `clientCompatibility` noch nicht ausliefern.

## Server ↔ Desktop: Kompatibilität und Support-Richtlinie

| Client / Oberfläche                                                | Server-Linie                                       | Erwartetes Verhalten                                                                                                                                         |
| :----------------------------------------------------------------- | :------------------------------------------------- | :----------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Browser-Web & Admin**                                            | Passendes Server-Release                           | Wird durch die Administration gemeinsam mit dem Server bereitgestellt; Nutzende erhalten beim Laden die bereitgestellte Version.                             |
| **Electron Desktop (`>= minDesktopVersion`, aktuell `>= 0.41.5`)** | `0.42.x` oder `1.x`                                | Vollständig kompatibel ohne Update-Aufforderung.                                                                                                             |
| **Electron Desktop (`< minDesktopVersion`)**                       | `0.42.x` oder `1.x`                                | Zeigt ein nicht blockierendes Update-Banner, ohne Profile, Sitzungen oder lokale Arbeit zu entfernen; Socket.IO-Sync erzwingt `minWebSocketProtocolVersion`. |
| **Neuerer Electron Desktop**                                       | Älterer `0.42.x`-Server ohne `clientCompatibility` | Verbindet sich normal ohne Kompatibilitäts-Banner.                                                                                                           |

- **Wartungsfenster:** Myoxus ist ein unabhängiges Open-Source-Projekt ohne
  kommerzielles SLA. Sicherheits- und Fehlerbehebungen richten sich auf die
  aktuelle Minor-Release-Linie (die aktive `v1.x`-Linie); ältere Minor-Linien
  erhalten keine Rückportierungen. Siehe
  [SECURITY.md (Englisch)](../../../SECURITY.md) und
  [Release-Support & Kompatibilität (Englisch)](../../ops/release/README.md#support-window-and-server--desktop-compatibility).
- **Upgrade von `0.42.x` auf `1.0.0`:** Selbstbetreiber, die bestehende
  `0.42.x`-Server aktualisieren, behalten über die vorwärtsgerichtete
  Migrationskette ab Baseline `1000` alle Arbeitsbereiche, Dokumente,
  Datenbanken und Anhänge unverändert bei; siehe die Umstellungsregeln im
  Runbook
  [Upgrade von 0.42.x auf 1.0.0 (Englisch)](../../ops/runbooks/database-and-migrations.md#upgrading-from-042x-to-100).

## Ein Client-Modell für alle Betriebsgrößen

Web- und Rich-Clients verbinden sich mit derselben logischen Myoxus-Installation
– unabhängig davon, ob sie auf einem einzelnen selbst betriebenen Host, auf
Linux-VMs oder über mehrere API-Container in einer Private Cloud läuft. In
einer Multi-Instanz-Umgebung greifen Clients über den gemeinsamen öffentlichen
Origin zu; der Load Balancer verteilt Anfragen auf Anwendungsknoten, die sich
PostgreSQL 18 (16+ unterstützt), Valkey 9 (Redis 8+ kompatibel) und
Blob-Speicher teilen. Zusätzliche Knoten bewahren zentrale Vorlagen sowie das
Zugriffsmodell und verändern die Offline-Grenzen der Clients nicht.

Siehe [Skalierungsübersicht und Diagramme (Englisch)](../../ops/deployment/scaling.md),
[Betriebshandbuch (Englisch)](../../ops/README.md),
[Deployment-Leitfaden (Englisch)](../../ops/deployment/README.md) und
[Multi-Instanz-Betrieb (Englisch)](../../ops/deployment/multi-instance.md).

## Was „eingeschränkt offline“ konkret bedeutet

Der Rich Client unterstützt zwei lokale Dokumentkontexte:

| Kontext                                        | Offline-Nutzung                                                                                    | Verbindung zum Server                                                                                     |
| ---------------------------------------------- | -------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------- |
| **Nativer lokaler Arbeitsbereich**             | Gerätegebundene Dokumente folgen einem eigenen lokalen Speicher-Lebenszyklus                       | Lokale Arbeit bleibt getrennt von einem Server-Arbeitsbereich                                             |
| **Server-Arbeitsbereich mit lokalem Speicher** | Bereits auf dem Gerät vorhandene Dokumente und Anhänge unterstützen begrenztes getrenntes Arbeiten | Nach dem Wiederverbinden werden ausstehende Änderungen mit dem maßgeblichen Arbeitsbereich synchronisiert |

Live-Zusammenarbeit, servergestützte Datenbanken, aktuelle Zugriffsprüfungen,
Suche, HTML-Veröffentlichung, Typst-PDF-Produktion und Hintergrund-Integrationen
nutzen die jeweiligen Serverdienste. Prüfe vor dem Offline-Arbeiten, ob die
benötigten Dokumente und Anhänge lokal vorliegen, verbinde dich anschließend
wieder und vergewissere dich, dass die Synchronisation abgeschlossen ist.

**Dein eigenes Netz funktioniert auch ohne öffentliches Internet weiter.**
Clients können einen erreichbaren Myoxus-Server im lokalen Netzwerk nutzen;
konfigurierte externe Integrationen richten sich nach der Erreichbarkeit der
jeweiligen Anbieter.

Sichere rein lokale Inhalte selbst und folge dem
[Backup- und Export-Leitfaden (Englisch)](../../ops/data/backup-and-restore.md)
für Server-Wiederherstellung und Datenaustausch.

## Mobile Clients: Beiträge willkommen

Mobile Clients bilden **derzeit keinen Entwicklungsschwerpunkt**. Der aktuelle
Release-Fokus liegt auf Browser-Web und Electron-Desktop.

Beiträge von Mitwirkenden mit Interesse an mobiler Umsetzung,
Plattform-Integration, Barrierefreiheit und Dokumentation sind willkommen.
Starte mit [Contributing (Englisch)](../../../CONTRIBUTING.md) und stimme einen
konkreten Zuschnitt ab, der zum serverzentrierten Produktmodell passt.
