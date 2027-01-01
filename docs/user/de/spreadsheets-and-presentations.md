<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Tabellenkalkulation und Präsentationen

[Dokumentation](../../README.md) / [Benutzerdokumentation](./README.md) · [English](../spreadsheets-and-presentations.md)

Arbeite mit servergestützten **Tabellenkalkulationen (Workbooks)**, bette
interaktive **`/calc`-Rechentabellen** direkt auf Seiten ein und erstelle
Präsentationen im **Präsentations-Studio** mit Theme-fähigen Vorlagen,
Übergängen sowie PowerPoint-(`.pptx`)- und PDF-Export. Für native kollaborative
**Textdokumente** (`.docx` / WordCraft Studio) siehe
[Schreiben, Lesen und Wissen organisieren](./writing-and-organizing.md#textdokumente-wordcraft-studio).

| Abschnitt                                                                                            | Inhalt                                                                                  |
| ---------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------- |
| [Tabellenkalkulationen erstellen und bearbeiten](#tabellenkalkulationen-erstellen-und-bearbeiten)    | Anlegen, `.xlsx`-Import, Formeln, deutsche Funktionsnamen und Formatierung              |
| [Datenwerkzeuge, Blätter und Berechnungsinspektor](#datenwerkzeuge-blätter-und-berechnungsinspektor) | Bedingte Formatierung, Sortieren/Filtern, Suchen & Ersetzen, Fixieren und Excel-Hinweis |
| [Live-`/calc`-Rechentabellen auf Seiten einbetten](#live-calc-rechentabellen-auf-seiten-einbetten)   | Bereiche erstellen/verknüpfen, direkte Bearbeitung, Verlauf, PDF und öffentliche Seiten |
| [Ehrliche Excel-(`.xlsx`)-Grenzen](#ehrliche-excel-xlsx-grenzen)                                     | Was unverändert erhalten bleibt und wo Excel neu berechnen muss                         |
| [Präsentationen im Studio gestalten](#präsentationen-im-studio-gestalten)                            | 5 Theme-fähige 16:9-Vorlagen, 7 Folienlayouts, zweizeilige Studioleiste und Übergänge   |
| [Präsentieren sowie PowerPoint- und PDF-Export](#präsentieren-sowie-powerpoint--und-pdf-export)      | Wiedergabemodus, Sprechernotizen, PPTX-Grenzen und Typst-Folien-PDFs                    |

## Tabellenkalkulationen erstellen und bearbeiten

Tabellenkalkulationen laufen servergestützt in Online-Arbeitsbereichen (setzt
das Recht zum Erstellen von Dokumenten voraus):

- **Leer anlegen:** Pfeil neben **Neues Dokument** in der linken Seitenleiste →
  **Tabellenkalkulation**.
- **`.xlsx` importieren:** **Alle Inhalte** → Menü → **Importieren → Excel**
  (bis 32 MiB) oder eine `.xlsx`-Datei einfach auf eine Seite ziehen, um
  gespeicherte Werte (`A1:J20` auf bis zu 4 sichtbaren Blättern) in der Vorschau
  zu prüfen und bei Bedarf über **Als Tabellenkalkulation importieren** voll
  bearbeitbar zu machen.

### Formeln, Ausfüllkästchen und deutschsprachige Funktionsnamen

- Beginne Formeln mit `=` (oder mit `'`, um Eingaben als reinen Text zu
  speichern). Klicke oder ziehe über Zellen — auch über Blattgrenzen hinweg —,
  um Zellbezüge direkt einzufügen; `$` fixiert Spalte oder Zeile (`=A1*$B$1`).
- Ziehe das **Ausfüllkästchen** unten rechts an einer Zelle zum automatischen
  Ausfüllen, nutze **Kopieren / Einfügen** (passt relative Bezüge an) oder
  **Als Werte einfügen**, oder summiere markierte Zahlen per **AutoSumme (`Σ`)**.
- **Lokalisierte Formelsyntax (DE, EN, FR, ES):** Formeln werden intern
  standardkonform in `.xlsx` gespeichert, in der Oberfläche aber in deiner
  Sprache samt lokalen Trennzeichen (im Deutschen `;` für Argumente und `,` als
  Dezimaltrennzeichen) angezeigt und eingegeben:

| Deutsch      | Englisch  | Français     | Español    | Beispiel (DE / EN)                                        |
| ------------ | --------- | ------------ | ---------- | --------------------------------------------------------- |
| `SUMME`      | `SUM`     | `SOMME`      | `SUMA`     | `=SUMME(A1:A5;1,5)` / `=SUM(A1:A5,1.5)`                   |
| `MITTELWERT` | `AVERAGE` | `MOYENNE`    | `PROMEDIO` | `=MITTELWERT(B2:B10)` / `=AVERAGE(B2:B10)`                |
| `WENN`       | `IF`      | `SI`         | `SI`       | `=WENN(A1>0;"Ja";"Nein")` / `=IF(A1>0,"Yes","No")`        |
| `SVERWEIS`   | `VLOOKUP` | `RECHERCHEV` | `BUSCARV`  | `=SVERWEIS(A2;D:E;2;FALSCH)` / `=VLOOKUP(A2,D:E,2,FALSE)` |
| `RMZ`        | `PMT`     | `VPM`        | `PAGO`     | Regelmäßige Zahlungsberechnung                            |

_(Lokalisierte Namen umfassen ebenso `ANZAHL`, `RUNDEN`, `SUMMEWENN`,
`SUMMEWENNS`, `ZÄHLENWENN`, `WENNFEHLER`, `UND`, `ODER`, `HEUTE`, `DATUM`,
`TAG`, `MONAT`, `JAHR`, `WAHR`/`FALSCH` sowie `MIN`, `MAX` und `ABS`.)_

### Formatierung und Tastaturbedienung

- **Bestätigen / Abbrechen:** `Enter` speichert und springt nach unten, `Tab`
  speichert und springt nach rechts, `Escape` verwirft. Außerhalb der Eingabe
  verlässt `Tab` das Raster; `Umschalt + F10` öffnet das Zell-Kontextmenü.
- **Zellformatierung (bis zu 16.384 Zellen je Auswahl):** Schriftart (8
  Vorgaben + Standard), Größe (8–48 pt), **Fett (`Cmd/Strg + B`)**, **Kursiv
  (`Cmd/Strg + I`)**, **Unterstrichen (`Cmd/Strg + U`)**, Durchgestrichen, je
  16 Text- und Füllfarben, 9 Rahmenvorgaben, horizontale/vertikale Ausrichtung,
  **Textumbruch**, **Verbinden & zentrieren**, **Format übertragen**
  (Doppelklick zum Sperren) sowie Zahlenformate (`Allgemein`, `Zahl`, `Tausender`,
  `Prozent`, `Datum`, Währung `EUR €` / `USD $` / `GBP £`, Nachkommastellen
  +/-). Bei gemischten Formaten zeigt die Leiste **Gemischt** und ändert nur die
  gewählte Eigenschaft, ohne eigene Excel-Formate zu überschreiben.

## Datenwerkzeuge, Blätter und Berechnungsinspektor

- **Bedingte Formatierung:** Hervorhebungsregeln (`Größer als`, `Kleiner als`,
  `Gleich`, `Ungleich`, `Zwischen`, `Text enthält`, `Doppelte Werte`), 3
  **Farbskalen** und **Datenbalken**.
- **Sortieren & Filtern:** Schnellsortierung A–Z / Z–A, **Benutzerdefiniertes
  Sortieren** (bis 3 Ebenen, Kopfzeilen und Groß-/Kleinschreibung) sowie
  **AutoFilter** je Spalte.
- **Suchen & Ersetzen:** Groß-/Kleinschreibung (`Aa`), ganze Zelle (`=`), in
  Formeln suchen (`fx`), aktuelles Blatt vs. gesamte Arbeitsmappe, Ersetzen /
  Alle ersetzen.
- **Ansicht & Struktur:** **Fenster fixieren** (aktive Zelle, oberste Zeile,
  erste Spalte), ansichtslokale Schalter für **Gitternetzlinien** und
  **Zeilen-/Spaltenköpfe**, Rechtsklick auf Zeilen-, Spalten- oder Blattreiter
  zum Einfügen, Umbenennen, Verschieben oder Löschen (inkl. Prüfung auf
  beschädigte Bezüge).
- **Inspektor „Berechnung und Ergebnisse“:** Direkt neben den Blattreitern;
  ermöglicht manuelles **Neu berechnen** und den direkten Sprung zu Einträgen
  in allen fünf Kategorien: **Formel erhalten · Kein gespeichertes Ergebnis**,
  **Formel erhalten · Letzter gespeicherter Wert**, **Kein gespeichertes
  Ergebnis**, **Gespeichertes Ergebnis** und **Objektposition**. Mit **Für die
  Neuberechnung ist Excel erforderlich** markierte Formeln bleiben samt letztem
  gespeichertem Wert erhalten und zeigen niemals erfundene Nullen an.
- **Verlauf, Konflikte & Download:** Eingebauter **Versionsverlauf** (Vorschau
  und Download älterer Stände), sicheres **Neu laden → Erneut anwenden /
  Verwerfen** bei parallelen Änderungen sowie Download als **Aktuelle Version
  (`.xlsx`)** oder byte-identische **Original-XLSX**.

## Live-`/calc`-Rechentabellen auf Seiten einbetten

Tippe **`/calc`** auf einer bearbeitbaren Seite in einem servergestützten
Arbeitsbereich (keine Vorlage):

- **Neue Berechnung** _(Standard)_: Erstellt automatisch eine neue
  Tabellenkalkulation im Ordner der Seite und bettet das aktive Rechengitter
  ein.
- **Tabellenkalkulation wählen:** Verknüpft einen Bereich aus einer bestehenden
  Arbeitsmappe desselben Arbeitsbereichs über benannten Bereich, Excel-Tabelle,
  Ziehauswahl oder Bereichsangabe (z. B. `B14:H28`).
- **Direkt auf der Seite arbeiten:** Zellen direkt im Dokument bearbeiten (bei
  Bearbeitungsrecht an Seite und Arbeitsmappe), Höhe skalieren (`96–640 px`),
  **Gitternetzlinien** und **Kopfzeilen** je Block umschalten sowie
  Block- und Zell-Rückgängig sauber getrennt nutzen.
- **Verlauf, PDF & öffentliche Seiten:**
  - Der Seitenverlauf hält exakt Revision und Zellbereich fest; beim
    Wiederherstellen der Seite bleibt die Arbeitsmappe selbst unverändert.
  - Der **Typst-PDF-Export** gibt sichtbare formatierte Werte aus (breite
    Bereiche werden automatisch sauber auf Folgeseiten umbrochen) und prüft das
    Leserecht an der Arbeitsmappe erneut beim Download.
  - **Öffentliche HTML-Seiten** zeigen einen neutralen Platzhalter, sofern du
    nicht **sowohl** **Eingefrorene Werte auf öffentlicher Seite einschließen**
    am Block aktivierst **als auch** die zugrunde liegende Arbeitsmappe
    eigenständig veröffentlichst. Formeln, ausgeblendete Zeilen/Spalten und
    interne Kennungen werden in PDF und öffentlichem HTML stets entfernt.

## Ehrliche Excel-(`.xlsx`)-Grenzen

Myoxus setzt auf **verlässlichen `.xlsx`-Erhalt und flüssige Alltagsarbeit**
statt auf unhaltbare 100-%-Excel-Versprechen:

- **Unverändert erhalten:** Ungeänderte Dateien werden byte-identisch
  heruntergeladen. Bearbeitete Exporte bewahren unberührte Formeln,
  formatierte Tabellen, Druckbereiche, benutzerdefinierte Eigenschaften,
  `xl/richData/*`, `extLst` und verknüpfte Formularsteuerelemente
  (`xl/ctrlProps/*`).
- **Als „Für die Neuberechnung ist Excel erforderlich“ markiert (Formel & Cache bleiben):**
  Unbekannte Add-ins, Web-/Fremdfunktionen (`WEBSERVICE`, `IMAGE`, `RTD`,
  `STOCKHISTORY`), Ganzspalten-`XLOOKUP`-Sonderfälle, negative `XNPV`-Raten und
  spezielle `WORKDAY`/`WORKDAY.INTL`-Grenzfälle.
- **Sicher abgewiesen ohne Beschädigung:** Alte CSE-Matrixformeln (`{=...}`),
  Bearbeitungen in dynamischen Spill-Folgezellen sowie strukturelle
  Zeilen-/Spalteneingriffe, die verknüpfte Formularsteuerelemente verschieben
  würden.
- **Nicht unterstützt:** Makro-Ausführung (`.xlsm`), passwortverschlüsselte
  Arbeitsmappen und alte Binärformate (`.xls`, `.xlsb`).

## Präsentationen im Studio gestalten

Öffne den Pfeil neben **Neues Dokument** in der linken Seitenleiste →
**Präsentation**, um ein kollaboratives Foliendeck auf der Edgeless-Fläche zu
erstellen.

### Theme-fähige Vorlagen & Folienlayouts

In servergestützten Arbeitsbereichen startet eine neue Präsentation mit
**`Myoxus Klar 16:9`**, automatisch abgestimmt auf das Theme deines
Arbeitsbereichs. Über **Deck-Design** stehen **5 integrierte 16:9-Vorlagen**
bereit (`Myoxus Klar`, `Myoxus Executive`, `Myoxus Markenstark`, `Myoxus
Dunkel`, `Myoxus Split Studio`) — jede mit **7 Folienlayouts** (`Titelfolie`,
`Abschnittsüberschrift`, `Titel & Inhalt`, `Zwei Spalten`, `Medien & Text`,
`Tabelle`, `Leer`) sowie den Seitenverhältnissen `16:9`, `4:3` und frei
wählbar.

### Zweizeilige Studio-Werkzeugleiste

Sobald eine Präsentation geöffnet ist, dockt oben eine zweizeilige Studioleiste
an:

- **Zeile 1 (Hauptaktionen):** Rückgängig/Wiederholen, **Format übertragen**,
  Folienzähler, **Folie hinzufügen** (mit Layout-Wahl), Folie
  duplizieren/löschen, **Deck-Design**, **Folienhintergrund**, **Einfügen**
  (**Textfeld**, **Schnellformen** [Rechteck, abgerundetes Rechteck, Ellipse,
  Dreieck, Raute], **Verbinder** [Pfeil, Linie], interaktiver 6×6-**Tabellenwähler**,
  **Bild** — plus beliebige Notizen, Mermaid- oder BPMN-Diagramme),
  **Folien-/Rahmen-Leiste**, **Sprechernotizen**, **PowerPoint exportieren
  (`.pptx`)** und **Präsentieren** (**ab Anfang** oder **ab aktueller Folie**).
- **Zeile 2 (Typografie, Listen, Stil & Anordnen):** Schriftart & -größe
  (10–128 pt), Textstile & Farben, **14 Listenstile** (8 Aufzählungszeichen + 6
  Nummerierungsstile + Checklisten), horizontale & vertikale Ausrichtung,
  Füllung/Rahmen (1–8 pt, durchgezogen/gestrichelt, Verbinderkurven &
  Pfeilspitzen), Ebenenreihenfolge, Ausrichten & Verteilen, **Um 90° drehen**,
  **Gruppieren/Aufheben** sowie **Sperren/Entsperren**.

### Folienübergänge (inkl. Morph)

In der rechten **Rahmen**-Seitenleiste sortierst du Folien per Drag-and-Drop,
blendest Folien aus, schreibst **Sprechernotizen** und wählst aus **7
Übergängen**: `Keine`, `Überblenden`, `Schieben`, `Wischen`, `Zoom`,
`Schwenken` und **`Morph`** (animiert zusammengehörige Elemente fließend
zwischen aufeinanderfolgenden Folien) mit Richtung und Dauer (`0–5000 ms`).

## Präsentieren sowie PowerPoint- und PDF-Export

### Wiedergabemodus

Ein Klick auf **Präsentieren** aktiviert automatisch den **Fokusmodus** und
Vollbild:

- Steuere mit **`Pfeil links` / `Pfeil rechts`** (ausgeblendete Folien werden
  übersprungen); **`Esc`** schließt zunächst offene Einblendungen und beendet
  danach die Präsentation.
- Die schwebende Leiste unten bietet Folienwechsel, ein scrollbares
  **Sprechernotizen**-Fenster, die **Folienreihenfolge** zum direkten Springen
  oder Umsortieren, **Vollbild** sowie **Wiedergabe-Einstellungen**
  (**Bildschirm ausfüllen** vs. Einpassen, **Dunkler Hintergrund**, **Leiste
  ausblenden**).

### PowerPoint-(`.pptx`)-Import, -Export und Typst-Folien-PDFs

| Ablauf                                                                                                                                            | Was sauber übernommen wird                                                                                                                                                                                                                                              | Ehrliche Grenzen & Hinweise                                                                                                                                                                                                                                          |
| ------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Import `.pptx` / `.potx` / `.ppsx` / `.ppt`** _(Alle Inhalte → Importieren oder auf Seite ziehen; max. 100 MiB; akzeptiert auch `.pot`/`.pps`)_ | Folien, Seitenverhältnis, Hintergründe, formatierter Text/Listen/Links, Tabellen, Formen, Verbinder, Gruppen, Bilder (inkl. Vektor-SVG), Sprechernotizen und Übergänge                                                                                                  | **Passwortgeschützte PowerPoint-Dateien werden nicht unterstützt** (Passwort zuvor entfernen). Einzelobjekt-Animationen entfallen (`element_animations_omitted`); Diagramme, SmartArt, 3D und komplexe Vektorformen werden mit Hinweis sauber als 2×-WebP gerastert. |
| **Export `.pptx`** _(Studioleiste oder Exportmenü; erfordert Edgeless-Modus mit ≥ 1 Folienrahmen)_                                                | Native PowerPoint-Folien, Text, Formen, Verbinder, Tabellen, Bilder, Sprechernotizen und Übergänge (auch automatisch im **Auswahl exportieren**-ZIP)                                                                                                                    | LaTeX-Formeln werden als Monospace-Textfelder exportiert (`latex_exported_as_text`); Mermaid-/BPMN-Blöcke als Platzhalter mit Titel & Quelltext (`diagram_exported_as_placeholder`); Tabellen in eingebetteten Notizen werden vereinfacht.                           |
| **Export als PDF**                                                                                                                                | **Präsentations-Decks** exportierst du über `Exportieren → Als PDF exportieren`. Zusätzlich lassen sich normale **Seitendokumente** über 3 integrierte Typst-16:9-Folienvorlagen (`Klar`, `Fokus`, `Navigator`) als Folien-PDF setzen (`H1` = Abschnitt, `H2` = Folie). | Alle Optionen siehe [Zusammenarbeit, Freigabe & Export](./collaboration-and-publishing.md#typst-pdf-export).                                                                                                                                                         |

## Weiterführende Anleitungen

- Native kollaborative Textdokumente (`.docx` / WordCraft Studio): [Schreiben, Lesen und Wissen organisieren](./writing-and-organizing.md#textdokumente-wordcraft-studio)
- Diagramme auf Seiten & Folien: [Diagramme und visuelle Studios](./diagrams.md)
- Import von Office, Notion, Confluence & Obsidian: [Umstieg & Import](./migrating-and-importing.md)
- Typst-PDF- & Auswahl-Export: [Zusammenarbeit, Freigabe & Export](./collaboration-and-publishing.md)
