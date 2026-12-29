<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Konto, Sicherheit und Integrationen

[Dokumentation](../../README.md) / [Benutzerdokumentation](./README.md) · [English](../account-and-integrations.md)

Schütze dein Konto mit Zwei-Faktor-Authentifizierung, Passkeys und
Sitzungsverwaltung, passe Themes, Sprache und Benachrichtigungen an deinen
Alltag an und verbinde **Git-Sync**, **CalDAV / Google Kalender**, den
optionalen **KI-Assistenten** sowie **MCP-KI-Clients**.

| Abschnitt                                                                                                           | Inhalt                                                                                     |
| ------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| [Kontoprofil, 2FA, Passkeys und Sitzungen](#kontoprofil-2fa-passkeys-und-sitzungen)                                 | TOTP-Authenticator + 10 Wiederherstellungscodes, WebAuthn-Passkeys und aktive Sitzungen    |
| [Erscheinungsbild, Sprache, Editor und Benachrichtigungen](#erscheinungsbild-sprache-editor-und-benachrichtigungen) | Hell/Dunkel/System-Sync, 16 Städte-Themes, DE/EN/FR/ES, Hover-Vorschau und Posteingang     |
| [Git-Sync für Teams im Arbeitsbereich](#git-sync-für-teams-im-arbeitsbereich)                                       | Bidirektionaler Markdown-/Office-/Ordner-Abgleich und servergeführte Konfliktlösung        |
| [Kalender-Synchronisation (CalDAV und Google Kalender)](#kalender-synchronisation-caldav-und-google-kalender)       | Externe Konten verknüpfen, 15-Minuten-Abgleich, Erinnerungen und Rückschreiben             |
| [KI-Assistent und Arbeitsbereichs-Chat](#ki-assistent-und-arbeitsbereichs-chat)                                     | Striktes 4-Stufen-Opt-in, Chat-Kontext, Inline-Aktionen und Anbieter-Transparenz           |
| [MCP und KI-Agenten-Zugang](#mcp-und-ki-agenten-zugang)                                                             | OAuth 2.0 und persönliche API-Schlüssel für Antigravity, Codex, Claude, Cursor und VS Code |
| [Barrierefreiheit und Lesekomfort](#barrierefreiheit-und-lesekomfort)                                               | WCAG 2.1 AA, Tastaturbedienung, Fokusmodus und Lesemodus                                   |

## Kontoprofil, 2FA, Passkeys und Sitzungen

Öffne dein Profilbild unten links → **Kontoeinstellungen → Konto**:

- **Profil & Zugangsdaten:** Ändere Anzeigenamen (bis 64 Zeichen) und
  Profilbild (`gif`, `jpeg`, `png`, `svg`), bestätige oder ändere deine
  E-Mail-Adresse _(erfordert Server-SMTP)_ oder setze ein neues Passwort
  _(beendet sofort alle bestehenden Sitzungen)_.
- **Konto löschen (Gefahrenbereich):** Löscht dauerhaft dein Konto, Sitzungen,
  API-Schlüssel und allein gehaltene Arbeitsbereiche (gemeinsame Arbeitsbereiche
  bleiben für übrige Mitglieder bestehen). Erfordert das Eintippen deiner
  genauen E-Mail-Adresse.

### Zwei-Faktor-Authentifizierung (TOTP-MFA)

Unter **Konto → Sicherheit**:

1. Klicke auf **Einrichten**, um einen **lokal im Browser erzeugten QR-Code**
   (wird nie an externe Dienste gesendet) sowie den manuellen Base32-Schlüssel
   anzuzeigen.
2. Scanne ihn mit einer gängigen Authenticator-App (6-stellige 30-Sekunden-Codes
   nach RFC 6238) und bestätige mit dem aktuellen Code.
3. Sichere sofort deine **10 einmaligen Wiederherstellungscodes** (**Kopieren**
   oder Download `myoxus-recovery-codes.txt` — werden genau einmal angezeigt).

- **MFA verwalten:** Das Neuerzeugen von Wiederherstellungscodes oder
  Deaktivieren erfordert eine erneute Bestätigung per TOTP oder
  Wiederherstellungscode. Bei zentraler Richtlinie erscheint das Kennzeichen
  **Durch Richtlinie erforderlich**.
- **SSO & Aussperrung:** SAML-2.0- und OIDC-Anmeldungen nutzen die MFA deines
  Identity Providers ohne doppelte lokale Abfrage. Bei Verlust von App und
  allen Wiederherstellungscodes setzt der Myoxus-Betreiber MFA zurück.

### Passkeys (WebAuthn / FIDO2)

Unter **Konto → Sicherheit → Passkeys** vergibst du einen optionalen
Gerätenamen und klickst auf **Passkey hinzufügen**, um Touch ID, Windows Hello
oder einen Sicherheitsschlüssel zu registrieren. Passkeys dienen zur
**passwortlosen Anmeldung** und als **zweiter Faktor**, zeigen die letzte
Verwendung und lassen sich einzeln umbenennen oder entfernen.

### Aktive Sitzungen selbst verwalten

Die Tabelle **Aktive Sitzungen** listet jede aktive Anmeldung mit **Gerät /
User-Agent** (Markierung **Aktuell**), **IP-Adresse**, **Erstellt am** und
**Läuft ab am**. Über **Widerrufen** (einzelnes Gerät) oder **Andere Sitzungen
widerrufen** beendest du fremde Anmeldungen sofort — Cookies werden ungültig
und laufende WebSockets auf allen Serverknoten direkt getrennt.

## Erscheinungsbild, Sprache, Editor und Benachrichtigungen

- **Farbmodus (`Einstellungen → Erscheinungsbild`):** **System**, **Hell** oder
  **Dunkel** — auf dem Server gespeichert und automatisch zwischen Browser-Web
  und Admin-Konsole synchronisiert.
- **Persönliches Arbeitsbereichs-Theme:** In deinem kanonischen **Persönlichen
  Arbeitsbereich** übernimmst du das Server-Theme oder wählst eines der **16
  integrierten Städte-Themes** (`Stuttgart`, `Hamburg`, `Reykjavík`, `Zürich`,
  `Hannover`, `Bremen`, `Wien`, `Lyon`, `Berlin`, `Helsinki`, `Milano`,
  `Porto`, `Lisboa`, `Bordeaux`, `Habana`, `Sevilla`). Gemeinsame
  Arbeitsbereiche nutzen das von Administratoren festgelegte Theme.
- **Sprache & Region (`Einstellungen → Sprache & Region`):** Oberflächensprache
  (**Deutsch**, **English**, **Français**, **Español**), Standardsprache für
  neue Dokumente, IANA-Zeitzone, Datumsformat (`Automatisch`, `TT.MM.JJJJ`,
  `MM/TT/JJJJ`, `JJJJ-MM-TT`) und 12-/24-Stunden-Anzeige.
- **Editor-Einstellungen (`Einstellungen → Editor`):** Leseschriftgröße,
  Standardmodus neuer Dokumente (`Seite`, `Edgeless`, `Jedes Mal fragen`),
  **Dokument-Hover-Vorschau** (`Immer beim Überfahren`, `Mit Cmd/Strg`, oder
  `Aus`), persönlicher **KI**-Schalter sowie Edgeless-Standardstile.
- **Benachrichtigungen & dauerhafter Posteingang:** Unter **Einstellungen →
  Benachrichtigungen** steuerst du In-App-Hinweise für neue Dokumente sowie
  _(bei aktivem Server-SMTP)_ E-Mail-Benachrichtigungen für **Erwähnungen**,
  **Einladungen** und **Kommentare**. Die Glocke oben links führt zum
  durchsuchbaren **Posteingang** mit Filtern für **Ungelesen / Alle** sowie
  **Alle**, **Kommentare**, **Dokumentänderungen**, **Einladungen**,
  **Erwähnungen** und **Erinnerungen**.

## Git-Sync für Teams im Arbeitsbereich

Administratoren eines Arbeitsbereichs binden ein Git-Repository unter
**Arbeitsbereich-Einstellungen → Integrationen → Git-Sync** an:

- **Verbindung & Auslöser:** Remote-URL (HTTPS/SSH), Branch (Standard `main`),
  Inhaltspfad (Standard `content/`), Zugangsdaten (HTTPS Personal Access Token
  empfohlen, HTTPS-Passwort oder SSH-Schlüssel), Richtung (**Bidirektional**,
  **Push** oder **Pull**) sowie Auslöser (**Manuell**, **Polling**,
  **Webhook**, **Bei neuer Version** oder zentraler **Cron**-Zeitplan).
- **Was synchronisiert wird:** Verschachtelte Ordnerstrukturen, Markdown
  (`.md`) mit YAML-Frontmatter (GFM-Tabellen, Aufgaben, Mermaid, Fußnoten,
  Links), Office-Dokumente (`.docx`/`.odt`, optional `.pptx` oder
  Anhangsseiten), eigenständige Dateien (als Anhangsseiten mit integriertem
  PDF-Betrachter oder reine Dateibindungen) sowie eingebundene Medien.
- **Konfliktlösung:** Unter **Konflikte** prüfst du beide Stände im Vergleich
  und nutzt die vom Server freigegebenen Aktionen: **Myoxus behalten**, **Git
  behalten**, **Manuelle Zusammenführung anwenden** _(nur bei
  Markdown-Textkonflikten, mit Kopierhilfen)_ oder **Verwerfen**.

Details zu Webhooks und Richtlinien siehe
[Git-Sync-Betriebsleitfaden (Englisch)](../../ops/integrations/git-sync.md).

## Kalender-Synchronisation (CalDAV und Google Kalender)

Kalender richtest du unter **Kontoeinstellungen → Journal** ein:

1. Klicke auf **Konto verknüpfen** für **Google Kalender** (OAuth im Browser)
   oder einen **CalDAV**-Server über eine vom Administrator hinterlegte
   Anbieter-Vorlage (Benutzername + Passwort/App-Passwort über HTTPS).
2. Optionales Datenschutz-Opt-in: Aktiviere pro verknüpftem Konto
   **Frei/Belegt-Zeiten für Terminplanung teilen**, wenn andere Mitglieder
   deiner Arbeitsbereiche bei der Terminplanung anonymisierte blockierte
   Zeitfenster aus den synchronisierten Kalendern dieses verknüpften Kontos
   sehen dürfen. Die Freigabe ist **standardmäßig deaktiviert** und zeigt
   niemals Titel, Orte, Beschreibungen oder Teilnehmende.
3. Aktiviere die gewünschten Kalender für den aktuellen Arbeitsbereich und
   klicke **Speichern**.
4. Externe Termine werden im Server-Intervall (Standard **15 Minuten**)
   eingelesen und sind in Myoxus schreibgeschützt.
5. Lege native Arbeitsbereichs-Termine mit mehreren **In-App-** oder
   **E-Mail-Erinnerungen**, Teilnehmenden (alle Mitglieder des Arbeitsbereichs,
   ausgewählte Mitglieder oder externe Gäste), Ort bzw. Besprechungslink,
   iCalendar-Einladungen und farbigen Kalender-Tags an. Über **Rückschreib-Kalender**
   in den Kalender-Vorgaben des Arbeitsbereichs lassen sich native Termine
   sicher zurück in einen externen Kalender schreiben (ETag-Konflikte brechen
   sauber ab, statt fremde Änderungen zu überschreiben).

### Terminplanungsassistent und automatisierte Besprechungsprotokolle

Plane Besprechungen direkt samt vorausgefülltem Besprechungsprotokoll über die
rechte **Kalender-/Agenda-Seitenleiste** (**Termin planen**), die
**Arbeitsbereich-Startseite** (Karte **Heute** und Menü **Schnellaktionen**
`+`), die **Befehlspalette** (`Cmd+K` / `Strg+K` → **Termin planen…**) oder im
Dokumenteditor per Slash-Befehl `/meeting` (bzw. `/termin` oder `/besprechung`):

1. **Termin & Verfügbarkeit:** Wähle Teilnehmende, Dauer, optionale
   Wiederholung und Erinnerungen und prüfe die Live-Verfügbarkeit auf der
   Zeitachse. Freigegebene externe Kalender anderer Mitglieder erscheinen
   ausschließlich als anonymisierte **Belegt**-Blöcke; freie Zeitvorschläge
   übernimmst du mit einem Klick.
2. **Protokoll & Bestätigung:** Wähle eine Besprechungsvorlage, passe bei Bedarf
   den Standardtitel (`Protokoll zum Termin <Name> <Datum>`) an und bestimme den
   Zielordner. Für Serientermine lässt sich die automatische Vorab-Erstellung
   (Standard: **1 Woche vor jedem Termin** inkl. In-App-Benachrichtigung), ein
   gemeinsames Serienprotokoll oder nur das erste Protokoll konfigurieren.
3. **Bearbeitung & direkte Verknüpfung:** Ein Klick auf einen Termin in der
   **Agenda-Seitenleiste**, auf der **Startseite** oder auf eine eingebettete
   Terminkarte öffnet den vollständigen Terminbearbeitungsdialog mit
   Teilnehmenden, Ort, Erinnerungen, Verfügbarkeitsprüfung, direktem
   **Protokoll öffnen** bzw. **Protokoll aus Vorlage erstellen…** sowie der
   Vorab-Protokollplanung für Serientermine.

Anbieter-Einrichtung siehe [Calendar synchronization (Englisch)](../../ops/integrations/calendar.md).

## KI-Assistent und Arbeitsbereichs-Chat

KI-Funktionen sind in Myoxus strikt opt-in und erscheinen **erst, wenn alle 4
Freigaben aktiv sind**: (1) Server-KI durch den Betreiber aktiviert, (2)
KI-Schalter im Arbeitsbereich aktiv, (3) dein Konto besitzt die Berechtigung
`Workspace_Copilot` und (4) dein persönlicher Schalter unter **Einstellungen →
Editor → KI aktivieren** ist eingeschaltet.

Bei aktiver KI stehen bereit:

- **Arbeitsbereichs-Chat** (rechte Seitenleiste **KI-Chat**, schwebender
  KI-Button oder Chat-Ansicht): Mehrstufige Gespräche mit Dokument- und
  Arbeitsbereichs-Kontext, Modellauswahl, **Reasoning**-Schalter _(sofern vom
  Modell unterstützt)_ und **Arbeitsbereich durchsuchen**. Die
  Chat-Einstellungen zeigen transparent, ob Tool-Calling und semantische Suche
  verfügbar sind.
- **Inline-KI-Aktionen im Editor:**
  - _Prüfen:_ Zusammenfassen, Erklären, Aufgaben herausziehen, Bild erklären,
    Bildunterschrift erstellen.
  - _Bearbeiten:_ Formulierung verbessern, Grammatik/Rechtschreibung prüfen,
    Überschriften erzeugen, verlängern/kürzen, **Übersetzen** (11 Sprachen),
    **Ton ändern** (Professionell, Locker, Freundlich, Kritisch, Humorvoll).
  - _Entwerfen & Code:_ Weiterschreiben, Gliederung/Artikel/Beitrag erstellen,
    Brainstorming, Mindmap, Folien erstellen, Code erklären, Codefehler prüfen
    und **KI fragen**.

Anbieter-Einrichtung siehe [AI configuration (Englisch)](../../ops/integrations/ai.md).

## MCP und KI-Agenten-Zugang

Wenn dein Betreiber den nativen **Model-Context-Protocol-Endpunkt (`/mcp`)**
(`https://<dein-host>/mcp`) aktiviert hat, verbindest du KI-Clients direkt mit
Myoxus:

- **1-Klick-OAuth-2.0-Clients:** **Google Antigravity** (`myoxus`-Plugin),
  **OpenAI Codex**, **Claude Code** und **Claude Desktop** melden sich per
  Browser-OAuth-2.0 an (erfordert HTTPS).
- **Persönliche Bearer-API-Schlüssel:** Erstelle unter
  **Arbeitsbereich-Einstellungen → Integrationen → MCP-Server** einen
  persönlichen API-Schlüssel (z. B. für **Cursor**, **VS Code / GitHub
  Copilot** oder jeden Streamable-HTTP-MCP-Client). Wähle gezielt aus **16
  Scopes** (Standard: schreibgeschützt `read:workspaces` und `read:docs`). Das
  Geheimnis erscheint **genau einmal** — kopiere die Konfiguration sofort oder
  widerrufe und erzeuge bei Verlust einen neuen Schlüssel.

> **Wichtige Sicherheitsgrenze:** Ein MCP-API-Schlüssel gehört **deinem
> Benutzerkonto**, nicht einem einzelnen Arbeitsbereich (Namen wie
> `mcp:<id>` sind nur Etiketten). Jeder MCP-Aufruf prüft **sowohl** die Scopes
> des Schlüssels **als auch** deine aktuellen Arbeitsbereichs- und
> Dokumentrechte auf dem Server.

Fertige Client-Beispiele siehe [2-Minuten-MCP-Anleitung (Englisch)](../../ops/integrations/mcp/README.md).

## Barrierefreiheit und Lesekomfort

- **WCAG-2.1-AA-Kontrast & Themes:** Alle 16 integrierten Themes samt
  abgeleiteten Hover-Zuständen erfüllen mindestens 4,5:1 Textkontrast im hellen
  und dunklen Modus.
- **Vollständige Tastaturbedienung:** Saubere Fokus-Rückkehr in Dialogen,
  Schließen per `Escape`, ARIA-Struktur und anpassbare Tastaturkürzel
  (**Einstellungen → Tastaturkürzel**).
- **Ablenkungsfreies Arbeiten:** Kombiniere **Lesemodus**
  (`Cmd/Strg + Umschalt + E`) und **Fokusmodus** (`Cmd/Strg + Umschalt + \`)
  für maximale Ruhe beim Lesen und Schreiben.

## Weiterführende Anleitungen

- Erster Einstieg & Anmeldung: [Schnelleinstieg](./getting-started.md)
- Tastaturkürzel & Lesemodus: [Schreiben, Lesen & Organisieren](./writing-and-organizing.md)
- Fehlerhilfe bei KI, Sitzungen & MCP: [Häufige Fragen & Problemlösung](./faq-and-troubleshooting.md)
