<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Confidentialité et maîtrise des données (Français)

[Documentation](../../README.md) / [Guides utilisateur](../README.md) / [Aperçu confidentialité](./README.md)

**Langues :** [English](./en.md) · [Deutsch](./de.md) · **Français** · [Español](./es.md) · [Italiano](./it.md)

> [!IMPORTANT]
> **Aucun traitement de données par le projet Myoxus.**
> Ni le projet open source **Myoxus**, ni les auteurs et éditeurs des plugins
> officiels pour **Google Antigravity** et **OpenAI Codex** n'exploitent de
> serveur central, de relais, d'annuaire d'utilisateurs, de service de
> télémétrie ou de courtier de jetons. **Nous ne collectons, ne recevons, ne
> stockons et ne traitons à aucun moment vos données personnelles, identifiants,
> espaces de travail ou documents**, ni via le logiciel Myoxus, ni lors de
> l'utilisation de nos plugins. Chaque instance Myoxus est exploitée de manière
> indépendante par son propre administrateur, qui est l'unique responsable du
> traitement au sens du RGPD (art. 4, point 7).

## 1. Champ d'application de la présente notice

Cette notice explique clairement comment Myoxus et ses plugins officiels
traitent les données et qui est responsable au titre du Règlement général sur la
protection des données (Règlement (UE) 2016/679 – RGPD) pour :

- le logiciel **Myoxus** auto-hébergé (serveur Rust, interface Web, Admin et
  clients de bureau, sous licence `AGPL-3.0-or-later`), et
- les **plugins d'agents officiels Myoxus** pour **Google Antigravity** et
  **OpenAI Codex** (connexion via Model Context Protocol / Streamable HTTP avec
  OAuth 2.0).

Myoxus étant un logiciel auto-hébergé et non une plateforme cloud centralisée,
cette notice **ne remplace pas** la politique de confidentialité obligatoire
(art. 13 et 14 du RGPD) fournie par l'exploitant de votre instance Myoxus.

## 2. Rôles et responsabilités au titre du RGPD

