<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Datenbanken, Projekte und Aufgaben

[Dokumentation](../../README.md) / [Benutzerdokumentation](./README.md) · [English](../databases-and-tasks.md)

Verwandle wiederkehrende Informationen, Inventare, Recherche-Kataloge und
Teamprojekte in servergestützte **Datenbanken** mit typisierten Feldern,
mehreren gespeicherten Ansichten, Filtern, Relationen, Rollups, Formeln,
Automatisierungen und arbeitsbereichsweiten **Aufgaben**.

> **Servergestützte Funktion:** Datenbanken und Aufgaben laufen verbindlich in
> PostgreSQL auf deinem Myoxus-Server. Sie stehen in servergestützten
> Arbeitsbereichen (Browser-Web und verbundene Electron-Desktop-App) online zur
> Verfügung und sind in rein lokalen Offline-Arbeitsbereichen nicht aktiv.

| Abschnitt                                                                                                | Inhalt                                                                                       |
| -------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------- |
| [Datenbank oder Projekt anlegen](#datenbank-oder-projekt-anlegen)                                        | Leere Datenbanken, Vorlagen, Projekt-Presets und Einbettung auf Seiten                       |
| [Alle 29 Feldtypen im Überblick](#alle-29-feldtypen-im-überblick)                                        | Text, Zahlen, Datum/Erinnerungen, Status, geteilte Tags, Relationen, Rollups und Formeln     |
| [Alle 8 Datenbank-Ansichten](#alle-8-datenbank-ansichten)                                                | Tabelle, Kanban, Liste, Galerie, Kalender, Zeitleiste, Gantt und Fortschritt                 |
| [Gespeicherte Ansichten vs. persönliche Anpassungen](#gespeicherte-ansichten-vs-persönliche-anpassungen) | Filter, Sortierung, Gruppierung, Zeilendetails und Zeilenvorlagen                            |
| [Projekte und Aufgaben-Cockpit](#projekte-und-aufgaben-cockpit)                                          | Arbeitsbereichs-Aufgaben, Unteraufgaben, Blocker, Serienaufgaben und Verschieben in Projekte |
| [Erinnerungen und Automatisierungen](#erinnerungen-und-automatisierungen)                                | Persönliche Termin-Erinnerungen und serverseitige Regeln                                     |
| [Datenbanken importieren und exportieren](#datenbanken-importieren-und-exportieren)                      | CSV-Assistent, verlustfreie JSON-v4-Snapshots und Notion-Einzeldatenbanken                   |

## Datenbank oder Projekt anlegen

Öffne **Datenbanken** in der linken Seitenleiste und wähle **Neue Datenbank**
(oder über das Pfeilmenü **Neues Projekt**):

- **Datenbank-Vorlagen:** Starte mit **Leer** oder fertigen Vorlagen wie
  **Einfache Aufgabenliste**, **Redaktionskalender**, **CRM / Kontakte**,
  **Inventar / Assets**, **Recherche- / Wissensindex** und
  **Produktstart-Tracker** (optional mit Beispielzeilen).
- **Projekt-Vorlagen:** Wähle **Einfaches Projekt** _(Standard — Phasen,
  Fortschritt und Kalender)_, **Produkt-Roadmap** _(Releases, Verantwortliche,
  Abhängigkeiten, Aufwand und Kosten)_ oder **Bug- / Issue-Tracker**
  _(Triage, Abnahmekriterien und verknüpfte Dokumente)_.
- **Auf Seiten einbetten:** Tippe `/neue tabelle`, `/neues projekt` oder
  `/bestehende datenbank einbetten` auf einer Seite, um Datenbankansichten
  direkt im Dokumentkontext zu nutzen.

## Alle 29 Feldtypen im Überblick

Eine Datenbank unterstützt standardmäßig bis zu 100 typisierte Felder. Felder
gehören zum Datenbank-Schema — ein Ansichtenwechsel zeigt dieselben Datensätze
aus einer anderen Perspektive, ohne Daten zu duplizieren.

| Kategorie                 | Feldtypen                                                                              | Wichtigste Eigenschaften                                                                                                                                                                                                                                                                                                                                         |
| ------------------------- | -------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Basis & Text**          | **Titel**, **Text** _(ein- oder mehrzeilig)_, **Formatierter Text**                    | Fett, Kursiv, Durchgestrichen, Inline-Code und sichere Links in formatiertem Text                                                                                                                                                                                                                                                                                |
| **Zahlen & Zeit**         | **Zahl**, **Prozent**, **Währung**, **Dauer**                                          | ISO-4217-Währung (Standard `EUR`, pro Zelle überschreibbar); Dauer intern in Minuten (Anzeige in Minuten/Stunden/Tagen)                                                                                                                                                                                                                                          |
| **Status & Einordnung**   | **Status**, **Auswahl**, **Mehrfachauswahl**, **Tags**, **Checkbox**                   | **Status** bildet semantische Workflow-Gruppen (`Nicht begonnen`, `Aktiv`, `Abgeschlossen`, optional `Archiviert`); **Tags** nutzt direkt den gemeinsamen Tag-Katalog des Arbeitsbereichs                                                                                                                                                                        |
| **Datum & Dateien**       | **Datum**, **Datum & Uhrzeit**, **Dateien**, **Eindeutige ID**                         | **Datum & Uhrzeit** unterstützt Zeiträume, ganztägige Einträge und **bis zu 5 persönliche Erinnerungen pro Zelle**; **Eindeutige ID** vergibt fortlaufende Präfix-IDs (`TASK-001`) serverseitig                                                                                                                                                                  |
| **Personen & Links**      | **Nutzer**, **Nutzer (mehrfach)**, **Dokument-Link**, **URL**, **E-Mail**, **Telefon** | **Dokument-Link** verknüpft Dokumente des Arbeitsbereichs und erscheint im Dokumentgraph                                                                                                                                                                                                                                                                         |
| **Verknüpft & Berechnet** | **Relation**, **Rollup**, **Formel**                                                   | **Relation** verbindet Zeilen derselben oder einer anderen Datenbank im selben Arbeitsbereich (optional bidirektional); **Rollup** aggregiert über Relationen (`count`, `count_values`, `sum`, `average`, `min`, `max`, `earliest`, `latest`, `checked_percent`, `unchecked_percent`, `unique_values`); **Formel** berechnet typisierte Ausdrücke auf dem Server |
| **System-Metadaten**      | **Erstellt am**, **Erstellt von**, **Aktualisiert am**, **Aktualisiert von**           | Schreibgeschützte, automatisch gepflegte Felder                                                                                                                                                                                                                                                                                                                  |

## Alle 8 Datenbank-Ansichten

Über die Reiter oberhalb der Datensätze legst du bis zu 25 gespeicherte
Ansichten je Datenbank an:

| Ansicht         | Ideal für                      | Stärken                                                                                                                                                                  |
| --------------- | ------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| **Tabelle**     | Schnelle Dateneingabe & Pflege | Größenverstellbare Spalten, direkte Zellbearbeitung, Suchfelder, Gruppierung & Untergruppierung                                                                          |
| **Kanban**      | Workflows & Triage             | Gruppiert nach `Status` oder `Auswahl`, Drag-and-Drop & Tastatursteuerung, optionales Titelbild aus `Dateien`, 3 Dichten                                                 |
| **Liste**       | Kompakte Übersichten           | Kompakt/Standard/Komfortabel mit optionalen Feldnamen und Gruppierung                                                                                                    |
| **Galerie**     | Visuelle Kataloge & Medien     | Kartenraster (kompakt/standard/groß) mit optionaler Dateivorschau                                                                                                        |
| **Kalender**    | Termine & Fristen              | Tag / Woche / Monat / Jahr auf Basis eines Datumsfelds (inkl. mehrtägiger Zeiträume)                                                                                     |
| **Zeitleiste**  | Roadmaps & Zeitpläne           | Start- und optionales Enddatum, Zoom (`Tag` bis `Jahr`), Datumsgruppierung, Ziehen & Skalieren                                                                           |
| **Gantt**       | Abhängige Projektpläne         | Fixierte Metadaten-Tabelle, **Abhängigkeitspfeile über Relationen**, Gruppierung, Zoom sowie direktes Verschieben _(verschiebt Folgeaufgaben nie ungefragt automatisch)_ |
| **Fortschritt** | Projekt-Controlling            | Serverseitige Auswertung (gesamt, erledigt, offen, blockiert, überfällig, Durchschnitt) mit gruppiertem Drill-down                                                       |

## Gespeicherte Ansichten vs. persönliche Anpassungen

Myoxus unterscheidet klar zwischen **gemeinsamen gespeicherten Ansichten** und
**persönlichen Ansichts-Überschreibungen**:

- **Gemeinsame Ansicht:** Speichert Name, Symbol, Typ, sichtbare Spalten,
  Standardfilter, Sortierung, Gruppierung und Layout für alle Mitglieder.
- **Persönlicher Zustand („Für mich“):** Jede Person — auch mit reinem
  Leserecht — kann Suchbegriffe, temporäre Filter, Sortierungen, Spaltenbreiten
  oder eingeklappte Gruppen testen, ohne die Teamansicht zu verändern.
- Über **Zurücksetzen** verwirfst du persönliche Abweichungen; mit
  Bearbeitungsrecht übernimmst du sie über **In Ansicht speichern** gezielt in
  die gemeinsame Ansicht.

### Filtern, Sortieren, Zeilendetails und Zeilenvorlagen

- **Serverseitige SQL-Abfragen:** Verschachtelte `UND`-/`ODER`-Filterbäume
  passend zum jeweiligen Feldtyp (Statusgruppen, relative Datumsfilter,
  aktueller Benutzer, Tags, Relationen, Zahlenbereiche), bis zu 3 Sortierebenen
  und Gruppierungen.
- **Seitenansicht & angehängtes Inhaltsdokument:** Ein Klick auf den
  Zeilentitel öffnet rechts die **Zeilendetails** mit allen Feldern,
  Kommentaren/Aktivität, Unteraufgaben & Blockern sowie optional einem reichen
  **Inhaltsdokument** (normales Dokument des Arbeitsbereichs — beim Löschen der
  Zeile bleibt das Dokument erhalten).
- **Zeilenvorlagen:** Verbinde zentrale Vorlagen aus dem Vorlagen-Katalog (mit
  optionaler Standardvorlage pro Datenbank), damit neue Datensätze direkt mit
  einer einheitlichen Struktur starten.

## Projekte und Aufgaben-Cockpit

Jeder servergestützte Arbeitsbereich besitzt automatisch einen geschützten
**Arbeitsbereichs-Aufgaben**-Container (für schnelle Aufgaben ohne eigenes
Projekt) sowie beliebig viele **Projekt**-Datenbanken mit den Zeilentypen
**Aufgabe**, **Phase** und **Meilenstein** sowie allen 7 Standard-Projektansichten.

### Aufgaben-Cockpit (`Aufgaben`)

Öffne **Aufgaben** links in der Seitenleiste (oder die Vorschau **Meine
Aufgaben** auf **Start**), um Aufgaben aus dem Arbeitsbereichs-Container und
allen Projekten gebündelt zu steuern:

- **Ansichten:** **Liste** und **Kanban** (Statuswechsel per Drag-and-Drop oder
  Tastatur über die nativen Statusspalten).
- **Bereiche:** **Meine**, **Alle** oder **Beobachtet** (Aufgaben folgen /
  nicht mehr folgen).
- **Filter & Sortierung:** Lebenszyklus (**Offen**, **Alle**, **Abgeschlossen**,
  **Papierkorb**), Fälligkeit (**Überfällig**, **Heute**, **Nächste 7 Tage**,
  **Ohne Termin**), **Ziel** (Arbeitsbereichs-Aufgaben oder konkretes Projekt),
  **Zuständige Person**, **Statusgruppe** und **Nur blockierte**; Sortierung
  nach Fälligkeit, Priorität, Projekt oder Priorität + Projekt.
- **Unteraufgaben & Blocker:** Verschachtle Unteraufgaben innerhalb eines
  Projekts (mit automatischer Fortschrittsanzeige) und verknüpfe
  **Blockiert durch / Blockiert**-Abhängigkeiten (mit Zyklenprüfung).
- **In Projekt verschieben:** Überführe Aufgaben aus den
  Arbeitsbereichs-Aufgaben per Vorschau-Dialog atomar in ein Projekt — Identität
  und angehängte Inhaltsdokumente bleiben erhalten.

### Wiederkehrende Aufgaben

Klicke in den Details einer Aufgabe auf **Wiederholen**, um eine Serie
einzurichten:

- Lege Häufigkeit, Intervall, Wochentage/relative Einheiten sowie **zeitplan-**
  oder **abschlussbasierte** Wiederholung fest.
- Definiere Titel, Beschreibung, Zuständige und Ziel, prüfe die kommenden
  Termine in der Vorschau und pausiere, reaktiviere, überspringe den nächsten
  Termin oder beende die Serie jederzeit.
- Über **Wiederholungen verwalten** pflegst du alle aktiven Serien im
  Arbeitsbereich gesammelt.

## Erinnerungen und Automatisierungen

- **Persönliche Termin-Erinnerungen:** Über das Glockensymbol an einem
  `Datum & Uhrzeit`-Feld (mit aktivierten Erinnerungen) legst du bis zu **5
  persönliche Erinnerungen pro Zelle** an (Vorgaben oder eigener Vorlauf bis zu
  1 Jahr). Erinnerungen landen im **Posteingang** und werden beim Abschließen,
  Archivieren oder Löschen einer Aufgabe automatisch storniert.
- **Automatisierungen des Arbeitsbereichs:** In der rechten
  Datenbank-Kontextkarte unter **Automatisierungen** konfigurierst du
  serverseitige Regeln:
  - **4 Auslöser:** Zeile erstellt, Zeile aktualisiert, Relation geändert,
    Status/Auswahl geändert.
  - **4 Aktionen:** Zeile anlegen, Zelle aktualisieren, verknüpftes Dokument
    erstellen, Webhook auslösen (HMAC-signierter HTTP-Aufruf mit automatischen
    Wiederholungen).

## Datenbanken importieren und exportieren

Öffne **Datenbanken** → Kopfmenü (`☰`):

| Format                                  | Richtung                                                     | Einsatzbereich & Grenzen                                                                                                                                                                                                                                                                                                                                   |
| --------------------------------------- | ------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **CSV**                                 | Import (6-Schritt-Assistent) & Export                        | Einfacher Tabellenaustausch. Automatische Dialekt-Erkennung, Spaltenzuordnung und speicherbare **Zuordnungsvorlagen** (Standardlimit 5 MiB / 10.000 Zeilen / 100 Spalten). Export für ganze Datenbank, Ansicht oder bis zu 500 gewählte Zeilen (maschinenlesbar oder lokalisiert).                                                                         |
| **Myoxus JSON-Snapshot (v4)**           | Import (`CREATE` / `REPLACE` / `MERGE` + Probelauf) & Export | Verlustfreie Übertragung von Schema, Feldern, Relationen, Ansichten, Zeilenvorlagen und portablen Zeilen-Inhaltsdokumenten (`UniqueId`-Konfliktstrategien: `ABORT`, `RENAME`, `OVERWRITE`).                                                                                                                                                                |
| **Notion-Einzeldatenbank (HTML / ZIP)** | Import (max. 64 MiB)                                         | Übernahme einer einzelnen Notion-Datenbank samt verknüpften Zeilenseiten und Medien in einen bestehenden Arbeitsbereich. Datenbankübergreifende Relationen, Rollups und Formeln werden als `Text` übernommen — für komplette Multi-Datenbank-Bereiche nutze [Arbeitsbereich importieren → Notion](./migrating-and-importing.md#notion-arbeitsbereich-zip). |

## Weiterführende Anleitungen

- Komplette Umstiegsanleitung (Notion, Confluence, Obsidian, CSV): [Umstieg & Import](./migrating-and-importing.md)
- Tabellenkalkulation & `/calc`-Rechentabellen: [Tabellenkalkulation & Präsentationen](./spreadsheets-and-presentations.md)
- Betriebsgrenzen & Konfiguration (Englisch): [Databases operations guide](../../ops/data/databases/README.md)
