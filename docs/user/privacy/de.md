<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Datenschutz & Datenkontrolle (Deutsch)

[Dokumentation](../../README.md) / [Benutzerhandbücher](../README.md) / [Datenschutz-Übersicht](./README.md)

**Sprachen:** [English](./en.md) · **Deutsch** · [Français](./fr.md) · [Español](./es.md) · [Italiano](./it.md)

> [!IMPORTANT]
> **Keine Datenverarbeitung durch das Myoxus-Projekt.**
> Weder das Open-Source-Projekt **Myoxus** noch die Autoren und Herausgeber der
> offiziellen Plugins für **Google Antigravity** und **OpenAI Codex** betreiben
> einen zentralen Server, ein Relay, ein Benutzerverzeichnis, einen
> Telemetrie-Dienst oder einen Token-Broker. **Wir erheben, empfangen, speichern
> oder verarbeiten zu keinem Zeitpunkt personenbezogene Daten, Zugangsdaten,
> Workspaces oder Dokumente** aus Ihrer Myoxus-Installation oder bei der Nutzung
> der Plugins. Jede Myoxus-Instanz wird eigenständig durch ihren jeweiligen
> Betreiber betrieben, der alleiniger Verantwortlicher im Sinne der DSGVO
> (Art. 4 Nr. 7) ist.

## 1. Geltungsbereich dieses Hinweises

Diese Datenschutzinformation erklärt verständlich, wie Myoxus und die
offiziellen Plugins mit Daten umgehen und wer nach der
Datenschutz-Grundverordnung (Verordnung (EU) 2016/679 – DSGVO) verantwortlich
ist:

- die selbst gehostete **Myoxus**-Software (Rust-Server, Browser Web, Admin und
  Desktop-Clients unter der Lizenz `AGPL-3.0-or-later`) sowie
- die offiziellen **Myoxus-Agent-Plugins** für **Google Antigravity** und
  **OpenAI Codex** (Anbindung über Model Context Protocol / Streamable HTTP mit
  OAuth 2.0).

Da Myoxus eine reine selbst gehostete Software und kein zentraler Cloud-Dienst
ist, **ersetzt dieser Hinweis nicht** die Pflichtinformationen gemäß Art. 13/14
DSGVO des jeweiligen Betreibers Ihrer konkreten Myoxus-Instanz.

## 2. Rollenverteilung und Verantwortlichkeit nach der DSGVO

| Akteur                                          | Rolle nach DSGVO                                        | Verarbeitete Daten                                                                                                                                                                |
| ----------------------------------------------- | ------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Myoxus-Projekt & Plugin-Herausgeber**         | **Weder Verantwortlicher noch Auftragsverarbeiter**     | **Keine.** Kein zentraler Server, keine Telemetrie an das Projekt, kein Zugangsdaten-Relay, keinerlei Zugriff auf selbst gehostete Installationen.                                |
| **Betreiber Ihrer Myoxus-Instanz**              | **Alleiniger Verantwortlicher** (Art. 4 Nr. 7 DSGVO)    | Benutzerkonten, Anmeldesitzungen, Workspaces, Dokumente, Anhänge, OAuth-Freigaben, Server-Logs, ggf. instanzinterne Telemetrie (verbleibt allein in Ihrer Datenbank) und Backups. |
| **Ihr gewählter KI-Client / KI-Modellanbieter** | **Eigenständiger Dritter** (eigene Datenschutzhinweise) | Eingaben sowie Dokumentinhalte oder Metadaten, die Sie über Antigravity, Codex oder einen anderen MCP-Client aktiv in eine KI-Sitzung abrufen.                                    |

### Warum Myoxus weder Verantwortlicher noch Auftragsverarbeiter ist

Verantwortlicher im Sinne von Art. 4 Nr. 7 DSGVO ist die Stelle, die über Zwecke
und Mittel der Verarbeitung personenbezogener Daten entscheidet;
Auftragsverarbeiter nach Art. 28 DSGVO ist, wer personenbezogene Daten im
Auftrag des Verantwortlichen verarbeitet. Das Myoxus-Projekt stellt lediglich
Quellcode, Container-Images, Client-Pakete und Plugin-Pakete bereit, die
ausschließlich auf der Infrastruktur des jeweiligen Betreibers sowie auf Ihrem
eigenen Endgerät ausgeführt werden. Es fließt keinerlei Nutz- oder
Betriebsdatenverkehr an das Myoxus-Projekt, und das Myoxus-Projekt führt
weder Profiling noch automatisierte Entscheidungen im Einzelfall (Art. 22 DSGVO)
durch.

