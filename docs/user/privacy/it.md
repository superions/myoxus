<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Privacy e controllo dei dati (Italiano)

[Documentazione](../../README.md) / [Guide utente](../README.md) / [Panoramica privacy](./README.md)

**Lingue:** [English](./en.md) · [Deutsch](./de.md) · [Français](./fr.md) · [Español](./es.md) · **Italiano**

> [!IMPORTANT]
> **Nessun trattamento di dati da parte del progetto Myoxus.**
> Né il progetto open source **Myoxus** né gli autori e distributori dei plugin
> ufficiali per **Google Antigravity** e **OpenAI Codex** gestiscono un server
> centrale, un relay, una directory di utenti, un backend di telemetria o un
> broker di token. **Non raccogliamo, riceviamo, memorizziamo né trattiamo mai
> dati personali, credenziali, workspace o documenti** provenienti dalla Sua
> installazione Myoxus o dall'utilizzo dei plugin. Ogni istanza Myoxus è gestita
> in modo indipendente dal proprio gestore, che è l'unico Titolare del
> trattamento ai sensi del GDPR (art. 4, n. 7).

## 1. Ambito della presente informativa

La presente informativa spiega in modo chiaro come Myoxus e i suoi plugin
ufficiali gestiscono i dati e chi è responsabile ai sensi del Regolamento
generale sulla protezione dei dati (Regolamento (UE) 2016/679 – GDPR) per:

- il software **Myoxus** self-hosted (server Rust, client Web, Admin e client
  desktop, distribuito con licenza `AGPL-3.0-or-later`), e
- i **plugin ufficiali per agenti Myoxus** destinati a **Google Antigravity** e
  **OpenAI Codex** (connessione tramite Model Context Protocol / Streamable HTTP
  con OAuth 2.0).

Poiché Myoxus è un software self-hosted e non un servizio cloud centralizzato,
la presente informativa **non sostituisce** l'informativa obbligatoria ai sensi
degli artt. 13 e 14 del GDPR fornita dal gestore della Sua specifica istanza
Myoxus.

## 2. Ruoli e responsabilità ai sensi del GDPR

| Soggetto                                    | Ruolo ai sensi del GDPR                                 | Dati trattati                                                                                                                                                                                |
| ------------------------------------------- | ------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Progetto Myoxus & autori dei plugin**     | **Né Titolare né Responsabile del trattamento**         | **Nessuno.** Nessun server centrale, nessuna telemetria inviata al progetto, nessun relay di credenziali, nessun accesso alle installazioni self-hosted.                                     |
| **Gestore della Sua istanza Myoxus**        | **Unico Titolare del trattamento** (art. 4, n. 7, GDPR) | Account utente, sessioni di accesso, workspace, documenti, allegati, autorizzazioni OAuth, log del server, eventuale telemetria locale (conservata solo sul database dell'istanza) e backup. |
| **Il Suo fornitore di modello / client IA** | **Terzo indipendente** (propria informativa privacy)    | Prompt e qualsiasi contenuto o metadato di documenti che Lei recupera attivamente in una sessione IA tramite Antigravity, Codex o un altro client MCP.                                       |

### Perché Myoxus non è né Titolare né Responsabile del trattamento

Ai sensi dell'art. 4, n. 7 e dell'art. 28 del GDPR, il Titolare del trattamento
determina le finalità e i mezzi del trattamento, mentre il Responsabile tratta i
dati personali per conto del Titolare. Il progetto Myoxus distribuisce
esclusivamente codice sorgente, immagini container, client e pacchetti plugin
che vengono eseguiti unicamente sull'infrastruttura controllata dal gestore
dell'istanza e sul Suo dispositivo. Nessun traffico operativo viene instradato
verso il progetto Myoxus, e il progetto Myoxus non svolge alcuna profilazione né
alcun processo decisionale automatizzato (art. 22, GDPR).

## 3. Gestione dei dati nei plugin ufficiali (Antigravity e Codex)

Quando installa e utilizza il plugin ufficiale Myoxus in **Google Antigravity**
o **OpenAI Codex**, il Suo client si collega direttamente al Suo server:

- **Trasporto HTTPS diretto:** Il Suo client IA locale si collega direttamente
  al server Myoxus configurato (`https://<suo-host>/mcp`) con verifica rigorosa
  dei certificati TLS. Non è interposto alcun proxy, gateway o elenco centrale
  gestito da Myoxus.
- **Nessun server locale nascosto:** Nessuno dei due plugin installa un server
  locale in background o script esterni di raccolta dati.
- **Autenticazione OAuth 2.0 locale sull'istanza:** L'accesso e il consenso
  avvengono esclusivamente sulle pagine servite dalla Sua istanza Myoxus tramite
  OAuth 2.0 con PKCE `S256`, vincolo `resource` (RFC 8707) e Client ID Metadata
  Documents (CIMD). I plugin non richiedono mai password, cookie di sessione o
  chiavi API nella chat.
- **Minimizzazione dei dati e privilegio minimo (art. 5, par. 1, lett. c e art. 25, GDPR):**
  - Per impostazione predefinita, l'accesso OAuth è di **sola lettura**
    (`read:workspaces`, `read:docs`).
  - La creazione o la modifica di documenti (`write:docs`) richiede un Suo
    consenso esplicito e separato.
  - I privilegi amministrativi (gestione utenti o organizzazione) sono esclusi
    da MCP OAuth.
  - Ogni chiamata a uno strumento MCP applica lato server i Suoi permessi
    attuali sul workspace e sul documento.
- **Dove vengono conservate le credenziali:**
  - **Sul Suo dispositivo:** Il client host (Antigravity o Codex) conserva
    localmente i token OAuth di accesso e aggiornamento nel proprio archivio
    credenziali.
  - **Sulla Sua istanza Myoxus:** Solo la Sua istanza conserva codici di
    autorizzazione monouso sottoposti a hash (validità di 5 minuti), token di
    accesso sottoposti a hash di breve durata (1 ora), metadati
    dell'autorizzazione (etichetta verificata del client, scope concessi e
    scadenza assoluta di 30 giorni) e token di aggiornamento rotativi con hash
    collegati al Suo account (`api_keys`). Nessun segreto in chiaro viene mai
    memorizzato o registrato nei log applicativi.
