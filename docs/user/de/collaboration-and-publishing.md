<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Zusammenarbeit, Freigabe und Export

[Dokumentation](../../README.md) / [Benutzerdokumentation](./README.md) · [English](../collaboration-and-publishing.md)

Arbeite in Echtzeit gemeinsam an Dokumenten, diskutiere gezielt mit verankerten
Kommentaren, steuere Dokumente über Metadaten und Prüfpläne, trenne interne
Berechtigungen sauber von widerrufbaren öffentlichen HTML-Leseseiten, vergleiche
frühere Versionen und erzeuge archivfähige **Typst-PDF/A-2u**-Dokumente.

| Abschnitt                                                                                          | Inhalt                                                                                        |
| -------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------- |
| [Echtzeit-Zusammenarbeit und Datensicherheit](#echtzeit-zusammenarbeit-und-datensicherheit)        | Live-Präsenz, Cursor, Synchronisationsstatus und Schutz ausstehender Änderungen               |
| [Kommentare, Erwähnungen und Erledigen](#kommentare-erwähnungen-und-erledigen)                     | Verankerte Diskussionen, `@Erwähnungen`, Anhänge und Filter                                   |
| [Dokumentinfo, Metadaten und formale Prüfungen](#dokumentinfo-metadaten-und-formale-prüfungen)     | Reiter `Informationen`/`Bearbeiten`/`Prüfung & Freigabe`/`System`, Prüfungen & Prüfplanung    |
| [Internes Teilen vs. öffentliche HTML-Leseseiten](#internes-teilen-vs-öffentliche-html-leseseiten) | Rollen, 3-stufiges Opt-in, Widerruf und `Klassifizierung`-Regeln                              |
| [Versionsverlauf, Vergleich und Papierkorb](#versionsverlauf-vergleich-und-papierkorb)             | Benannte/geschützte Versionen, Änderungsvergleich, sicheres Wiederherstellen und Papierkorb   |
| [Typst-PDF-Export](#typst-pdf-export)                                                              | Alle 7 integrierten Vorlagen, `PDF/A-2u`-Standard, Konformitätsprofile und Optionen           |
| [Einzel- und Auswahl-Exporte](#einzel--und-auswahl-exporte)                                        | Word, ODT, PowerPoint, HTML, Markdown, Snapshot und `Auswahl exportieren` (bis 100 Dokumente) |

## Echtzeit-Zusammenarbeit und Datensicherheit

Myoxus synchronisiert Bearbeitungen live per WebSocket über Yjs-CRDTs:

- **Aktive Personen:** Öffne **Aktive Personen** in der rechten Seitenleiste,
  um zu sehen, wer das aktuelle Dokument oder die Datenbank gerade ansieht oder
  bearbeitet; fremde Cursor und Textauswahlen erscheinen direkt im Dokument.
- **Synchronisationsstatus im Blick:** Sowohl das obere Verbindungsbanner als
  auch die untere **Dokument-Statusleiste** zeigen den exakten Zustand:
  `Synchronisiert`, `Speichert…`, `Verbindung wird hergestellt…`, `Verbindung
wird wiederhergestellt…`, `Offline`, `Ausstehende Offline-Änderungen`,
  `Synchronisierung pausiert` oder `Sitzung abgelaufen`.
- **Kein Datenverlust bei Trennung oder Sitzungsablauf:** Noch nicht gesendete
  Änderungen bleiben sicher im Browser-Speicher (IndexedDB) erhalten. Bei
  `Sitzung abgelaufen` bleibt dein Dokument geöffnet — klicke im Banner auf
  **Anmelden**, um die Sitzung zu erneuern und Änderungen automatisch zu
  übertragen. **Lösche niemals Browserdaten, solange Änderungen ausstehen.**

## Kommentare, Erwähnungen und Erledigen

Markiere eine Textstelle (oder ein Element) und öffne **Kommentare** rechts:

- **Reichhaltige Gesprächsfäden:** Formatiere Antworten (Fett, Kursiv,
  Unterstrichen, Durchgestrichen, Inline-Code, Link), nutze `@` für
  Erwähnungen (löst Benachrichtigungen aus) und hänge **bis zu 10 Dateien oder
  Bilder** je Kommentar an. `Enter` sendet, `Umschalt + Enter` erzeugt einen
  Zeilenumbruch, `Escape` bricht ab.
- **Direkt springen & teilen:** Ein Klick auf eine Kommentarkarte springt zur
  verankerten Stelle (wechselt bei Bedarf zwischen Seite und Edgeless); über
  **Link kopieren** erhältst du einen Direktlink zum Thread.
- **Erledigen & Wiedereröffnen:** Erledigte Threads sind strikt
  **schreibgeschützt** (für weitere Antworten zuerst wieder öffnen). Filtere die
  Leiste über **Erledigte anzeigen**, **Nur meine Antworten** und **Nur
  aktueller Modus**.

## Dokumentinfo, Metadaten und formale Prüfungen

Klicke in der Dokument-Kopfzeile auf **Dokumentinfo**, um serverseitige
Governance-Metadaten und formale Prüfzyklen einzusehen und zu steuern:

- **Reiter `Informationen`** _(Standard)_: Ruhige, rein lesende Übersicht über
  Erstellung, Aktualisierung und zentrale Metadaten.
- **Reiter `Bearbeiten`:** Pflege die von der Administration freigegebenen
  Pflicht- und Zusatzfelder (**Status** mit regelkonformen Übergängen,
  **Dokumenttyp**, **Version**, **Klassifizierung**, **Dokumentnummer**,
  **Sprache**, **Verantwortlich**, **Zielgruppe**, **Prüfung fällig am**,
  **Gültig ab**, **Gültig bis**, **Aufbewahrungsrichtlinie**), sieh
  Validierungshinweise und verwalte **Aliase** (durchsuchbare Alternativtitel)
  sowie importierte Eigenschaften.
- **Reiter `Prüfung & Freigabe`:** Sieh den aktuellen Prüfstatus, starte direkt
  eine neue formale Prüfung, konfiguriere die automatische wiederkehrende
  Prüfplanung (Vorlaufzeit `1–90` Tage, Erneuerungszyklus, optionale
  Verlängerung von `Gültig bis`, abweichende prüfende Person, Ziel-Datenbank
  und Automationsoptionen) und verfolge die chronologische Prüfhistorie
  inklusive Direktlinks zu angepinnten freigegebenen Versionen. Eine kompakte
  Statuskarte erscheint zusätzlich rechts im Bereich **Dokumentinfo**.
- **Reiter `System`:** Darstellungsdaten (Primärmodus, Seitenbreite,
  Edgeless-Theme, Vorlagenstatus, Journal-Datum, Integrationsquelle) und
  technische Kennungen.

> **Zentrale Richtlinien:** Globale Administratoren und Administratoren des
> Arbeitsbereichs steuern, welche Felder sichtbar oder verpflichtend sind oder
> den PDF-Export blockieren. Persönliche Anzeige-Einstellungen in der Kopfzeile
> können Chips nur ausblenden — niemals Richtlinien aushebeln.

### Ablauf formaler Dokumentprüfungen

Nutze formale Dokumentprüfungen immer dann, wenn ein Dokument eine
nachvollziehbare Freigabeentscheidung statt eines informellen Kommentars
erfordert:

- **Prüfung anfordern:** Öffne in der Dokument-Kopfzeile das Menü **`…` →
  Prüfung anfordern** (oder **Dokumentinfo → Prüfung & Freigabe → Prüfung
  anfordern**). Der zweistufige Dialog prüft bereits vorab live die
  Berechtigungen der gewählten Person (Leserecht am Dokument und
  Entscheidungsrecht an der Aufgabe), zeigt fehlende Pflicht-Metadaten oder
  offene Kommentare, schlägt eine prüfende Person samt Frist-Vorgaben
  (`+3` / `+7` / `+14` Tage oder benutzerdefiniert) vor, übernimmt einen
  optionalen Hinweis und lässt automatische Statusübergänge, angepinnte
  Freigabeversionen sowie eine optionale Übergabeaufgabe gezielt steuern.
- **Prüfen und entscheiden:** Solange eine Prüfung läuft, zeigt das Dokument
  oberhalb des Inhalts ein **Prüfbanner**, und die verknüpfte Prüfaufgabe unter
  **Aufgaben** blendet die Entscheidungskarte direkt inline ein. Die zugewiesene
  Person kann **Freigeben** (mit optionaler Freigabenotiz) oder **Änderungen
  anfordern** (mit konkreter Begründung, die direkt in die
  Überarbeitungsaufgabe der anfordernden Person übernommen wird). Das normale
  Abhaken oder Neuzuweisen einer formalen Prüfaufgabe unter **Aufgaben** löst
  eine Sicherheitsabfrage aus, damit eine laufende Prüfung nicht versehentlich
  ungültig wird.
- **Änderungen vergleichen und mit einem Klick erneut einreichen:** Prüfende
  Personen können über **Änderungen seit letzter Runde** direkt den Vergleich
  zwischen dem Stand bei Prüfbeginn und dem aktuellen Dokument öffnen. Wird ein
  Dokument während einer laufenden Prüfung bearbeitet, weist das Banner auf die
  Ungültigkeit hin — inklusive **Änderungen ansehen** und direktem Neustart mit
  einem Klick. Nach eingearbeiteten Änderungswünschen lässt sich ebenso direkt
  die nächste Prüfrunde starten.
- **Automatische wiederkehrende Prüfungen:** Aktiviere unter **Dokumentinfo →
  Prüfung & Freigabe** die automatische Prüfplanung, damit rechtzeitig vor
  `Prüfung fällig am` bzw. `Gültig bis` formale Prüfungen gestartet werden und
  sich das nächste Prüfdatum nach erfolgreicher Freigabe automatisch
  fortschreibt.
- **Arbeitsbereich-Übersicht & Benachrichtigungen:** Unter **Aufgaben →
  Dokumentprüfungen** findest du alle Prüfungen des Arbeitsbereichs filterbar
  nach Rolle (**Mir zugewiesen**, **Von mir angefordert**, **Alle** für
  Manager/Admins), Status und Suche — ergänzt um dezente **Prüfung**-Abzeichen
  in Liste und Kanban. Eigene Prüfbenachrichtigungen (angefordert,
  48h/24h-Erinnerung, freigegeben, Änderungen angefordert, Handlungsbedarf)
  erscheinen in der Glocke, im **Posteingang** und auf der **Startseite** mit
  Direktlink zum Dokument oder zur Prüfübersicht.

## Internes Teilen vs. öffentliche HTML-Leseseiten

Öffne **Teilen** in der Dokument-Kopfzeile (zeigt ein **Schloss** bei privaten
Dokumenten oder einen **Globus**, sobald eine öffentliche Leseseite aktiv ist):

```mermaid
flowchart TD
  Doc["Dokument im Arbeitsbereich"] --> Internal["Internes Teilen\nRolle im Arbeitsbereich + Einzelfreigaben\nErfordert Anmeldung & Recht"]
  Doc --> PublicCheck{"Alle 3 Freigaben aktiv?\n1. Server erlaubt\n2. Arbeitsbereich-Teilen aktiv\n3. Öffentlicher Arbeitsbereich aktiv\n& Klassifizierung != Streng vertraulich"}
  PublicCheck -- Ja --> Public["Öffentliche HTML-Leseseite\nAnonymes schreibgeschütztes HTML\nSofort am Server widerrufbar"]
  PublicCheck -- Nein --> Blocked["Nur privat\nVeröffentlichen gesperrt"]
```

### Interne Zusammenarbeit (Reiter `Teilen`)

- **Mitglieder im Arbeitsbereich (`Allgemeiner Zugriff`):** Lege den
  Standardzugriff fest: **Kann verwalten**, **Kann bearbeiten**, **Kann lesen**
  oder **Kein Zugriff** (Eigentümer und Administratoren des Arbeitsbereichs
  behalten immer Verwaltungsrechte).
- **Einzelpersonen einladen:** Vergib gezielte Rollen (**Kann verwalten**,
  **Kann bearbeiten**, **Kann kommentieren** _(erlaubt verankerte Kommentare
  ohne Bearbeitung des Fließtexts)_, **Kann lesen**), entziehe Einzelfreigaben
  oder übertrage die Eigentümerschaft (sofern berechtigt). _(Auf
  Arbeitsbereichsebene gibt es zudem die eigene Rolle **Kommentator**.)_
- **Internen Link kopieren:** Kopiert die private URL (über das Pfeilmenü auch
  gezielt für **Seite**, **Edgeless** oder **markierten Block**; Kürzel
  `Cmd/Strg + Umschalt + C`). Das Kopieren eines Links erteilt niemals
  automatisch Zugriff.

### Öffentliche HTML-Leseseiten (`Jeder mit dem Link` / Globus-Menü)

Öffentliches Veröffentlichen liefert schlankes, **anonymes, schreibgeschütztes
HTML** direkt vom Rust-Server im Theme des Arbeitsbereichs (ohne den
kollaborativen Editor zu laden):

- **Aktionen (erfordert `Doc_Publish`):** **Als Seite veröffentlichen**, **Als
  Edgeless veröffentlichen**, **Öffentliche URL kopieren** und **Öffentlichen
  Link widerrufen**. Bei **Textdokumenten** stellt die Veröffentlichung
  ausschließlich eine anonyme, schreibgeschützte Seitenansicht mit
  **PDF**-Download bereit (keine Edgeless-Ansicht; Kommentare, nachverfolgte
  Änderungen und das `.docx`-Quellpaket werden niemals offengelegt).
- **3-stufiges Opt-in erforderlich:** Veröffentlichen funktioniert erst, wenn
  (1) der Server öffentliches Publizieren erlaubt, (2) in den
  Arbeitsbereich-Einstellungen **Seitenfreigabe im Arbeitsbereich** aktiviert
  ist und (3) der **öffentliche Arbeitsbereich** freigeschaltet wurde. Wird die
  Arbeitsbereichs-Freigabe deaktiviert, pausiert die Auslieferung (`404 Not
Found`), ohne einzelne Dokument-Einstellungen zu löschen.
- **Sofortiger Widerruf:** Ein Widerruf greift sofort direkt am Server (bereits
  heruntergeladene Kopien oder PDFs sind eigenständige Dateien und lassen sich
  nicht zurückrufen).
- **Wichtige Unterscheidung zur `Klassifizierung`:** Die Metadaten-Angabe
  **`Klassifizierung: Öffentlich` veröffentlicht ein Dokument NICHT** — sie ist
  nur ein Ordnungsmerkmal. Umgekehrt **blockiert `Klassifizierung: Streng
vertraulich` (`Restricted`) jede öffentliche Freigabe aktiv**.

## Versionsverlauf, Vergleich und Papierkorb

### Stände prüfen, vergleichen und wiederherstellen

Öffne **Dokumentmenü → Dokumentverlauf öffnen** (oder rechts **Versionsverlauf
→ Alle Stände**):

- **Benannte & geschützte Versionen:** Klicke in der Versions-Seitenleiste auf
  **Stand sichern**, um eine benannte Version festzuhalten (wartet auf
  Server-Bestätigung). Angepinnte Versionen sind vor automatischer Bereinigung
  geschützt. Arbeitsbereich-Einstellungen unterstützen zudem automatische
  Versionierung beim **Veröffentlichen**, beim **PDF-Export** (`Aktuell`) oder
  **Täglich**.
- **`Historische Vorschau` vs. `Änderungen zum aktuellen Stand`:** Betrachte den
  exakten historischen Stand oder vergleiche Textänderungen (grün = ergänzt,
  rot durchgestrichen = entfernt) mit dem aktuellen Dokument. _(Hinweis:
  **Keine erkannten Textänderungen** beweist nicht, dass Formatierung, Bilder
  oder Canvas identisch sind.)_
- **Sicheres Wiederherstellen (`Doc_Restore`):** Vor jeder Wiederherstellung
  sichert Myoxus den bisherigen Stand automatisch als unbenannten
  **Wiederherstellungsstand**; Geschäfts-Metadaten (Status, Klassifizierung,
  Fristen, Verantwortliche) werden nicht zurückgedreht.

### Papierkorb

**In Papierkorb verschieben** blendet ein Dokument sicher aus (inkl. Stopp
öffentlicher HTML-Seiten). Im **Papierkorb** links kannst du es über
**Wiederherstellen** zurückholen (entfernte Ordnerverweise bei Bedarf neu
zuordnen) oder über **Endgültig löschen** unwiderruflich entfernen.

## Typst-PDF-Export

Öffne **Dokumentmenü → Exportieren → Als PDF exportieren** (oder **Teilen →
Exportieren**). Myoxus setzt druckreife PDFs serverseitig mit **Typst 0.15.1**
(sofort für ≤ 80 Blöcke; für große Dokumente asynchron mit Fortschrittsanzeige
und **Abbrechen**-Button).

### Alle 7 integrierten Systemvorlagen

| Vorlage                                  | Ideal für                        | Vorgaben & Besonderheiten                                                                                                                                                                            |
| ---------------------------------------- | -------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Standard** (`default`)                 | Klare Alltags-Ausdrucke          | Neutraler Kopf, Seitenzahl-Fußzeile, 29 Sprachen                                                                                                                                                     |
| **Bericht** (`report`)                   | Geschäfts- & Fachberichte        | Deckblatt, automatisches Inhaltsverzeichnis, Vertraulichkeits-Wasserzeichen (`Intern` / `Vertraulich` / `Streng vertraulich`), `subtitle`, `executive_summary`, `author`, `report_date`, 29 Sprachen |
| **Brief** (`letter`)                     | DIN-5008-Form-B-Briefe           | Standardmäßig Deutsch (`de`), eigene Ränder, DIN-Falz- und Lochmarken im Hochformat, 29 Sprachen                                                                                                     |
| **Dokumentation** (`myoxus-doc`)         | Handbücher & Spezifikationen     | Deckblatt, automatisches Inhaltsverzeichnis (≥ 2 Überschriften), Marken- & Seiten-Fußzeile, 4 Sprachen (`en`/`de`/`fr`/`es`)                                                                         |
| **Klar** (`presentation-clean`)          | Minimalistische 16:9-Folien-PDFs | Luftiges Folienlayout, Deckblatt, `Fortsetzung`-Überlauf (`H1` = Abschnitt, `H2` = Folie)                                                                                                            |
| **Fokus** (`presentation-focus`)         | Strukturierte Präsentationen     | Abschnittshierarchie und Fortschritts-Fußzeile (`16:9`)                                                                                                                                              |
| **Navigator** (`presentation-navigator`) | Vorträge & Schulungen            | Kompakte obere Navigationsleiste (`16:9`)                                                                                                                                                            |

_(Administratoren weisen jedem Arbeitsbereich die verfügbaren Vorlagen zu und
können eigene Typst-Vorlagen und Schriften hinterlegen.)_

### Export-Optionen, Konformität & Verlauf

- **Hauptoptionen:** **Farbvariante** (`Farbe`, `Graustufen` oder
  `Akzent-Highlights` — stets im hellen Dokument-Branding unabhängig vom
  Dark-Mode der Oberfläche), **Papierformat** (`A4`, `Letter`, `A3`, `A5` oder
  `16:9`) und **Ausrichtung** (`Hochformat` / `Querformat`).
- **Erweiterte Optionen:** **Dokumentversion** (`Aktuell` oder benannte
  Version), **Sprache / Gebietsschema** (steuert Ausgabetexte & Zahlenformate,
  übersetzt keinen Inhalt), **Bildqualität** (`niedrig`, `mittel`, `hoch`,
  `verlustfrei`), **Konformitätsprofil** (**`PDF/A-2u` als Standard**, `PDF 1.7
(Tagged)`, `PDF/A-1b`, `PDF/A-2b`, `PDF/A-3b`, `PDF/UA-1`),
  **Inhaltsverzeichnis** (`Aus` / `Automatisch` / `Immer`), **Fußzeilenstil**,
  **Seitennummerierung**, **Deckblatt**, **Vertraulichkeitsvermerk** und
  typisierte Vorlagenfelder.
- **Inhaltstreue:** Fußnoten landen am Seitenende, Endnoten am Dokumentende,
  LaTeX-Formeln werden nativ über MiTeX/Typst gesetzt, eingebettete
  `/calc`-Tabellen drucken sichtbare formatierte Werte auf mehrseitigen
  Spaltenbändern, und große Edgeless-Flächen zeigen vorab einen
  Skalierungshinweis.
- **PDF-Export-Verlauf (rechte Seitenleiste):** Zeigt Status, Seitenzahl,
  Sprache und Fehlerklasse, erlaubt **Erneut herunterladen** sowie **Erneut
  exportieren** mit vorausgefüllten Einstellungen. Fehlende Pflicht-Metadaten
  mit Export-Sperre verhindern den Export bis zur Vervollständigung.

## Einzel- und Auswahl-Exporte

### Einzel-Exportmenü (`Exportieren`)

- **Seitenmodus:** **Typst-PDF**, **Word (`.docx`)** _(online)_, **OpenDocument
  Text (`.odt`)** _(online)_, **HTML** _(eigenständige Lesekopie)_,
  **Markdown**, **PNG**, **Snapshot (`.zip`)** und **Drucken**.
- **Textdokumente (WordCraft Studio):** Über **Dokument herunterladen** in der
  Kopfzeile (und `… → Exportieren`) stehen **Aktuelle Datei
  (`.docx`/`.docm`/`.dotx`/`.dotm`)**, **Hochgeladene Originaldatei**, **Als
  PDF herunterladen** _(WordCraft-Layout-PDF)_ und **Drucken** (`Cmd/Strg + P`)
  bereit; im Versionsverlauf zusätzlich **Diese Version herunterladen**.
- **Edgeless / Präsentationen:** **PowerPoint (`.pptx`)** _(erfordert ≥ 1
  Folienrahmen, online)_, **Typst-PDF**, **HTML**, **Markdown** und **Snapshot**.
- **Diagramme:** `.mmd`, Mermaid-Markdown, `.svg`, `.png` (BPMN: `.bpmn`,
  `.svg`).
- **Tabellenkalkulationen & Datenbanken:** Direkt über deren eigene
  Werkzeugleisten (**Aktuelle `.xlsx` / Original-XLSX**; **CSV /
  JSON-v4-Snapshot**).

### Mehrfach-Auswahl-Export (`Auswahl exportieren`)

Markiere in **Alle Inhalte** per Kontrollkästchen **1 bis 100 Dokumente** und
wähle im Kopfmenü **Auswahl exportieren**:

- Wähle das Zielformat für Seiten: **Word (`.docx`)**, **PDF** _(nutzt die
  Standard-Typst-Vorlage des Arbeitsbereichs)_ oder **Markdown**.
- Markierte **Textdokumente** werden als aktuelle `.docx`-Datei oder als
  WordCraft-Layout-**PDF** exportiert (sind ausschließlich Textdokumente
  markiert, erscheint direkt **Format für Textdokumente** ohne Markdown-Option).
  Enthält ein markiertes Textdokument externe Serienbrief-Verknüpfungen, bricht
  der Auswahl-Export sicher ab (`HTTP 409`) – exportiere dieses Dokument
  einzeln, um das Entfernen der Verknüpfungen gezielt zu bestätigen.
- Markierte **Tabellenkalkulationen** werden automatisch als aktuelle `.xlsx`
  und gerahmte **Präsentationen** als `.pptx` mit eingepackt.
- Ergebnis ist ein einzelnes atomares ZIP (bis **256 MiB**). Bei
  Konvertierungshinweisen liegt eine **`conversion-warnings.json`** im Archiv.
  Datenbanken exportierst du separat unter **Datenbanken**.

## Weiterführende Anleitungen

- Grenzen bei Tabellenkalkulation & Präsentationen: [Tabellenkalkulation & Präsentationen](./spreadsheets-and-presentations.md)
- Inhalte importieren & migrieren: [Umstieg & Import](./migrating-and-importing.md)
- PDF-Fehler & gesperrtes Veröffentlichen lösen: [Häufige Fragen & Problemlösung](./faq-and-troubleshooting.md)
- Betriebsleitfäden (Englisch): [Public publishing](../../ops/data/public-publishing.md) · [PDF templates](../../ops/data/pdf-export-templates.md) · [Metadata & versioning](../../ops/administration/document-metadata-versioning.md)
