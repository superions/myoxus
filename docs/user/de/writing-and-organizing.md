<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Schreiben, Lesen und Wissen organisieren

[Dokumentation](../../README.md) / [Benutzerdokumentation](./README.md) · [English](../writing-and-organizing.md)

Verfasse strukturierte Dokumente im Virgultum-Editor, wechsle fließend zwischen
ruhigem Lesemodus und gemeinsamer Bearbeitung, organisiere wachsende
Arbeitsbereiche mit Ordnern, Übersichtsseiten, Sammlungen, Tags und
Tagesjournalen und erkunde Zusammenhänge visuell im Dokumentgraph.

| Abschnitt                                                                                         | Inhalt                                                                                   |
| ------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------- |
| [Schreiben im Virgultum-Editor](#schreiben-im-virgultum-editor)                                   | Blöcke, Slash-Menü (`/`), Callouts, Verweise, Einbettungen, Mathe, Fußnoten und Tabellen |
| [Textdokumente (WordCraft Studio)](#textdokumente-wordcraft-studio)                               | Native `.docx`-Bearbeitung, Menüband, Kommentare, Änderungen nachverfolgen, Druck & PDF  |
| [Lesemodus, Fokusmodus und Suchen & Ersetzen](#lesemodus-fokusmodus-und-suchen--ersetzen)         | Sicheres Lesen, Statusleiste, Seitenbreite, Überschriften falten und Suchen & Ersetzen   |
| [Strukturieren mit Ordnern und Übersichtsseiten](#strukturieren-mit-ordnern-und-übersichtsseiten) | Verschachtelte Ordnerverweise, manuelle Sortierung und Register-Übersichten              |
| [Sammlungen, Tags und Tagesjournale](#sammlungen-tags-und-tagesjournale)                          | Manuelle + regelbasierte Sammlungen, zentraler Tag-Katalog, Baum-Tags und Journale       |
| [Dokumentgraph](#dokumentgraph)                                                                   | Lokaler Graph in der Seitenleiste und Gesamtgraph mit Filtern                            |
| [Tastaturkürzel und Tastaturschemata](#tastaturkürzel-und-tastaturschemata)                       | `Myoxus-Standard` vs. `Obsidian-kompatibel` und eigene Belegungen                        |

## Schreiben im Virgultum-Editor

Jedes Dokument besteht aus einem **Seitentitel** und frei kombinierbaren
**Blöcken** (Absätze, Überschriften, Listen, Callouts, Tabellen, Code, Formeln,
Bilder, Diagramme und eingebettete Ansichten). Tippe `/` in eine leere Zeile,
um das **Slash-Menü** zu öffnen, filtere per Suchbegriff oder schließe es mit
`Escape`.

### Blockgruppen im Slash-Menü (`/`)

| Kategorie                                         | Wichtige Blöcke & Aktionen                                                                                                                                                                                                                                                                                                                |
| ------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Grundlagen**                                    | Text, **Überschrift 1–3** und Untermenü **Überschrift 4–6**, Dachzeile (**Eyebrow**), **Zitat**, **Trennlinie**, **Codeblock** (Syntaxhervorhebung), **Inline-Formel** (KaTeX), **Anmerkung**, **Fußnote** und **Endnote**                                                                                                                |
| **Listen**                                        | Aufzählung, Nummerierte Liste, **Aufgabenliste** (interaktive Kontrollkästchen)                                                                                                                                                                                                                                                           |
| **Callouts**                                      | **13 semantische Callout-Typen** (direkt: Hinweis/Callout, Info, Tipp, Warnung; Untermenü: Zusammenfassung, Aufgabe, Erfolg, Frage, Fehler, Gefahr, Bug, Beispiel, Zitat)                                                                                                                                                                 |
| **Seite & Verweise**                              | **Neues verknüpftes Dokument**, **Bestehendes Dokument verlinken** (auch direkt im Text über `@` oder `[[`)                                                                                                                                                                                                                               |
| **Inhalte & Medien**                              | **Tabelle**, **Bild**, **Lesezeichen**, **Dateianhang**, eingebetteter **PDF**-Betrachter, **Einbettung / Iframe** (YouTube, GitHub/GitLab/Forgejo, Figma, Loom), **Termin**, **Inhaltsverzeichnis**, **Block-Formel** (KaTeX), **Rechentabelle** (`/calc`), **Seitenverzeichnis**, **Seitenbericht**, **Abschnitt oder Block einbetten** |
| **Diagramme**                                     | **BPMN 2.0**-Prozesseditor und **Mermaid**-Untermenü (25 Starter-Vorlagen über 22 visuelle Studios) — siehe [Diagramme und visuelle Studios](./diagrams.md)                                                                                                                                                                               |
| **Datum**                                         | **Heute**, **Morgen**, **Gestern** (`JJJJ-MM-TT`) und **Jetzt** (`HH:MM`)                                                                                                                                                                                                                                                                 |
| **Datenbank** _(servergestützte Arbeitsbereiche)_ | **Neue Aufgabe**, **Bestehende Datenbank einbetten**, **Neue Tabelle**, **Neues Projekt**                                                                                                                                                                                                                                                 |
| **Aktionen & KI**                                 | Nach oben/unten verschieben, Kopieren, Duplizieren, Löschen, **Dokumentfelder / Vorlagenvariablen**, **Baustein einfügen** sowie **KI fragen** _(wenn aktiviert)_                                                                                                                                                                         |

### Callouts, Textformatierung und Verweise

- **Callouts anpassen:** Wähle für jedes Callout eine von **3 Darstellungen**
  (**Weich**, **Akzent**, **Umriss**), eine Hintergrundfarbe, ein eigenes
  Symbol/Emoji, einen bearbeitbaren Titel sowie optionales **Auf-/Zuklappen**
  mit Standardzustand offen oder geschlossen.
- **Formatierung & Markdown-Kürzel:** Markiere Text für die schwebende
  Formatierungsleiste (Fett, Kursiv, Unterstrichen, Durchgestrichen,
  Inline-Code, Link, 8 Textfarben, 5 Hervorhebungsfarben, Label-Töne). Gängige
  Markdown-Kürzel funktionieren direkt beim Tippen: `# `–`###### `, `**fett**`,
  `*kursiv*`, `~~durchgestrichen~~`, `` `code` ``, ` ``` ` + Leertaste
  und `***`.
- **Interne Verweise & Einbettungen:** Mit `@` oder `[[` verknüpfst du
  Dokumente oder Blöcke, ohne Text zu kopieren. Über **Abschnitt oder Block
  einbetten** bindest du einen live synchronisierten Ausschnitt ein. Verweise
  erteilen niemals zusätzliche Rechte — Empfänger benötigen weiterhin
  Leserecht am Ziel.
- **Fußnoten, Endnoten & Anmerkungen:** Fußnoten erscheinen im PDF-Export am
  Seitenende, Endnoten gesammelt am Textende. **Anmerkungen** (`%% … %%`)
  bleiben im Editor sichtbar, werden in öffentlichen HTML-Seiten und PDFs aber
  ausgeblendet.
- **Seite vs. Edgeless:** Mit `Alt/Option + S` (oder dem Kopfzeilen-Umschalter)
  wechselst du ein Dokument zwischen fließender **Seite** und freier
  **Edgeless**-Arbeitsfläche, ohne eine Kopie anzulegen.

## Textdokumente (WordCraft Studio)

Neben fließenden Seiten unterstützen servergestützte Arbeitsbereiche native
kollaborative **Textdokumente** (`.docx`-, `.docm`-, `.dotx`- und `.dotm`-Pakete)
im **WordCraft Studio**:

- **Erstellen & importieren:** Klicke in der linken Seitenleiste auf **Neues
  Dokument** → **Textdokument** (leere A4-/Letter-Seite), wähle eine
  **Arbeitsbereichs-Vorlage** oder **Neues Textdokument aus `.dotx`** in der
  Vorlagengalerie (unterstützt `.dotx` und `.dotm`, auch passwortgeschützte
  Vorlagen) oder importiere `.docx`-, `.docm`-, `.dotx`-, `.dotm`-, `.doc`-,
  `.odt`-, `.fodt`- und `.rtf`-Dateien (bis 100 MiB) über **Alle Inhalte →
  **Alle Inhalte → Importieren** (samt Ablagebereich), direkt per
  Drag-and-Drop aus Finder/Explorer auf einen Ordner in der linken Seitenleiste
  bzw. auf eine geöffnete Ordner-Übersichtsseite oder per Drag-and-Drop auf
  eine geöffnete Cloud-Seite. Native OOXML-Importe behalten ihr Paket unverändert bei und über
  **Hochgeladene Originaldatei** lädst du jederzeit die unveränderten
  Original-Bytes herunter; ältere `.doc`-, `.odt`-, `.fodt`- und `.rtf`-Dateien
  werden beim Import in natives `.docx` überführt, und `.docm`- bzw.
  `.dotm`-Uploads erfordern eine ausdrückliche MIME-Freigabe auf dem Server
  (Makros werden niemals ausgeführt).
- **Zweizeiliges Menüband, Lineal & kontextabhängige Rechtsklick-Menüs:**
  Formatiere Text, Formatvorlagen, Listen, Absätze, Tabstopps, Tabellen (samt
  verbundenen Zellen, Spalten-/Zeilengrößen und verschachtelten Tabellen),
  eingebundene und textumflossene Bilder, Formen, Textfelder,
  Inhaltssteuerelemente, Gleichungen, Felder, Textmarken, Fuß- und Endnoten
  sowie mehrteilige Seitenlayouts, Kopf-/Fußzeilen, Wasserzeichen und
  Seitenrahmen über die Tabs **Start**, **Einfügen**, **Layout**, **Überprüfen**
  und **Ansicht** samt kontextbezogenen Tabs (**Tabelle**, **Bild**, **Kopf- und
  Fußzeile**). Das Kontextmenü per Rechtsklick passt sich direkt an das
  angeklickte Element an: Textformatierung und Tabstopps im Fließtext; Zeilen
  und Spalten einfügen/löschen, Zellen verbinden/teilen, Kopfzeile wiederholen,
  Spalten gleichmäßig verteilen und Beschriftung in Tabellen; Textumbruch, Drehen,
  Spiegeln, Beschriftung, Verknüpfung und Löschen bei Bildern und Formen;
  Öffnen, Bearbeiten und Entfernen bei Hyperlinks; Feldfunktion umschalten und
  Sperren/Entsperren bei Feldern sowie direktes **Annehmen** und **Ablehnen**
  bei nachverfolgten Änderungen.
- **Echtzeit-Zusammenarbeit & Dokumentschutz:** Mehrere Personen bearbeiten
  dasselbe Textdokument gleichzeitig mit Live-Cursorn, **Versionsverlauf**
  (Vorschau, Versionsvergleich, Wiederherstellen und **Diese Version
  herunterladen** für ältere Paketstände) sowie vollem OOXML-Schutz für alle
  fünf Bearbeitungsbeschränkungen (**Schreibgeschützt**, **Nur Kommentare**,
  **Änderungen nachverfolgen**, **Formulare** und **Formatierungsschutz**)
  sowie **Änderungsschutz** und **digitale Signatur** – samt direktem
  **Entsperren** (ggf. mit Passwortabfrage), **Kopie bearbeiten** und
  erzwungener Änderungsverfolgung.
- **Verankerte Kommentare & Rolle „Kommentator“ / „Kann kommentieren“:**
  Markiere Text und lege über **Überprüfen**, das Kontextmenü oder die rechte
  Seitenleiste **Kommentare** verankerte Diskussionsstränge an, antworte oder
  schließe Kommentare ab und lade Prüferinnen und Prüfer mit der
  Arbeitsbereichs-Rolle **Kommentator** oder der Dokumentberechtigung **Kann
  kommentieren** ein, ohne den Fließtext freizugeben. Importierte
  Word-Kommentare bleiben beim `.docx`-Export erhalten.
- **Änderungen nachverfolgen & Überprüfung:** Aktiviere **Änderungen
  nachverfolgen** unter **Überprüfen**, um Einfügungen, Löschungen,
  Formatierungen sowie Absatz- und Tabellenänderungen mit Autor und Zeitstempel
  aufzuzeichnen. Wechsle zwischen **Alle Markups**, **Einfaches Markup**,
  **Kein Markup** und schreibgeschütztem **Original**, springe über die rechte
  Seitenleiste **Überprüfung** von Änderung zu Änderung und nimm einzelne oder
  alle Änderungen an bzw. lehne sie ab.
- **Ansicht, Live-Gliederung, Druckvorschau & Drucken (`Cmd/Strg + P`):**
  - Schalte **Lineal**, **Seitenhilfslinien**, **Feldfunktionen
    (`Umschalt + F9`)** und **Kommentare anzeigen** (standardmäßig aus für ein
    sauberes Druck- und Lesebild) um und zoome stufenlos und gestochen scharf
    von `50 %` bis `200 %` (in der Druckvorschau zusätzlich **Seitenbreite**).
  - Die rechte **Struktur**-Gliederung aktualisiert sich unter **Bearbeiten**
    live bei jeder Überschriftenänderung und springt in der **Druckvorschau**
    direkt zur passenden Seite.
  - Wechsle im Tab **Ansicht** zwischen **Bearbeiten** und **Druckvorschau**,
    um exakt umbrochene Seiten passend zu deinen aktuellen Änderungen, dem
    aktiven Markup-Modus und der Einstellung **Kommentare anzeigen** zu prüfen.
  - Mit **`Cmd/Strg + P`** (oder über **Drucken** im Tab **Ansicht** bzw. im
    Menü **Dokument herunterladen**) druckst du exakt gerenderte
    hochauflösende Seiten direkt im Browser und in der Electron-Desktop-App; im
    Menü **Dokument herunterladen** (und unter `… → Exportieren`) stehen
    **Aktuelle Datei (`.docx`/`.docm`/`.dotx`/`.dotm`)**, **Hochgeladene
    Originaldatei**, **Als PDF herunterladen** und **Drucken** bereit.
- **Öffentliche Freigabe:** Veröffentliche ein Textdokument über **Teilen** als
  schreibgeschützte Seitenansicht mit **PDF**-Download – Kommentare,
  nachverfolgte Änderungen und die Original-`.docx`-Datei werden über
  öffentliche Links niemals offengelegt.

## Lesemodus, Fokusmodus und Suchen & Ersetzen

### Lesemodus vs. Bearbeitungsmodus

Wenn du Bearbeitungsrechte an einem Seitendokument hast, schaltest du über die
Kopfzeile, die untere Statusleiste oder `Cmd/Strg + Umschalt + E`
(`Cmd/Strg + E` im Obsidian-kompatiblen Schema) zwischen **Bearbeitungsmodus**
und **Lesemodus** um:

- Im **Lesemodus** ist das Dokument vor versehentlichen Änderungen geschützt,
  Links öffnen sich direkt beim Klick und Diagramme passen sich sauber an die
  Lesespalte an.
- Ein Klick zurück in den **Bearbeitungsmodus** stellt alle Editorfunktionen
  sofort wieder her. Der Lesemodus ist rein persönlich und ändert keine
  Berechtigungen.

### Statusleiste, Seitenbreite, Fokusmodus & Überschriften falten

Die untere **Dokument-Statusleiste** in der Seitenansicht zeigt:

- Aktuellen **Synchronisationsstatus** (`Synchronisiert`, `Speichert…`,
  `Offline`, `Ausstehende Offline-Änderungen`, `Sitzung abgelaufen`)
- **Wortanzahl**, **Zeichenanzahl** und **geschätzte Lesezeit** (200 Wörter/Min.)
- Klickbaren **Backlinks-Zähler** (öffnet **Links & Verweise** in der rechten
  Seitenleiste)
- Umschalter **Standard / Volle Breite** (globaler Standard unter
  **Einstellungen → Editor**)
- **Fokusmodus** (`Cmd/Strg + Umschalt + \`) — blendet beide Seitenleisten für
  maximale Ruhe aus; beim Beenden wird der vorherige Zustand wiederhergestellt

In langen Dokumenten helfen die rechte **Struktur**-Gliederung sowie die
Befehlspaletten-Aktionen **Alle einklappen** / **Alle ausklappen**.

### Suchen & Ersetzen

Mit `Cmd/Strg + F` öffnest du **Suchen**, mit `Cmd/Strg + Umschalt + H`
(`Strg + H` unter Windows/Linux, `Cmd + Option + F` unter macOS) **Suchen &
Ersetzen** in der rechten Kontextleiste. Eine kurze einzeilige Textauswahl
(bis 200 Zeichen) wird automatisch als Suchbegriff übernommen. In
**Textdokumenten** durchsucht Suchen & Ersetzen neben dem Haupttext auch Kopf-
und Fußzeilen, Fuß- und Endnoten sowie Textfelder (unter Wahrung von
**Original**-Ansicht und Dokumentschutz). Im **Lesemodus** oder bei
schreibgeschützten Dokumenten funktioniert die Suche normal, während Ersetzen
sicher deaktiviert bleibt.

## Strukturieren mit Ordnern und Übersichtsseiten

Myoxus trennt **Ablage** und **Zugang** — ein Dokument kann gleichzeitig über
Ordner, Sammlungen, Tags und Favoriten erreichbar sein, ohne doppelt zu
existieren.

### Ordner

Unter **Ordner** in der linken Seitenleiste baust du verschachtelte Strukturen
für Dokumente, Datenbanken und Unterelemente auf:

- Über das Kontextmenü an der Wurzel des Arbeitsbereichs oder an einem Ordner
  erstellst du **Neuer Ordner**, **Unterordner**, **Neues Dokument** oder
  verknüpfst bestehende Dokumente über **Dokumente hinzufügen**.
- **Direktes Datei-Drag-and-Drop in Ordner:** Ziehe eine oder mehrere
  unterstützte Dateien direkt aus dem Finder oder Explorer auf einen Ordner in
  der Seitenleiste (oder auf einen Eintrag innerhalb eines aufgeklappten
  Ordners), um sie direkt in diesem Ordner anzulegen — unterstützt werden
  Word/Office (`.docx`, `.docm`, `.dotx`, `.dotm`, `.doc`, `.odt`, `.fodt`,
  `.rtf`), Excel (`.xlsx`), PowerPoint (`.pptx`, `.potx`, `.ppsx`, `.ppt`,
  `.pot`, `.pps`), Markdown (`.md`, `.markdown`), HTML (`.html`, `.htm`),
  Mermaid (`.mmd`, `.mermaid`) und BPMN 2.0 (`.bpmn`). Myoxus reißt dir dabei
  nicht den Fokus weg: Der Zielordner klappt automatisch auf, neu importierte
  Dokumente werden hervorgehoben, der erste neue Eintrag scrollt ins Sichtfeld
  und Fortschritt sowie Zusammenfassung erscheinen als kompakte Hinweise. Ganze
  Betriebssystem-Ordner und nicht unterstützte Dateitypen werden sauber
  abgelehnt; die Arbeitsbereichs-Wurzel akzeptiert keine direkten Datei-Drops.
- **Manuelle Drag-and-Drop-Reihenfolge** bleibt der Standard neben optionaler
  alphabetischer oder zeitlicher Sortierung.
- **Verweis vs. Löschen:** „Aus Ordner entfernen“ löst nur die Ordnerzuordnung
  und löscht das Dokument **nicht**. Zum Löschen nutzt du **In Papierkorb
  verschieben** am Dokument.

### Arbeitsbereichs- und Ordner-Übersichtsseiten

Die Wurzel jedes Arbeitsbereichs und jeder Ordner kann eine eigene
**Übersichtsseite** besitzen, die bearbeitbaren Einführungstext mit einem
aktuellen **Register** (Verzeichnis der enthaltenen Dokumente und Unterordner)
verbindet:

- Im Register konfigurierst du, ob Unterordner eingeschlossen werden, filterst
  nach **Tags** oder **Dokument-Metadaten**, wählst sichtbare Spalten (Titel,
  Dokumenttyp, Status, Version, Erstellt von, Erstellt am, Tags, Aktualisiert)
  und legst die Standardsortierung fest.
- **Typspezifische Dokumentsymbole im Register:** Jede Tabellenzeile zeigt das
  kanonische Symbol des jeweiligen Dokumenttyps (Seite, Textdokument,
  Tabellenkalkulation, Präsentation, Diagramm, Edgeless, Tagesjournal oder
  benutzerdefiniertes Symbol) ohne den Editor zu öffnen; frisch importierte
  Dokumente werden direkt im Register hervorgehoben.
- **Dateien direkt auf einer Ordner-Übersichtsseite ablegen:** Beim Ziehen
  unterstützter Dateien aus dem Finder oder Explorer auf eine geöffnete
  Ordner-Übersicht erscheint ein zentriertes Ablage-Overlay (auch bei
  gescrollter Liste), Dateien werden sequenziell mit Live-Fortschritt importiert
  und das Register aktualisiert sich automatisch. Beim Ablegen auf einer
  bearbeitbaren **Einleitung** übernimmt sauber der Editor selbst, ohne einen
  Doppelimport auszulösen.
- Ordner-Übersichten erben die Einstellungen des Arbeitsbereichs, bis sie
  gezielt angepasst werden.
- Übersichtsseiten unterstützen **öffentliche Veröffentlichung** (als
  Einstiegsseite) sowie **OKF-v0.3-Bundle-Export und -Import** direkt über das
  Kopfmenü.

## Sammlungen, Tags und Tagesjournale

### Sammlungen (manuelle Auswahl + dynamische Regeln)

Über **Bibliothek → Sammlungen → Neue Sammlung** kombinierst du zwei
Auswahlwege:

1. **Reiter „Dokumente“:** Wähle einzelne Dokumente gezielt per Hand aus.
2. **Reiter „Regeln“:** Erstelle dynamische Filterregeln (z. B. Tags, Titel
   oder Änderungsdatum), sodass passende Dokumente automatisch aufgenommen
   werden (Papierkorb-Einträge und leere Journale bleiben außen vor).

Eine Live-Vorschau zeigt vor dem Speichern die zusammengestellten Treffer.
Sammlungen verändern oder verschieben keine Dokumente.

### Tag-Katalog und Tag-Explorer

Myoxus pflegt einen gemeinsamen **Tag-Katalog des Arbeitsbereichs**
(**Bibliothek → Tags**), der sowohl für **Dokumente** als auch für
**Datenbank-`Tags`-Spalten** gilt:

- Ordne Tags am Dokument über die rechte Seitenleiste (**Tags**) zu oder pflege
  Name, Beschreibung und die **9 semantischen Farben** (`Rot`, `Magenta`,
  `Orange`, `Gelb`, `Grün`, `Türkis`, `Blau`, `Violett`, `Grau`) zentral unter
  **Bibliothek → Tags**.
- **Hierarchische Tags:** Ein `/` im Namen (z. B. `projekt/alpha` oder
  `betrieb/runbook`) gliedert Tags im linken **Tag-Explorer** automatisch als
  aufklappbaren Baum.
- **Reversibles Archivieren:** Archivierte Tags verschwinden aus neuen
  Auswahllisten, bleiben an historischen Dokumenten aber sichtbar und
  wiederherstellbar. Erst ein bereits archiviertes Tag lässt sich endgültig
  löschen (bereinigt verbliebene Zuordnungen).

### Tagesjournale

Öffne **Journale** links in der Seitenleiste oder drücke **`Alt + D`**, um
direkt das heutige Journal (`JJJJ-MM-TT`) zu öffnen:

- Über den **Journal**-Kalender rechts wechselst du zu beliebigen vergangenen
  oder künftigen Tagen (ergänzt durch **Agenda** und die Tages-**Aktivität**
  mit an diesem Tag erstellten oder geänderten Dokumenten).
- Wähle in den Einstellungen des Arbeitsbereichs eine **Journal-Vorlage**,
  damit jeder neue Tageseintrag automatisch deine Struktur übernimmt.
- Kalenderwochen (KW), Wochenbeginn (`Montag` oder `Sonntag`) sowie externe
  Kalenderkonten konfigurierst du unter **Einstellungen → Journal**.

## Dokumentgraph

Myoxus erzeugt einen serverseitigen **Dokumentgraph** aus
Dokument-zu-Dokument-Verweisen und Datenbank-zu-Dokument-Referenzen (fehlende
Berechtigungen oder gelöschte Ziele erscheinen als sichere Platzhalter ohne
Titelleck):

- **Lokaler Graph (rechte Seitenleiste am Dokument):** Zeigt die Umgebung des
  geöffneten Dokuments mit umschaltbarer Tiefe (**1 Schritt** / **2 Schritte**),
  Richtungsfilter (**Beide Richtungen**, **Eingehend**, **Ausgehend**) und
  direktem Sprung über **Im Gesamtgraph öffnen**.
- **Gesamtgraph (`Alle Inhalte` → Graph-Ansicht):** Visualisiert Zusammenhänge
  über den gesamten Arbeitsbereich, bietet Knotensuche mit Fokusflug, Wechsel
  zwischen **Arbeitsbereichs-Übersicht** und **Fokus-Umgebung** (bis 3 Schritte),
  Schalter **Unverknüpfte Dokumente anzeigen**, Einfärbung nach **Tag**,
  **Status** oder **Dokumenttyp**, Knotendarstellung (**Auto / Punkte /
  Karten**) sowie Filter für **Tags**, **Status**, **Dokumenttyp** und
  **Klassifikation**. Ein Klick auf einen Knoten öffnet seine direkten
  Verbindungen rechts in den **Dokumentgraph-Details**.

## Tastaturkürzel und Tastaturschemata

Unter **Kontoeinstellungen → Tastaturkürzel** durchsuchst du alle Befehle,
wechselst zwischen Tastaturschemata oder hinterlegst eigene Belegungen
(automatische **Konflikt**-Erkennung warnt bei Doppelbelegungen; eigene
Anpassungen haben stets Vorrang vor dem Schema).

### Vergleich der Tastaturschemata

| Aktion                                   | `Myoxus-Standard`         | `Obsidian-kompatibel`                       |
| ---------------------------------------- | ------------------------- | ------------------------------------------- |
| Schnelle Suche / Schnellwechsel          | `Cmd/Strg + K`            | `Cmd/Strg + O`                              |
| Befehlspalette (`>`-Modus)               | `Cmd/Strg + Umschalt + P` | `Cmd/Strg + P` _(druckt in Textdokumenten)_ |
| Lesemodus / Bearbeitungsmodus umschalten | `Cmd/Strg + Umschalt + E` | `Cmd/Strg + E`                              |
| Dokumentgraph des Arbeitsbereichs öffnen | _(nicht belegt)_          | `Cmd/Strg + G`                              |
| Heutiges Journal öffnen                  | `Alt + D`                 | `Alt + D`                                   |
| Volltext-Suchergebnisse öffnen           | `Cmd/Strg + Umschalt + F` | `Cmd/Strg + Umschalt + F`                   |

### Wichtigste Kürzel im Alltag

| Bereich         | Aktion                                                               | Tastenkürzel                                                                                       |
| --------------- | -------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------- |
| **Navigation**  | Linke Seitenleiste ein-/ausblenden                                   | `Cmd/Strg + /`                                                                                     |
| **Navigation**  | Zurück / Vorwärts                                                    | `Cmd/Strg + [` / `Cmd/Strg + ]`                                                                    |
| **Navigation**  | Einstellungen öffnen                                                 | `Cmd/Strg + ,`                                                                                     |
| **Navigation**  | Fokusmodus umschalten                                                | `Cmd/Strg + Umschalt + \`                                                                          |
| **Navigation**  | Seite ↔ Edgeless umschalten                                          | `Alt/Option + S`                                                                                   |
| **Navigation**  | Privaten Link kopieren                                               | `Cmd/Strg + Umschalt + C`                                                                          |
| **Suche**       | Suchen / Suchen & Ersetzen                                           | `Cmd/Strg + F` / `Cmd/Strg + Umschalt + H` _(auch `Strg + H` Win/Linux, `Cmd + Option + F` macOS)_ |
| **Bearbeitung** | Rückgängig / Wiederholen                                             | `Cmd/Strg + Z` / `Cmd + Umschalt + Z` _(macOS)_ bzw. `Strg + Y` _(Win/Linux)_                      |
| **Bearbeitung** | Fett / Kursiv / Unterstrichen / Durchgestrichen                      | `Cmd/Strg + B` / `I` / `U` / `Cmd/Strg + Umschalt + S`                                             |
| **Bearbeitung** | Inline-Code / Codeblock                                              | `Cmd/Strg + E` _(Standardschema)_ / `Cmd/Strg + Alt/Option + C`                                    |
| **Bearbeitung** | Fließtext & Überschriften H1–H6                                      | `Cmd + Option + 0..6` _(macOS)_ / `Strg + Umschalt + 0..6` _(Win/Linux)_                           |
| **Bearbeitung** | Liste einrücken / ausrücken                                          | `Tab` / `Umschalt + Tab`                                                                           |
| **Bearbeitung** | Auswahl hervorheben                                                  | `Cmd/Strg + Umschalt + M`                                                                          |
| **WordCraft**   | Feldfunktionen umschalten (Textdokument)                             | `Umschalt + F9`                                                                                    |
| **WordCraft**   | Textdokument drucken                                                 | `Cmd/Strg + P` _(hat in Textdokumenten Vorrang vor der Befehlspalette im Obsidian-Schema)_         |
| **WordCraft**   | Nächste / vorherige Tabellenzelle (hängt am Ende eine Zeile an)      | `Tab` / `Umschalt + Tab`                                                                           |
| **WordCraft**   | Link beim Bearbeiten öffnen / Format übertragen bzw. Auswahl beenden | `Cmd/Strg + Klick` / `Esc`                                                                         |

## Weiterführende Anleitungen

- Strukturierte Daten & Projekte: [Datenbanken, Projekte & Aufgaben](./databases-and-tasks.md)
- Tabellenkalkulation, `/calc`-Tabellen & Folien: [Tabellenkalkulation & Präsentationen](./spreadsheets-and-presentations.md)
- Visuelle Diagramme (Mermaid & BPMN 2.0): [Diagramme und visuelle Studios](./diagrams.md)
- Freigabe, Verlauf & Typst-PDF-Export: [Zusammenarbeit, Freigabe & Export](./collaboration-and-publishing.md)
