<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Privacidad y control de datos (Español)

[Documentación](../../README.md) / [Guías de usuario](../README.md) / [Resumen de privacidad](./README.md)

**Idiomas:** [English](./en.md) · [Deutsch](./de.md) · [Français](./fr.md) · **Español** · [Italiano](./it.md)

> [!IMPORTANT]
> **Ningún tratamiento de datos por parte del proyecto Myoxus.**
> Ni el proyecto de código abierto **Myoxus** ni los autores y editores de los
> plugins oficiales para **Google Antigravity** y **OpenAI Codex** operan un
> servidor central, un intermediario (relay), un directorio de usuarios, un
> servicio de telemetría ni un gestor de tokens. **En ningún momento recopilamos,
> recibimos, almacenamos ni tratamos datos personales, credenciales, espacios de
> trabajo ni documentos** de su instalación de Myoxus ni del uso de los plugins.
> Cada instancia de Myoxus funciona de forma independiente bajo la gestión de su
> propio operador, quien es el único responsable del tratamiento conforme al
> RGPD (art. 4, apdo. 7).

## 1. Alcance de este aviso

Este aviso explica con claridad cómo tratan los datos Myoxus y sus plugins
oficiales y quién es responsable conforme al Reglamento General de Protección de
Datos (Reglamento (UE) 2016/679 – RGPD) para:

- el software **Myoxus** autoalojado (servidor Rust, cliente Web, Admin y
  aplicaciones de escritorio, bajo licencia `AGPL-3.0-or-later`), y
- los **plugins oficiales de agentes de Myoxus** para **Google Antigravity** y
  **OpenAI Codex** (conexión mediante Model Context Protocol / Streamable HTTP
  con OAuth 2.0).

Dado que Myoxus es software autoalojado y no un servicio central en la nube,
este aviso **no sustituye** la política de privacidad obligatoria (arts. 13 y
14 del RGPD) que debe facilitar el operador de su instancia concreta de Myoxus.

## 2. Funciones y responsabilidades conforme al RGPD

| Parte                                         | Función conforme al RGPD                                      | Datos tratados                                                                                                                                                                  |
| --------------------------------------------- | ------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Proyecto Myoxus y editores de los plugins** | **Ni responsable ni encargado del tratamiento**               | **Ninguno.** Sin servidores centrales, sin telemetría enviada al proyecto, sin intermediarios de credenciales y sin acceso a ninguna instalación autoalojada.                   |
| **Operador de su instancia de Myoxus**        | **Único responsable del tratamiento** (art. 4, apdo. 7, RGPD) | Cuentas de usuario, sesiones, espacios de trabajo, documentos, archivos adjuntos, permisos OAuth, registros del servidor, telemetría local (solo en su base de datos) y copias. |
| **Su proveedor de modelo / cliente de IA**    | **Tercero independiente** (su propia política de privacidad)  | Consultas y cualquier contenido o metadato de documentos que usted recupere activamente en una sesión de IA mediante Antigravity, Codex u otro cliente MCP.                     |

### Por qué Myoxus no es ni responsable ni encargado del tratamiento

Conforme al art. 4, apdo. 7 y al art. 28 del RGPD, el responsable del
tratamiento determina los fines y medios del tratamiento y el encargado trata
datos personales por cuenta de aquel. El proyecto Myoxus únicamente publica
código fuente, imágenes de contenedores, binarios de cliente y paquetes de
plugins que se ejecutan exclusivamente en la infraestructura del operador y en
su propio dispositivo. Ningún tráfico operativo se dirige al proyecto Myoxus, y
el proyecto Myoxus no realiza elaboración de perfiles ni decisiones individuales
automatizadas (art. 22, RGPD).

## 3. Tratamiento de datos en los plugins oficiales (Antigravity y Codex)

Al instalar y utilizar el plugin oficial de Myoxus en **Google Antigravity** o
**OpenAI Codex**, su cliente se conecta directamente con su servidor:

- **Transporte HTTPS directo:** Su cliente de IA local se conecta directamente a
  su servidor Myoxus configurado (`https://<su-host>/mcp`) con verificación
  estricta de certificados TLS. No interviene ningún proxy, pasarela ni
  directorio gestionado por Myoxus.
- **Sin servidor local oculto:** Ninguno de los plugins incluye un servidor
  local en segundo plano ni scripts externos de recopilación de datos.
- **Autenticación OAuth 2.0 local en su instancia:** El inicio de sesión y el
  consentimiento tienen lugar exclusivamente en las páginas servidas por su
  propia instancia de Myoxus mediante OAuth 2.0 con PKCE `S256`, vinculación
  `resource` (RFC 8707) y Client ID Metadata Documents (CIMD). Los plugins nunca
  solicitan contraseñas, cookies de sesión ni claves API en el chat.
- **Minimización de datos y mínimo privilegio (art. 5, apdo. 1, letra c y art. 25, RGPD):**
  - Por defecto, el acceso OAuth es exclusivamente de **solo lectura**
    (`read:workspaces`, `read:docs`).
  - Crear o editar documentos (`write:docs`) requiere su consentimiento expreso
    y separado.
  - Los permisos administrativos (gestión de usuarios u organización) quedan
    excluidos de MCP OAuth.
  - Cada llamada a una herramienta MCP aplica en el servidor sus permisos
    vigentes sobre el espacio de trabajo y el documento.