## 3. Datenverarbeitung bei Nutzung der offiziellen Plugins (Antigravity & Codex)

Wenn Sie das offizielle Myoxus-Plugin in **Google Antigravity** oder **OpenAI
Codex** installieren und verwenden, verbindet sich Ihr Client direkt mit Ihrem
Server:

- **Direkte HTTPS-Verbindung:** Ihr lokaler KI-Client verbindet sich direkt mit
  Ihrem konfigurierten Myoxus-Server (`https://<ihr-host>/mcp`) bei aktiver
  TLS-Zertifikatsprüfung. Es ist kein von Myoxus betriebener Proxy, kein Gateway
  und kein zentrales Verzeichnis zwischengeschaltet.
- **Kein gebündelter lokaler Server:** Keines der beiden Plugins installiert
  einen lokalen Hintergrunddienst oder ein verstecktes Erfassungsskript.
- **Instanzlokale OAuth-2.0-Anmeldung:** Anmeldung und Einwilligung (Consent)
  erfolgen ausschließlich auf den serverseitig gerenderten Seiten Ihrer eigenen
  Myoxus-Instanz über OAuth 2.0 mit `S256`-PKCE, RFC-8707-`resource`-Bindung und
  Client ID Metadata Documents (CIMD). Die Plugins fragen niemals Passwörter,
  Sitzungs-Cookies oder manuelle API-Keys im Chat ab.
- **Datenminimierung und Least Privilege (Art. 5 Abs. 1 lit. c, Art. 25 DSGVO):**
  - Standardmäßig wird ausschließlich **Lesezugriff** gewährt (`read:workspaces`,
    `read:docs`).
  - Das Erstellen oder Bearbeiten von Dokumenten (`write:docs`) erfordert eine
    ausdrückliche, gesonderte Freigabe durch Sie.
  - Administrative Berechtigungen (Benutzer- oder Organisationsverwaltung) sind
    von MCP-OAuth vollständig ausgeschlossen.
  - Jeder MCP-Tool-Aufruf prüft serverseitig Ihre aktuellen Workspace- und
    Dokument-Berechtigungen.
- **Speicherort der Zugangsdaten:**
  - **Auf Ihrem Gerät:** Ihr KI-Client (Antigravity oder Codex) speichert die
    ausgestellten OAuth-Access- und Refresh-Tokens lokal in seinem eigenen
    Credential-Speicher.
  - **Auf Ihrer Myoxus-Instanz:** Ausschließlich Ihre Instanz speichert gehashte
    Einmal-Autorisierungscodes (5 Minuten Gültigkeit), gehashte kurzlebige
    Access-Tokens (1 Stunde Gültigkeit), Freigabe-Metadaten (verifizierter
    Client-Name, gewährte Scopes, feste 30-Tage-Laufzeit) sowie gehashte,
    rotierende Refresh-Tokens in Verbindung mit Ihrem Benutzerkonto
    (`api_keys`). Klartext-Tokens werden weder gespeichert noch in
    Anwendungsprotokolle geschrieben.
- **Weitergabe an Ihren gewählten KI-Anbieter & Drittlandtransfers (Art. 44–49 DSGVO):**
  Durch den direkten Transport zwischen Ihrem Client und Ihrer Myoxus-Instanz
  erhält das Myoxus-Projekt keinerlei Einblick in Ihre Inhalte und löst selbst
  keinerlei Drittlandübermittlung aus. Beachten Sie jedoch, dass Dokumenttitel,
  Auszüge, Metadaten oder vollständige Dokumentinhalte, die Ihr KI-Client im
  Rahmen einer Unterhaltung abruft, von diesem Client an den von Ihnen
  gewählten KI-Modellanbieter (z. B. Google oder OpenAI) gemäß dessen eigenen
  Datenschutzbedingungen, Auftragsverarbeitungsvereinbarungen und
  Übermittlungsgarantien übermittelt werden. Prüfen Sie vor dem Verbinden
  sensibler Workspaces, ob Ihr gewählter KI-Anbieter für diese Daten freigegeben
  ist.

