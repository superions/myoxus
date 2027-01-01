<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Häufige Fragen und Problemlösung

[Dokumentation](../../README.md) / [Benutzerdokumentation](./README.md) · [English](../faq-and-troubleshooting.md)

Schnelle Antworten auf Alltagsfragen, Synchronisations- und Offline-Hinweise,
fehlende Dokumente, ausgegraute Schaltflächen, PDF- und Import-Diagnosen sowie
eine sichere Checkliste für Fehlerberichte ohne Geheimnis-Lecks.

| Abschnitt                                                                                                | Inhalt                                                                          |
| -------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------- |
| [Browser-Web vs. Electron-Desktop-App](#browser-web-vs-electron-desktop-app)                             | Servergestützte vs. lokale Arbeitsbereiche, Offline-Grenzen und Update-Hinweise |
| [Verbindungs-, Sync- und Sitzungswarnungen](#verbindungs--sync--und-sitzungswarnungen)                   | Ausstehende Änderungen schützen, `Sitzung abgelaufen` und Asset-Fehler          |
| [Warum fehlt mein Dokument?](#warum-fehlt-mein-dokument)                                                 | Sechs-Punkte-Prüfliste (Arbeitsbereich, Filter, Rechte, Papierkorb, Index)      |
| [Warum ist eine Aktion ausgegraut oder deaktiviert?](#warum-ist-eine-aktion-ausgegraut-oder-deaktiviert) | Voraussetzungen für Veröffentlichen, Import, KI, Datenbanken und Exporte        |
| [PDF-Export- und Importfehler](#pdf-export--und-importfehler)                                            | Typst-PDF-Fehlerklassen, blockierte Import-Vorschauen und `cleanup_required`    |
| [Fehler sicher melden](#fehler-sicher-melden)                                                            | Welche Diagnosen helfen und welche Geheimnisse zwingend geschwärzt gehören      |

## Browser-Web vs. Electron-Desktop-App

### Unterstützt Browser-Web rein lokale Offline-Arbeitsbereiche?

Nein. **Browser-Web** arbeitet strikt servergestützt gegen deinen Myoxus-Server
(inkl. serverseitiger Theme-Auslieferung). Wenn du getrennte lokale
Arbeitsbereiche auf deinem Gerät oder begrenztes Offline-Lesen/-Bearbeiten
synchronisierter Dokumente benötigst, nutze die **Electron-Desktop-App** —
siehe [Web- und Rich-Clients](./web-and-rich-clients.md) und
[Downloads und Release-Kanäle](./downloads.md).

### Was funktioniert offline in der Electron-Desktop-App?

Synchronisierte Dokumente bleiben lokal les- und bearbeitbar und gleichen sich
nach Wiederverbindung ab. Funktionen mit verbindlicher Server-Logik —
**Echtzeit-Zusammenarbeit, servergestützte Datenbanken & Aufgaben, Live-Rechteprüfung,
Volltext-/semantische Suche, öffentliche HTML-Seiten, Typst-PDF-Export,
Office-/OKF-/Arbeitsbereichs-Importe sowie Git-, Kalender- und KI-Integrationen**
— setzen eine aktive Serververbindung voraus.

### Warum zeigt die Desktop-App ein Update-Banner oder fragt nach einer Server-URL?

- **Update-Banner:** Server teilen eine empfohlene Mindestversion
  (`minDesktopVersion`) mit. Ältere Desktop-Builds zeigen einen ruhigen,
  **nicht blockierenden** Hinweis, ohne Profile, Sitzungen oder lokale Daten zu
  löschen.
- **Leere Serverliste beim Erststart:** Gib direkt die exakte `https://`-Adresse
  deines Servers ein (ohne Weiterleitungen). Ein Wechsel des Release-Kanals
  behebt keine falsche Server-URL.

## Verbindungs-, Sync- und Sitzungswarnungen

| Status / Banner                                                            | Ursache                                                               | Richtige Reaktion                                                                                                                                                      |
| -------------------------------------------------------------------------- | --------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **`Offline`** / **`Ausstehende Offline-Änderungen`**                       | Netzwerk während der Bearbeitung getrennt                             | Tab geöffnet lassen; ungesicherte Änderungen liegen sicher in IndexedDB. **Keine Browserdaten löschen.** Vor dem Schließen warten, bis **`Synchronisiert`** erscheint. |
| **`Verbindung wird wiederhergestellt…`** / **`Synchronisierung pausiert`** | Kurze Störung oder Server-Neustart                                    | Im oberen Banner auf **Neu verbinden** klicken oder automatischen Neuversuch abwarten.                                                                                 |
| **`Sitzung abgelaufen`**                                                   | Anmelde-Cookie abgelaufen oder Sitzung widerrufen                     | Dein Dokument bleibt samt ausstehenden Änderungen geöffnet. Im Banner auf **Anmelden** klicken, um die Sitzung zu erneuern und automatisch zu synchronisieren.         |
| **Ladefehler bei UI-Modul / Bereich**                                      | Unvollständiges Frontend-Rollout oder Proxy liefert HTML statt Skript | **Wiederholen** klicken oder nach Abschluss des Betreiber-Updates neu laden — Browserdaten **nicht** löschen.                                                          |

> **Praxistipp:** Halte bei Versions-Wiederherstellungen, Importen oder
> instabiler Verbindung möglichst nur einen Tab auf demselben Dokument offen.

## Warum fehlt mein Dokument?

Prüfe diese sechs Punkte der Reihe nach, bevor du von Datenverlust ausgehst:

1. **Aktiver Arbeitsbereich:** Prüfe den Arbeitsbereich-Wechsler oben links
   (persönliche und gemeinsame Arbeitsbereiche sind strikt getrennt).
2. **Aktive Filter oder Ordneransicht:** Öffne **Alle Inhalte** und setze
   aktive Filter (Tags, Status, Dokumenttyp, Prüftermin) zurück.
3. **Berechtigungen:** Der Standardzugriff des Dokuments steht eventuell auf
   **Kein Zugriff**, oder externe Mitglieder sehen nur explizit freigegebene
   Inhalte.
4. **Papierkorb:** Prüfe den **Papierkorb** in der linken Seitenleiste —
   gelöschte Dokumente lassen sich dort mit einem Klick wiederherstellen.
5. **Indexierungs-Verzögerung:** Volltext- und semantische Suche indizieren
   direkt nach Anlage oder Import asynchron; über **Alle Inhalte** oder
   **Ordner** ist das Dokument sofort erreichbar.
6. **Zwischengespeicherte Metadaten:** Lade den Browser-Tab neu, um frische
   Server-Metadaten zu laden.

## Warum ist eine Aktion ausgegraut oder deaktiviert?

- **Veröffentlichen (`Als Seite` / `Als Edgeless`):** Erfordert **alle** fünf
  Punkte: (1) `Doc_Publish`-Recht am Dokument, (2) öffentliches Publizieren am
  Server aktiv, (3) **Seitenfreigabe im Arbeitsbereich** UND **Öffentlicher
  Arbeitsbereich** aktiviert, (4) `Klassifizierung` ist **nicht `Streng
vertraulich` (`Restricted`)** und (5) neu erstelltes Dokument ist bereits
  **`Synchronisiert`**.
- **Importieren (Word/Office, PowerPoint, Excel, OKF-Bundle):** Gesperrt in
  Offline- oder lokalen Electron-Arbeitsbereichen sowie ohne
  `Workspace_CreateDoc` (bzw. `Workspace_Properties_Update` für
  OKF-Ordnerablage). Makrofähige `.docm`- und `.dotm`-Dateien werden
  standardmäßig sicher abgewiesen, solange der Betreiber sie nicht ausdrücklich
  in der Server-MIME-Freigabeliste ergänzt. Verschlüsselte `.pptx`/`.xlsx`,
  `.xlsm`-Makros, alte `.xls`/`.xlsb` und Dateien über dem Größenlimit (100 MiB
  Office/PPTX, 32 MiB XLSX, 64 MiB Notion-Einzeldatenbank) werden abgewiesen.
- **Textdokumente (WordCraft Studio) nicht verfügbar oder schreibgeschützt:**
  Native Textdokumente stehen nur in servergestützten Arbeitsbereichen bereit
  (Druckvorschau und Downloads erfordern eine bestehende Serververbindung).
  Zeigt ein geöffnetes Textdokument ein Schutzbanner (schreibgeschützt,
  Formulare, nur Kommentare, Formatierungsschutz oder digital signiert), nutze
  **Entsperren** (sofern zulässig, ggf. mit Passwort) oder **Kopie bearbeiten**,
  um eine bearbeitbare Kopie zu erzeugen.
- **KI / Chat fehlt oder `Zugriff verweigert`:** Mindestens eine der 4
  Freigaben ist aus (Server-KI, Arbeitsbereich-KI, `Workspace_Copilot`-Recht
  oder persönlicher Schalter unter **Einstellungen → Editor → KI aktivieren**).
- **Datenbanken / Aufgaben nicht verfügbar:** Nur online in servergestützten
  Arbeitsbereichen mit passenden Rechten verfügbar.
- **Einzelnes Exportformat ausgegraut:**
  - **Word (`.docx`), ODT (`.odt`), PNG, Drucken:** Nur im **Seitenmodus**
    (`.docx`/`.odt` erfordern Online-Serververbindung).
  - **PowerPoint (`.pptx`):** Nur im **Edgeless-Modus** mit **mindestens einem
    Folienrahmen** auf der Fläche (Online-Serververbindung).
  - **Typst-PDF / Textdokument-PDF & Auswahl-Export:** Dem Arbeitsbereich ist
    keine PDF-Vorlage zugewiesen, ein Pflichtfeld unter **Dokumentinfo** fehlt
    und sperrt den PDF-Export, oder ein markiertes Textdokument enthält externe
    Serienbrief-Verknüpfungen (**Auswahl exportieren** bricht mit `HTTP 409` ab,
    bis du das Dokument einzeln exportierst und das Entfernen bestätigst).

## PDF-Export- und Importfehler

### Typst-PDF-Fehlerklassen

Klicke in der PDF-Fehlermeldung auf **Details kopieren**, um bereinigte
Diagnosedaten zu erhalten. Typische Fehlerklassen:

| Fehlerklasse                                         | Ursache & Lösung                                                                                                                                                          |
| ---------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **`Forbidden`**                                      | Fehlendes Leserecht oder gewählte Vorlage ist dem Arbeitsbereich nicht zugewiesen                                                                                         |
| **`Throttled`**                                      | Limit gleichzeitiger aktiver PDF-Aufträge im Arbeitsbereich erreicht (Standard: 3 aktive Aufträge) — warten, bis laufende Exporte abgeschlossen sind, und erneut starten  |
| **`TooLarge`**                                       | Maximale Blockzahl (Standard 10.000) oder Seitenzahl überschritten — Dokument aufteilen                                                                                   |
| **`Timeout` / `RenderError`**                        | Fehlerhafte oder nicht unterstützte LaTeX-Formel (max. 8 KiB/Formel, 64 Verschachtelungen, keine eigenen Makros/Pakete — Fehler nennt die Fundstelle) oder Vorlagenfehler |
| **`DecodeError`**                                    | Nicht unterstützte Blockstruktur oder zyklische/verschachtelte Fußnoten                                                                                                   |
| **`AssetError`**                                     | Eingebettetes Bild oder Datei fehlt bzw. ist unlesbar                                                                                                                     |
| **`PdfaValidationFailed` / `PdfuaValidationFailed`** | Externe veraPDF-Archivprüfung fehlgeschlagen — falls PDF/A nicht zwingend nötig ist, **PDF 1.7 (Tagged)** wählen oder Betreiber kontaktieren                              |

### Blockierte Importe & `cleanup_required`

- **Arbeitsbereichs-Import in Vorschau blockiert:** Klappe die blockierenden
  Diagnosen auf (z. B. ungültiges YAML, Groß-/Kleinschreibungs-Kollisionen,
  fehlerhafte Fußnoten, unzulässige MIME-Typen/SVGs oder Archivtiefe > 1),
  bereinige das Quellarchiv und lade es neu hoch. Blockierende Funde lassen sich
  nicht überspringen.
- **Status `cleanup_required`:** Die automatische Bereinigung nach Abbruch
  oder Fehler ist unvollständig geblieben. Notiere die angezeigte **Import-ID**
  und gib sie an den Betreiber weiter.
- **Konvertierungsberichte prüfen:** Kontrolliere **`conversion-warnings.json`**
  (Auswahl-Export), **`myoxus-export-report.json`** (Obsidian-Export) sowie
  die aufklappbaren **Konvertierungsdetails** (Office/PPTX).

## Fehler sicher melden

Wende dich bei Anmeldung, Einladungen, Rechten, Backups und Erreichbarkeit
zuerst an den **Betreiber deiner Instanz**. Für Produktfehler gilt:

| Immer angeben                                                                                                                                     | Immer schwärzen (NIEMALS teilen)                                                                                                     |
| ------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| Myoxus-Serverversion & Client-Typ/-Version (Browser + OS oder Electron-Version & Paketformat)                                                     | Sitzungs-Cookies und `myoxus_csrf_token`-Header                                                                                      |
| Zeitstempel (mit Zeitzone) und genaue Schritte zum Nachstellen                                                                                    | Persönliche MCP-API-Schlüssel (`myoxus_*`), OAuth-/Bearer-`Authorization`-Header und Client-`.json`-Dateien mit Geheimnissen         |
| Unkritischer Routenpfad, Arbeitsbereichs-ID, PDF-`jobId` + `errorClass` (**Details kopieren**), Import-ID oder Diagnosecodes (`MIX_*`, `E*`/`W*`) | Kontopasswörter, Office-Entsperrpasswörter, TOTP-Geheimnisse, MFA-Wiederherstellungscodes, Passwort-Reset- oder signierte RSVP-Links |
| HTTP-Statuscode und fehlgeschlagener URL-Pfad aus den Browser-DevTools                                                                            | Git-Sync-PATs/SSH-Schlüssel, CalDAV-App-Passwörter, KI-API-Schlüssel sowie vertrauliche Dokument- oder Datenbankinhalte              |

## Weiterführende Anleitungen

- Einstieg & Clients: [Schnelleinstieg](./getting-started.md) · [Web- und Rich-Clients](./web-and-rich-clients.md) · [Downloads und Release-Kanäle](./downloads.md)
- Umstieg & Import-Checklisten: [Umstieg & Import](./migrating-and-importing.md)
- Veröffentlichen, Verlauf & Typst-PDF: [Zusammenarbeit, Freigabe & Export](./collaboration-and-publishing.md)
- Sicherheit, Sitzungen & MCP: [Konto, Sicherheit & Integrationen](./account-and-integrations.md)
