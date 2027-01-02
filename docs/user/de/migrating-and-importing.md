<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Umstieg und Import deiner Inhalte

[Dokumentation](../../README.md) / [Benutzerdokumentation](./README.md) · [English](../migrating-and-importing.md)

Überführe bestehende Wikis, Notizen, Tabellenkalkulationen, Präsentationen,
Diagramme und strukturierte Wissenspakete sicher nach Myoxus. Jeder
serverseitige Importer zeigt dir vorab eine Vorschau mit ehrlichen
Konvertierungshinweisen, bevor etwas übernommen wird.

> **Originale aufbewahren:** Behalte dein ursprüngliches Exportarchiv immer so
> lange auf, bis du Seiten, Verweise, Datenbanken und Anhänge in Myoxus geprüft
> hast.

| Abschnitt                                                                                   | Inhalt                                                                                            |
| ------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------- |
| [Den richtigen Importweg wählen](#den-richtigen-importweg-wählen)                           | Neuer Arbeitsbereich vs. aktueller Arbeitsbereich vs. Datenbanken                                 |
| [Notion-Arbeitsbereich-ZIP](#notion-arbeitsbereich-zip)                                     | Komplette Notion-Migration mit Seitenbaum und mehreren Datenbanken (HTML oder Markdown & CSV)     |
| [Confluence-Space-ZIP](#confluence-space-zip)                                               | Cloud-, Server- & Data-Center-Import (XML oder HTML) mit Makros und Labels                        |
| [Obsidian-Vault-ZIP und kompatibler Export](#obsidian-vault-zip-und-kompatibler-export)     | Vollständiger Vault-Import, Wiederherstellungsanhänge und Obsidian-kompatibler Export             |
| [Markdown-, HTML-, Office- und E-Mail-Dateien](#markdown--html--office--und-e-mail-dateien) | `.md`, Medien-ZIP, DOCX/ODT (Smart-Drop & Passwortentsperrung), PowerPoint, Excel & `.eml`/`.msg` |
| [Open Knowledge Format (OKF v0.3) Bundles](#open-knowledge-format-okf-v03-bundles)          | Strukturierte Wissenspakete, Export-/Importmodi und `E*`/`W*`/`I*`-Diagnosen                      |
| [Diagramme, Datenbanken und ältere Snapshots](#diagramme-datenbanken-und-ältere-snapshots)  | `.mmd`, `.bpmn`, CSV, JSON v4, Notion-Einzeldatenbank und ältere AFFiNE-/Myoxus-Archive           |
| [Prüf-Checkliste nach dem Import](#prüf-checkliste-nach-dem-import)                         | Fünf schnelle Prüfungen vor der Ablösung deines alten Tools                                       |

## Den richtigen Importweg wählen

Myoxus trennt **komplette Arbeitsbereichs-Migrationen** (die immer einen neuen,
isolierten Arbeitsbereich anlegen und bei Abbruch sauber zurückrollen) von
**Importen in den aktuellen Arbeitsbereich**:

| Quelle                                                                                             | Einstiegspunkt                                                                                                                                                                                                                              | Ergebnis                                                                               |
| -------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------- |
| **Notion-Arbeitsbereich (`.zip`)**                                                                 | Arbeitsbereich-Wechsler → **Arbeitsbereich importieren → Notion**                                                                                                                                                                           | Legt einen **neuen** Arbeitsbereich an                                                 |
| **Confluence-Space (`.zip`)**                                                                      | Arbeitsbereich-Wechsler → **Arbeitsbereich importieren → Confluence-Space**                                                                                                                                                                 | Legt einen **neuen** Arbeitsbereich an                                                 |
| **Obsidian-Vault (`.zip`)**                                                                        | Arbeitsbereich-Wechsler → **Arbeitsbereich importieren → Obsidian-Vault**                                                                                                                                                                   | Legt einen **neuen** Arbeitsbereich an                                                 |
| **OKF-v0.3-Bundle (`.okf.zip` / `.zip` / `.tar.gz`)**                                              | **Arbeitsbereich importieren → OKF-Bundle** _(neu)_ ODER **Alle Inhalte → Importieren → OKF-Bundle** _(aktuell)_                                                                                                                            | Neuer Arbeitsbereich oder Zielordner im aktuellen Arbeitsbereich                       |
| **Arbeitsbereich-Sicherung (`.myoxus` / `.affine` / `.db` / `.zip`)**                              | Arbeitsbereich-Wechsler → **Arbeitsbereich importieren → Arbeitsbereich-Sicherung**                                                                                                                                                         | Legt einen **neuen** Arbeitsbereich an                                                 |
| **DOCX/ODT, PowerPoint, Excel, E-Mail (`.eml`/`.msg`), Markdown, HTML, `.mmd`, `.bpmn`, Snapshot** | **Alle Inhalte** → Menü → **Importieren**, **Seitenmenü** (`…`) → **Importieren**, **Ordner-Kontextmenü** → **Importieren**, **Drag-and-Drop direkt auf einen Ordner** _(Seitenleiste oder Ordner-Übersicht)_ oder auf eine geöffnete Seite | Fügt Dokumente in den **aktuellen** Arbeitsbereich (oder direkt in den Zielordner) ein |
| **CSV, Datenbank-JSON v4, Notion-Einzeldatenbank**                                                 | **Datenbanken** → Kopfmenü (`☰`) → **Importieren**                                                                                                                                                                                         | Erstellt oder ergänzt eine **Datenbank** im aktuellen Arbeitsbereich                   |

> **Ablauf des Arbeitsbereichs-Import-Assistenten:** Komplette Migrationen
> laufen in 3 dauerhaften Server-Schritten (**Hochladen** in 8-MiB-Teilen →
> **Vorschau** → **Anwenden**). Blockierende Funde sperren **Anwenden**;
> normalisierte oder als Quelle erhaltene Inhalte erfordern eine bewusste
> Bestätigung. Schließt du den Dialog zwischendurch, verbindet sich Myoxus beim
> erneuten Öffnen wieder mit dem laufenden Auftrag; **Neu starten** bricht den
> Serverauftrag sauber ab. Standardgrenzen: 2 GiB Upload, 8 GiB entpackt,
> 100.000 Dokumente, 250.000 Assets, 24 h Zwischenspeicherung.

## Notion-Arbeitsbereich-ZIP

### Schritte

1. Öffne in Notion **Settings → Workspace → Export all workspace content** (oder
   exportiere einen Hauptseitenbaum mit **Include subpages**).
2. Wähle **HTML** _(empfohlen für bestmögliche Callouts, Toggles, Formeln und
   eingebettete Datenbanken)_ oder **Markdown & CSV**.
3. Öffne in Myoxus den Arbeitsbereich-Wechsler → **Arbeitsbereich importieren →
   Notion** und lade die `.zip`-Datei direkt hoch (Myoxus entpackt Notions
   äußeres `Export-*.zip` bis zu 1 verschachtelten Ebene automatisch).
4. Prüfe Stückzahlen (Dokumente, Datenbanken, Zeilen, Assets) sowie
   Vorschau-Diagnosen und klicke auf **Anwenden**.

### Was übernommen wird vs. ehrliche Grenzen

- **Übernommen:** Verschachtelter Seiten-/Ordnerbaum, reiche Dokumentblöcke
  (Überschriften, Listen, Checklisten, Callouts, Toggles, Tabellen, Codeblöcke,
  Formeln, Bilder und Anhänge), umgeschriebene interne Seiten- und
  Datenbanklinks, deduplizierte Assets (geprüft gegen Server-MIME-Regeln und
  SVG-Bereinigung) sowie **mehrere eingebettete Datenbanken inklusive
  datenbankübergreifender Relationen** (auch wechselseitige `A ↔ B`-Bezüge) und
  Personen-Zuordnung zu Mitgliedern des Arbeitsbereichs.
- **Nicht übernommen (in der Vorschau ausgewiesen):** Notion-Berechtigungen und
  Freigaben, Kommentare, Versionsverlauf, Live-Verhalten synchronisierter Blöcke,
  Notion-Formel-/Rollup-Auswertung sowie benutzerdefinierte Nicht-Tabellen-Ansichten.
  Erstellt immer einen **neuen** Arbeitsbereich (keine Zusammenführung).

## Confluence-Space-ZIP

### Schritte

1. Öffne in Confluence (Cloud, Server oder Data Center) **Bereichseinstellungen
   → Bereich exportieren** (bzw. **Inhaltstools → Exportieren**).
2. Wähle **XML** _(empfohlen: erhält Makros, Startseiten-Metadaten, globale
   Labels, Blogbeiträge und Anhänge)_ oder **HTML**.
3. Öffne **Arbeitsbereich importieren → Confluence-Space**, lade das `.zip`
   hoch, prüfe Zähler und Diagnosen in der **Vorschau** und klicke **Anwenden**.

### Was übernommen wird vs. ehrliche Grenzen

- **Übernommen:** Verschachtelter Seitenbaum (Ordner), Space-Startseite als
  Übersichtsseite des Arbeitsbereichs, aktuelle Seiten und Blogbeiträge,
  globale Labels als Tags des Arbeitsbereichs, interne Verweise, deduplizierte
  Anhänge sowie Standard-Makros: `code` (unverändert mit Sprache), `mermaid`,
  `info`/`note`/`tip`/`warning`/`panel`-Callouts, klappbare `expand`-Callouts,
  natives `toc`, `status`-Badges, Aufgabenlisten, `view-file`-Anhänge und
  Tabellen (`colspan`/`rowspan` werden mit Info-Hinweis aufgelöst).
- **Nicht übernommen (in der Vorschau ausgewiesen):** Frühere Seitenversionen,
  unveröffentlichte Entwürfe, gelöschte Seiten, Kommentare, Space-Berechtigungen,
  Benutzerverzeichnisse und Zugangsdaten. Drittanbieter-Marketplace-Makros
  werden nicht ausgeführt (lesbarer Textinhalt bleibt mit Info-Hinweis erhalten);
  bereichsübergreifende Links werden als lesbarer Text übernommen.

## Obsidian-Vault-ZIP und kompatibler Export

### Obsidian-Vault importieren

1. Packe den **Inhalt** deines Vaults so ins ZIP, dass Notizen und Ordner direkt
   an der Archivwurzel liegen (ein einzelner umschließender Ordner bleibt als
   echter Ordner erhalten).
2. Öffne **Arbeitsbereich importieren → Obsidian-Vault** und lade das `.zip`
   hoch.
3. Prüfe die Vorschau-Klassifizierung (**Nativ**, **Normalisiert**, **Als Quelle
   erhalten**, **Blockierend**), bestätige bei Bedarf die Checkbox und wähle
   **Anwenden**.

- **Übernommen:** Markdown-Notizen, Ordner (auch leere Verzeichnisse),
  YAML-Frontmatter, `aliases`, YAML-`tags` (als Tags des Arbeitsbereichs),
  Wikilinks `[[Notiz]]` samt Überschriften- (`[[Notiz#Überschrift]]`) und
  Block-Links (`[[Notiz#^anker]]`, die Umbenennungen überstehen),
  Hervorhebungen, Mermaid-Blöcke, typisierte & klappbare Callouts (`+`/`-`),
  `%% … %%`-Anmerkungen, Inline- & Block-LaTeX-Formeln, Live-Einbettungen
  (`![[…]]`), GFM-Fußnoten und deduplizierte Bilder/Anhänge. `.obsidian`,
  Papierkorb und Systemdateien werden automatisch ausgeschlossen.
- **Ehrliche Grenzen:** Obsidian Canvas, Bases, Dataview-/Plugin-Ausführung,
  Themes und Live-Dauersynchronisation werden nicht unterstützt. Komplexe
  Blöcke _innerhalb_ von Callouts (Tabellen, Bilder, Mermaid, Block-Mathe,
  Einbettungen) bleiben als **quelltreue Wiederherstellungsanhänge** erhalten.
  Defektes YAML, doppelte Pfade (Groß-/Kleinschreibung) oder fehlerhafte
  Fußnotendefinitionen blockieren **Anwenden** bis zur Korrektur.

### Obsidian-kompatiblen Vault exportieren

Unter **Arbeitsbereich-Einstellungen → Speicher → Exportieren** lädst du
`<arbeitsbereich>-obsidian.zip` herunter (bis 10.000 Dokumente, 10.000 Blobs,
512 MiB entpackt). Das Archiv enthält Notizen, YAML-Eigenschaften/Aliase,
Ordner, Links, Assets, **`myoxus-export-report.json`** (Übersicht aller
übernommenen Elemente und Normalisierungen wie Endnoten → Fußnoten) sowie
eventuelle Wiederherstellungsquellen unter `.myoxus-recovery/sources.zip`. Ein
Vault-Export dient dem Wissens-Austausch und ersetzt keine Server-Datensicherung.

## Markdown-, HTML-, Office- und E-Mail-Dateien

Öffne **Alle Inhalte** → Menü → **Importieren**, das **Seitenmenü (`…`) →
Importieren**, das **Ordner-Kontextmenü → Importieren** _(legt das Ergebnis
direkt in diesem Ordner ab)_ oder ziehe eine Datei direkt auf einen Ordner bzw.
eine geöffnete Cloud-Seite:

| Format                                                                                         | Limit & Einstieg                                                                                        | Verhalten & Grenzen                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| ---------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Markdown (`.md`) & Medien-ZIP (`.zip`)**                                                     | Alle Inhalte → **Importieren** (Mehrfachauswahl `.md` oder `.zip`)                                      | CommonMark + GFM-Tabellen/Aufgaben/Durchstreichung, Mermaid-Blöcke und relative Medien. Abschlusswarnungen für nicht unterstützte Syntax beachten.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| **HTML (`.html` / `.htm`)**                                                                    | Alle Inhalte → **Importieren** (Mehrfachauswahl)                                                        | Bestmögliche Umwandlung in native Blöcke (unsicheres Roh-HTML/Skripte werden entfernt).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| **Office-Textdokumente (`.docx`, `.docm`, `.dotx`, `.dotm`, `.doc`, `.odt`, `.fodt`, `.rtf`)** | **100 MiB** – Importmenü ODER **Smart-Drop** auf eine geöffnete Seite                                   | Unter **Alle Inhalte → Importieren** wählst du **Textdokument (`.docx`, `.doc`, `.odt`, `.rtf`)** _(nimmt auch `.docm`, `.dotx`, `.dotm`, `.fodt` an)_ für originalgetreue Office-Formatierung, Formatvorlagen, Tabellen, Kopf-/Fußzeilen und Abschnitte (`.docm`/`.dotm` erfordern eine ausdrückliche MIME-Freigabe am Server; Makros werden nie ausgeführt) – oder **Office als Myoxus-Seite** für die Umwandlung in native Myoxus-Blöcke. Beim Ziehen auf eine geöffnete Seite ist **(1) Als verknüpftes Textdokument speichern** _(Empfohlen)_ vorausgewählt, neben **(4) Als Dateianhang behalten** _(die Anhangsvorschau bietet primär **Als Textdokument öffnen** und sekundär **Als Myoxus-Seite bearbeiten**)_. Für `.docx`, `.doc`, `.odt`, `.fodt` und `.rtf` stehen zusätzlich **(2) Bearbeitbaren Inhalt hier einfügen** _(ein Rückgängig-Schritt)_ und **(3) Als verknüpfte Myoxus-Seite importieren** bereit. Passwortgeschützte `.docx`/`.docm`/`.dotx`/`.dotm`/`.doc`/`.odt`-Dateien fragen ein **flüchtiges Entsperrpasswort** ab (wird nur kurzzeitig im Arbeitsspeicher gehalten und anschließend überschrieben, nie gespeichert oder protokolliert). |
| **PowerPoint (`.pptx`, `.potx`, `.ppsx`, `.ppt`, `.pot`, `.pps`)**                             | **100 MiB** — Importmenü, **Ordner-Drop** ODER **Smart-Drop** auf eine Seite                            | Importiert bearbeitbare Folien, Formen, Text, Tabellen, Sprechernotizen und Übergänge. **Passwortgeschützte PowerPoint-Dateien werden nicht unterstützt.** Siehe [Tabellenkalkulation & Präsentationen](./spreadsheets-and-presentations.md#powerpoint-pptx-import--export-und-typst-folien-pdfs).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| **Excel (`.xlsx`)**                                                                            | **32 MiB** — Importmenü, **Ordner-Drop** ODER auf Seite als Anhang ablegen                              | Erstellt eine native Tabellenkalkulation (oder zeigt als Anhang `A1:J20` in der Vorschau). Verschlüsselte Dateien, `.xlsm`-Makros und `.xls`/`.xlsb` werden nicht unterstützt.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| **E-Mail (`.eml`, `.msg`)**                                                                    | **50 MiB** — Ordnermenü, **Ordner-Drop**, Seiten-/Alle-Inhalte-Menü, Importdialog ODER als Seitenanhang | Wertet RFC-5322-`.eml`- und Outlook-`.msg`-Dateien serverseitig aus (bis zu 50 Anhänge und 3 verschachtelte Weiterleitungsebenen, max. 16 eingebettete Nachrichten) und erzeugt eine bearbeitbare Seite mit dem fachlichen Dokumenttyp **E-Mail** (`Dokumenttyp = E-Mail` zum Filtern und Gruppieren unter **Alle Inhalte**) samt Volltextsuche über Absender, Empfänger, Betreff, Nachrichtentext und Dateinamen von Anhängen. **Datenschutz ab Werk:** Externe Tracking-Pixel und nachgeladene Bilder werden automatisch blockiert (mit klarem Datenschutzhinweis), HTML/RTF wird bereinigt und sicher in native Blöcke umgewandelt, und jedes eingebettete Bild sowie jeder Anhang wird gegen die Server-MIME-Richtlinie geprüft (blockierte Anhänge werden übersprungen und in den Import-Hinweisen ausgewiesen). **Verlustfreier Originalerhalt:** Die ursprüngliche `.eml`- bzw. `.msg`-Datei bleibt immer als herunterladbarer Anhang am Seitenende erhalten. Als Anhang auf einer bestehenden Seite bietet die integrierte Inline- und Peek-Vorschau markierbaren Text, Anhangsliste, Download und die Aktion **In bearbeitbare Seite umwandeln**.                |

> **Online-Voraussetzung:** Office-, Excel-, PowerPoint-, E-Mail- und
> OKF-Bundle-Importe laufen auf dem Myoxus-Server und stehen in lokalen
> Offline-Arbeitsbereichen nicht zur Verfügung.

### Direktes Drag-and-Drop in Ordner (Finder / Explorer)

Um Dateien ohne Umweg und ohne Verlassen deiner aktuellen Ansicht direkt in
einen bestimmten Ordner zu importieren, ziehe eine oder mehrere unterstützte
Dateien aus dem Finder oder Explorer auf:

- einen **Ordner** (oder einen Eintrag innerhalb eines aufgeklappten Ordners)
  in der linken Seitenleiste **Ordner** oder
- eine geöffnete **Ordner-Übersichtsseite** (`/overview?folder=<id>`), auf der
  ein zentriertes Ablage-Overlay den Zielordner auch bei weit gescrolltem
  Register klar anzeigt.

**Unterstützte Einzeldatei-Formate:** Office-Textdokumente (`.docx`, `.docm`, `.dotx`,
`.dotm`, `.doc`, `.odt`, `.fodt`, `.rtf` → natives Textdokument), Excel
(`.xlsx` → native Tabellenkalkulation), PowerPoint (`.pptx`, `.potx`, `.ppsx`,
`.ppt`, `.pot`, `.pps` → native Präsentation), E-Mails (`.eml`, `.msg` →
bearbeitbare E-Mail-Seite mit verlustfreiem Originalanhang), Markdown (`.md`,
`.markdown`), HTML (`.html`, `.htm`), Mermaid (`.mmd`, `.mermaid`) und BPMN 2.0
(`.bpmn`).

**Verhalten und Schutzmechanismen:**

- **Kein Fokusverlust:** Dateien werden sequenziell importiert, ohne das
  aktuell geöffnete Dokument zu verlassen. Myoxus klappt den Zielordner in der
  Seitenleiste auf, hebt die neu importierten Einträge in Seitenleiste und
  Ordner-Register kurz hervor, scrollt den ersten neuen Eintrag ins Sichtfeld
  und zeigt kompakte Fortschritts- sowie Erfolgs- oder Teilmeldungen.
- **Passwortgeschützte Office-Dateien:** Bei verschlüsselten Office-Textdokumenten
  öffnet sich direkt die flüchtige Passwortabfrage; nach dem Entsperren wird
  das Dokument automatisch im Zielordner platziert und hervorgehoben.
- **Bearbeitbare Ordner-Einleitung:** Beim Ablegen direkt auf einer
  bearbeitbaren **Einleitung** innerhalb einer Ordner-Übersicht übernimmt
  weiterhin der Dokument-Editor (Anhang/Smart-Drop) ohne doppelten
  Ordner-Import.
- **Saubere Ablehnung:** Ganze Betriebssystem-Ordner, nicht unterstützte
  Dateitypen und Drops auf der Arbeitsbereichs-Wurzel werden mit klarem Hinweis
  abgelehnt. Serverseitige Office- und E-Mail-Formate erfordern einen
  Online-Arbeitsbereich mit Erstell- und Ordnerrechten (`CreateDoc` und
  `OrganizeUpdate`); Markdown, HTML, Mermaid und BPMN funktionieren auch in
  lokalen Electron-Arbeitsbereichen.

## Open Knowledge Format (OKF v0.3) Bundles

Myoxus exportiert und importiert **OKF-v0.3-Bundles** (`.okf.zip`, `.zip`,
`.tar.gz`, `.tgz`) nativ:

- **Export:** Über **Arbeitsbereich-Einstellungen → Speicher → OKF-Bundle
  exportieren**, jedes Ordnermenü oder eine Ordner-Übersicht. Die Vorschau zeigt
  Konzepte, Übersichten, Assets, externe Links und den Validierungsstatus
  (Download ist bei `E*`-Fehlern gesperrt).
- **Import in aktuellen Arbeitsbereich:** **Alle Inhalte → Importieren →
  OKF-Bundle** (atomarer Import bis 2.000 Dokumente / 512 MiB). Wähle Zielordner
  und Ablage: **Neuer Unterordner** _(Standard — Übersichtsseite erhält den
  Text der Wurzel-`index.md`)_ oder **Direkt** _(bestehende Ordner-Übersicht
  bleibt erhalten)_.
- **Import als neuer Arbeitsbereich:** **Arbeitsbereich importieren →
  OKF-Bundle**.
- **Validierungsdiagnosen:** **`E*`-Fehler** (`E002`, `E004`–`E007`: fehlende
  Wurzel-`okf_version: "0.3"`, Frontmatter in Unterordner-`index.md` oder
  `log.md`, kaputtes YAML) blockieren; **`W*`-Warnungen** (`W101`–`W126`) weisen
  auf defekte Links oder fehlende Pflichtfelder hin; **`I*`-Hinweise** benennen
  optionale Angaben. `log.md` wird beim Import übersprungen.

## Diagramme, Datenbanken und ältere Snapshots

- **Mermaid (`.mmd`, `.mermaid`) & BPMN 2.0 (`.bpmn`):** Import über **Alle
  Inhalte → Importieren** (Mehrfachauswahl) oder direkt per Drag-and-Drop in
  einen Ordner. Exakter Quelltext bzw. XML bleibt erhalten; siehe
  [Diagramme und visuelle Studios](./diagrams.md).
- **CSV, Datenbank-JSON v4 & Notion-Einzeldatenbank:** Über **Datenbanken** →
  Kopfmenü → **Importieren**; Details siehe
  [Datenbanken, Projekte & Aufgaben](./databases-and-tasks.md#datenbanken-importieren-und-exportieren).
- **Ältere AFFiNE-/Myoxus-Sicherungen:** Für komplette
  `.myoxus`/`.affine`/`.db`/`.zip`-Arbeitsbereichs-Sicherungen nutze
  **Arbeitsbereich importieren → Arbeitsbereich-Sicherung** (ältere
  Editor-Datenbanken werden automatisch in servergestützte Datenbanken
  umgewandelt); für einzelne Snapshot-ZIPs im bestehenden Arbeitsbereich nutze
  **Alle Inhalte → Importieren → Snapshot**.

## Prüf-Checkliste nach dem Import

1. **Vorschau & Berichte prüfen:** Lies Hinweise in der Vorschau, unter
   **Konvertierungsdetails** oder in `myoxus-export-report.json`.
2. **Struktur stichprobenartig kontrollieren:** Öffne **Ordner** und **Alle
   Inhalte**, um Hierarchie, Übersichtsseiten und Tags zu prüfen.
3. **2–3 interne Links & Anhänge anklicken:** Prüfe, ob Querverweise das
   richtige Ziel öffnen und Bilder/PDFs sauber laden.
4. **Datenbanken verifizieren (Notion / JSON / CSV):** Kontrolliere Feldtypen
   und Relationen und richte gewünschte Ansichten (Kanban, Kalender, Gantt) ein.
5. **Berechtigungen bewusst setzen:** Importe übernehmen niemals fremde
   Freigaben — vergib Mitgliederrollen gezielt, bevor du dein Team einlädst.

## Weiterführende Anleitungen

- Datenbanken & Einzeldatenbank-Importe: [Datenbanken, Projekte & Aufgaben](./databases-and-tasks.md)
- Excel- & PowerPoint-Grenzen: [Tabellenkalkulation & Präsentationen](./spreadsheets-and-presentations.md)
- Fehlerdiagnose bei blockierten Importen: [Häufige Fragen & Problemlösung](./faq-and-troubleshooting.md)
- Betriebs- und Importgrenzen (Englisch): [Backup, restore and interchange](../../ops/data/backup-and-restore.md)