## 4. Sofortiger Widerruf und volle Kontrolle (Art. 7 Abs. 3 DSGVO)

Sie behalten jederzeit die vollständige Kontrolle über jede verbundene
KI-Anwendung:

1. **Serverseitiges Trennen (sofortige Wirkung):** Öffnen Sie auf Ihrer
   Myoxus-Instanz `https://<ihr-host>/api/auth/mcp/oauth/connections` und
   klicken Sie neben dem Client auf **Trennen** (in englischer Sprache
   **Disconnect**). Access- und Refresh-Tokens werden sofort ungültig (diese
   Seite bleibt auch dann erreichbar, wenn der Admin `mcp.oauth.enabled` später
   deaktiviert).
2. **Clientseitiges Abmelden:** Nutzen Sie in Antigravity die Funktion **Sign
   out** oder in Codex `codex mcp logout myoxus` bzw. `codex mcp remove myoxus`,
   um lokal gespeicherte Tokens zu entfernen.
3. **Sofort-Abschaltung durch den Admin:** Der Betreiber Ihrer Instanz kann
   `mcp.oauth.enabled` oder `mcp.enabled` im Myoxus-Admin (**AI → MCP**) live
   und ohne Neustart abschalten und damit alle OAuth-MCP-Zugriffe unmittelbar
   sperren.

## 5. Ihre Rechte nach der DSGVO

Nach der DSGVO (Verordnung (EU) 2016/679) stehen betroffenen Personen
grundsätzlich folgende Rechte zu:

- **Recht auf Auskunft** (Art. 15 DSGVO)
- **Recht auf Berichtigung** (Art. 16 DSGVO)
- **Recht auf Löschung** (Art. 17 DSGVO)
- **Recht auf Einschränkung der Verarbeitung** (Art. 18 DSGVO)
- **Recht auf Datenübertragbarkeit** (Art. 20 DSGVO)
- **Widerspruchsrecht** (Art. 21 DSGVO)
- **Recht auf jederzeitigen Widerruf einer Einwilligung** mit Wirkung für die
  Zukunft (Art. 7 Abs. 3 DSGVO)
- **Beschwerderecht bei einer Datenschutz-Aufsichtsbehörde** (Art. 77 DSGVO)

**An wen Sie sich wenden:** Da das Myoxus-Projekt keinerlei Benutzerdaten
speichert und keinen technischen Zugriff auf selbst gehostete Installationen
hat, richten Sie sämtliche Betroffenenanfragen (Auskunft, Export, Berichtigung,
Löschung, Widerspruch sowie Fragen zu Rechtsgrundlagen und Speicherfristen)
bitte **direkt an den Betreiber Ihrer Myoxus-Instanz**. Für Datenverarbeitungen
innerhalb Ihres KI-Chats wenden Sie sich bitte an den Betreiber Ihres gewählten
KI-Clients bzw. KI-Modellanbieters.

## 6. Aufruf öffentlicher Dokumentation und Releases auf GitHub

Wenn Sie diese Dokumentation lesen, den Quellcode einsehen oder Releases über
GitHub (`https://github.com/superions/myoxus`) herunterladen, verarbeitet GitHub
als eigenständiger Diensteanbieter übliche Zugriffsdaten (z. B. IP-Adresse und
HTTP-Header) nach Maßgabe der Datenschutzerklärung von GitHub. Auch hierbei ist
kein von Myoxus betriebener Server beteiligt.

## 7. Technische Hinweise für Instanzbetreiber

Wenn Sie eine eigene Myoxus-Instanz betreiben und Betroffenenanfragen
(DSGVO-Export, Löschung, Telemetrie-Steuerung, Sicherheitsmaßnahmen) technisch
umsetzen möchten, finden Sie die vollständige Betreiber-Dokumentation im
[Betreiber-Leitfaden zu Datenschutz-Operationen (Englisch)](../../ops/security/privacy.md).

---

_Hinweis: Dieses Dokument erklärt den Datenfluss und die Zuständigkeiten nach
der DSGVO für die Myoxus-Software und die offiziellen Plugins. Es stellt keine
individuelle Rechtsberatung dar und ersetzt nicht die instanzspezifische
Datenschutzerklärung, die jeder Betreiber gemäß Art. 13/14 DSGVO für seine
Installation bereitstellen muss._
