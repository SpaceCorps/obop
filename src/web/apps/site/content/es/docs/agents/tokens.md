---
title: "Crear un token de agente"
description: "Crea un token de agente de obop de alcance limitado en el back office, mediante REST (POST /api/auth/agent-token) o con la CLI (obop agent-token). El token se muestra una sola vez y solo puede reducir lo que su propietario puede hacer."
lead: "Un token de agente es un bearer token que pertenece a una persona y lleva una lista de grupos de permisos. Crea uno por agente y por tarea."
---

## Qué es un token

- Pertenece a la persona que lo creó (su _propietario_) y actúa con un subconjunto de los grupos de esa persona.
- Se muestra **una sola vez**. obop solo guarda un hash, así que un token perdido no se puede recuperar; crea uno nuevo.
- Empieza por `obop_`. Trátalo como una contraseña.
- Solo una persona puede crear tokens. Un agente no puede emitir otro token.
- No caduca. Su propietario puede revocarlo en cualquier momento (consulta [Listar y revocar](#listar-y-revocar)). También deja de funcionar mientras la cuenta de su propietario está desactivada, y para siempre cuando se da de baja al propietario.

## Elige los ámbitos (scopes)

Los ámbitos son [grupos de permisos](/docs/concepts/permission-groups/). Piensa en lo que debe hacer el agente y dale solo esos grupos. Grupos habituales de las aplicaciones integradas:

| Grupo               | Permite al agente                                                    |
| ------------------- | -------------------------------------------------------------------- |
| `base.user`         | leer y escribir Contactos (los datos personales siguen enmascarados) |
| `crm.user`          | leer y escribir oportunidades y moverlas por el embudo               |
| `sales.user`        | leer y escribir presupuestos y pedidos                               |
| `invoicing.user`    | leer y escribir facturas y anular borradores                         |
| `invoicing.manager` | proponer la contabilización de una factura (la aprueba una persona)  |
| `product.user`      | leer productos y precios                                             |

Los paquetes instalados añaden sus propios grupos, por ejemplo `helpdesk.agent`. Las [páginas de aplicaciones](/apps/) indican los grupos de cada una.

## En el back office

Abre _Personalizar, Seguridad_ y ve a **Tokens de agente**. Escribe una etiqueta (el programa o agente que usará el token), marca los grupos y elige **Crear token de agente**. El token se muestra una sola vez, con un botón **Copiar**; elige **Hecho** cuando lo hayas guardado. La sección también lista los tokens que creaste, cada uno con **Revocar**.

## Mediante REST

Inicia sesión como persona y después pide un token. Esto requiere una instancia en marcha; los ejemplos usan una local en el puerto 8080.

```bash
curl -s -X POST http://127.0.0.1:8080/api/auth/login \
  -H 'content-type: application/json' \
  -d '{"username":"alice","password":"your password"}'
```

La respuesta es `{"token":"obop_..."}`: un token de sesión que dura 12 horas. Si la cuenta tiene activada la autenticación en dos pasos, la respuesta es en cambio `{"mfa_required":true,"mfa_token":"..."}`; envía `{"mfa_token":"...","code":"123456"}`, con un código de tu aplicación de autenticación, a `POST /api/auth/login/mfa` para obtener el token de sesión. Usa el token de sesión como bearer token para crear el token de agente:

```bash
curl -s -X POST http://127.0.0.1:8080/api/auth/agent-token \
  -H "Authorization: Bearer $SESSION_TOKEN" \
  -H 'content-type: application/json' \
  -d '{"scopes":["base.user","crm.user"],"label":"triage-bot"}'
```

```json
{ "token": "obop_1e00c3..." }
```

`scopes` es obligatorio y no puede estar vacío. Indica grupos que figuran en tu propia cuenta. Un administrador (una persona que tiene `platform.admin`) puede indicar cualquier grupo que tenga la instancia, porque ese grupo ya los permite todos. El token sigue llevando solo los grupos que indiques: `*` no es un grupo y se rechaza, y un grupo que ningún módulo instalado declara también se rechaza. `label` admite como máximo 80 caracteres en una sola línea. En una instancia creada por un plano de control, usa su dirección en lugar de `127.0.0.1:8080` e inicia sesión con el correo electrónico con el que te registraste como nombre de usuario.

## Con la CLI

Si alojas obop por tu cuenta, puedes emitir un token directamente desde la línea de comandos. El comando se conecta a la base de datos sin pasar por el servidor, así que ejecútalo donde esta sea accesible:

```bash
obop agent-token alice --scopes base.user,crm.user --label triage-bot
```

```text
obop_1e00c32430532fdcef...
shown once; store it like a password
```

Añade `--db postgres://...` (o define `OBOP_DATABASE_URL`) si la instancia no usa el valor predeterminado `sqlite://obop.db`. Los ámbitos siguen la misma regla que mediante REST, para el usuario que indiques. La línea de comandos todavía no puede listar ni revocar tokens.

## Listar y revocar

Puedes ver y revocar tus propios tokens de agente en _Personalizar, Seguridad, Tokens de agente_, o mediante REST con tu token de sesión:

```bash
curl -s http://127.0.0.1:8080/api/auth/agent-tokens \
  -H "Authorization: Bearer $SESSION_TOKEN"
```

```json
{
  "tokens": [
    {
      "id": "5f0c...",
      "label": "triage-bot",
      "scopes": ["base.user", "crm.user"],
      "created_at": 1794650000
    }
  ],
  "delegable": ["base.user", "crm.user"]
}
```

`tokens` nunca contiene un token, solo cómo se llama cada uno y qué puede hacer. `delegable` es la lista de grupos que puedes poner en uno nuevo. Para revocar un token, envía un POST a su `id`:

```bash
curl -s -X POST http://127.0.0.1:8080/api/auth/agent-tokens/5f0c.../revoke \
  -H "Authorization: Bearer $SESSION_TOKEN"
```

El token deja de funcionar al instante. Solo el propietario puede hacerlo: un administrador no puede listar ni revocar uno por uno los tokens de otra persona (desactivar o dar de baja la cuenta pone fin a todos). Tanto la creación como la revocación de un token quedan en el registro de seguridad, sin el token.

## Usa el token para MCP

El mismo token conecta un cliente MCP con el servidor MCP remoto de la instancia, `https://YOUR-INSTANCE/mcp`: envíalo como `Authorization: Bearer obop_...` (los clientes tienen un campo `headers` o una variable de bearer token para ello). Un token creado con la CLI o mediante REST sirve para ambos; no hay nada específico de MCP que crear. Ten en cuenta estos puntos:

- Crea un token distinto por cliente y dale solo los ámbitos que ese cliente necesita. La lista de herramientas MCP contiene exactamente los comandos que permiten los ámbitos.
- Un token de sesión obtenido al iniciar sesión también sirve, pero caduca a las 12 horas (un token de agente no) y actúa como tú: los datos personales no se enmascaran y los comandos sujetos a aprobación se ejecutan sin ella. Usa un token de agente para un agente.
- El token debe enviarse en cada petición, no solo en la primera; los clientes lo hacen una vez que está en su configuración.
- Los clientes que admiten un inicio de sesión en el navegador (OAuth) no necesitan que pegues un token: se conectan con un inicio de sesión y reciben un token que dura una hora y solo funciona en `/mcp`. Aún no lo hemos probado con Claude Desktop, claude.ai ni Claude Code; consulta [Conectar mediante MCP](/docs/agents/mcp/#conectar-con-un-inicio-de-sesion-en-el-navegador-oauth).

## Guárdalo de forma segura

- Ponlo en una variable de entorno o en un almacén de secretos, no en un repositorio.
- Es preferible un token por agente y por tarea, cada uno solo con los ámbitos que necesita ese agente.
- Cualquiera que pueda leer el archivo de configuración de un cliente puede leer también los tokens que contiene.

## Errores

| Respuesta                                                                          | Significado                                                                                                             |
| ---------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------- |
| `400 {"error":"an agent token needs at least one scope"}`                          | `scopes` estaba vacío.                                                                                                  |
| `400 {"error":"you do not hold invoicing.manager, so you cannot delegate it"}`     | Pediste un grupo que no figura en tu cuenta y no eres administrador.                                                    |
| `400 {"error":"nope.user is not a registered permission group, ..."}`              | Un administrador pidió un grupo que ningún módulo instalado declara.                                                    |
| `400 {"error":"only a human user can issue agent tokens"}`                         | Usaste un token de agente para pedir otro.                                                                              |
| `401`                                                                              | Token de sesión ausente, incorrecto o caducado.                                                                         |
| `403 {"error":"two-factor authentication must be set up before you can continue"}` | Primero hay que configurar la autenticación en dos pasos de tu cuenta; hasta entonces, esta sesión solo sirve para eso. |

Siguiente: [conectar mediante MCP](/docs/agents/mcp/) o [usar la API REST](/docs/agents/rest/).
