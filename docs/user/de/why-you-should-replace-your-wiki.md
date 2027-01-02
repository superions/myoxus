<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Warum du dein Wiki ablösen solltest

[Dokumentation](../../README.md) / [Benutzerdokumentation](./README.md) · [English](../why-you-should-replace-your-wiki.md)

**Mach aus deiner Wissensbasis einen Arbeitsbereich, den Menschen jeden Tag gern
nutzen.** Myoxus ist eine moderne Open-Source-Wiki-Alternative, die gemeinsames
Wissen, kollaboratives Schreiben, strukturierte Informationen und professionelle
Veröffentlichung auf deiner eigenen Infrastruktur vereint. Dein Handbuch, dein
Service-Katalog und deine Projektdokumentation können direkt mit der Arbeit
mitwachsen, die sie beschreiben.

**Alle erhalten einen privaten persönlichen Arbeitsbereich – neben gemeinsamen
Arbeitsbereichen für Teams, Abteilungen, Themen und Projekte.** Gerade diese
Kombination macht Myoxus als Wiki-Nachfolger so wirkungsvoll: eigenes Denken und
gemeinsames Organisationswissen haben im selben System jeweils ihren passenden
Platz.

| Was du von einem modernen Wiki erwartest          | Was Myoxus dir bietet                                                                                                          |
| ------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------ |
| Eigener Raum und passende gemeinsame Kontexte     | Automatischer privater persönlicher Arbeitsbereich plus gemeinsame Arbeitsbereiche für Abteilungen, Themen, Teams und Projekte |
| Wissen, zu dem Menschen tatsächlich beitragen     | Reichhaltiges Schreiben, Live-Zusammenarbeit, Kommentare und wiederverwendbare Vorlagen                                        |
| Struktur, die mit der Organisation wächst         | Verknüpfte Dokumente, Ordner, Sammlungen, Tags und durchsuchbare Arbeitsbereiche                                               |
| Informationen, mit denen man direkt arbeiten kann | Typisierte Datenbank-Datensätze, gespeicherte Ansichten, Erinnerungen und Automatisierungen                                    |
| Einheitliche Standards über Teams hinweg          | Zentrale Vorlagen-Registry, Arbeitsbereichs-Zuweisungen und gemeinsame Dokumentproduktion                                      |
| Überzeugendes Leseerlebnis für Zielgruppen        | Serverseitig gerendertes öffentliches HTML und Typst-PDFs mit Vorlagen, Schriftarten und Dokument-Branding                     |
| Langfristige Kontrolle                            | **AGPL-Open-Source, keine Lizenzgebühren pro Person, Selbstbetrieb von der Linux-VM bis zur Private Cloud**                    |

![Ein Myoxus-Wissenskreislauf: gemeinsam erfassen, Dokumente und Datensätze verbinden, Wissen pflegen und als HTML oder PDF ausgeben – gestützt auf zentrale Standards und deine eigene Infrastruktur](../../assets/readme/wiki-knowledge-cycle.svg)

<p align="center">
  <a href="#dein-eigener-arbeitsbereich-gemeinsame-räume-für-gemeinsame-arbeit"><strong>Arbeitsbereiche</strong></a> ·
  <a href="#was-menschen-an-klassischen-wikis-frustriert"><strong>Typische Hürden</strong></a> ·
  <a href="#myoxus-mediawiki-dokuwiki-und-confluence"><strong>Der Vergleich</strong></a> ·
  <a href="#so-setzt-du-myoxus-in-der-praxis-ein"><strong>Praxisbeispiele</strong></a> ·
  <a href="#ein-praxisnaher-weg-von-deinem-bestehenden-wiki"><strong>Umstieg planen</strong></a>
</p>

## Dein eigener Arbeitsbereich. Gemeinsame Räume für gemeinsame Arbeit.

In jeder Organisation überschneiden sich viele Wissenskontexte. Persönliche
Recherche, Abteilungsabläufe, teamübergreifende Standards und
Projektentscheidungen brauchen jeweils einen eigenen Ort. **Myoxus macht
Arbeitsbereiche zu einem zentralen Strukturbaustein.**

Jede Nutzerin und jeder Nutzer erhält automatisch einen persönlichen
Arbeitsbereich, der standardmäßig privat ist. Gemeinsame Arbeitsbereiche
bringen ausgewählte Personen rund um ihre geteilte Arbeit zusammen. Nutze
mehrere für eine Abteilung, widme einem Projekt einen eigenen Arbeitsbereich
oder bündle verwandte Projekte in einem gemeinsamen Raum. Menschen können in
mehreren gemeinsamen Bereichen mitwirken und behalten zugleich ihren
persönlichen Arbeitsbereich.