| Acteur                                      | Rôle au titre du RGPD                                        | Données traitées                                                                                                                                                                   |
| ------------------------------------------- | ------------------------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Projet Myoxus & éditeurs des plugins**    | **Ni responsable du traitement, ni sous-traitant**           | **Aucune.** Aucun serveur central, aucune télémétrie envoyée au projet, aucun relais d'identifiants, aucun accès aux instances auto-hébergées.                                     |
| **Exploitant de votre instance Myoxus**     | **Unique responsable du traitement** (art. 4, point 7, RGPD) | Comptes utilisateurs, sessions, espaces de travail, documents, pièces jointes, autorisations OAuth, journaux serveur, télémétrie locale (base propre à l'instance) et sauvegardes. |
| **Votre fournisseur de modèle / client IA** | **Tiers indépendant** (politique de confidentialité propre)  | Requêtes ainsi que contenus ou métadonnées de documents que vous récupérez activement dans une session IA via Antigravity, Codex ou un autre client MCP.                           |

### Pourquoi Myoxus n'est ni responsable du traitement ni sous-traitant

Au sens de l'art. 4, point 7 et de l'art. 28 du RGPD, le responsable du
traitement détermine les finalités et les moyens du traitement, tandis que le
sous-traitant traite des données pour le compte de ce responsable. Le projet
Myoxus publie uniquement du code source, des images de conteneurs, des binaires
clients et des paquets de plugins exécutés exclusivement sur l'infrastructure de
l'exploitant et sur votre propre appareil. Aucun trafic opérationnel ne transite
par le projet Myoxus, et le projet Myoxus n'effectue aucun profilage ni aucune
décision individuelle automatisée (art. 22, RGPD).

## 3. Fonctionnement des plugins officiels (Antigravity & Codex)

Lorsque vous installez et utilisez le plugin officiel Myoxus dans **Google
Antigravity** ou **OpenAI Codex**, votre client communique directement avec
votre serveur :

- **Transport HTTPS direct :** Votre client IA local se connecte directement à
  votre serveur Myoxus (`https://<votre-hote>/mcp`) avec vérification stricte
  des certificats TLS. Aucun proxy, aucune passerelle et aucun annuaire géré par
  Myoxus ne s'interpose.
- **Aucun serveur local caché :** Aucun des deux plugins n'installe de serveur
  local en arrière-plan ni de script de collecte de données.
- **Authentification OAuth 2.0 propre à l'instance :** La connexion et le
  consentement s'effectuent exclusivement sur les pages servies par votre
  instance Myoxus via OAuth 2.0 avec PKCE `S256`, liaison `resource` (RFC 8707)
  et Client ID Metadata Documents (CIMD). Les plugins ne demandent jamais de mot
  de passe, de cookie de session ou de clé API dans le chat.
- **Minimisation des données et moindre privilège (art. 5, par. 1, point c et art. 25, RGPD) :**
  - Par défaut, l'accès OAuth est strictement en **lecture seule**
    (`read:workspaces`, `read:docs`).
  - La création ou la modification de documents (`write:docs`) exige votre
    consentement explicite et distinct.
  - Les privilèges d'administration (gestion des utilisateurs ou de
    l'organisation) sont exclus de MCP OAuth.
  - Chaque appel d'outil MCP applique côté serveur vos droits d'accès actuels
    sur l'espace de travail et le document.
- **Lieu de stockage des jetons :**
  - **Sur votre appareil :** Votre client hôte (Antigravity ou Codex) stocke les
    jetons d'accès et de rafraîchissement OAuth localement dans son propre
    gestionnaire d'identifiants.
  - **Sur votre instance Myoxus :** Seule votre instance stocke des codes
    d'autorisation à usage unique hachés (durée de vie de 5 minutes), des jetons
    d'accès hachés de courte durée (1 heure), les métadonnées d'autorisation
    (nom vérifié du client, scopes accordés, expiration absolue à 30 jours) et
    des jetons de rafraîchissement rotatifs hachés liés à votre compte
    (`api_keys`). Aucun secret en clair n'est enregistré ni écrit dans les
    journaux.
- **Transmission à votre fournisseur de modèle IA et transferts internationaux (art. 44 à 49, RGPD) :**
  Le transport direct entre votre client et votre serveur Myoxus garantit que le
  projet Myoxus ne voit jamais vos contenus et n'initie aucun transfert vers un
  pays tiers. Toutefois, les titres, extraits, métadonnées ou contenus de
  documents que votre client IA consulte au cours d'une conversation sont
  transmis par ce client au fournisseur de modèle IA que vous avez choisi (par
  exemple Google ou OpenAI) selon ses propres conditions, sa politique de
  confidentialité et ses garanties de transfert international. Vérifiez que
  votre organisation autorise ce fournisseur avant de connecter des espaces de
  travail sensibles.

## 4. Révocation immédiate et maîtrise de vos accès (art. 7, par. 3, RGPD)

Vous gardez à tout moment le contrôle total de chaque client IA connecté :

1. **Déconnexion côté serveur (effet immédiat) :** Ouvrez
   `https://<votre-hote>/api/auth/mcp/oauth/connections` sur votre instance
   Myoxus et cliquez sur **Déconnecter** (en anglais **Disconnect**) en face du
   client. Les jetons d'accès et de rafraîchissement sont immédiatement révoqués
   (cette page reste accessible même si votre Admin désactive ultérieurement
   `mcp.oauth.enabled`).
2. **Déconnexion côté client :** Utilisez **Sign out** dans Antigravity ou
   `codex mcp logout myoxus` / `codex mcp remove myoxus` dans Codex pour effacer
   les jetons locaux en cache.
3. **Coupure globale par l'Admin :** L'exploitant de votre instance peut
   désactiver `mcp.oauth.enabled` ou `mcp.enabled` à chaud dans l'interface
   Admin (**AI → MCP**) sans redémarrer le serveur, bloquant immédiatement tous
   les appels MCP OAuth.

## 5. Vos droits au titre du RGPD

Conformément au RGPD (Règlement (UE) 2016/679), vous disposez en principe des
droits suivants concernant vos données personnelles :

- **Droit d'accès** (art. 15, RGPD)
- **Droit de rectification** (art. 16, RGPD)
- **Droit à l'effacement** (art. 17, RGPD)
- **Droit à la limitation du traitement** (art. 18, RGPD)
- **Droit à la portabilité des données** (art. 20, RGPD)
- **Droit d'opposition** (art. 21, RGPD)
- **Droit de retirer votre consentement à tout moment**, sans porter atteinte à
  la licéité du traitement antérieur (art. 7, par. 3, RGPD)
- **Droit d'introduire une réclamation auprès d'une autorité de contrôle**
  (art. 77, RGPD)

**Qui contacter :** Le projet Myoxus ne détenant aucune donnée utilisateur et ne
disposant d'aucun accès technique aux installations auto-hébergées, veuillez
adresser toutes vos demandes d'exercice de droits (accès, export, rectification,
effacement, opposition ou informations sur la base légale et la conservation)
**directement à l'exploitant de votre instance Myoxus**. Pour les traitements
effectués dans votre service de chat IA, veuillez contacter votre fournisseur de
client ou de modèle IA.

## 6. Consultation de la documentation publique et des versions sur GitHub

Lorsque vous consultez cette documentation, parcourez le code source ou
téléchargez une version sur GitHub (`https://github.com/superions/myoxus`),
GitHub traite les métadonnées standards d'accès Web (adresse IP, en-têtes HTTP)
en tant que prestataire indépendant selon sa propre déclaration de
confidentialité. Aucun serveur exploité par Myoxus n'intervient.

## 7. Documentation technique pour les exploitants d'instances

Si vous exploitez une instance Myoxus et devez traiter des demandes RGPD, gérer
l'opt-out de télémétrie, définir les durées de conservation ou consulter la
cartographie complète des données serveur, reportez-vous au
[guide d'opérations de confidentialité (en anglais)](../../ops/security/privacy.md).

---

_Remarque : Le présent document explique les flux de données et les
responsabilités au titre du RGPD pour le logiciel Myoxus et ses plugins
officiels. Il ne constitue pas un conseil juridique individuel et ne remplace
pas la notice d'information spécifique que chaque exploitant doit fournir au
titre des art. 13 et 14 du RGPD._