- **Trasferimento al Suo fornitore di modelli IA e trasferimenti internazionali (artt. 44–49, GDPR):**
  Il trasporto diretto tra il Suo client e il Suo server Myoxus garantisce che
  il progetto Myoxus non veda mai i Suoi contenuti e non avvii alcun
  trasferimento verso paesi terzi. Tuttavia, titoli, estratti, metadati o testi
  integrali di documenti letti dal Suo client IA durante una conversazione
  vengono trasmessi da tale client al fornitore di modelli IA da Lei scelto (ad
  esempio Google o OpenAI) secondo la relativa informativa privacy, gli accordi
  sul trattamento dei dati e le garanzie per i trasferimenti internazionali.
  Verifichi che la Sua organizzazione autorizzi il fornitore scelto prima di
  collegare workspace sensibili.

## 4. Revoca immediata e controllo dell'utente (art. 7, par. 3, GDPR)

Lei mantiene in ogni momento il pieno controllo su ciascun client IA collegato:

1. **Disconnessione lato server (effetto immediato):** Apra
   `https://<suo-host>/api/auth/mcp/oauth/connections` sulla Sua istanza Myoxus
   e faccia clic su **Disconnect** (l'interfaccia server di revoca è
   attualmente disponibile in inglese, tedesco, francese e spagnolo). I token di
   accesso e di aggiornamento vengono invalidati immediatamente (questa pagina
   rimane raggiungibile anche se l'Admin disattiva successivamente
   `mcp.oauth.enabled`).
2. **Disconnessione lato client:** Utilizzi **Sign out** in Antigravity oppure
   `codex mcp logout myoxus` / `codex mcp remove myoxus` in Codex per rimuovere
   i token salvati localmente.
3. **Disattivazione globale da parte dell'Admin:** Il gestore della Sua istanza
   può disattivare `mcp.oauth.enabled` o `mcp.enabled` in tempo reale nel
   pannello Admin (**AI → MCP**) senza riavviare il server, bloccando subito
   tutte le chiamate MCP OAuth.

## 5. I Suoi diritti ai sensi del GDPR

Ai sensi del GDPR (Regolamento (UE) 2016/679), agli interessati sono riconosciuti
in linea generale i seguenti diritti in relazione ai propri dati personali:

- **Diritto di accesso** (art. 15, GDPR)
- **Diritto di rettifica** (art. 16, GDPR)
- **Diritto alla cancellazione** (art. 17, GDPR)
- **Diritto di limitazione di trattamento** (art. 18, GDPR)
- **Diritto alla portabilità dei dati** (art. 20, GDPR)
- **Diritto di opposizione** (art. 21, GDPR)
- **Diritto di revocare il consenso in qualsiasi momento**, senza pregiudicare
  la liceità del trattamento precedente (art. 7, par. 3, GDPR)
- **Diritto di proporre reclamo a un'autorità di controllo** (art. 77, GDPR)

**A chi rivolgersi:** Poiché il progetto Myoxus non detiene alcun dato utente e
non dispone di alcun accesso tecnico alle installazioni self-hosted, indirizzi
tutte le richieste relative ai diritti degli interessati (accesso, esportazione,
rettifica, cancellazione, opposizione o chiarimenti su basi giuridiche e tempi
di conservazione) **direttamente al gestore della Sua istanza Myoxus**. Per i
trattamenti effettuati all'interno del servizio di chat IA, contatti il Suo
fornitore di client o di modelli IA.

## 6. Consultazione di documentazione pubblica e release su GitHub

Quando consulta questa documentazione, esamina il codice sorgente o scarica una
release ospitata su GitHub (`https://github.com/superions/myoxus`), GitHub
tratta i normali metadati di accesso web (come indirizzo IP e intestazioni HTTP)
in qualità di servizio autonomo secondo la propria informativa sulla privacy.
Nessun server gestito da Myoxus è coinvolto.

## 7. Documentazione tecnica per i gestori di istanze

Se gestisce un server Myoxus e deve evadere richieste GDPR, configurare
l'opt-out dalla telemetria, gestire la conservazione o esaminare la mappatura
completa dei dati sul server, consulti la
[guida tecnica alle operazioni di privacy (in inglese)](../../ops/security/privacy.md).

---

_Nota: Il presente documento spiega il flusso dei dati e le responsabilità ai
sensi del GDPR per il software Myoxus e i suoi plugin ufficiali. Non costituisce
consulenza legale individuale e non sostituisce l'informativa privacy specifica
che ciascun gestore è tenuto a fornire ai sensi degli artt. 13 e 14 del GDPR._