- **Dónde se almacenan las credenciales:**
  - **En su dispositivo:** Su cliente anfitrión (Antigravity o Codex) guarda los
    tokens OAuth de acceso y actualización localmente en su propio almacén de
    credenciales.
  - **En su instancia de Myoxus:** Solo su instancia almacena códigos de
    autorización de un solo uso con hash (validez de 5 minutos), tokens de
    acceso con hash de corta duración (1 hora), metadatos de la concesión
    (nombre verificado del cliente, scopes concedidos y caducidad absoluta de 30
    días) y tokens de actualización rotativos con hash vinculados a su cuenta
    (`api_keys`). Nunca se almacenan secretos en texto plano ni se escriben en
    los registros de la aplicación.
- **Transferencia a su proveedor de modelo de IA y transferencias internacionales (arts. 44 a 49, RGPD):**
  El transporte directo entre su cliente y su servidor Myoxus garantiza que el
  proyecto Myoxus nunca accede a su contenido ni inicia transferencias
  internacionales a terceros países. Sin embargo, los títulos, extractos,
  metadatos o contenidos de documentos que su cliente de IA lea durante una
  conversación son transmitidos por dicho cliente al proveedor de modelo de IA
  que usted haya seleccionado (por ejemplo, Google u OpenAI) bajo su política de
  privacidad, contratos de tratamiento y garantías de transferencia
  internacional. Compruebe que su organización aprueba dicho proveedor antes de
  conectar espacios de trabajo sensibles.

## 4. Revocación inmediata y control del usuario (art. 7, apdo. 3, RGPD)

Usted mantiene en todo momento el control sobre cada cliente de IA conectado:

1. **Desconexión en el servidor (efecto inmediato):** Abra
   `https://<su-host>/api/auth/mcp/oauth/connections` en su instancia de Myoxus
   y pulse **Desconectar** (en inglés **Disconnect**) junto al cliente. Los
   tokens de acceso y actualización quedan invalidados al instante (esta página
   sigue disponible incluso si el Admin desactiva posteriormente
   `mcp.oauth.enabled`).
2. **Cierre de sesión en el cliente:** Utilice **Sign out** en Antigravity o
   `codex mcp logout myoxus` / `codex mcp remove myoxus` en Codex para eliminar
   los tokens almacenados localmente.
3. **Desactivación global por el Admin:** El operador de su instancia puede
   desactivar `mcp.oauth.enabled` o `mcp.enabled` en caliente desde el panel
   Admin (**AI → MCP**) sin reiniciar el servidor, bloqueando de inmediato todas
   las llamadas MCP OAuth.

## 5. Sus derechos conforme al RGPD

De acuerdo con el RGPD (Reglamento (UE) 2016/679), las personas interesadas
disponen, con carácter general, de los siguientes derechos sobre sus datos
personales:

- **Derecho de acceso** (art. 15, RGPD)
- **Derecho de rectificación** (art. 16, RGPD)
- **Derecho de supresión** (art. 17, RGPD)
- **Derecho a la limitación del tratamiento** (art. 18, RGPD)
- **Derecho a la portabilidad de los datos** (art. 20, RGPD)
- **Derecho de oposición** (art. 21, RGPD)
- **Derecho a retirar el consentimiento en cualquier momento**, sin que ello
  afecte a la licitud del tratamiento previo (art. 7, apdo. 3, RGPD)
- **Derecho a presentar una reclamación ante una autoridad de control**
  (art. 77, RGPD)

**A quién dirigirse:** Puesto que el proyecto Myoxus no conserva datos de
usuarios ni tiene acceso técnico a ninguna instalación autoalojada, dirija todas
sus solicitudes de ejercicio de derechos (acceso, exportación, rectificación,
supresión, oposición o consultas sobre bases jurídicas y plazos de conservación)
**directamente al operador de su instancia de Myoxus**. Para los tratamientos
realizados en su servicio de chat de IA, póngase en contacto con su proveedor de
cliente o modelo de IA.

## 6. Consulta de documentación pública y versiones en GitHub

Al consultar esta documentación, revisar el código fuente o descargar versiones
alojadas en GitHub (`https://github.com/superions/myoxus`), GitHub trata los
metadatos habituales de acceso web (como la dirección IP y los encabezados HTTP)
como servicio independiente conforme a su propia declaración de privacidad. No
interviene ningún servidor operado por Myoxus.

## 7. Documentación técnica para operadores de instancias

Si usted opera un servidor Myoxus y necesita atender solicitudes del RGPD,
configurar la exclusión de telemetría, gestionar la retención o revisar el mapa
completo de datos del servidor, consulte la
[guía técnica de operaciones de privacidad (en inglés)](../../ops/security/privacy.md).

---

_Nota: Este documento explica el flujo de datos y las responsabilidades conforme
al RGPD del software Myoxus y sus plugins oficiales. No constituye asesoramiento
jurídico individual ni sustituye la política de privacidad específica que cada
operador debe facilitar en virtud de los arts. 13 y 14 del RGPD._
