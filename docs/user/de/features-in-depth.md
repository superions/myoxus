<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Myoxus-Funktionen im Detail

[Dokumentation](../../README.md) / [Benutzerdokumentation](./README.md) · [English](../features-in-depth.md)

Myoxus verbindet persönliches Wissen, gemeinsame Teamarbeit und professionelle
Veröffentlichung. Dieser Leitfaden zeigt, wie die einzelnen Bausteine
ineinandergreifen und wie du sie im Alltag konkret einsetzt. Das
[Benutzerhandbuch](../handbook/de/index.md) führt Schritt für Schritt durch die
Oberfläche; weiterführende Betriebs-Links liefern bei Bedarf die genauen
Konfigurationsdetails.

Der Selbstbetrieb basiert auf dem Rust-Server mit Browser-Web und Admin;
Desktop-Pakete werden unabhängig je Plattform bereitgestellt. Alle
veröffentlichten Artefakte findest du unter
[Downloads und Release-Kanäle](./downloads.md).

| Arbeitskontext aufbauen                                                                                                                                                                                                                        | Konkret nutzen                                                               |
| ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------- |
| **Erstellen** · [Arbeitsbereiche](#arbeitsbereiche-eigener-raum-und-passende-gemeinsame-kontexte), [Dokumente](#dokumente-von-der-notiz-zur-gemeinsamen-wissensbasis), [Canvas & Diagramme](#canvas-und-diagramme-über-die-seite-hinausdenken) | Eigenes Denken und gemeinsames Wissen sauber am richtigen Ort halten         |
| **Organisieren** · [Datenbanken](#datenbanken-informationen-in-arbeitsdatensätze-verwandeln), [Zusammenarbeit](#zusammenarbeit-und-organisation)                                                                                               | Informationen in Datensätze, Ansichten und gemeinsame Abläufe überführen     |
| **Steuern** · [Einsatz im Unternehmen](#einsatz-im-unternehmen-standards-zentral-pflegen), [Erscheinungsbild](#erscheinungsbild-clients-und-betrieb)                                                                                           | Vorlagen, Zugriffsrechte und organisatorische Identität zentral pflegen      |
| **Ausgeben** · [HTML](#veröffentlichen-echte-html-seiten-für-lesende), [Typst-PDF](#pdfs-typst-als-dokumentproduktions-engine), [Austausch](#import-und-export-wissen-flexibel-mitnehmen)                                                      | Lesende direkt online erreichen und portable Dokumente weitergeben           |
| **Verbinden** · [Integrationen](#integrationen-und-automatisierung), [Clients](./web-and-rich-clients.md)                                                                                                                                      | Git, Kalender, KI und Desktop-Arbeitsabläufe in den Arbeitsbereich einbinden |

## Arbeitsbereiche: eigener Raum und passende gemeinsame Kontexte

**Arbeitsbereiche sind ein Kernkonzept von Myoxus.** Jede Nutzerin und jeder
Nutzer erhält automatisch einen persönlichen Arbeitsbereich – standardmäßig
privat – für Notizen, Ideen, Entwürfe und die eigene Wissensarbeit. Neue
Arbeitsbereiche starten standardmäßig als **Leerer Arbeitsbereich**, sodass
nichts unerwartet hinzugefügt wird; optional steht auf der Startseite des
Arbeitsbereichs oder im Dialog zum Anlegen eines Arbeitsbereichs der
Starter-Arbeitsbereich **Myoxus entdecken** mit kuratierten, reichhaltigen
Dokumenten, Mermaid- und BPMN-2.0-Diagrammen, einer Datenbank mit mehreren
Ansichten sowie
einem Typst-PDF/A-2u-Bericht bereit. Gemeinsame Arbeitsbereiche stehen neben
diesem persönlichen Raum und bringen genau die richtigen Personen rund um eine
Abteilung, ein Thema, ein Team oder ein Projekt zusammen.

Die Struktur folgt deiner Arbeit. Eine Abteilung kann mehrere Arbeitsbereiche
nutzen, ein einzelnes Projekt einen eigenen Arbeitsbereich erhalten und ein
Portfolio verwandter Projekte sich einen teilen. Eine Person kann an mehreren
gemeinsamen Arbeitsbereichen mitwirken und gleichzeitig ihr persönliches Wissen
im eigenen Bereich behalten. Jeder Arbeitsbereich bündelt seine Dokumente,
Datenbanken, Vorlagen und den zugehörigen Mitgliedschaftskontext.

![Ein persönlicher Arbeitsbereich neben gemeinsamen Arbeitsbereichen für eine Abteilung, ein Projekt und ein teamübergreifendes Thema](../../assets/user/workspaces.svg)

| Arbeitsbereichs-Kontext | Beispiel                                               | Was dir das bringt                                                              |
| ----------------------- | ------------------------------------------------------ | ------------------------------------------------------------------------------- |
| Persönlich              | Notizen, Entwürfe und eigene Recherche                 | Ein privater Startpunkt, automatisch für jede Nutzerin und jeden Nutzer bereit  |
| Abteilung oder Team     | Betrieb, Personalwesen oder Entwicklung                | Gemeinsames Wissen und Arbeitsdatensätze für die jeweils verantwortlichen Teams |
| Thema oder Community    | Architektur, Qualitätsstandards oder Fachgruppe        | Zusammenarbeit über Abteilungsgrenzen hinweg                                    |
| Projekt oder Portfolio  | Ein einzelnes Vorhaben oder mehrere verwandte Projekte | Dokumente, Entscheidungen und strukturierte Datensätze gebündelt am Vorhaben    |

Organisationen und Organisationseinheiten bilden den übergeordneten
Verwaltungsrahmen. Eine Organisationseinheit kann mehrere Arbeitsbereiche
besitzen, verwalten oder verknüpfen; Mitgliedschaften, Rollen und serverseitige
Berechtigungsprüfungen steuern die Teilnahme. Zentrale Vorlagenzuweisungen und
Erscheinungsbild-Profile für Arbeitsbereiche ermöglichen es der Administration,
einheitliche Standards über diese getrennten Arbeitsräume hinweg anzuwenden.

Siehe [Organisationen und Arbeitsbereichs-Verwaltung (Englisch)](../../ops/administration/organization.md)
und den [Wiki-Vergleich](./why-you-should-replace-your-wiki.md#dein-eigener-arbeitsbereich-gemeinsame-räume-für-gemeinsame-arbeit).

## Dokumente: von der Notiz zur gemeinsamen Wissensbasis

Der Virgultum-Editor unterstützt reichhaltige Dokumente mit Überschriften,
Listen, Aufgabenblöcken, Code, Bildern, Links und weiteren strukturierten
Blöcken. Ordner, Sammlungen und Tags helfen dabei, wachsende Arbeitsbereiche
übersichtlich zu halten. Dokumentverknüpfungen und unterstützte Einbettungen
verbinden zusammengehörendes Material, ohne überall manuell kopierte Stände
pflegen zu müssen.

Kommentare halten Diskussionen unmittelbar am Inhalt. Dokumentverlauf und
Wiederherstellung erleichtern den Blick auf frühere Stände und ergänzen die
regelmäßigen Server-Backups. Arbeitsbereichs-Navigation, Suche und zuletzt
bearbeitete Dokumente bieten direkte Einstiegspunkte, sobald du zu einem
Projekt zurückkehrst.

Serverseitig geführte Metadaten und Berechtigungen halten die umgebende
Organisationsstruktur konsistent, während am Dokumentinhalt gemeinsam
gearbeitet wird. Starte mit dem
[Benutzerhandbuch](../handbook/de/index.md) und den Hinweisen zu
[Dokument-Metadaten und Versionierung (Englisch)](../../ops/administration/document-metadata-versioning.md).

> **Du baust eine Wissensbasis auf?** Siehe
> [Warum du dein Wiki ablösen solltest](./why-you-should-replace-your-wiki.md)
> mit Beispielen für Handbücher, Service-Kataloge und Projekte sowie einem
> Vergleich mit MediaWiki, DokuWiki und Confluence.

## Canvas und Diagramme: über die Seite hinausdenken

Die Arbeitsfläche (Canvas) bietet eine räumliche Ebene, um Ideen und
Zusammenhänge neben klassischen Dokumenten anzuordnen. Elf
Vektor-Canvas-Familien von Mermaid – **Flowchart**, **Sequence**,
**Architecture**, **C4**, **Entity Relationship**, **Mindmap**, **State**,
**Class**, **Requirement**, **Block** und **Git Graph** – bieten
produktionsreife, zweizeilige visuelle **Diagramm-Studios** auf der
Edgeless-Arbeitsfläche. Fünf strukturierte Mermaid-Familien – **Gantt**,
**Timeline**, **Kanban**, **User Journey** und **Packet** – bieten dedizierte
produktive visuelle Editoren (Zeitpläne, Boards, Nutzerreise-Kurven und
Bitfeld-Layouts), und sechs interaktive Chart-Studios – **Pie**, **Quadrant**,
**Radar**, **Sankey**, **XY Chart** und **Treemap** – stellen dedizierte
produktive Diagramm-Editoren mit eingebetteten Datentabellen und
Darstellungs-Popovers sowohl auf Seiten als auch auf der Edgeless-Fläche
bereit. Neue produktive Diagramme starten sauber und leer – mit kuratierten
Beispielen auf Abruf über **Diagrammvorlagen**, bidirektionaler
Live-Mermaid-Quelltextbearbeitung, atomarem Rückgängig/Wiederholen sowie
`.mmd`- und `.svg`-Export.

**BPMN** bietet einen produktionsreifen Vollbild-BPMN-2.0-Prozesseditor mit
angedockter, durchsuchbarer Element-Palette, schnellem Anfügen von
Folgeelementen und Typumwandlung, Eigenschafts- und Definitions-Inspektoren,
optionalen kuratierten BPMN-Starter-Vorlagen, `.bpmn`- und `.svg`-Export,
eigenständigem `.bpmn`-Import sowie exakter XML-Erhaltung (ausschließlich
Modellierung und Dokumentation; Myoxus stellt Workflows weder bereit noch führt
es sie aus). Nur die übrigen 7 Mermaid-Dialekte bleiben im Katalog
transparent als **Alpha** markiert und tragen zusätzlich das Abzeichen
**Quellbasiertes Diagramm** für die direkte Bearbeitung in Mermaid-Syntax.

Siehe [Diagramme und visuelle Studios](./diagrams.md) für die vollständige
Funktionsmatrix und den Arbeitsablauf. Das
[Benutzerhandbuch](../handbook/de/index.md) beschreibt die Navigation im
Editor; die Leitfäden zu
[öffentlicher Veröffentlichung (Englisch)](../../ops/data/public-publishing.md)
und [PDF-Export (Englisch)](../../ops/data/pdf-export-templates.md) erläutern
die jeweiligen Leseausgaben.

## Datenbanken: Informationen in Arbeitsdatensätze verwandeln

Myoxus-Datenbanken liefern serverseitige Datensätze mit typisierten Feldern,
gespeicherten Ansichten, Filtern und Gruppierungen. Damit entstehen
Projekt-Tracker, Kataloge und Recherchesammlungen. Kalender-, Gantt- und
Zeitleisten-Ansichten bieten zeitbezogene Perspektiven. Aktivitäten und
Erinnerungen verknüpfen hinterlegte Informationen mit der anschließenden
Umsetzung.

Der Datenbankzustand liegt in PostgreSQL und wird über die Server-API genutzt.
Abfragen, Validierung und Zugriffskontrolle folgen in Browser-Web und
Desktop-Clients demselben zentral verwalteten Servermodell.

Der CSV-Import unterstützt Spaltenzuordnungen; unterstützte
Notion-Datenbankexporte bieten Vorschau, Feldzuordnung und Diagnosen. CSV
eignet sich für einfachen tabellarischen Austausch, während
Myoxus-Datenbank-JSON-Snapshots deutlich mehr Struktur erhalten.
Vorschaudiagnosen weisen frühzeitig auf Konvertierungen hin, die geprüft werden
sollten. Siehe [Datenbanken (Englisch)](../../ops/data/databases/README.md),
[Import/Export (Englisch)](../../ops/data/databases/import-export.md) und
[Zusammenarbeit & Wiederherstellung (Englisch)](../../ops/data/databases/collaboration-and-recovery.md).

## Zusammenarbeit und Organisation

Durch gemeinsame Live-Bearbeitung arbeiten mehrere Beteiligte gleichzeitig im
selben Kontext. Arbeitsbereiche, Organisationen, Mitgliedschaften und Rollen
definieren das umgebende Zugriffsmodell. Benachrichtigungen, Kommentare,
Erinnerungen und Aktivitäten machen unterschiedliche Arten von Änderungen in
gemeinsamen Arbeitsbereichen sichtbar.

Das Admin-Frontend ist die Betreiber-Oberfläche für Systemkonfiguration und
Verwaltung und ausschließlich auf Desktop-Geräten nutzbar. Durch die zentrale
Zuständigkeit greifen Web, Desktop und authentifizierte Automatisierungen auf
dieselben Server-Fähigkeiten zu, statt getrennte Berechtigungsregeln zu pflegen.

Siehe [Organisationen (Englisch)](../../ops/administration/organization.md),
[Administration (Englisch)](../../ops/administration/README.md) und
[Suche (Englisch)](../../ops/runbooks/search.md).

## Einsatz im Unternehmen: Standards zentral pflegen

Ein professioneller Arbeitsbereich braucht eine verlässlich verwaltete Basis
für gemeinsame Zugriffsrechte, freigegebene Dokumentstandards und stabile
Hintergrunddienste. Das Client-Server-Modell von Myoxus macht diese
Verantwortlichkeiten eindeutig: Der Server trägt gemeinsame Entscheidungen, und
das Admin-Frontend liefert die Steuerungsfunktionen für den Betrieb. Teams
nutzen Browser-Web und Rich Clients auf genau derselben Grundlage.

### Zentrale Dokumentvorlagen

Die **Vorlagen-Registry** ist der von der Administration geführte Katalog für
wiederverwendbare Dokumentpakete. Betreiber importieren Pakete, veröffentlichen
versionierte Revisionen und weisen Vorlagen gezielt Arbeitsbereichen zu.
Zuweisungen können laufend einer veröffentlichten Revision folgen oder eine
bestimmte Revision festpinnen. Standardrichtlinien können neue Arbeitsbereiche
automatisch mit Vorlagen versorgen; der Abgleich macht das Update-Verhalten
explizit nachvollziehbar.

| Aktualisierungsmodus                      | Wirkung                                                           | Typischer Einsatz in der Organisation                         |
| ----------------------------------------- | ----------------------------------------------------------------- | ------------------------------------------------------------- |
| **Einmalig einspielen**                   | Erstellt den Erstinhalt ohne Verwaltung späterer Aktualisierungen | Starthilfe oder einmaliges Ausgangsdokument                   |
| **Verwaltet bis zur lokalen Bearbeitung** | Übernimmt verwaltete Updates, bis die Quelle lokal angepasst wird | Gemeinsame Standards mit klarer Grenze für lokale Anpassungen |
| **Manuelle Aktualisierung**               | Meldet verfügbare Updates und erfordert eine bewusste Übernahme   | Kontrollierte Einführung überarbeiteter Vorlagen              |

Eigene Vorlagen des Arbeitsbereichs bleiben zusätzlich über **Bibliothek →
Vorlagen** verfügbar. Sie geben Teams eigene wiederverwendbare Ausgangspunkte
neben dem zentralen Katalog. Die Administration konfiguriert die Registry für
die organisationsweite Verteilung. Siehe
[Vorlagen-Registry (Englisch)](../../ops/integrations/template-registry.md),
[Dokumentvorlagen-Pakete (Englisch)](../../ops/integrations/document-template-bundles.md)
und [Vorlagenvariablen (Englisch)](../../ops/integrations/template-variables.md).

### Gemeinsame Dokumentproduktion und Erscheinungsbild

Zentrale PDF-Vorlagen, Schriftarten und Dokument-Branding ermöglichen es,
Berichte, Briefe und Dokumentationen unabhängig von lokalen
Arbeitsplatzeinstellungen einheitlich auszugeben. Serverseitige Theme-Profile,
Typografie und Anwendungs-Branding geben Web, Admin, Rich Clients und
unterstützten Leseausgaben ein gemeinsames Erscheinungsbild.
Arbeitsbereichs-Profile erlauben abgegrenzte Gestaltungen, während der Server
die führende Instanz bleibt.

### Gemeinsame Dienste für verlässliche Abläufe

Datenbankvalidierung, Automatisierungen, Erinnerungen, Git- und
Kalender-Synchronisation, öffentliche Auslieferung und authentifizierte
MCP-Operationen nutzen dieselben Server-Fähigkeiten. Hintergrunddienste laufen
unabhängig davon weiter, ob Client-Sitzungen geöffnet sind. Mitgliedschaften,
Rollen und Veröffentlichungsregeln bilden eine tragfähige Grundlage für
organisatorische Standards und verlässliche Abläufe. Konfiguration, Wartung und
Wiederherstellung beschreibt das
[Betriebshandbuch (Englisch)](../../ops/README.md). Siehe auch
[Administration (Englisch)](../../ops/administration/README.md),
[PDF-Produktion (Englisch)](../../ops/data/pdf-export-templates.md) und
[Design & Erscheinungsbild (Englisch)](../../ops/administration/design.md).

## Veröffentlichen: echte HTML-Seiten für Lesende

Die öffentliche Veröffentlichung liefert anonyme, schreibgeschützte HTML-Seiten
direkt vom Rust-Server aus. Lesende öffnen unmittelbar eine eigenständige Seite.
Der Renderer verwandelt Dokumentblöcke – einschließlich Überschriften, Tabellen,
Links und Bildern – unter Verwendung des serverseitigen Themes in semantische
Leseinhalte.

Die Steuerung liegt auf Ebene von Arbeitsbereich und Einzeldokument; eine
öffentliche Auslieferung lässt sich jederzeit an der Quelle widerrufen. Wähle
die Ausgabe, die zu deiner Zielgruppe passt:

| Ausgabe                             | Geeignet für                                | Verhalten                                                                  |
| ----------------------------------- | ------------------------------------------- | -------------------------------------------------------------------------- |
| Öffentliche HTML-Seite              | Dokumente direkt mit Lesenden teilen        | Dynamisch ausgeliefert; aktuelle Rechte und Veröffentlichungsstatus gelten |
| Dokument-HTML-Download              | Lesekopie an anderer Stelle weitergeben     | Zum Exportzeitpunkt erzeugte eigenständige Datei                           |
| Öffentlicher CLI-HTML-Schnappschuss | Vom Betrieb erstelltes Offline-Lesematerial | Statischer Schnappschuss, getrennt von der laufenden Live-Veröffentlichung |

Details zu Einrichtung, Zugriffsgrenzen und Caching findest du unter
[Öffentliche Veröffentlichung (Englisch)](../../ops/data/public-publishing.md);
Informationen zu portablen Exporten unter
[Portable Arbeitsbereichs-Exporte (Englisch)](../../ops/data/backup-and-restore.md#portable-workspace-exports).

## PDFs: Typst als Dokumentproduktions-Engine

Myoxus erzeugt PDFs serverseitig mit **Typst**. Vorlagen, Seitenlayout,
Schriftarten und Dokument-Branding bilden eine vollständige Satz-Pipeline für
Dokumentationen, Berichte, Briefe und Präsentationen.

Der mitgelieferte Vorlagenkatalog enthält neutrale Standard-, Berichts-,
DIN-5008-Brief-, Dokumentations- und Präsentationsvorlagen. Die Administration
verwaltet PDF-Vorlagen und Schriftarten zentral. Durch getrenntes
Dokument-Branding erhalten exportierte Unterlagen auf Wunsch eine eigene
visuelle Identität – unabhängig vom Erscheinungsbild der Anwendung.

Fußnoten werden am Seitenende gesetzt, Endnoten folgen nach dem Haupttext. Der
PDF-Leitfaden beschreibt Vorlagen, mathematische Inhalte und Ausgabediagnosen.

Siehe [PDF-Vorlagen und Schriftarten (Englisch)](../../ops/data/pdf-export-templates.md)
und [Design & Erscheinungsbild (Englisch)](../../ops/administration/design.md).

## Import und Export: Wissen flexibel mitnehmen

| Quelle oder Ziel                                                                           | Weg in Myoxus                                                                                                                                                                                                                                                                                                                               | Worauf du achten solltest                                                                                            |
| ------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------- |
| Markdown                                                                                   | Einzelne Dokumentdateien und unterstützte ZIP-Sammlungen                                                                                                                                                                                                                                                                                    | Verknüpfungen, Medienanhänge und syntaxspezifische Umwandlungen                                                      |
| HTML / Word & Office (`.docx`, `.doc`, `.odt`, `.fodt`, `.rtf`, `.dotx`, `.docm`, `.pptx`) | Native kollaborative **Textdokumente** (`.docx`- / `.docm`- / `.dotx`-Pakete im WordCraft Studio sowie `.doc`- / `.odt`- / `.fodt`- / `.rtf`-Konvertierung beim Import inkl. flüchtiger Passwortentsperrung), Präsentations-Import/-Export (`.pptx`) sowie Seiten-Export nach Word (`.docx`), OpenDocument Text (`.odt`) und HTML           | Erhaltsgrenzen unten; ältere `.doc`- / `.odt`- / `.fodt`- / `.rtf`-Dateien werden beim Import in `.docx` umgewandelt |
| Obsidian-Vault                                                                             | Expliziter Vault-ZIP-Import; kompatibler Vault-ZIP-Export                                                                                                                                                                                                                                                                                   | Vorschaudiagnosen und `myoxus-export-report.json`                                                                    |
| Open Knowledge Format (OKF v0.3)                                                           | Strukturierter Wissens-Bundle-Export und -Import (`index.md`, `x-myoxus-*`-Frontmatter, Unterordner-Hierarchien und verlustfreie Anhänge)                                                                                                                                                                                                   | Validierungsdiagnosen (`E*`/`W*`/`I*`) und erhaltene Übersichtsprosa                                                 |
| Notion-Arbeitsbereich-ZIP                                                                  | Vollständiger serverseitiger HTML- oder Markdown-&-CSV-Import in einen neuen Arbeitsbereich mit Ordnern, formatierten Seiten, mehreren eingebetteten Datenbanken (inkl. datenbankübergreifender Relationen) und Anhängen ([Migrationsleitfaden (Englisch)](../../ops/data/backup-and-restore.md#notion-workspace-import))                   | Vorschauzahlen, herabgestufte Formeln/Rollups sowie ausgelassene Berechtigungen und Kommentare                       |
| Confluence-Space-ZIP                                                                       | Vollständiger serverseitiger HTML- oder XML-Import in einen neuen Arbeitsbereich mit Seitenbaum, Space-Startseite, Standard-Makros (`code`, `mermaid`, Callouts, `expand`, `toc`, `status`, Aufgabenlisten), Tabellen, Labels und Anhängen ([Migrationsleitfaden (Englisch)](../../ops/data/backup-and-restore.md#confluence-space-import)) | Vorschaudiagnosen für Drittanbieter-Makros, Space-übergreifende Links sowie ausgelassene Historie/Kommentare         |
| Einzelner Notion-Datenbankexport                                                           | Unterstützter CSV-/HTML-/ZIP-Import einer einzelnen Datenbank in einen bestehenden Arbeitsbereich                                                                                                                                                                                                                                           | Feldzuordnung, Relationen und nicht unterstützte Inhalte                                                             |
| Bestehender AFFiNE-Arbeitsbereichs-Export                                                  | Unterstützter Legacy-SQLite-/Snapshot-ZIP-Importer                                                                                                                                                                                                                                                                                          | Akzeptiertes Format und Konvertierungsdiagnosen                                                                      |
| Tabellarische Daten                                                                        | CSV und Myoxus-Datenbank-JSON                                                                                                                                                                                                                                                                                                               | Verluste bei CSV im Vergleich zu strukturierten Snapshot-Inhalten                                                    |
| Mermaid- & BPMN-Diagramme                                                                  | `.mmd`- und `.bpmn`-Import; `.mmd`-, `.bpmn`- und `.svg`-Export aus Diagramm-Studios und dem BPMN-Editor                                                                                                                                                                                                                                    | Reifegrad-Kennzeichnungen und exakte XML- bzw. quellbasierte Erhaltung                                               |

### Textdokumente (WordCraft Studio) und klare Kompatibilitätsgrenzen

Servergestützte Arbeitsbereiche bieten neben fließenden Seiten native
kollaborative **Textdokumente** (`.docx`, `.docm`, `.dotx`, `.dotm`) im
**WordCraft Studio** – mit zweizeiligem Menüband, kontextabhängigen
Rechtsklick-Menüs, Live-Cursorn, Formatvorlagen, Tabellen (verbunden und
verschachtelt), Bildern, Formen, Textfeldern, Inhaltssteuerelementen,
Gleichungen, Feldern, Textmarken, Fuß-/Endnoten, Kopf-/Fußzeilen, verankerten
Kommentaren (Arbeitsbereichs-Rolle **Kommentator** bzw. Dokumentberechtigung
**Kann kommentieren**), **Änderungen nachverfolgen** (4 Markup-Modi +
Annehmen/Ablehnen), Live-Wechsel zwischen Bearbeiten und Druckvorschau,
`Cmd/Strg + P`-Druck sowie PDF- und `.docx`-Export.

Myoxus setzt dabei auf **verlässliche Formattreue und transparente Grenzen**
statt auf unhaltbare 100-%-Word-Desktop-Versprechen:

- **Byte-identischer Erhalt vor Bearbeitung:** **Hochgeladene Originaldatei**
  bewahrt die exakt hochgeladene `.docx`-, `.docm`-, `.dotx`- oder
  `.dotm`-Datei auch nach späteren Bearbeitungen. Der Download des aktuellen
  Stands eines unbearbeiteten Imports ist ebenfalls byte-identisch, solange
  weder eingebettete Word-Kommentare noch Myoxus-Kommentare vorhanden sind;
  sobald Kommentare vorliegen, übernimmt der Export des aktuellen Stands die
  aktiven Myoxus-Kommentare direkt in die Datei. Ältere `.doc`-, `.odt`-,
  `.fodt`- und `.rtf`-Dateien werden beim Import sauber in `.docx` überführt
  und klar als konvertiert markiert.
- **Über Bearbeitungen hinweg erhalten (schreibgeschützt auf der Arbeitsfläche,
  verlustfrei beim Export):** Eingebettete SmartArt-Grafiken, OOXML-Diagramme,
  Zeichnungsgruppen, OLE-Objekte (`word/embeddings/*`), benutzerdefinierte
  XML-Teile, Designs, Serienbrief-Verknüpfungen (defekte oder nicht nutzbare
  externe Serienbrief-Verknüpfungen blockieren den Export sicher, bis du sie
  ausdrücklich verwirfst) sowie VBA-Makroteile (bleiben beim Export als `.docm`
  oder `.dotm` erhalten, sofern die Server-MIME-Freigabeliste sie ausdrücklich
  zulässt – Makros werden **niemals ausgeführt**).
- **Dokumentschutz & digitale Signaturen:** Digital signierte,
  schreibgeschützte, änderungsgeschützte und formularbeschränkte Dokumente
  werden sicher schreibgeschützt mit klarem Schutzhinweis geöffnet; auf
  Kommentare beschränkte Dokumente bleiben im Textkörper schreibgeschützt und
  erlauben weiterhin verankerte Kommentare, und bei **Formatierungsschutz**
  zeigt der Editor einen klaren Hinweis und erhält das Schutzflag beim
  `.docx`-Export. Berechtigte können über **Entsperren** passwortgeschützte
  Bearbeitungseinschränkungen direkt aufheben (sofern zulässig) oder über
  **Kopie bearbeiten** ein bearbeitbares Duplikat anlegen (digitale Signaturen
  werden in der Kopie sauber entfernt, damit niemals ungültige Signaturen
  entstehen). Dokumente mit erzwungenem **Änderungen nachverfolgen** bleiben
  bearbeitbar, während die Änderungsaufzeichnung dauerhaft aktiviert bleibt und
  Annehmen/Ablehnen bis zum Entsperren gesperrt sind.
- **Schriften & einheitliches Druckbild:** Myoxus nutzt seinen zentral
  verwalteten **Server-Schriftkatalog** (mitgelieferte Basisschriften,
  freigegebene Google Fonts sowie vom Administrator hochgeladene eigene
  Schriften – ohne Zugriff auf lokale Betriebssystem-Schriften), damit
  Bearbeitungsfläche, serverseitige Druckvorschau, `Cmd/Strg + P`-Druck und
  PDF-Export übereinstimmen. Proprietäre Arbeitsplatzschriften ohne
  Server-Installation bleiben in der Schriftauswahl als **Importiert** markiert
  (im `.docx`-XML erhalten) und werden mit der nächstpassenden Ersatzschrift
  dargestellt; bei Bedarf können Administratoren metrikkompatible Schriften
  zentral hinterlegen.
- **Öffentliche Freigabe & Speicherisolation:** Veröffentlichte Textdokumente
  liefern anonym ausschließlich eine schreibgeschützte Seitenansicht samt
  **PDF**-Download aus – Kommentare, nachverfolgte Änderungen und das
  `.docx`-Quellpaket gelangen niemals über öffentliche Links nach außen. Aktive
  und historische Paketstände liegen getrennt vom übrigen Dateispeicher und sind
  durch Versionsbindung vor der automatischen Speicherbereinigung geschützt.

Alle alltäglichen Arbeitsabläufe beschreibt
[Schreiben, Lesen und Wissen organisieren](./writing-and-organizing.md#textdokumente-wordcraft-studio).

### Tabellenkalkulation, Live-`/calc`-Tabellen, Präsentationen und Stapel-Export

Myoxus enthält native, servergestützte **Arbeitsmappen (Workbooks)**
(`.xlsx`-Import und -Export mit lokalisierter Formeleingabe in EN/DE/FR/ES,
Zellformatierung, bedingter Formatierung, Sortieren/Filtern, fixierten
Fensterbereichen und einem transparenten Inspektor **Berechnung und
Ergebnisse**), eingebettete **`/calc`-Rechentabellen** auf Seiten (serverseitig
neu berechnet mit mehrseitiger PDF-Ausgabe und optional eingefrorenen Werten auf
öffentlichen Seiten) sowie ein zweizeiliges **Präsentations-Studio** mit fünf
Theme-angepassten 16:9-Vorlagen, Folienübergängen (einschließlich **Morph**),
Referentennotizen sowie `.pptx`- und PDF-Export.

Schritt-für-Schritt-Anleitungen und genaue Kompatibilitätsgrenzen für Excel und
PowerPoint findest du in
[Tabellenkalkulation & Präsentationen](./spreadsheets-and-presentations.md).
Wie du bis zu 100 Dokumente für den ZIP-Sammel-Export (**Auswahl exportieren**)
zusammenstellst, beschreibt
[Zusammenarbeit, Freigabe & Export](./collaboration-and-publishing.md#einzel--und-auswahl-exporte);
vollständige Checklisten für Notion, Confluence, Obsidian, Office und OKF
stehen unter [Umstieg & Import](./migrating-and-importing.md).

### Obsidian-kompatibler Vault-Austausch

Der Vault-Import kann unterstützte Markdown-Notizen, Ordnerstrukturen,
YAML-Eigenschaften, Aliase, Tags, Verknüpfungen und referenzierte Anhänge
übernehmen. Unterstützt werden außerdem Callouts, Anmerkungen, Einbettungen
ganzer Dokumente und Fußnoten – jeweils innerhalb dokumentierter
Konvertierungsgrenzen. Jeder bewusste Import legt einen neuen, serverseitig
verwalteten Arbeitsbereich an. Prüfe vor der Übernahme stets die Vorschau.

Über die **Arbeitsbereichs-Einstellungen** lassen sich unterstützte aktuelle
Inhalte als Vault-ZIP exportieren; Betreiber können dieselbe serverseitige
Projektion über die CLI nutzen. Das Archiv enthält einen Exportbericht
(`myoxus-export-report.json`), sodass du übertragene Notizen und Medienanhänge
gemeinsam prüfen kannst.

Der Vault-Austausch überträgt Inhalte, Eigenschaften und Anhänge. Der
Vault-Leitfaden beschreibt genaue Link- und Einbettungsumwandlungen, von
Plugins erzeugte Inhalte und den Exportbericht. Markdown normalisiert beim
Reimport die Position von Endnoten auf Fußnoten; native Snapshots und
Myoxus-HTML behalten die ursprüngliche Platzierung bei. Für den Schutz von
Berechtigungen, Versionsverlauf und Konfiguration nutzen Betreiber ein
vollständiges Server-Backup.

Der maßgebliche
[Vault-Austausch-Leitfaden (Englisch)](../../ops/data/backup-and-restore.md#obsidian-vault-interchange)
dokumentiert alle exakten Grenzen. Obsidian ist eine Marke Dritter; der Name
bezeichnet ausschließlich das kompatible Format. Zwischen Myoxus und dem
Markeninhaber besteht weder eine Verbindung noch eine Unterstützung.

## Integrationen und Automatisierung

**Git-Sync** synchronisiert Inhalte eines Arbeitsbereichs bidirektional mit
einem Git-Repository – einschließlich verschachtelter Ordner-Hierarchien,
Markdown-Dokumente mit YAML-Frontmatter, bearbeitbarer Office-Dokumente
(`.docx`/`.odt` sowie `.pptx`-Präsentationen, sofern aktiviert), verlustfreier
Anhangseiten für eigenständige Dateien (eingebetteter PDF-Viewer mit
Volltextsuche, Audio, Video, passive Textvorschauen und Binärkarten) sowie aus
Markdown referenzierter Medienanhänge. Serverweite Vorgaben zur
Dateibehandlung und MIME-Richtlinien können von Arbeitsbereichen geerbt und bei
Bedarf pro Arbeitsbereich überschrieben werden; Konflikte erscheinen mit
klaren, servergeführten Lösungsoptionen. Siehe
[Git-Sync (Englisch)](../../ops/integrations/git-sync.md).

**Kalender** binden externe CalDAV- und Google-Kalender mit konfigurierter
Synchronisation und Rückschreib-Funktion ein. Betreiber verwalten Anbieter,
Authentifizierung und Zeitpläne zentral. Siehe
[Kalender-Synchronisation (Englisch)](../../ops/integrations/calendar.md).

**Arbeitsbereichs-Automatisierungen** führen serverseitige Abläufe innerhalb
konfigurierter Grenzen und Berechtigungen aus. **MCP** stellt KI-Werkzeugen und
Integrationen authentifizierte Server-Fähigkeiten – einschließlich
Veröffentlichungsaktionen – unter Anwendung der aktuellen serverseitigen
Zugriffsprüfungen bereit. Siehe
[Datenbank- und Automatisierungskonfiguration (Englisch)](../../ops/data/databases/README.md)
und [MCP (Englisch)](../../ops/integrations/mcp/README.md).

**KI und Copilot** unterstützen konfigurierbare Anbieter, gestreamte Antworten
und Embeddings. Betreiber entscheiden, ob KI aktiviert wird und welche
Endpunkte Anfragen verarbeiten; die Anbieterwahl ist damit Teil der
Instanzkonfiguration. Diese optionalen Integrationen hängen vom jeweiligen
Anbieter und seinen konfigurierten Fähigkeiten ab; die Aktivierung garantiert
kein identisches Verhalten über jede beliebige Drittanbieter-Kombination
hinweg. Siehe [KI-Konfiguration (Englisch)](../../ops/integrations/ai.md).

## Erscheinungsbild, Clients und Betrieb

Das globale serverseitige Theme steuert Darstellung, Typografie und Branding
über alle anwendbaren Clients und Ausgaben hinweg. Dokument-Branding besitzt
einen eigenen Geltungsbereich. Betreiber konfigurieren Themes und Schriftarten
über das gemeinsame System; Browser-Web setzt die serverseitige
Theme-Projektion zwingend voraus.

Nutze Browser-Web für den unmittelbaren Zugriff auf einen
Server-Arbeitsbereich oder den Electron-Rich-Client für Desktop-Integration und
eingeschränktes natives bzw. Offline-Arbeiten. Die Pakethinweise beschreiben
jedes konkrete Plattform-Release, den Signaturstatus und den Update-Weg; die
Verfügbarkeit von Desktop-Paketen hat keinen Einfluss auf die Verfügbarkeit von
Server, Web und Admin. Mobile Pakete liegen außerhalb des aktuellen
Release-Umfangs. Lies dazu
[Web- und Rich-Clients](./web-and-rich-clients.md) und
[Downloads](./downloads.md).

### Installation mit der Organisation skalieren

Starte auf einem einzelnen Linux-Host oder einer VM (vom kompakten
2–4-GiB-Small-/Homelab-Profil bis zu einem regulären 16-GiB-Team-Host) und
wachse bei Bedarf auf dedizierte Datendienste und mehrere API-Container in
einer Private Cloud. Gemeinsames PostgreSQL 18 (16+ unterstützt), Valkey 9
(Redis 8+ kompatibel) und Blob-Speicher erhalten zentrale Vorlagen, Branding
und Zugriffsrechte über alle Knoten hinweg. Der Skalierungsleitfaden beschreibt
Topologien, Größenabschätzungen und plattformgestützte Verfügbarkeit. Seine
Beispiele sind Planungsgrundlagen – keine garantierte Nutzerkapazität und kein
Hochverfügbarkeitsversprechen für eine Einzelhost-Installation.

Siehe
[Skalierung vom Selbstbetrieb zur Private Cloud (Englisch)](../../ops/deployment/scaling.md)
für Topologiediagramme und Betriebsvoraussetzungen. Weiter geht es im
[Betriebshandbuch (Englisch)](../../ops/README.md), im
[Deployment-Leitfaden (Englisch)](../../ops/deployment/README.md), bei der
[Docker-Installation (Englisch)](../../ops/deployment/docker.md), der
[Linux-VM-/systemd-Installation (Englisch)](../../ops/deployment/systemd/README.md)
oder beim
[Multi-Instanz-Betrieb (Englisch)](../../ops/deployment/multi-instance.md).

Myoxus erhebt keine Lizenzgebühren und keine kostenpflichtigen Nutzerstufen.
Betreiber verwalten Infrastruktur, optionale Drittanbieter sowie abgestimmte
Backups für PostgreSQL, Blobs und PDF-Schriftarten. Einstiegspunkte bieten
[Selbstbetrieb (Englisch)](../../ops/getting-started/README.md) und
[Backup & Wiederherstellung (Englisch)](../../ops/data/backup-and-restore.md).
