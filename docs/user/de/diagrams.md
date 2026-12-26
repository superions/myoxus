<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Diagramme und visuelle Studios

[Dokumentation](../../README.md) / [Benutzerdokumentation](./README.md) · [English](../diagrams.md)

Erstelle Architekturkarten, Prozessabläufe, Datenmodelle, Softwarediagramme und
Mindmaps direkt in deinem Myoxus-Arbeitsbereich. Diagramme sind vollwertige
kollaborative Dokumente neben deinen Seiten und Datenbanken, bleiben laufend mit
standardkonformem Mermaid- oder BPMN-Quelltext synchronisiert und passen sich
automatisch an den hellen und dunklen Modus deines Arbeitsbereichs an.

| Abschnitt                                                                               | Inhalt                                                                                                           |
| --------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------- |
| [Neues Diagramm starten](#neues-diagramm-starten)                                       | Diagramm-Katalog, leerer Start ohne Platzhalter, optionale Vorlagen sowie `.mmd`- und `.bpmn`-Import             |
| [Arbeiten im Diagramm-Studio](#arbeiten-im-diagramm-studio)                             | Einheitliche zweizeilige Werkzeugleiste, Kontext-Inspektor, Live-Mermaid-Quelltext und Exporte                   |
| [Produktive Mermaid-Diagramm-Studios](#produktive-mermaid-diagramm-studios)             | Vollständige Funktionsübersicht aller 22 produktiven Mermaid-Studios (11 Canvas + 5 strukturiert + 6 Charts)     |
| [BPMN-2.0-Prozesseditor](#bpmn-20-prozesseditor)                                        | Vollbild-BPMN-2.0-Modellierer, angedockte Palette, Vorlagen, exakte XML-Treue und Vorschaukarten                 |
| [Alpha-Familien und quellbasierte Dialekte](#alpha-familien-und-quellbasierte-dialekte) | Klare Reifegrad-Kennzeichnung für die 7 verbleibenden quellbasierten Mermaid-Dialekte                            |
| [Diagramme auf Seiten, Teilen und Verlauf](#diagramme-auf-seiten-teilen-und-verlauf)    | Eingebettete Seitenblöcke, Wechsel zwischen Seite und Edgeless, Zusammenarbeit, Veröffentlichung und PDF-Ausgabe |

## Neues Diagramm starten

Öffne **Diagramme** in der Seitenleiste des Arbeitsbereichs, um den Katalog zu
durchsuchen und zuletzt bearbeitete Diagramme wieder zu öffnen.

- **Standardmäßig saubere leere Arbeitsfläche:** Alle 23 produktiven
  Diagramm-Editoren starten leer, damit du sofort modellieren kannst, ohne zuerst
  Platzhalterknoten oder Beispieleinträge entfernen zu müssen.
- **Optionale verwaltete Diagrammvorlagen:** Wenn du eine praxisnahe Ausgangsbasis
  möchtest, öffne **Diagrammvorlagen** in der Kopfzeile von **Diagramme**,
  wechsle in **Vorlagen** zum Tab **Diagramme**, nutze **Diagrammvorlagen**
  direkt in jedem Mermaid-Studio (in allen 11 Canvas-Studios, allen 11
  strukturierten und Chart-Studios sowie in eingebetteten Mermaid-Blöcken auf
  Seiten) sowie im BPMN-2.0-Editor oder öffne **Diagrammvorlagen** im Dock-Menü
  der Edgeless-Arbeitsfläche (bei mehr als 12 verfügbaren Vorlagen automatisch
  nach Kategorien gruppiert). Die mitgelieferten Starter-Pakete enthalten **41
  kuratierte Vorlagen** (36 Mermaid-Vorlagen über alle 22 visuellen Familien
  sowie 5 BPMN-2.0-Prozessvorlagen), filterbar per Suche, nach Komplexität
  (_Einstieg_ / _Erweitert_) sowie nach den Kategorien _Prozesse_, _Software_,
  _Planung_ und _Daten_. Administratorinnen und Administratoren können eigene
  Organisationspakete zur Laufzeit aktualisieren oder ergänzen, ohne Myoxus neu
  zu starten. In lokalen Offline-Arbeitsbereichen von Electron bleiben
  serververwaltete Vorlagen-Einstiege sauber ausgeblendet.
- **Kategoriefilter und Suche:** Nutze **Beliebt** für die 14 meistgenutzten
  produktiven Diagramm-Editoren (**BPMN**, alle 11 Canvas-Diagramm-Studios,
  **Gantt** und **Timeline** – zu 100 % produktionsreif ohne Alpha-Abzeichen)
  oder wechsle zu **Alle**, **Prozesse**, **Software**, **Planung** oder
  **Daten**, um alle 30 Diagrammtypen zu durchsuchen (einschließlich **Kanban**,
  **User Journey**, **Packet** und aller sechs interaktiven Chart-Studios).
- **Vorhandene Dateien importieren:** Öffne das Import-Menü unter **Alle
  Inhalte**, um standardkonforme Mermaid-Quelldateien (`.mmd`) oder
  BPMN-2.0-XML-Dateien (`.bpmn`) direkt in deinen Arbeitsbereich zu importieren.

> **Diagrammdokumente sind reguläre Arbeitsbereichs-Dokumente.** Jedes im
> Katalog erstellte Diagramm erscheint unter **Alle Inhalte**, unterstützt
> Ordner, Tags, Sammlungen, Kommentare, Berechtigungen und Versionsverlauf und
> öffnet sich direkt auf der ganzseitigen Edgeless-Arbeitsfläche.

## Arbeiten im Diagramm-Studio

Die elf Vektor-Canvas-Familien von Mermaid öffnen sich mit einer einheitlichen,
angedockten **Diagramm-Studio**-Leiste oberhalb der Edgeless-Arbeitsfläche. Die
fünf strukturierten Mermaid-Familien (**Gantt**, **Timeline**, **Kanban**,
**User Journey** und **Packet**) öffnen sich in spezialisierten, quellbasierten
interaktiven Arbeitsumgebungen (Zeitpläne, Boards, Nutzerreisen und
Bitfeld-Raster), und die sechs interaktiven Chart-Studios (**Pie**,
**Quadrant**, **Radar**, **Sankey**, **XY Chart** und **Treemap**) bieten
spezialisierte, quellbasierte Diagramm-Editoren mit eingebetteten Datentabellen
und Darstellungs-Popovers sowohl auf Seiten als auch auf der
Edgeless-Arbeitsfläche. Allgemeine Zeichenwerkzeuge bleiben dabei dezent im
Hintergrund, während alle familienspezifischen Erstell- und
Bearbeitungsaktionen direkt erreichbar sind.

```mermaid
flowchart LR
  Catalog["Diagramm-Katalog"] -->|"Leere Arbeitsfläche"| Studio["Zweizeiliges Diagramm-Studio"]
  Templates["Verwaltete Diagrammvorlagen"] -->|"Kuratierte Ausgangsbasis"| Studio
  Studio -->|"Zeile 1: Erstellen, verbinden, anordnen"| Source["Standard-Mermaid-Quelltext"]
  Studio -->|"Zeile 2: Ausgewähltes Element bearbeiten"| Source
  Source -->|"Atomares Rückgängig/Wiederholen & Live-Sync"| Canvas["Native Vektor-Arbeitsfläche"]
  Source -->|"Exportieren"| Output[".mmd-Quelltext oder .svg-Vektorgrafik"]
```

### Zeile 1: erstellen, verbinden, strukturieren und exportieren

- **Gruppierte Element-Galerien:** Formen, Teilnehmer, Services, C4-Elemente,
  Zustände oder Klassen-Stereotypen sind in kompakten Auswahlmenüs gebündelt,
  statt die Werkzeugleiste mit Einzelschaltflächen zu überladen.
- **Verbinder und Beziehungen:** Spezialisierte Verbindungsassistenten verknüpfen
  zwei Elemente mit der jeweils passenden Fachsemantik (Pfeile, Ports,
  Nachrichtenstile, Krähenfuß-Kardinalitäten, UML-Beziehungen oder
  Zustandsübergänge) samt sinnvollen Voreinstellungen und Schnellauswahl.
- **Struktur und Layout:** Ändere die Ausrichtung eines Diagramms (zum Beispiel
  von oben nach unten oder von links nach rechts), gruppiere Elemente in
  Subgraphen, Systemgrenzen oder Namespaces, schalte Optionen wie `autonumber`
  in Sequenzdiagrammen um oder wende auf Abruf automatisches Layout bzw.
  Baum-Ausbalancierung an, ohne manuelle Positionierungen stillschweigend zu
  überschreiben.
- **Rechts fixierte Werkzeuge:** Jedes Studio fixiert vier Werkzeuge am rechten
  Rand von Zeile 1, sodass sie nie aus dem Sichtfeld scrollen:
  - **Diagrammvorlagen:** Durchsuche und übernimm eine verwaltete
    Diagrammvorlage für die aktive Diagrammfamilie (auf leeren Arbeitsflächen
    wird sie sofort in einem rückgängig machbaren Schritt übernommen; bei
    vorhandenem Inhalt fragt Myoxus vor dem Ersetzen nach einer Bestätigung).
  - **Mermaid-Quelltext:** Prüfe oder bearbeite den Live-Mermaid-Quelltext
    direkt in einem größenveränderbaren Popover und übernimm Änderungen
    unmittelbar zurück auf die Arbeitsfläche.
  - **Exportieren:** Lade das Diagramm als portablen Mermaid-Quelltext (`.mmd`)
    oder als gestochen scharfe, an das aktive Theme angepasste Vektorgrafik
    (`.svg`) herunter.
  - **Diagramm einpassen:** Zentriere das gesamte Diagramm und passe es in den
    aktuellen sichtbaren Ausschnitt ein.

### Zeile 2: kontextbezogener Inspektor für die aktuelle Auswahl

Sobald du einen Knoten, einen Verbinder, eine Grenze, einen Teilnehmer oder ein
Fragment auswählst, zeigt Zeile 2 zielgerichtete Steuerelemente genau für
dieses Objekt – etwa zum Umbenennen von Beschriftungen, Wechseln von Formen
oder Stereotypen, Verwalten von Entitätsattributen oder Klassen-Elementen
(Attribute und Methoden), Ändern von Beziehungskardinalitäten oder Linienstilen,
Umsortieren von Mindmap-Geschwisterthemen, Duplizieren von Elementen und Löschen
der Auswahl. Solange ein Diagramm noch leer ist, blendet Zeile 2 einen kurzen
Hinweis ein, wie du dein erstes Element einfügst oder eine Vorlage lädst.

### Quellführendes Bearbeiten und atomares Rückgängig

Der Mermaid-Quelltext ist die alleinige verbindliche Quelle hinter jedem
Diagramm-Studio. Jede Aktion in der Werkzeugleiste, jedes direkte Ziehen auf der
Arbeitsfläche und jede Quelltextbearbeitung wird in einem einzelnen, vollständig
rückgängig machbaren Schritt gespeichert: **Rückgängig** und **Wiederholen**
stellen Mermaid-Syntax und visuelles Layout gemeinsam wieder her. Da stets
standardkonforme Mermaid-Syntax gespeichert wird, kannst du `.mmd`-Dateien
jederzeit in Git-Repositories, Pull Requests oder externe Mermaid-Werkzeuge
kopieren oder exportieren.

## Produktive Mermaid-Diagramm-Studios

Alle 22 unten aufgeführten Mermaid-Diagrammfamilien sind geprüfte produktive
Studios und erscheinen im Katalog ohne Alpha- oder Beta-Hinweis.

### Zweizeilige Canvas-Diagramm-Studios (11 Familien)

Diese elf Diagrammfamilien bieten vollständige, zweizeilige angedockte visuelle
Diagramm-Studios auf der Edgeless-Arbeitsfläche mit nativen Vektorelementen,
kontextbezogenen Zeile-2-Inspektoren, Live-Mermaid-Quelltextbearbeitung sowie
`.mmd`- und `.svg`-Export.

| Diagramm-Studio         | Mermaid-Syntax                                                         | Wesentliche Bearbeitungsfunktionen                                                                                                                                                                                                                                                                                                                 | Kuratierte Starter-Vorlagen                                                                                                                     |
| ----------------------- | ---------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------- |
| **Flowchart**           | `flowchart`, `flowchart-elk`                                           | Gruppierte Formengalerien (Prozess & Ablauf, Entscheidung & Steuerung, Daten & Speicher, Dokumente & Notizen), stilisierte Verbinder & Pfeilspitzen, Subgraphen, Ausrichtung (`TD`/`LR`/`BT`/`RL`), Ausrichten, ELK-Auto-Layout, Füll- und Rahmenfarben                                                                                            | Freigabe-Workflow, Enterprise-Freigabe & Compliance, Incident-Response im Betrieb, E-Commerce-Auftragsabwicklung, CI/CD-Canary-Release-Pipeline |
| **Sequence**            | `sequenceDiagram`                                                      | Teilnehmer und Akteure (Teilnehmer, Akteur, Database, Queue, Collections, Boundary, Control, Entität), 10 Nachrichtenstile (synchron, asynchron, Antwort, gepunktet, Kreuz, bidirektional, Erzeugen, Zerstören), Kontrollfragmente (`alt`, `opt`, `loop`, `par`, `critical`, `break`), Notizen, `box`/`rect`-Gruppen, `autonumber`                 | OAuth-/OIDC-Anmeldeablauf, Asynchrone Webhook-Zustellung & Retry                                                                                |
| **Architecture**        | `architecture-beta`                                                    | Cloud- und Infrastruktur-Services mit semantischen Symbolen (Cloud, Database, Disk, Internet, Server), Verbindungspunkte (Junctions), verschachtelte Service-Gruppen, gerichtete `L`/`R`/`T`/`B`-Port-Verbindungen, Zeilen-/Spaltenausrichtung, Auto-Layout                                                                                        | Cloud-Webplattform, Hochverfügbare Multi-Region-Microservices                                                                                   |
| **C4**                  | `C4Context`, `C4Container`, `C4Component`, `C4Dynamic`, `C4Deployment` | Auswahl der C4-Ebene, Personen und Systeme (Person, External Person, System, External System, System DB, System Queue), Container & Komponenten, Grenzen (Enterprise, System, Container, Deployment Node), typisierte Beziehungen (`Rel`, `BiRel`, gerichtete Varianten) mit Technologieangaben                                                    | C4-Container der Webplattform, C4-Systemkontext im Unternehmen                                                                                  |
| **Entity Relationship** | `erDiagram`                                                            | Entitäten, Inline-Attribut-Editor (`PK`/`FK`/`UK`-Schlüssel, Datentypen, Kommentare), Krähenfuß-Kardinalitäten (identifizierend und nicht identifizierend), gruppierende Subgraphen, Layout-Ausrichtung, Auto-Layout                                                                                                                               | `SaaS-Workspace-Datenmodell`, E-Commerce-Bestell- & Lagerschema                                                                                 |
| **Mindmap**             | `mindmap`                                                              | Anlegen von Wurzel-, Unter- und Geschwisterthemen, 7 Mermaid-Knotenformen (Standard, Rechteck, Abgerundet, Kreis, Explosion, Wolke, Sechseck), Geschwisterthemen nach oben/unten verschieben, Zweige duplizieren, Baum-Ausbalancierung                                                                                                             | Produkt-Launch-Plan, Architekturentscheidung (ADR-Mindmap)                                                                                      |
| **State**               | `stateDiagram-v2`, `stateDiagram`                                      | Zustände, zusammengesetzte Zustände, parallele Nebenläufigkeitsregionen, `[*]`-Start-/Endknoten, Pseudozustände für Entscheidung, Gabelung und Zusammenführung (Choice/Fork/Join), beschriftete Übergänge, angehängte Notizen, Layout-Ausrichtung, Auto-Layout                                                                                     | Bestell-Lebenszyklus (Zustandsautomat), Dokumentprüfung & Veröffentlichung                                                                      |
| **Class**               | `classDiagram`, `classDiagram-v2`                                      | Klassen & Stereotypen (`class`, `«interface»`, `«abstract»`, `«service»`, `«enumeration»`), Felder & Methoden mit Sichtbarkeit (`+`/`-`/`#`/`~`) und Klassifikatoren (`*`/`$`), UML-Beziehungen (Vererbung, Realisierung, Komposition, Aggregation, Assoziation, Abhängigkeit, Link), Namespaces, Notizen, Ausrichtung                             | Service- & Repository-Muster, DDD-Aggregatmodell                                                                                                |
| **Requirement**         | `requirementDiagram`                                                   | Gruppierte Anforderungstypen (`requirement`, funktional, Schnittstelle, Leistung, physisch, Design-Einschränkung) und Design-Elemente, Metadaten-Inspektor (`id`, `text`, `risk`, `verifymethod`, `type`, `docref`), 7 SysML-Beziehungen (`satisfies`, `verifies`, `refines`, `traces`, `contains`, `copies`, `derives`), Ausrichtung, Auto-Layout | Auth- & Compliance-Nachverfolgbarkeit                                                                                                           |
| **Block**               | `block-beta`                                                           | Gruppierte Blockform-Galerie (Rechteck, abgerundet, Stadion, Datenbank, Raute, Sechseck, Kreis, Doppelkreis, Unterprogramm/Subroutine, Blockpfeil), zusammengesetzte Blockgruppen, Raster-Abstandhalter, Spaltenanzahl für Wurzel und Gruppen, Spaltenbelegung, gerichtete Verbindungen mit Pfeilstilen und Beschriftungen                         | Schichtenarchitektur (Blöcke), Datenverarbeitungs-Pipeline                                                                                      |
| **Git Graph**           | `gitGraph`                                                             | Commits mit ID, Tag und Typ (`NORMAL`, `REVERSE`, `HIGHLIGHT`), Branches erstellen und wechseln (`checkout`) mit Anzeige des aktiven Branches, Merges mit optionaler ID und Tag, Cherry-Pick-Commits über Branches hinweg, Ausrichtung (`LR`/`TB`/`BT`)                                                                                            | Feature-Branch- & Release-Flow, Hotfix- & Mainline-Integration                                                                                  |

### Spezialisierte strukturierte visuelle Studios (5 Familien)

Diese fünf Mermaid-Familien bieten spezialisierte interaktive Editoren auf Basis
verlustfreien Live-Mermaid-Quelltexts – mit leerem Start, kuratierten
Starter-Vorlagen, Kommentaren, Darstellungs- und Barrierefreiheits-Optionen,
atomarem Rückgängig/Wiederholen sowie nahtlosem Betrieb im hellen und dunklen
Modus sowohl auf Seiten als auch auf der Edgeless-Arbeitsfläche.

| Visuelles Studio | Mermaid-Syntax | Wesentliche Bearbeitungsfunktionen                                                                                                                                                                                                                                                                                            | Kuratierte Starter-Vorlagen                            |
| ---------------- | -------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------ |
| **Gantt**        | `gantt`        | Abschnitte, Aufgaben, Meilensteine und vertikale Markierungen; direktes Ziehen und Skalieren von Balken, Abhängigkeiten (`after`/`until`), Aufgabenzeitplan- & Klick-Bindungs-Inspektor, Kalender-/Ausschluss- sowie Achsen-/Tick-Einstellungen, gebietsschemaabhängige Datumsformatierung, responsive Zeitskalen-Umschaltung | Produkt-Release-Zeitplan, Plattform-Migrations-Roadmap |
| **Timeline**     | `timeline`     | Abschnitte, Zeiträume und Ereignisse mit direkter 1-Klick-Erstellung, Umsortierung per Drag-and-Drop und Tastatur, Zeitraumabstand und Breitenanpassung, Kommentare, Darstellungs- & Barrierefreiheits-Popovers                                                                                                               | Jahres-Produkt-Roadmap                                 |
| **Kanban**       | `kanban`       | Spalten und Karten mit direkter Bearbeitung, Umsortierung per Drag-and-Drop und Tastatur, Karten-Metadaten-Popover (Symbol, zuständige Person, Ticket-Link mit konfigurierbarer Basis-URL, Priorität, Spaltenwechsel), Kommentare, Darstellung & Rohdatenansicht, `.mmd`-Export                                               | Sprint-Delivery-Board                                  |
| **User Journey** | `journey`      | Abschnitte und bewertete Schritte (interaktive Bewertungskurve 1–5 und Schnellauswahl), Akteur-Tags mit Akteur-Hervorhebung, direkte Bearbeitung, Drag-and-Drop-Umsortierung über Abschnitte hinweg, Kommentare, Darstellung/Barrierefreiheit & `.mmd`-Export                                                                 | Kunden-Onboarding-Journey                              |
| **Packet**       | `packet`       | Bitfeld-Zeilen mit direktem Verschieben der Feldgrenzen, Popovers zum Hinzufügen, Teilen, Zusammenführen und Löschen mit Änderungsvorschau auf den Bitbereich, konfigurierbare Bits pro Zeile und Bit-Anzeigeoptionen, Kommentare, Barrierefreiheits-Metadaten & `.mmd`-Export                                                | TCP-Protokoll-Header-Layout                            |

### Interaktive Chart-Studios (6 Familien)

Diese sechs Mermaid-Familien zur Datenvisualisierung stellen spezialisierte,
quellbasierte interaktive Chart-Editoren bereit – mit leerem Start, kuratierten
Starter-Vorlagen in der Kategorie _Daten_, eingebetteten Datentabellen,
Darstellungs-Popovers mit fixierter Fußzeile, Kommentaren, `.mmd`-Export auf
Seiten und auf der Edgeless-Arbeitsfläche, gebietsschemaabhängiger
Zahlenformatierung, atomarem Rückgängig/Wiederholen sowie angepassten
Farbpaletten für den hellen und dunklen Modus.

| Chart-Studio | Mermaid-Syntax            | Wesentliche Bearbeitungsfunktionen                                                                                                                                                                                                                                                                     | Kuratierte Starter-Vorlage       |
| ------------ | ------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | -------------------------------- |
| **Pie**      | `pie`                     | Segmente per Popover und eingebetteter Datentabelle bearbeiten (hinzufügen, ändern, löschen, umsortieren), `showData`, Titel sowie Legenden- und Darstellungseinstellungen, lokalisierte Zahlen, Kommentare, Barrierefreiheits-Metadaten & `.mmd`-Export                                               | Cloud-Kostenverteilung           |
| **Quadrant** | `quadrantChart`           | Eingetragene Punkte mit Inline-Popover, vier Quadrantenbeschriftungen, X-/Y-Achsenbeschriftungen und Beschriftungsformat-Optionen, eingebettete Datentabelle, Darstellungs- & Barrierefreiheits-Popovers, Kommentare & `.mmd`-Export                                                                   | Nutzen-Aufwand-Matrix            |
| **Radar**    | `radar-beta`              | Achsen und mehrere Datenreihen, direkte Bearbeitung der Eckpunkte per Popover, eingebettete Datentabelle, Konfigurations- & Darstellungs-Popovers für Netz, Ticks, Min/Max, Legende und Kurven, Kommentare, Barrierefreiheits-Metadaten & `.mmd`-Export                                                | Architektur-Qualitätsdimensionen |
| **Sankey**   | `sankey`, `sankey-beta`   | Knoten und gewichtete gerichtete Flüsse mit Knoten-/Verbindungs-Popovers und interaktivem Verbindungs-Overlay, eingebettete Datentabelle, Knotenausrichtung & Flussfarbmodi (einschließlich eigener Farbe), Kommentare & `.mmd`-Export                                                                 | Lead-zu-Umsatz-Konversionsfluss  |
| **XY Chart** | `xychart`, `xychart-beta` | Kombinierte Balken- und Linienreihen, vertikale/horizontale Ausrichtung, kategoriale oder numerische X-Achse sowie Y-Achsen-Bereichs- und Titel-Popovers, direkte Punkt-/Plot-/Kategoriebearbeitung, eingebettete Datentabelle, Darstellungs- & Barrierefreiheits-Popovers, Kommentare & `.mmd`-Export | Monatsumsatz & Wachstumstrend    |
| **Treemap**  | `treemap`, `treemap-beta` | Verschachtelte Bereiche und gewichtete Blätter mit Breadcrumb-Drill-down, Beschriftungs-/Wert-Popovers, Overlays zum Hinzufügen/Verschieben/Löschen, Stilklassen-Editor (`classDef`), eingebettete Datentabelle, Darstellungs- & Barrierefreiheits-Popovers, Kommentare & `.mmd`-Export                | Budgetverteilung nach Bereichen  |

## BPMN-2.0-Prozesseditor

**BPMN** ist ein produktionsreifer BPMN-2.0-Prozessmodellierer, der direkt in
Myoxus integriert ist. Neue BPMN-Diagramme starten auf einer sauberen leeren
Arbeitsfläche und öffnen unmittelbar den Vollbild-Prozesseditor.

- **Angedockte, durchsuchbare Element-Palette:** Wähle aus **Ereignisse**
  (Startereignis, einfangendes Zwischenereignis, auslösendes Zwischenereignis,
  Endereignis), **Aufgaben** (allgemein, Benutzer, manuell, Service,
  Geschäftsregel, Skript, Senden, Empfangen), **Gateways** (XOR, AND, OR,
  ereignisbasiert, komplex), **Container** (Aufrufaktivität, Unterprozess,
  Ad-hoc-Unterprozess, Transaktion, Ereignis-Unterprozess, Bahnen) sowie **Daten
  und Anmerkungen** (Datenobjekt, Datenobjektreferenz, Dateneingabe/-ausgabe,
  Datenspeicher, Gruppe, Textanmerkung). Durchsuche Elemente in Echtzeit,
  platziere sie per Einzelklick auf der Arbeitsfläche (`Esc` bricht ab) oder
  ziehe sie direkt per Drag-and-Drop hinein.
- **Schnelles Modellieren direkt auf der Arbeitsfläche:** Wähle ein Element aus,
  um über **Nächstes Element** direkt verbundene Folgeelemente anzufügen, wandle
  Ereignis-, Aufgaben-, Gateway- oder Unterprozess-Typen mit beschrifteten
  Kurzbefehlen um (**Typ**), prüfe oder ändere Details über die
  Schnellinfo-Schaltfläche und führe Sequenzflüsse, Assoziationen oder
  Datenassoziationen mit Rasterfang und Hilfslinien.
- **Eigenschaften, Definitionen und Prozessdaten:** Öffne das angedockte Panel
  **Eigenschaften**, um Elementnamen, Dokumentation, Gateway-Marker,
  Bedingungsausdrücke, Schleifen-/Mehrfachinstanz-Regeln, Ressourcenrollen und
  Ein-/Ausgabesätze zu pflegen. Prozessweite **Dateneigenschaften** und
  **Definitionen** (Ressourcen, Datentypen, Nachrichten, Signale, Eskalationen
  und Fehler) verwaltest du über **Prozessdaten** in der Palette.
- **Optionale verwaltete BPMN-2.0-Vorlagen:** Obwohl neue BPMN-Diagramme stets
  leer starten, durchsuchst und übernimmst du über **Diagrammvorlagen** in der
  Editor-Leiste (oder unter **Diagramme** bzw. **Vorlagen → Diagramme**)
  serververwaltete BPMN-2.0-Prozesse – darunter **Antrags- & Freigabeprozess**,
  **Serviceanfrage mit Timer-Eskalation**, **Bereichsübergreifender
  Swimlane-Prozess**, **Order-to-Cash-Unternehmensprozess** und **IT-Change- &
  Release-Governance** sowie alle weiteren von der Administration
  bereitgestellten Pakete – jeweils mit neuen Element-IDs und Rückgängig in
  einem Schritt.
- **Exakte BPMN-2.0-XML-Erhaltung und Exporte:** Importiere eigenständige
  `.bpmn`-Dateien über **Alle Inhalte** oder direkt im Editor (**Importieren**)
  und exportiere jederzeit die unverändert gespeicherte `.bpmn`-Quelle, das
  aktuelle Arbeitsmodell als `.bpmn` oder eine an das Theme angepasste
  `.svg`-Vektorgrafik. Sichere BPMN-Dateien außerhalb des editierbaren Profils
  bleiben wortgetreu erhalten und herunterladbar, statt umgeschrieben zu werden.
  Myoxus modelliert und dokumentiert standardkonforme BPMN-Prozesse; es stellt
  Workflows weder bereit noch führt es sie aus.
- **Aufgeräumte passive Vorschaukarte:** Wenn du den Editor schließt, erscheint
  dein BPMN-Diagramm sowohl auf Seiten als auch auf der Edgeless-Arbeitsfläche
  als gerahmte Vorschaukarte (automatisch angepasst an den hellen und dunklen
  Modus) mit direkter Titelbearbeitung, Synchronisationsstatus,
  1-Klick-`.bpmn`-Download und **Bearbeiten** (oder Doppelklick auf das
  Diagramm), um den Editor wieder zu öffnen.

## Alpha-Familien und quellbasierte Dialekte

Myoxus kennzeichnet den Reifegrad im **Diagramme**-Katalog transparent, damit du
jederzeit weißt, welchen Umfang an visueller Bearbeitung du erwarten kannst.
**BPMN** und alle 22 oben beschriebenen produktiven Mermaid-Studios erscheinen
ohne Alpha- oder Beta-Abzeichen – das heißt, jeder Diagrammtyp mit eigenem
visuellem Editor in Myoxus ist produktionsreif (einschließlich 100 % des Tabs
**Beliebt** und 6 von 7 Einträgen unter **Daten**). Nur die übrigen 7
quellbasierten Mermaid-Dialekte bleiben mit **Alpha** markiert:

- **Quellbasierte Mermaid-Dialekte (7 Typen):** **Swimlanes**, **Event
  Modeling**, **TreeView**, **Wardley**, **Cynefin**, **Ishikawa** und **Venn**
  tragen sowohl das Abzeichen **Alpha** als auch **Quellbasiertes Diagramm**. Du
  verfasst diese Typen direkt in Mermaid-Syntax und betrachtest sie im Modus
  **Ansehen**.

Enthält ein Mermaid-Block Syntax, die der visuelle Editor einer Familie nicht
verlustfrei ändern kann, behält Myoxus den Quelltext unverändert im
quellbasierten Modus bei, statt nicht unterstützte Zeilen umzuschreiben oder zu
verwerfen.

## Diagramme auf Seiten, Teilen und Verlauf

- **Diagramme in Fließtextseiten einbetten:** Öffne beim Schreiben einer
  regulären Seite das Slash-Menü (`/`) und wähle **Diagramme** – oder tippe
  direkt `/bpmn`, `/flowchart`, `/mindmap` oder `/requirement` –, um einen
  eingebetteten BPMN- oder Mermaid-Block neben Überschriften, Tabellen und Text
  einzufügen. Eingebettete Mermaid-Blöcke bieten die Modi **Ansehen**,
  **Visuell** und **Quelle** sowie einen unabhängigen Block-Zoom (`Automatisch`
  oder `10%–150%`); eingebettete BPMN-Blöcke zeigen eine gerahmte Vorschaukarte,
  die bei Bedarf den Vollbild-BPMN-Editor öffnet.
- **Wechsel zwischen Seite und Edgeless:** Eigenständige Diagramme von der
  Edgeless-Arbeitsfläche bleiben auch in der Seitenansicht lesbar und
  bearbeitbar, ohne fremde Canvas-Rahmen oder Zeichenformen einzublenden.
- **Heller und dunkler Modus:** Diagrammflächen, Studios, Popovers und
  gerenderte Vektorelemente übernehmen automatisch das aktive Farbschema deines
  Arbeitsbereichs.
- **Zusammenarbeit, Verlauf und Veröffentlichung:** Diagramme nehmen vollständig
  an der Live-Mehrbenutzerbearbeitung, am Dokument-Versionsverlauf, an
  Kommentaren und an den Zugriffsregeln des Arbeitsbereichs teil. Weitere
  Hinweise zu Lese- und Exportwegen findest du im
  [Benutzerhandbuch](../handbook/de/index.md), in
  [Myoxus-Funktionen im Detail](./features-in-depth.md), im Leitfaden zur
  [öffentlichen Veröffentlichung (Englisch)](../../ops/data/public-publishing.md)
  und zu den [PDF-Vorlagen (Englisch)](../../ops/data/pdf-export-templates.md).