| Kontext                        | Beispiel-Arbeitsbereich                              | Warum das hilft                                                                         |
| ------------------------------ | ---------------------------------------------------- | --------------------------------------------------------------------------------------- |
| **Mein eigenes Wissen**        | Persönliche Notizen, Entwürfe und Recherche          | Gedanken im privaten Arbeitsbereich festhalten, bevor du entscheidest, was geteilt wird |
| **Unsere Abteilung**           | Betriebshandbuch, HR-Abläufe oder Entwicklungswissen | Ein gemeinsames Zuhause für die Abteilung – oder mehrere für getrennte Aufgabenfelder   |
| **Ein gemeinsames Thema**      | Architektur, Qualität oder eine Fach-Community       | Mitwirkende aus verschiedenen Teams rund um dasselbe Fachthema verbinden                |
| **Ein einzelnes Projekt**      | Dokumentation und Entscheidungen eines Lieferteams   | Projektkontext unmittelbar bei den Menschen halten, die ihn umsetzen                    |
| **Mehrere verwandte Projekte** | Ein Programm oder ein Produktportfolio               | Gemeinsames Wissen und strukturierte Datensätze projektübergreifend pflegen             |

Das ist ein deutlicher Schritt über klassische Wikis hinaus, die lediglich über
Seitennamen und Namensräume strukturieren: Der Arbeitsbereich selbst umfasst
Dokumente, Datenbanken, Vorlagen, Mitglieder und Rollen. Organisationseinheiten
können mehrere Arbeitsbereiche besitzen, verwalten oder verknüpfen – so folgt
die Administration der realen Organisationsstruktur. Zentrale
Vorlagenzuweisungen halten gemeinsame Standards über alle Bereiche hinweg
konsistent.

