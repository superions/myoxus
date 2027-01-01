<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Schnelleinstieg in Myoxus

[Dokumentation](../../README.md) / [Benutzerdokumentation](./README.md) · [English](../getting-started.md)

In 15 Minuten produktiv mit Myoxus arbeiten: Diese Anleitung führt dich durch
die Anmeldung, persönliche und gemeinsame Arbeitsbereiche, den Beispielbestand
**Myoxus entdecken**, die Benutzeroberfläche sowie deine persönlichen
Darstellungs- und Spracheinstellungen.

| Abschnitt                                                                                 | Inhalt                                                                                            |
| ----------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------- |
| [Am Myoxus-Server anmelden](#am-myoxus-server-anmelden)                                   | Passwort, Magic Link, Passkeys, 2FA, OIDC/OAuth und SAML 2.0                                      |
| [Persönliche und gemeinsame Arbeitsbereiche](#persönliche-und-gemeinsame-arbeitsbereiche) | Abgrenzung von Inhalten und Starter-Vorlagen (`Myoxus entdecken`)                                 |
| [Oberfläche verstehen](#oberfläche-verstehen)                                             | Linke Seitenleiste, Ansichten, Akkordeon-Bereiche und rechte Kontextleiste                        |
| [Erste Inhalte anlegen](#erste-inhalte-anlegen)                                           | Seiten, Textdokumente, Tabellenkalkulationen, Präsentationen, Diagramme, Datenbanken und Aufgaben |
| [Schnell suchen und wechseln](#schnell-suchen-und-wechseln)                               | Schnelle Suche (`Cmd/Strg + K`), Befehlspalette und Favoriten                                     |
| [Erscheinungsbild und Sprache anpassen](#erscheinungsbild-und-sprache-anpassen)           | Hell/Dunkel/System, persönliches Theme und Oberflächensprache                                     |

## Am Myoxus-Server anmelden

Öffne die Myoxus-Adresse deiner Organisation (oder deiner selbst gehosteten
Instanz). Welche Anmeldeverfahren verfügbar sind, legt der Betreiber fest:

| Verfahren                    | Ablauf                                                                                                                                                                                                                                |
| ---------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **E-Mail & Passwort**        | E-Mail-Adresse eingeben, anschließend Passwort bestätigen. Bei aktivierter Zwei-Faktor-Authentifizierung gibst du zusätzlich deinen 6-stelligen Authenticator-Code oder einen Wiederherstellungscode ein oder bestätigst per Passkey. |
| **Magic Link / E-Mail-Code** | Verfügbar bei Konten ohne Passwort oder über **Mit Magic Link anmelden** (setzt Server-E-Mail-Versand voraus). Gib den 6-stelligen Code ein oder öffne den Link aus deinem Postfach.                                                  |
| **Passkeys (WebAuthn)**      | Über **Mit Passkey anmelden** loggst du dich passwortlos per Biometrie oder Sicherheitsschlüssel ein (auch als zweiter Faktor nutzbar).                                                                                               |
| **OIDC / OAuth SSO**         | Melde dich über **Mit Google / GitHub / Apple fortfahren** oder den OpenID-Connect-Anbieter deiner Organisation (z. B. Authentik oder Keycloak) an.                                                                                   |
| **SAML 2.0 SSO**             | Klicke auf die von deinem Betreiber konfigurierte SAML-Schaltfläche (oder **SAML SSO**), um dich über deinen Identity Provider anzumelden.                                                                                            |

> **Browser vs. Desktop-App:** Die Webanwendung im Browser arbeitet immer
> servergestützt und legt keine rein lokalen Offline-Arbeitsbereiche an. Die
> Electron-Desktop-App verbindet sich mit denselben Servern und kann zusätzlich
> getrennte lokale Arbeitsbereiche auf deinem Gerät verwalten. Siehe
> [Web- und Rich-Clients](./web-and-rich-clients.md).

## Persönliche und gemeinsame Arbeitsbereiche

Jedes Konto erhält automatisch einen privaten **Persönlichen Arbeitsbereich**.
Daneben kannst du **Gemeinsamen Arbeitsbereichen** für Teams, Abteilungen,
Projekte oder Themen beitreten oder neue anlegen. Dokumente, Ordner, Tags,
Sammlungen und Datenbanken gehören immer zu ihrem jeweiligen Arbeitsbereich —
über den **Arbeitsbereich-Wechsler** oben links schaltest du dazwischen um.

### Arbeitsbereich anlegen und `Myoxus entdecken` ausprobieren

Öffne den Namen des Arbeitsbereichs oben in der linken Seitenleiste und wähle
**Neuer Arbeitsbereich** (sofern vom Betreiber freigegeben). Unter
**Starter-Inhalt** wählst du deinen Einstieg:

| Starter-Option                         | Ideal für                                   | Enthaltene Inhalte                                                                                                                                                                                                                                                                                         |
| -------------------------------------- | ------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Leerer Arbeitsbereich** _(Standard)_ | Sauberer Start ohne Beispielinhalte         | Wurzel des Arbeitsbereichs und integrierter **Aufgaben**-Container                                                                                                                                                                                                                                         |
| **Myoxus entdecken**                   | Sofortiger Überblick über die Möglichkeiten | Interaktiver **Produktstart-Tracker** (Datenbank mit Tabelle, Kanban, Kalender, Gantt und 6 Beispieleinträgen), **Willkommen & Funktionsüberblick**, **Visuelle Diagramme** (Mermaid Studio + BPMN 2.0) sowie ein **Quartalsbericht** für den Typst-PDF/A-2u-Export — jeder Baustein vorab einzeln wählbar |
| **Persönliches Wissen**                | Eigene Notizen und Recherche                | Wissens-Startseite, Recherchenotiz und optionaler **Recherche-Index** (Datenbank)                                                                                                                                                                                                                          |
| **Team-Wiki**                          | Gemeinsame Team-Dokumentation               | Team-Wiki-Startseite, Ablaufbeschreibung und Entscheidungsprotokoll                                                                                                                                                                                                                                        |

Du kannst **Myoxus entdecken** auch jederzeit direkt über **Start** im
aktuellen Arbeitsbereich anlegen.

## Oberfläche verstehen

```mermaid
flowchart LR
  Left["Linke Seitenleiste\nArbeitsbereich-Wechsler, Neues Dokument,\nStart, Alle Inhalte, Ansichten,\nFavoriten, Bibliothek, Ordner, Tags"]
  Center["Hauptarbeitsfläche\nAktives Dokument, Übersicht,\nDatenbank, Aufgaben, Diagramm\noder Tabellenkalkulation"]
  Right["Rechte Kontextleiste\nStruktur, Links, Tags,\nLokaler Graph, Info, Verlauf,\nPDF-Exporte, Kommentare, KI-Chat"]
  Left --> Center --> Right
```

### Linke Seitenleiste

1. **Obere Werkzeugzeile:** Markenlogo, Lupe für die **Schnelle Suche**,
   **Benachrichtigungen**-Glocke (öffnet den Feed und führt zum dauerhaften
   **Posteingang**) sowie Ein-/Ausklappen der Seitenleiste (`Cmd/Strg + /`).
2. **Fixierter Kopfbereich:**
   - **Arbeitsbereich-Wechsler:** Zeigt zuerst persönliche, dann gemeinsame
     Arbeitsbereiche alphabetisch, dazu **Neuer Arbeitsbereich**,
     **Arbeitsbereich importieren**, **Mitglieder einladen** und
     **Arbeitsbereich-Einstellungen**.
   - **Neues Dokument**: Öffnet das Erstellmenü für **Seite**, **Textdokument**,
     **Tabellenkalkulation**, **Präsentation**, **Diagramm**, **Edgeless** und
     **Vorlage**.
   - **Start:** Personalisierte Startseite mit zuletzt bearbeiteten Inhalten,
     Aufgaben und Benachrichtigungen.
   - **Alle Inhalte:** Einheitliche Übersicht aller Dokumente mit Umschalter
     für **Liste**, **Raster**, **Masonry** und **Dokumentgraph**.
3. **Ansichten des Arbeitsbereichs:** **Journale**, **Datenbanken**,
   **Aufgaben** und **Diagramme**.
4. **Aufklappbare Bereiche (Einzel-Akkordeon):** Das Öffnen eines Bereichs
   schließt die anderen automatisch, damit die Navigation ruhig bleibt:
   - **Favoriten** _(erscheint, sobald ein Eintrag mit Stern markiert ist)_
   - **Bibliothek** (**Sammlungen**, **Tags**, **Vorlagen** und gespeicherte Filter)
   - **Ordner** _(standardmäßig geöffnet; manuelle Drag-and-Drop-Sortierung bleibt Standard)_
   - **Tag-Explorer** _(erscheint, sobald Tags existieren; verschachtelt Tags mit `/`)_
5. **Fußbereich:** **Papierkorb** (auch als Drag-and-Drop-Ziel nutzbar) und
   dein **Kontomenü** (Kontoeinstellungen, Desktop-App herunterladen,
   Admin-Konsole für Administratoren, Abmelden).

### Rechte Kontextleiste

Über die Bereichssymbole oder **Dokumentaktionen → Werkzeuge** blendest du
kontextbezogene Werkzeuge rechts ein:

- **Dokumente:** **Struktur** (Gliederung), **Links & Verweise**, **Tags**,
  **Lokaler Graph**, **Information**, **Journal** & **Agenda**,
  **Versionsverlauf** (bei Journalen stattdessen **Aktivität**),
  **PDF-Exporte**, **Kommentare**, **KI-Chat** _(nur wenn vom Betreiber aktiviert)_,
  **Analyse** und **Aktive Personen**.
- **Textdokumente (WordCraft Studio):** **Struktur** (Live-Gliederung),
  **Tags**, **Information**, **Formatvorlagen**, **Suchen & Ersetzen**,
  **Kommentare** und **Überprüfung** (Änderungen nachverfolgen).
- **Edgeless & Präsentationen:** **Rahmen** (Folienliste, Reihenfolge,
  Sprechernotizen und Übergänge) ersetzt **Struktur**.
- **Tabellenkalkulationen:** **Tags** und **Information**.
- **Datenbanken:** Gemeinsame Datenbank-Kontextkarte für Eigenschaften, Filter,
  Sortierung, Gruppierung, Ansichten, Felder, Zeilenvorlagen, Automatisierungen
  und Aktivität.

> **Tipp:** Der Pfeil neben einer Bereichsüberschrift klappt den Bereich nur
> ein; das `×` blendet den Bereich aus der rechten Leiste aus, ohne Inhalte zu
> löschen.

## Erste Inhalte anlegen

| Gewünschter Inhalt                          | Schnellster Weg                                                                            |
| ------------------------------------------- | ------------------------------------------------------------------------------------------ |
| Fließtextdokument (**Seite**)               | Klick auf **Neues Dokument** links in der Seitenleiste → **Seite**                         |
| Natives **Textdokument** (`.docx`)          | Klick auf **Neues Dokument** → **Textdokument** _(servergestützte Arbeitsbereiche)_        |
| Freie Arbeitsfläche (**Edgeless**)          | Klick auf **Neues Dokument** → **Edgeless** oder `Alt/Option + S` im Dokument              |
| **Tabellenkalkulation** (Workbook)          | Klick auf **Neues Dokument** → **Tabellenkalkulation** _(servergestützte Arbeitsbereiche)_ |
| **Präsentation**                            | Klick auf **Neues Dokument** → **Präsentation**                                            |
| **Diagramm** (Mermaid Studio oder BPMN 2.0) | **Diagramme** in der Seitenleiste oder **Neues Dokument** → **Diagramm**                   |
| **Datenbank** oder **Projekt**              | **Datenbanken** → **Neue Datenbank** (oder **Neues Projekt**)                              |
| **Aufgabe**                                 | **Aufgaben** → **Neue Aufgabe** oder `/neue aufgabe` direkt auf einer Seite                |

## Schnell suchen und wechseln

- **Schnelle Suche (`Cmd/Strg + K`):** Springe direkt per Titel oder Inhalt zu
  Dokumenten, Ordnern, Tags, Datenbanken oder zuletzt geöffneten Zielen. (Im
  **Obsidian-kompatiblen** Tastaturschema liegt die Schnelle Suche auf
  `Cmd/Strg + O`.)
- **Befehlspalette (`Cmd/Strg + Umschalt + P`):** Führe Navigations-, Layout-,
  Export- und Editor-Aktionen direkt über die Tastatur aus (Präfix `>` in der
  Schnellen Suche; `Cmd/Strg + P` im Obsidian-kompatiblen Schema).
- **Volltext-Suchergebnisse (`Cmd/Strg + Umschalt + F`):** Öffnet die
  ausführliche Suchansicht mit Filtern für den gesamten Arbeitsbereich.
- **Favoriten:** Der Stern in der Dokument-Kopfzeile heftet wichtige Seiten
  unter **Favoriten** in der linken Seitenleiste an.

## Erscheinungsbild und Sprache anpassen

Öffne dein Profilbild unten links → **Kontoeinstellungen**:

- **Erscheinungsbild → Farbmodus:** Wähle **System**, **Hell** oder **Dunkel**.
  Deine Auswahl wird auf dem Server gespeichert und automatisch zwischen
  Browser-Web und Admin-Oberfläche synchronisiert.
- **Erscheinungsbild → Persönliches Theme:** In deinem kanonischen
  **Persönlichen Arbeitsbereich** übernimmst du entweder das Server-Theme oder
  wählst eines der 16 integrierten Städte-Themes (gemeinsame Arbeitsbereiche
  nutzen das vom Administrator zugewiesene Theme).
- **Sprache & Region:** Schalte die Oberfläche zwischen **Deutsch**,
  **English**, **Français** und **Español** um und lege Zeitzone, Datumsformat
  und 12-/24-Stunden-Anzeige fest.
- **Tastaturkürzel:** Wechsle zwischen **Myoxus-Standard** und
  **Obsidian-kompatibel** oder passe einzelne Tastenkombinationen an.

## Weiterführende Anleitungen

- Nächster Schritt: [Schreiben, Lesen & Organisieren](./writing-and-organizing.md)
- Strukturierte Daten & Projekte: [Datenbanken, Projekte & Aufgaben](./databases-and-tasks.md)
- Vorhandenes Wissen übernehmen: [Umstieg & Import](./migrating-and-importing.md)
- Sicherheit & Integrationen: [Konto, Sicherheit & Integrationen](./account-and-integrations.md)
