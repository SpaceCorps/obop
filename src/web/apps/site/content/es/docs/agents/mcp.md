---
seoTitle: "CRM de código abierto con servidor MCP y aprobación de facturas"
title: "Conecta tu CRM por MCP"
description: "Conecta Claude Code, Cursor, VS Code, Windsurf, Codex o Gemini CLI a una instancia de obop por URL con el servidor MCP remoto (Streamable HTTP, bearer token), o ejecuta obop mcp sobre stdio. Configuración exacta para cada cliente."
lead: "Cada instancia de obop tiene un servidor MCP en /mcp. Apunta un cliente a la URL con un token de agente y cada comando que el token puede usar se convierte en una herramienta MCP: no hace falta ningún binario local."
---

## ¿Qué pasa si rechazo la contabilización de una factura?

Conecta un cliente MCP con un modelo configurado y un token para leer oportunidades y proponer la contabilización de facturas. Los permisos y la acción determinan si se necesita aprobación. Tu cliente MCP proporciona el modelo. Para el [asistente integrado](/assistant/) en tu servidor, configura por separado la URL y la clave API del proveedor del modelo.

1. Abre el [ejemplo de CRM](/apps/crm/#lead-to-invoice). El agente ve [datos de contacto enmascarados](/docs/agents/masking/) como `CONTACT_NAME_1` y `CONTACT_EMAIL_2`. Busca el borrador de 800 € desde el pedido.
2. Pide al agente que contabilice la factura. `invoice__post` devuelve `approval_required` y un `plan_id`.
3. Con el permiso `invoicing.manager`, rechaza la solicitud en [Aprobaciones](/docs/agents/approvals/). La factura sigue en borrador y sin número. El agente puede consultar el rechazo con `plan__get`.

[Preparar facturas para su aprobación](/docs/agents/workflows/#prepare-invoices-for-approval)

## MCP remoto: conectar por URL

Una instancia ofrece el [Model Context Protocol](https://modelcontextprotocol.io/) mediante **Streamable HTTP** en `https://YOUR-INSTANCE/mcp`. Lo tienen tanto una instancia en un servidor (por ejemplo en Sliplane) como un `obop serve` local; no hay nada que activar.

- **Autenticación:** un inicio de sesión en el navegador (OAuth, [más abajo](#conectar-con-un-inicio-de-sesion-en-el-navegador-oauth); aún no probado con las aplicaciones reales de Claude) para Claude Desktop, claude.ai y Claude Code, o `Authorization: Bearer <token>` en cada petición con un token de agente. En ambos casos el token se comprueba como en REST. Sin token, la respuesta es `401` con `WWW-Authenticate: Bearer resource_metadata="https://YOUR-INSTANCE/.well-known/oauth-protected-resource/mcp"`, y con un token no válido, la misma cabecera con `error="invalid_token"` y una `error_description` añadidos, como pide la especificación de autorización de MCP; ese documento indica el servidor de autorización de la instancia (`/.well-known/oauth-authorization-server`). Un token emitido por el inicio de sesión solo vale para `/mcp`, no para `/api`.
- **Revisiones del protocolo:** `2025-11-25`, `2025-06-18` y `2025-03-26`, negociadas en `initialize`. La revisión más reciente, `2026-07-28`, no tiene estado y funciona de otra manera; obop todavía no la implementa. Un cliente que admite ambas vuelve a `initialize` cuando recibe un `400` simple, que es lo que envía obop ante una cabecera de versión no admitida.
- **Sesiones:** `initialize` devuelve un `Mcp-Session-Id`; envíalo en todas las peticiones posteriores. La sesión conserva la bóveda de enmascaramiento, de modo que un marcador como `NAME_1` significa lo mismo en todas las llamadas de la sesión y puedes enviarlo de vuelta. Una sesión distinta empieza con una bóveda nueva. `DELETE /mcp` termina una sesión; una sesión desconocida o caducada responde `404` y el cliente vuelve a empezar con `initialize`. Una sesión pertenece al token que la abrió y caduca tras dos horas sin ninguna petición.
- **Las respuestas son JSON simple.** No hay un flujo SSE del servidor al cliente (`GET /mcp` responde `405`), y los lotes JSON-RPC solo se aceptan en `2025-03-26`, la única revisión que los tiene.
- **Límites:** cuerpos de petición de hasta 1 MiB (`413`), 600 peticiones por minuto y token (`429` con `Retry-After`, ajustable con `OBOP_MCP_RATE_PER_MINUTE`), 25 sesiones abiertas por token (abrir la 26.ª cierra la que lleva más tiempo sin usarse, que después responde `404`).
- **Cuando la base de datos está ocupada:** si la base de datos rechaza una llamada a `tools/call`, la respuesta es HTTP `503` con `Retry-After` y un error JSON-RPC `-32000` cuyo `data.applied` indica qué ha pasado con la llamada (`none`: no se ha cambiado nada, repítela; `unknown`: después de `storage_unavailable`, lee los datos antes de repetir una escritura; `partial`: se aplicó una parte de la llamada y se rechazó un paso que necesitaba; no la repitas a ciegas, lee los registros que tocó). Nunca es un error de herramienta con HTTP 200, de modo que un cliente que solo reintenta los 503 reintenta lo correcto. El servidor stdio local (`obop mcp`) no tiene estado HTTP: responde al mismo rechazo con un error de herramienta cuyo contenido estructurado lleva `code` (`storage_busy`, `storage_unavailable` o `storage_timeout`), `applied` (`none`, `unknown` o `partial`, con el mismo significado), `hint` y `retry_after` (segundos).
- **Navegadores:** una petición con cabecera `Origin` se rechaza con `403` salvo que el origen sea la URL pública de la propia instancia (`OBOP_PUBLIC_URL`), el mismo origen en un host de loopback, o esté incluido en `OBOP_ALLOWED_ORIGINS` (separado por comas). Esto protege las instancias locales frente al DNS rebinding. Los clientes que no son navegadores no envían `Origin`. Detrás de un proxy, define `OBOP_PUBLIC_URL` (por ejemplo `https://acme.example.com`) para que los documentos de descubrimiento indiquen la dirección pública.

### Conectar con un inicio de sesión en el navegador (OAuth)

Claude Desktop, claude.ai y Claude Code están pensados para conectarse a una instancia sin pegar un token; aún no lo hemos probado con las aplicaciones reales. En la aplicación añade un conector personalizado (custom connector) con la dirección `https://YOUR-INSTANCE/mcp` (Claude Code: `claude mcp add --transport http obop https://YOUR-INSTANCE/mcp`, después escribe `/mcp` y elige autenticarte). La aplicación debería encontrar sola el inicio de sesión y abrir en el navegador una página de **tu instancia**. Allí:

1. inicias sesión con tu cuenta de obop e introduces tu código de verificación en dos pasos si la cuenta lo tiene (una clave de acceso también sirve, como segundo paso o sola si lo permitiste en Seguridad);
2. ves qué aplicación lo solicita y a qué dirección volverá el navegador;
3. marcas los grupos de permisos que cedes, eliges cuánto dura el acceso (1, 7, 30 o 90 días) y pulsas **Permitir**.

Qué significa:

- **La aplicación nunca puede hacer más que tú.** Se te ofrecen los grupos que tienes; la aplicación actúa en tu nombre con los que marques, nunca con más (los [tokens de agente](/docs/agents/tokens/) funcionan igual). Sus acciones se registran como las de tu agente.
- **Las aprobaciones siguen necesitando a una persona.** Un paso que requiere aprobación espera en obop a una persona; la aplicación no puede aprobar sus propias propuestas.
- **Tokens de corta duración.** La aplicación recibe un token de acceso que dura una hora y un token de renovación que se usa una vez y se sustituye cada vez. Si un token de renovación se usa dos veces, se cierra toda la conexión. Un token de acceso de este inicio de sesión vale solo para `/mcp`.
- **Mantienes el control.** En _Personalizar, Seguridad, Aplicaciones conectadas_ aparece cada conexión con sus grupos y su fecha de fin; **Revocar** la termina al instante. Las conexiones, los rechazos, las revocaciones y el uso repetido de un token figuran en el registro de seguridad.
- **No se confía en nada de antemano.** Cualquier aplicación puede registrarse sola, así que la página muestra el nombre que eligió y la dirección de retorno, y dice que obop no puede comprobar quién la gestiona. Las direcciones de retorno deben ser `https` (o `http` en `localhost`, `127.0.0.1` o `[::1]`), los registros están limitados y los que no se usan caducan.

Protocolo, para autores de clientes: metadatos según RFC 9728 y RFC 8414, registro dinámico de clientes (RFC 7591, clientes públicos), código de autorización con PKCE **S256** (obligatorio), el parámetro `resource` (RFC 8707, debe ser la dirección `/mcp` de la instancia), rotación de tokens de renovación con detección de reutilización, revocación (RFC 7009) y el parámetro `iss` en la redirección (RFC 9207). Endpoints: `/oauth/register`, `/oauth/authorize`, `/oauth/token`, `/oauth/revoke`. Una redirección loopback (`http://127.0.0.1:PUERTO/...`) puede usar cualquier puerto (RFC 8252); cualquier otra debe coincidir exactamente. Una instancia detrás de un proxy necesita `OBOP_PUBLIC_URL` para que las direcciones de estos documentos sean las públicas. Lo hemos construido según la especificación y probado con un cliente propio en pruebas automatizadas; **todavía no hemos conectado** las aplicaciones reales de Claude.

### Herramientas

`tools/list` muestra una herramienta por cada comando que el token puede usar, con el nombre `<model>__<command>`: `party__search`, `lead__create`, `invoice__post`. Cada una tiene un `inputSchema` en JSON Schema generado a partir del modelo: los campos de dinero y numéricos son enteros, las fechas son `format: date`, los campos de selección son un `enum` con sus opciones, un campo de referencia es una cadena que nombra su modelo de destino, y los campos obligatorios están en `required`. `list` y `search` aceptan `filter`, `order`, `limit` y `offset`; `get`, `delete` y las acciones aceptan un `id`. Las anotaciones marcan las lecturas (`readOnlyHint`) y la eliminación (`destructiveHint`). Una herramienta adicional de solo lectura, `obop__meta`, devuelve lo mismo que `GET /api/meta`: empieza por ahí. Una herramienta que el token no puede usar no aparece en la lista y responde como una herramienta que no existe.

Los resultados tienen `structuredContent` y el mismo JSON como texto:

```json
{ "status": "ok", "value": [{ "id": "...", "name": "NAME_1" }], "denied": ["party.tax_id"] }
```

- Un paso que necesita a una persona (eliminar cualquier registro, contabilizar una factura) no se ejecuta para un agente. El resultado es un resultado normal con `"status": "approval_required"`, un `plan_id` y una instrucción para consultar a una persona, que lo aprueba en el back office o con `POST /api/approve/<plan_id>`. Consulta [El ciclo de aprobación](/docs/agents/approvals/).
- Una entrada rechazada (un valor incorrecto, un campo que falta) es un error de herramienta: `isError: true` y el mensaje del servidor en `structuredContent.error`.
- `initialize` también devuelve `instructions`, un texto breve que indica al modelo cómo usar la instancia.

`tools/list` se pagina con un `cursor` solo cuando un token ve más de 200 herramientas. La lista no anuncia cambios (`listChanged` es `false`): tras instalar un módulo, inicia una sesión nueva.

### Compruébalo con curl

```bash
export OBOP_URL=https://YOUR-INSTANCE
export OBOP_TOKEN=obop_...
curl -si -X POST "$OBOP_URL/mcp" \
  -H "Authorization: Bearer $OBOP_TOKEN" \
  -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"curl","version":"0"}}}'
```

Copia la cabecera `mcp-session-id` de la respuesta y después envía `{"jsonrpc":"2.0","method":"notifications/initialized"}` (respuesta `202`) y `{"jsonrpc":"2.0","id":2,"method":"tools/list"}`, ambos con `-H "Mcp-Session-Id: <id>"`.

### Configuración de clientes remotos

Sustituye `https://YOUR-INSTANCE/mcp` y guarda el token en una variable de entorno o en un almacén de secretos. Los formatos siguientes se tomaron de la documentación de cada cliente el 2026-10-17. El endpoint remoto está cubierto por nuestras propias pruebas automatizadas (Rust sobre HTTP y Playwright). No iniciamos estos clientes, así que cada fragmento está **documentado, no probado**.

#### Claude Code

```bash
claude mcp add --transport http obop https://YOUR-INSTANCE/mcp \
  --header "Authorization: Bearer $OBOP_TOKEN"
```

Añade `--scope project` para escribir un `.mcp.json` compartido o `--scope user` para usarlo en todos los proyectos. En un archivo compartido, lee el token del entorno para que no se suba al repositorio:

```json
{
  "mcpServers": {
    "obop": {
      "type": "http",
      "url": "https://YOUR-INSTANCE/mcp",
      "headers": { "Authorization": "Bearer ${OBOP_TOKEN}" }
    }
  }
}
```

Si el servidor rechaza la cabecera, Claude Code informa de un fallo de conexión en lugar de iniciar OAuth. Compruébalo con `/mcp`. Sin cabecera, `/mcp` ofrece el inicio de sesión en el navegador descrito arriba.

#### Claude Desktop y claude.ai

Las aplicaciones añaden servidores remotos como _conectores personalizados_ (Settings, Connectors, Add custom connector) y los autentican con OAuth. Introduce `https://YOUR-INSTANCE/mcp` y sigue el inicio de sesión en el navegador descrito [más arriba](#conectar-con-un-inicio-de-sesion-en-el-navegador-oauth); no se pega ningún token. Para claude.ai la instancia debe ser accesible desde internet por `https`, porque las peticiones las hacen los servidores de Anthropic. La configuración stdio [más abajo](#claude-desktop-stdio) funciona en Claude Desktop con un binario local. Un puente como el paquete de la comunidad `mcp-remote` puede añadir una cabecera a un servidor remoto para clientes que solo hablan stdio; no lo hemos probado con obop.

#### Cursor

`.cursor/mcp.json` (proyecto) o `~/.cursor/mcp.json` (todos los proyectos):

```json
{
  "mcpServers": {
    "obop": {
      "url": "https://YOUR-INSTANCE/mcp",
      "headers": { "Authorization": "Bearer ${env:OBOP_TOKEN}" }
    }
  }
}
```

#### VS Code

`.vscode/mcp.json`. La clave de nivel superior es `servers`, y una entrada pide el token para que no se escriba en disco:

```json
{
  "inputs": [
    {
      "type": "promptString",
      "id": "obop-token",
      "description": "obop agent token",
      "password": true
    }
  ],
  "servers": {
    "obop": {
      "type": "http",
      "url": "https://YOUR-INSTANCE/mcp",
      "headers": { "Authorization": "Bearer ${input:obop-token}" }
    }
  }
}
```

La documentación de VS Code no mostraba un ejemplo completo con cabeceras y una entrada, así que este fragmento se ha montado a partir de sus tablas de campos.

#### Windsurf

La documentación de Windsurf ahora está en el sitio de Devin Desktop. Indica `~/.config/devin/mcp_config.json` (macOS y Linux) y `%APPDATA%\devin\mcp_config.json` (Windows); las instalaciones antiguas de Windsurf usaban `~/.codeium/windsurf/mcp_config.json`. Comprueba cuál lee tu versión. Los servidores remotos usan `serverUrl` (o `url`) y `headers`, y `${env:NAME}` se expande:

```json
{
  "mcpServers": {
    "obop": {
      "serverUrl": "https://YOUR-INSTANCE/mcp",
      "headers": { "Authorization": "Bearer ${env:OBOP_TOKEN}" }
    }
  }
}
```

#### Codex CLI

En `~/.codex/config.toml`. `bearer_token_env_var` nombra la variable de entorno que contiene el token; Codex lo envía como bearer token en `Authorization`:

```toml
[mcp_servers.obop]
url = "https://YOUR-INSTANCE/mcp"
bearer_token_env_var = "OBOP_TOKEN"
```

`codex mcp add` documenta `--url` solo con opciones de OAuth, así que usa el archivo para un bearer token.

#### Gemini CLI

La documentación que leímos indica que Gemini CLI fue sustituido por Antigravity CLI el 2026-06-18; consulta la página de la herramienta que uses. El formato de Gemini CLI es `httpUrl` para Streamable HTTP (`url` es para el transporte SSE anterior), en `~/.gemini/settings.json`:

```json
{
  "mcpServers": {
    "obop": {
      "httpUrl": "https://YOUR-INSTANCE/mcp",
      "headers": { "Authorization": "Bearer your-agent-token" }
    }
  }
}
```

o `gemini mcp add --transport http --header "Authorization: Bearer $OBOP_TOKEN" obop https://YOUR-INSTANCE/mcp`. No pudimos confirmar que este archivo expanda variables de entorno en `headers`, por lo que aquí el token está escrito en claro.

### Descubrimiento

Una instancia publica lo siguiente sin necesidad de token, salvo `/api/meta`:

| URL                                       | Qué                                                                                                                                                                                                                                                                   |
| ----------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `/.well-known/oauth-protected-resource`   | Metadatos del recurso protegido OAuth (RFC 9728) para `/mcp`, que nombran el servidor de autorización. También en `/.well-known/oauth-protected-resource/mcp`, al que apunta la respuesta `401`.                                                                      |
| `/.well-known/oauth-authorization-server` | Metadatos del servidor de autorización OAuth (RFC 8414): los endpoints, solo PKCE `S256`, solo clientes públicos.                                                                                                                                                     |
| `/.well-known/mcp/server-card.json`       | Tarjeta del servidor MCP: nombre, versión, el endpoint `streamable-http`, versiones del protocolo, la cabecera `Authorization`. También en `/mcp/server-card`.                                                                                                        |
| `/.well-known/ai-catalog.json`            | Un AI Catalog de una sola entrada que apunta a la tarjeta del servidor.                                                                                                                                                                                               |
| `/api/openapi.json`, `/api/meta`          | El documento OpenAPI tiene un campo `x-mcp` con el endpoint, el transporte y las versiones del protocolo (sin token solo incluye el inicio de sesión y el descubrimiento). `GET /api/meta` necesita un token; su respuesta lleva una cabecera `Link` con `rel="mcp"`. |

La tarjeta del servidor es una extensión de la especificación MCP que aún se está desarrollando (SEP-2127, mantenida en un repositorio de incubación), por lo que su forma puede cambiar; el archivo lo indica en su `$comment`. También incluye los campos simples `serverInfo`, `transport`, `endpoint` y `capabilities` de un borrador anterior, para los analizadores que los buscan.

## MCP sobre stdio (binario local)

Úsalo cuando el cliente solo pueda iniciar un programa local, o cuando ejecutes obop en la misma máquina. El servidor remoto descrito arriba no necesita nada de esto.

### Cómo funciona

`obop mcp` es un servidor MCP que habla JSON-RPC por la entrada y la salida estándar. Un cliente MCP lo inicia como proceso hijo. Este servidor:

- abre él mismo la base de datos de la instancia, por lo que debe ejecutarse en una máquina con acceso a la base de datos (archivo SQLite o URL de PostgreSQL);
- identifica al agente mediante un token de agente;
- lista las mismas herramientas, con los mismos esquemas, que el servidor remoto (ambos transportes usan un único camino de código): una herramienta por cada comando que ese token puede usar, con el nombre `<model>__<command>`. El doble guion bajo ocupa el lugar de la barra en la ruta REST;
- responde a `tools/call` a través del mismo despachador que REST, de modo que se aplican el enmascaramiento y las aprobaciones. Los marcadores no cambian mientras el proceso siga en ejecución.

### Antes de empezar

1. La base de datos de una instancia en marcha y el binario `obop` en la máquina que ejecuta el cliente MCP (o usa su ruta absoluta).
2. Un [token de agente](/docs/agents/tokens/) con los ámbitos (scopes) que quieras.
3. La dirección de la base de datos, como `OBOP_DATABASE_URL` o `--db`. El valor predeterminado es `sqlite://obop.db` en el directorio actual, así que indica una ruta absoluta: `sqlite:///home/me/obop.db`.

El comando que ejecuta cada cliente es:

```bash
obop mcp --db sqlite:///home/me/obop.db --token obop_...
```

Si faltan las opciones, lee `OBOP_TOKEN` y `OBOP_DATABASE_URL` del entorno. Es preferible usar el entorno: así el token no aparece en la lista de procesos.

Compruébalo primero a mano. Esto envía una petición `initialize` y otra `tools/list` e imprime las respuestas:

```bash
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
  | OBOP_TOKEN=obop_... OBOP_DATABASE_URL=sqlite:///home/me/obop.db obop mcp
```

El servidor responde con la revisión que pide el cliente si es una de `2025-11-25`, `2025-06-18` y `2025-03-26`, y admite `initialize`, `ping`, `tools/list` y `tools/call`. Los argumentos de una herramienta son el mismo JSON que el [cuerpo REST](/docs/reference/rest-api/).

Los fragmentos siguientes usan `/usr/local/bin/obop` y un token de ejemplo. Sustituye ambos. Los formatos se comprobaron con la documentación de cada cliente el 2026-10-16; lo que no se pudo confirmar está indicado.

### Claude Desktop (stdio)

Abre _Settings_, luego _Developer_ y después _Edit Config_. El archivo es `~/Library/Application Support/Claude/claude_desktop_config.json` en macOS y `%APPDATA%\Claude\claude_desktop_config.json` en Windows. Añade:

```json
{
  "mcpServers": {
    "obop": {
      "command": "/usr/local/bin/obop",
      "args": ["mcp"],
      "env": {
        "OBOP_TOKEN": "obop_your_agent_token",
        "OBOP_DATABASE_URL": "sqlite:///Users/me/obop.db"
      }
    }
  }
}
```

Cierra Claude Desktop y vuelve a abrirlo. Claude pide tu aprobación antes de usar una herramienta.

### Claude Code (stdio)

Usa la línea de comandos. Todo lo que va después de `--` es el comando del servidor:

```bash
claude mcp add --transport stdio \
  --env OBOP_TOKEN=obop_your_agent_token \
  --env OBOP_DATABASE_URL=sqlite:///home/me/obop.db \
  obop -- /usr/local/bin/obop mcp
```

Coloca al menos otra opción (aquí `--transport stdio`) entre el último `--env` y el nombre del servidor. Añade `--scope project` para escribir en su lugar un `.mcp.json` compartido, o `--scope user` para usarlo en todos los proyectos. Un archivo de proyecto tiene este aspecto; la forma `${...}` lee el valor de tu entorno para que el token no se suba al repositorio:

```json
{
  "mcpServers": {
    "obop": {
      "type": "stdio",
      "command": "/usr/local/bin/obop",
      "args": ["mcp"],
      "env": {
        "OBOP_TOKEN": "${OBOP_TOKEN}",
        "OBOP_DATABASE_URL": "sqlite:///home/me/obop.db"
      }
    }
  }
}
```

Compruébalo con `claude mcp get obop` o con `/mcp` dentro de Claude Code.

### Cursor (stdio)

Crea `.cursor/mcp.json` en un proyecto, o `~/.cursor/mcp.json` para todos los proyectos:

```json
{
  "mcpServers": {
    "obop": {
      "type": "stdio",
      "command": "/usr/local/bin/obop",
      "args": ["mcp"],
      "env": {
        "OBOP_TOKEN": "${env:OBOP_TOKEN}",
        "OBOP_DATABASE_URL": "sqlite:///Users/me/obop.db"
      }
    }
  }
}
```

Los ejemplos propios de Cursor omiten `type` en los servidores stdio; su tabla de campos sí lo incluye. `${env:NAME}` lee del entorno en el que se inició Cursor.

### VS Code (stdio)

Crea `.vscode/mcp.json`. La clave de nivel superior de VS Code es `servers`, no `mcpServers`, y puede pedir el token para que nunca se escriba en disco:

```json
{
  "inputs": [
    {
      "type": "promptString",
      "id": "obop-token",
      "description": "obop agent token",
      "password": true
    }
  ],
  "servers": {
    "obop": {
      "type": "stdio",
      "command": "/usr/local/bin/obop",
      "args": ["mcp"],
      "env": {
        "OBOP_TOKEN": "${input:obop-token}",
        "OBOP_DATABASE_URL": "sqlite:///Users/me/obop.db"
      }
    }
  }
}
```

El comando guiado _MCP: Add Server_ de VS Code puede sugerir en su lugar un `.mcp.json` portable con el formato `mcpServers`; según su documentación, se aceptan ambos.

### Windsurf (stdio)

La documentación de Windsurf se ha trasladado al sitio de Devin Desktop y describe el archivo como `mcp_config.json`. No pudimos confirmar la ubicación actual del archivo para el propio Windsurf. Antes, Windsurf usaba `~/.codeium/windsurf/mcp_config.json`; la página de Devin Desktop indica `~/.config/devin/mcp_config.json` (macOS y Linux) y `%APPDATA%\devin\mcp_config.json` (Windows). Comprueba la ubicación en los ajustes de tu versión. El formato es la misma estructura `mcpServers`:

```json
{
  "mcpServers": {
    "obop": {
      "command": "/usr/local/bin/obop",
      "args": ["mcp"],
      "env": {
        "OBOP_TOKEN": "${env:OBOP_TOKEN}",
        "OBOP_DATABASE_URL": "sqlite:///Users/me/obop.db"
      }
    }
  }
}
```

### Codex CLI (stdio)

Añade una tabla a `~/.codex/config.toml` (o a `.codex/config.toml` en un proyecto de confianza), o ejecuta `codex mcp add`:

```toml
[mcp_servers.obop]
command = "/usr/local/bin/obop"
args = ["mcp"]
env_vars = ["OBOP_TOKEN"]

[mcp_servers.obop.env]
OBOP_DATABASE_URL = "sqlite:///home/me/obop.db"
```

`env_vars` reenvía `OBOP_TOKEN` desde tu shell en lugar de escribirlo en el archivo.

### Gemini CLI (stdio)

Añade a `~/.gemini/settings.json`:

```json
{
  "mcpServers": {
    "obop": {
      "command": "/usr/local/bin/obop",
      "args": ["mcp"],
      "env": {
        "OBOP_TOKEN": "$OBOP_TOKEN",
        "OBOP_DATABASE_URL": "sqlite:///home/me/obop.db"
      }
    }
  }
}
```

La documentación de Gemini CLI indica que en 2026 fue sustituido por otra herramienta, así que consulta esa página para tu versión. No hemos probado obop con él.

### Cualquier otro cliente MCP

obop es un servidor stdio sencillo. Sea cual sea el aspecto del archivo del cliente, necesita un `command` (`obop`), unos `args` (`["mcp"]`) y dos variables de entorno. Si el cliente solo admite servidores remotos, usa el servidor remoto descrito arriba.

## Qué ve el agente

Tras conectar, pide al agente que liste sus herramientas. Deberías ver solo los comandos que permiten sus ámbitos, con una nota en los que requieren aprobación. Prueba primero una lectura, por ejemplo _"Lista las tres oportunidades más recientes"_, y después consulta [El ciclo de aprobación](/docs/agents/approvals/).

Si el cliente no muestra herramientas o da un error, ve a [Solución de problemas](/docs/agents/troubleshooting/).

Cada modelo que el agente puede crear tiene también una herramienta `<model>__bulk_create`: hasta 1000 filas en una llamada (`rows` o texto `csv`), todo o nada de forma predeterminada, `mode: "partial"` conserva las filas correctas y lista las incorrectas, `dry_run: true` comprueba primero y una `idempotency_key` hace seguro un reintento. El enmascaramiento, los ámbitos y la aprobación son los de `create`. `<model>__bulk_upsert` crea o actualiza hasta 1000 registros en una llamada, por `id` o por una regla de unicidad del modelo, y `<model>__bulk_delete` elimina hasta 1000; un agente solo puede proponer `bulk_delete`, igual que `delete`. La forma de la petición está en la referencia REST, en «Update or delete many records».

Un agente cuyo propietario es administrador ve además las herramientas `user_account` (`user_account__list`, `__get`, `__add`, `__set_groups`, `__offboard`, `__disable`, `__enable`, `__bind_sso`, `__unbind_sso`, `__set_sso_only`). Las que cambian una cuenta devuelven siempre `approval_required`: un administrador aprueba el plan, que se ejecuta como el propietario del agente, cuyos derechos de administrador se comprueban de nuevo en ese momento. `__add` exige una contraseña elegida por una persona; el servidor nunca entrega a un agente una contraseña generada.

## Verificado y no verificado

| Elemento                                                                                                     | Estado                                                                                            |
| ------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------- |
| Handshake de `obop mcp`, `tools/list`, `tools/call`, resultado de aprobación                                 | Ejecutado con una instancia local real.                                                           |
| `/mcp` remoto: handshake, herramientas, enmascaramiento, ciclo de aprobación, sesiones, 401, origen, límites | Pruebas automatizadas (Rust sobre HTTP, Playwright) con una instancia real.                       |
| `/mcp` remoto con un cliente MCP real                                                                        | No registrado; solo cubierto por nuestras propias pruebas automatizadas.                          |
| Suite oficial de conformidad de MCP                                                                          | No es significativa: necesita un servidor sin autenticación y sus propias herramientas de prueba. |
| Configuración remota de Claude Code, Cursor, VS Code, Windsurf, Codex CLI, Gemini CLI                        | Tomada de la documentación de cada cliente; los clientes no se iniciaron.                         |
| Formatos de configuración stdio                                                                              | Tomados de la documentación de cada cliente. No iniciamos todos los clientes.                     |
| Ubicación del archivo de Windsurf                                                                            | Sin confirmar, véase arriba.                                                                      |
| Inicio de sesión en el navegador (OAuth): registro, PKCE, consentimiento, tokens, reutilización, revocación  | Pruebas automatizadas (Rust y Playwright en un navegador real) con nuestro propio cliente.        |
| Conectores de Claude Desktop y claude.ai, inicio de sesión de Claude Code                                    | **No probado** con las aplicaciones reales; hecho según la especificación.                        |
