<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

<div align="center">
  <img src="../../../client/branding/artwork/welcome.webp" alt="Bilch, the Myoxus dormouse mascot, smiling with documents and a checkmark" width="260">
  <br>
  <img src="../../../assets/branding/myoxus_text.svg" alt="Myoxus" width="176">

  <h1>Everything under your control. · Alles unter deiner Kontrolle.</h1>

  <p><strong>Zero data collection by Myoxus. Your instance. Your server. Your rules.</strong></p>
  <p><em>Keine Datenerhebung durch Myoxus. Deine Instanz. Dein Server. Deine Regeln.</em></p>

  <p>
    <strong><a href="./en.md">English</a></strong> ·
    <strong><a href="./de.md">Deutsch</a></strong> ·
    <strong><a href="./fr.md">Français</a></strong> ·
    <strong><a href="./es.md">Español</a></strong> ·
    <strong><a href="./it.md">Italiano</a></strong>
  </p>
</div>

[Documentation](../../README.md) / [User guides](../README.md)

> [!IMPORTANT]
> **Myoxus does not collect, store, receive, or process any personal data or
> document content — ever.**
> Neither the Myoxus open-source project nor the authors of the official
> **Google Antigravity** and **OpenAI Codex** plugins operate a central server,
> relay, telemetry collector, or token broker. Every Myoxus installation runs
> exclusively on infrastructure chosen by its operator, who is the sole data
> controller under the GDPR (Art. 4(7)).

## Choose your language · Sprache wählen

Read the full privacy notice for Myoxus and its official AI plugins in your
language:

| Language     | Privacy notice                                                | Summary                                                                                          |
| ------------ | ------------------------------------------------------------- | ------------------------------------------------------------------------------------------------ |
| **English**  | [Privacy & data control (English)](./en.md)                   | Zero data processing by Myoxus; your instance operator is the sole controller.                   |
| **Deutsch**  | [Datenschutz & Datenkontrolle (Deutsch)](./de.md)             | Keine Datenverarbeitung durch Myoxus; allein der Betreiber Ihrer Instanz ist Verantwortlicher.   |
| **Français** | [Confidentialité et maîtrise des données (Français)](./fr.md) | Aucun traitement par Myoxus ; l'exploitant de votre instance est seul responsable du traitement. |
| **Español**  | [Privacidad y control de datos (Español)](./es.md)            | Ningún tratamiento por parte de Myoxus; el operador de su instancia es el único responsable.     |
| **Italiano** | [Privacy e controllo dei dati (Italiano)](./it.md)            | Nessun trattamento da parte di Myoxus; il gestore della Sua istanza è l'unico titolare.          |

## Who processes what?

| Actor                                    | Receives your data? | Role under the GDPR                                                                                                          |
| ---------------------------------------- | ------------------- | ---------------------------------------------------------------------------------------------------------------------------- |
| **Myoxus project & plugin publishers**   | **No (0 bytes)**    | Software and plugin authors only — **neither** controller **nor** processor for your instance or plugin sessions.            |
| **Operator of your Myoxus instance**     | **Yes**             | **Sole Data Controller (Art. 4(7) GDPR)** for accounts, workspaces, documents, OAuth grants, server logs, and backups.       |
| **Your chosen AI provider** _(optional)_ | **Only if enabled** | Independent controller/processor under **its own terms** for document content you actively retrieve into an AI chat session. |

## Direct connection — no Myoxus server in between

```mermaid
flowchart LR
  subgraph Direct["Direct data path (your infrastructure)"]
    User["Your browser or AI client (Antigravity, Codex, MCP)"]
    Instance["Your self-hosted Myoxus instance (Sole GDPR Data Controller)"]
    User <-->|"Direct HTTPS + OAuth 2.0 (PKCE)"| Instance
  end

  AI["Your chosen AI model provider (Only content you retrieve in chat)"]
  User -.->|"Only when you use an AI chat"| AI

  subgraph Outside["Outside the data path"]
    Project["Myoxus project & plugin authors — 0 bytes received"]
  end
```

- **Read-only by default:** Official Myoxus plugins start with read-only access
  (`read:workspaces`, `read:docs`). Creating or editing documents (`write:docs`)
  always requires your explicit, separate consent.
- **No passwords or API keys in chat:** Sign-in and consent happen directly on
  your own Myoxus server over HTTPS.
- **Instant disconnect:** Revoke any connected AI client immediately at
  `https://<your-host>/api/auth/mcp/oauth/connections` — even if OAuth is later
  disabled by your administrator.

## For instance operators

Running your own Myoxus installation? See the technical
[Privacy operations runbook](../../ops/security/privacy.md) for data-subject
exports, erasure commands, telemetry switches, encryption boundaries, and the
GDPR operator checklist.