Lies dazu
[Arbeitsbereiche im Detail](./features-in-depth.md#arbeitsbereiche-eigener-raum-und-passende-gemeinsame-kontexte)
und
[Organisationen und Arbeitsbereichs-Verwaltung (Englisch)](../../ops/administration/organization.md).

## Was Menschen an klassischen Wikis frustriert

Studien zu Unternehmens-Wikis zeigen ein wiederkehrendes Muster: Beiträge
fühlen sich nach Zusatzarbeit an, Informationen verteilen sich auf
konkurrierende Werkzeuge, frühe Strukturen passen irgendwann nicht mehr, und
die Pflege hängt an wenigen Engagierten. Außerdem zögern viele, unfertige
Entwürfe zu teilen oder fremde Texte zu überarbeiten. Diese Befunde stammen aus
der MITRE-Fallstudie und der Studie zur Nachhaltigkeit von Unternehmens-Wikis in
der [Forschungsgrundlage](#forschungsgrundlage).

Unsere Antwort ist, Wissensarbeit schon während der eigentlichen Tätigkeit
nützlich zu machen. Ein gemeinsames Dokument kann als Besprechungsnotiz
beginnen, zu einem gepflegten Leitfaden reifen und Lesende als HTML oder PDF
erreichen. Die folgende Gegenüberstellung zeigt, wie Myoxus auf diese
Erkenntnisse aus der Praxis reagiert.

| Die Hürde                                    | Wie es sich im Alltag anfühlt                                                      | Der Ansatz von Myoxus                                                                                                               |
| -------------------------------------------- | ---------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| Dokumentation wird zur lästigen Zusatzarbeit | Das Team erledigt die Aufgabe und muss sie danach woanders noch einmal beschreiben | Im selben Arbeitsbereich schreiben und abstimmen, in dem auch Projektdaten, Diagramme und Folgeaufgaben liegen                      |
| Menschen warten, bis Inhalte „fertig“ sind   | Wertvolles Wissen verharrt in privaten Entwürfen oder E-Mails                      | Gemeinsam reichhaltige Dokumente entwickeln; Kommentare und Verlauf nutzen, um Inhalte direkt im Kontext zu schärfen                |
| Die ursprüngliche Struktur passt nicht mehr  | Wachsende Inhalte lassen sich immer schlechter durchstöbern und umsortieren        | Links, Ordner, Sammlungen, Tags und Suche kombinieren; gespeicherte Datenbank-Ansichten für unterschiedliche Fragestellungen nutzen |
| Seiten verlieren über die Zeit ihren Nutzen  | Anleitungen und manuell kopierte Statusangaben entfernen sich von der Realität     | Betriebsdaten in strukturierten Datensätzen pflegen; Prüfaufgaben mit Erinnerungen steuern und Änderungen im Verlauf prüfen         |
| Standards hängen an wenigen Personen         | Teams erfinden unterschiedliche Strukturen und Ausgabeformate                      | Zentrale Vorlagenquellen verteilen und PDF-Vorlagen, Schriftarten sowie Branding an einer Stelle pflegen                            |
| Informationen sind über Werkzeuge verstreut  | Erklärung, Daten und Diskussion liegen voneinander getrennt                        | Dokumente, Datenbanken, Canvas-Arbeit und Kommentare in einem gemeinsamen Arbeitsbereich zusammenführen                             |

Der praktische Gewinn ist ein kürzerer Weg zwischen der eigentlichen Arbeit und
der Pflege des Wissens. Gemeinsames Bearbeiten senkt die Hürde für Beiträge,
strukturierte Datensätze liefern wiederverwendbare Fakten, und Vorlagen geben
Teams einen einheitlichen Startpunkt.

## Myoxus, MediaWiki, DokuWiki und Confluence

Diese drei bekannten Systeme stehen für unterschiedliche Konzepte: eine
Enzyklopädie-Plattform, ein dateibasiertes Dokumentations-Wiki und eine
kommerzielle Kollaborationssuite. Myoxus bringt einen umfassenden
kollaborativen Arbeitsbereich in das selbst betriebene Wissensmanagement – mit
einem ausgereiften Rust-Server und zentraler Steuerung.

### Eigentum und Betrieb

|                   | **Myoxus**                                            | MediaWiki                     | DokuWiki                                       | Confluence Cloud                                                                |
| ----------------- | ----------------------------------------------------- | ----------------------------- | ---------------------------------------------- | ------------------------------------------------------------------------------- |
| Leitmodell        | **Kollaboratives Wissen und Arbeiten**                | Verlinkte Enzyklopädie-Seiten | Dateibasiertes Dokumentations-Wiki             | Gehostetes Teamwissen und Zusammenarbeit                                        |
| Software-Lizenz   | **AGPL-3.0-or-later**                                 | GPL-2.0-or-later              | GPL-2.0                                        | Proprietärer Abo-Dienst                                                         |
| Betrieb / Hosting | **Dein Linux-Host, deine VMs oder Private Cloud**     | Selbstbetrieb                 | Selbstbetrieb                                  | Von Atlassian gehostet; Data Center ist ein eigenes, selbst verwaltetes Angebot |
| Lizenzkosten      | **Keine Lizenz- oder Nutzergebühren**                 | Keine Software-Lizenzgebühren | Keine Software-Lizenzgebühren                  | Kostenlos bis 10 Nutzende; kostenpflichtige Pläne nach Nutzerzahl und Tarif     |
| Server-Grundlage  | **Rust, PostgreSQL 18 (16+) und Valkey 9 / Redis 8+** | PHP und eine Datenbank        | PHP und Klartextdateien; keine Datenbank nötig | Vom Anbieter betriebener Cloud-Dienst                                           |

### Wissens-Arbeitsabläufe

| Arbeitsablauf                            | **Myoxus**                                                                   | MediaWiki                                                                  | DokuWiki                                             | Confluence Cloud                                                       |
| ---------------------------------------- | ---------------------------------------------------------------------------- | -------------------------------------------------------------------------- | ---------------------------------------------------- | ---------------------------------------------------------------------- |
| Persönliche & gemeinsame Arbeitsräume    | **Privater persönlicher + gemeinsame Arbeitsbereiche**                       | Benutzerseiten und Namensräume                                             | Namensräume mit Seiten-/Namensraum-Zugriffskontrolle | Persönliche sowie Team-/Projekt-Spaces                                 |
| Schreiben                                | **Strukturierte Block-Dokumente und Canvas**                                 | Wikitext und VisualEditor                                                  | Wiki-Syntax; visuelles Bearbeiten über Plugins       | Formatierte Seiten und Live-Docs                                       |
| Gleichzeitig am selben Dokument arbeiten | **Kollaborative Live-Bearbeitung**                                           | Revisionsbearbeitung mit Bearbeitungskonflikten; experimentelles CollabPad | Seitensperre im Standard-Editor                      | Kollaborative Live-Bearbeitung                                         |
| Wissen strukturieren                     | **Links, Ordner, Sammlungen, Tags und Suche**                                | Links, Kategorien, Namensräume und Suche                                   | Links, Namensräume und Suche                         | Spaces, Inhaltsbaum, Labels und Suche                                  |
| Strukturierte Informationen verwalten    | **Serverseitige Datenbanken, typisierte Felder und gespeicherte Ansichten**  | Erweiterungen wie Semantic MediaWiki                                       | Plugins für strukturierte Daten                      | Integrierte Datenbanken                                                |
| Visuelles Denken                         | **Canvas, produktives BPMN 2.0 und 22 Mermaid-Diagramm-Studios**             | Diagramm-/Visualisierungs-Erweiterungen                                    | Diagramm-/Visualisierungs-Plugins                    | Integrierte Whiteboards; Umfang tarifabhängig                          |
| Wiederverwendbare Standards              | **Lokale Vorlagen + zentrale versionierte Vorlagen-Registry**                | Eingebundene Vorlagen und Parameter                                        | Namensraum-Seitenvorlagen                            | Globale und Space-Vorlagen                                             |
| Teamzugriff                              | **Organisationen, Arbeitsbereiche und Rollen**                               | Gruppen und Seitenschutz; selektiver Lesezugriff erfordert Zusatzkonzept   | Zugriffskontrolllisten (ACL) für Seiten/Namensräume  | Site-, Space- und Inhaltsberechtigungen; Funktionsumfang tarifabhängig |
| Lesende erreichen                        | **Widerrufbares öffentliches HTML, HTML-Downloads und Typst-PDF-Produktion** | HTML-Wiki-Seiten; PDF-Export über Erweiterungen                            | HTML-Wiki-Seiten; PDF-Export über Plugins            | Öffentliche Links, PDF- und Space-HTML-Exporte                         |

<sub>Geprüft am 5. Oktober 2026. MediaWiki und DokuWiki beschreiben die
Standardsysteme und benennen passende Erweiterungs- bzw. Plugin-Wege. Confluence
beschreibt Cloud-Funktionen über seine Tarife hinweg. Bei selbst betriebenen
Systemen fallen reguläre Betriebskosten für Infrastruktur an.</sub>

Confluence vereint bereits modernes Schreiben, Datenbanken und Whiteboards. Das
Besondere an Myoxus ist, genau diese Breite in **ein unabhängiges, selbst
betriebenes Open-Source-System** zu bringen – kombiniert mit zentraler
Vorlagenverteilung, Typst-Dokumentproduktion und einem Rust-Server. Gegenüber
klassischen seitenorientierten Wikis gewinnst du einen deutlich breiteren
Alltags-Arbeitsbereich rund um deine Wissensbasis.

## So setzt du Myoxus in der Praxis ein

### Ein internes Handbuch, das direkt im Team entsteht

Erstelle Onboarding-Leitfäden, Teamvereinbarungen und Abteilungsdokumentation
als verknüpfte Dokumente. Nutze wiederverwendbare Vorlagen für eine gemeinsame
Struktur, Kommentare für Rückfragen und Live-Bearbeitung für die gemeinsame
Pflege. Suche und Arbeitsbereichs-Navigation führen zuverlässig wieder zu
diesem Wissen zurück.

Die zentrale **Vorlagen-Registry** verteilt veröffentlichte Vorlagenrevisionen
an Arbeitsbereiche. Betreiber können eine Revision festpinnen, eine
Ausgangsvorlage einmalig einspielen, Updates bis zur lokalen Bearbeitung
verwalten oder eine bewusste manuelle Übernahme vorsehen. So starten Teams auf
einer gemeinsamen Grundlage mit klarer Update-Steuerung. Registry-Updates
pflegen dabei die Vorlagenquellen; bereits daraus entstandene Dokumente
behalten ihren eigenen Inhalt.

Siehe [zentrale Vorlagenverwaltung (Englisch)](../../ops/integrations/template-registry.md)
und [Organisationen und Zugriff (Englisch)](../../ops/administration/organization.md).

### Ein Service-Katalog, der sich nutzen statt nur lesen lässt

Pflege Servicenamen, Ansprechpersonen, Lebenszyklusstatus und Prüftermine in
typisierten Datenbankfeldern. Lege gespeicherte Ansichten für unterschiedliche
Teams oder Fragestellungen an. Verknüpfe zugehörige Runbooks und
Architekturerklärungen als Dokumente und organisiere regelmäßige Prüfungen über
Aufgaben und Erinnerungen.

So trennst du wiederverwendbare Betriebsdaten sauber von erklärendem Fließtext,
während beides im selben Arbeitsbereich bleibt. Canvas-Arbeit, BPMN und
visuelle [Mermaid-Diagramm-Studios](./diagrams.md) ergänzen Architektur- und
Prozesskontext (während spezialisierte Katalogfamilien klar als Alpha markiert
bleiben); Kommentare halten Rückfragen unmittelbar am Material.

Siehe [Datenbanken und Ansichten (Englisch)](../../ops/data/databases/README.md)
und [Myoxus-Funktionen im Detail](./features-in-depth.md).

### Projektwissen, das nah an der Umsetzung bleibt

Besprechungsnotizen, Entscheidungen, Recherchen, Projektdaten und Folgeaufgaben
gehören in denselben gemeinsamen Kontext. Schreibe gemeinsam mit dem Team, prüfe
den Verlauf, diskutiere Änderungen und nutze Datenbank-Ansichten für die
strukturierte Seite des Projekts. Git-Sync verbindet unterstützte Dokumente mit
Repository-Abläufen; authentifizierte MCP-Werkzeuge ermöglichen Automatisierung
auf Basis der Server-Fähigkeiten.

Siehe [Git-Sync (Englisch)](../../ops/integrations/git-sync.md) und
[MCP-Integrationen (Englisch)](../../ops/integrations/mcp/README.md).

### Eine Wissensbasis mit professioneller Leseausgabe

Veröffentliche ausgewählte Dokumente als **schreibgeschütztes öffentliches
HTML**, direkt ausgeliefert vom Rust-Server. Lesende erhalten eine eigene
Leseseite, ohne den kollaborativen Editor laden zu müssen. Über die
Veröffentlichungsregeln auf Arbeitsbereichs- und Dokumentebene bestimmst du
genau, was öffentlich sichtbar ist, und widerrufst die Freigabe bei Bedarf
direkt an der Quelle.

Für Handbücher, Berichte und Übergaben erzeugt **Typst PDFs** mit zentral
gepflegten Vorlagen, Schriftarten und eigenem Dokument-Branding. HTML- und
Markdown-Downloads liefern zusätzlich portable Kopien. Dein Arbeitsbereich
bedient damit sowohl aktiv Mitwirkende als auch Menschen, die einfach ein gut
lesbares Ergebnis brauchen.

Siehe [öffentliche Veröffentlichung (Englisch)](../../ops/data/public-publishing.md)
und [Typst-PDF-Vorlagen (Englisch)](../../ops/data/pdf-export-templates.md).

## Ein praxisnaher Weg von deinem bestehenden Wiki

Beginne mit einem lebendigen Teil deiner Wissensbasis: Onboarding, ein
Service-Katalog oder die Runbooks eines einzelnen Teams. Gib diesem Bereich eine
klare Struktur, benannte Verantwortliche und einen wiederkehrenden Prüfrhythmus.
Hole anschließend genau die Arbeitsabläufe in denselben Arbeitsbereich, die den
Inhalt aktuell halten.

| Schritt                                              | Was zu tun ist                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| ---------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **1 · Eine aktive Sammlung auswählen**               | Wähle tatsächlich genutzte Dokumente samt Anhängen aus; entscheide, was als Fließtext und was als strukturierter Datensatz besser aufgehoben ist                                                                                                                                                                                                                                                                                                                                                                                                                             |
| **2 · Inhalte in unterstützten Formaten übernehmen** | Importiere direkt aus **Confluence-Space-ZIP (HTML oder XML)**, **Notion-Arbeitsbereich-ZIP (HTML oder Markdown & CSV)**, **Open Knowledge Format (OKF v0.3)**, **Obsidian-Vault-ZIP**, Markdown, HTML oder Office-Dokumenten (`.docx`, `.doc`, `.odt`, `.fodt`, `.rtf`, `.pptx`, `.xlsx`) über serverseitige Vorschau → Anwenden ([Confluence-](../../ops/data/backup-and-restore.md#confluence-space-import) und [Notion-Leitfaden](../../ops/data/backup-and-restore.md#notion-workspace-import), Englisch); wandle eigene Wiki-Erweiterungen Dritter bei Bedarf vorab um |
| **3 · Die gemeinsame Struktur etablieren**           | Lege gemeinsame Arbeitsbereiche für Abteilungen, Themen oder Projekte an; ordne die Dokumente ein und richte typisierte Datenbank-Datensätze für Kataloge und Prüfaufgaben ein                                                                                                                                                                                                                                                                                                                                                                                               |
| **4 · Dem Team eine gemeinsame Grundlage geben**     | Erstelle Arbeitsbereichs-Vorlagen oder verteile zentrale Registry-Quellen; konfiguriere Mitgliedschaften und Zugriffsrechte                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| **5 · Wissen in die Routine einbetten**              | Pflege Inhalte gemeinsam, kläre Fragen in Kommentaren und nutze Erinnerungen für vereinbarte Prüfaufgaben                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| **6 · Ausgeben und mitwachsen**                      | Veröffentliche ausgewählte HTML-Seiten, erzeuge PDFs und skaliere den Betrieb gemeinsam mit deiner Organisation                                                                                                                                                                                                                                                                                                                                                                                                                                                              |

Prüfe importierte Links, Anhänge und repräsentative Seitenlayouts, bevor du die
Sammlung an das Team übergibst. Halte das Altsystem während der Übergangsphase
für historische Revisionen verfügbar. Diese Migration stützt sich vollständig
auf die unterstützten Dokumentimporte von Myoxus.

Browser-Web und der Electron-Rich-Client teilen sich denselben verwalteten
Server-Arbeitsbereich. Rich Clients bieten zusätzlich **eingeschränkte
Offline-Fähigkeiten**. Dieselbe zentrale Verwaltung startet auf einem
2–4-GiB-Homelab-Host (`--profile small`) und skaliert über gemeinsames
PostgreSQL, Valkey/Redis und gemeinsamen Speicher auf mehrere
Anwendungscontainer.

Lies weiter in [Web- und Rich-Clients](./web-and-rich-clients.md),
[Deployment und Skalierung (Englisch)](../../ops/deployment/scaling.md) und im
[Betriebshandbuch (Englisch)](../../ops/README.md).

## Forschungsgrundlage

Die Darstellung typischer Wiki-Hürden stützt sich auf empirische Studien aus
Unternehmen; der Produktvergleich nutzt aktuelle offizielle Produktdokumentation
und Lizenzen. Die Zuordnung dieser Erkenntnisse zu Myoxus stellt unsere
Einschätzung auf Basis der dokumentierten Funktionen dar.

<details>
<summary><strong>Forschungs- und Vergleichsquellen · geprüft am 5. Oktober 2026</strong></summary>

- **Lester Holtzblatt, Laurie Damianos und Daniel Weiss:** _Factors Impeding
  Wiki Use in the Enterprise: A Case Study._ MITRE Research Report, 2009; CHI 2010. Beitragsaufwand, Zurückhaltung beim Teilen unfertiger Inhalte, Offenheit
  und Ausweichen auf andere Werkzeuge.
- **Jonathan Grudin und Erika Shehan Poole:** _Wikis at Work: Success Factors
  and Challenges for Sustainability of Enterprise Wikis._ WikiSym 2010, Artikel 5. Pflegeaufwand, sich wandelnde Strukturen, veraltende Inhalte und Passung zu
  bestehenden Arbeitsabläufen.
- **MediaWiki-Dokumentation:** _Copyright_, _VisualEditor_, _Help:Edit
  conflict_, _VisualEditor/Real-time collaboration_, _Help:Templates_,
  _Help:User page_, _Manual:Namespace_, _Manual:Preventing access_,
  _Extension:Semantic MediaWiki_ und _Extension:ElectronPdfService_.
- **Offizielles DokuWiki-Repository:** die mitgelieferte _DokuWiki_-Einführung,
  `COPYING` sowie die Implementierungen von Seitensperre, Namensraumvorlagen und
  Zugriffskontrolle in `inc/common.php` und `inc/auth.php`; die gepflegten
  Plugin-Repositories `struct`, `dw2pdf` und `ckgedit` dokumentieren die
  jeweiligen Wege für strukturierte Daten, PDF-Export und visuelles Bearbeiten.
- **Atlassian-Dokumentation:** _Confluence Pricing_, _Use spaces to organize
  your work_, _Customize your personal space_, _Create and edit content_,
  _Create and collaborate in real time with live docs_, _Manage permissions at
  the content level_, _Create a template_, _Export a space's content_ und _How
  whiteboards work under different Confluence plans_.

Die Feldstudien beschreiben Organisationserfahrungen aus den Jahren 2009–2010;
die Produktfunktionen in den Tabellen wurden gesondert anhand aktueller Quellen
geprüft.

</details>
