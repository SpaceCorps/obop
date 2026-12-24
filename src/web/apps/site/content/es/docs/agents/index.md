---
title: "Agentes"
description: "Cómo configurar agentes de IA para que trabajen con obop: el modelo de agente, tokens con alcance limitado, datos personales enmascarados y aprobaciones que dejan a una persona al mando de los pasos marcados como sujetos a aprobación."
lead: "obop trata a los agentes de IA como usuarios de primera clase, limitados a propósito. Esta página explica el modelo; las siguientes muestran cómo configurar uno."
---

Esta sección trata de los agentes que conectas desde fuera. obop también tiene su propio asistente en el back office, que no necesita token: consulta [Usar el asistente de IA](/docs/assistant/).

## El modelo de agente

Un **agente** es cualquier cosa que actúa sobre obop con un token de agente: un cliente MCP como Claude Desktop o Cursor, un script que llama a la API REST, o la línea de comandos. Los agentes trabajan sobre los mismos registros y con los mismos comandos que las personas. Cuatro reglas lo hacen seguro.

1. **Alcance limitado.** Un token de agente lleva una lista de grupos de permisos (sus _scopes_). Solo puede reducir lo que su propietario puede hacer, nunca ampliarlo. Si pide un grupo que el propietario no tiene, se rechaza.
2. **Enmascarado.** Los datos personales se devuelven como tokens marcadores, como `EMAIL_1`. Los campos financieros, de RR. HH. y de categorías especiales se retienen. Un agente puede seguir razonando sobre los registros y devolver tokens, pero nunca ve los valores reales. Consulta [Tokens de enmascarado](/docs/agents/masking/).
3. **Proponer, no ejecutar.** Un agente puede ejecutar acciones ordinarias dentro de sus scopes, pero para los comandos marcados como sujetos a aprobación (por ejemplo, contabilizar una factura, reembolsar, publicar y eliminar un registro) solo puede _proponerlos_. El servidor devuelve el identificador de un plan y no cambia nada. Una persona aprueba. Consulta [El ciclo de aprobación](/docs/agents/approvals/).
4. **La misma puerta.** REST, MCP y la CLI pasan por un único despachador, así que un agente tiene exactamente los mismos permisos, el mismo enmascarado y las mismas aprobaciones se conecte como se conecte.

## Tres formas de conectar

| Superficie | Úsala cuando                                                                                                          | Página                                     |
| ---------- | --------------------------------------------------------------------------------------------------------------------- | ------------------------------------------ |
| MCP        | Un cliente MCP (Claude Desktop, Claude Code, Cursor, VS Code, Windsurf y otros) debe llamar a obop como herramientas. | [Conectar mediante MCP](/docs/agents/mcp/) |
| REST       | Un script o servicio llama a endpoints HTTP.                                                                          | [Usar la API REST](/docs/agents/rest/)     |
| CLI        | Una shell o una tarea cron llama a `obop call`.                                                                       | [Usar la CLI](/docs/agents/cli/)           |

## Configuración en cinco pasos

1. Decide qué debe hacer el agente y qué grupos necesita para ello. Cuanto menos, mejor.
2. [Crea un token de agente](/docs/agents/tokens/) con solo esos scopes.
3. Conecta el agente mediante [MCP](/docs/agents/mcp/), [REST](/docs/agents/rest/) o la [CLI](/docs/agents/cli/).
4. Prueba una lectura inofensiva y después un cambio que requiera aprobación, y apruébalo como persona.
5. Lee las [Buenas prácticas de seguridad](/docs/agents/safety/) antes de entregar el token a cualquier proceso desatendido.

## Qué existe hoy y qué no

- Construido: tokens con alcance limitado y la pantalla para crearlos y revocarlos, enmascarado y restauración, planes de aprobación y la bandeja de aprobaciones, MCP sobre stdio y sobre HTTP en `/mcp`, REST y la CLI.
- Construido, pero probado solo con nuestro propio cliente de pruebas y con pruebas automatizadas, no con Claude Desktop, claude.ai ni Claude Code: el inicio de sesión en el navegador (OAuth) para clientes MCP.
- Aún no construido: una fecha de caducidad que puedas fijar para un token de agente, y una forma de que un administrador revoque el token de otra persona. Cada persona revoca los suyos en _Personalizar, Seguridad, Tokens de agente_; una aplicación conectada mediante el inicio de sesión en el navegador se revoca en _Personalizar, Seguridad, Aplicaciones conectadas_.

Consulta [Flujos de ejemplo](/docs/agents/workflows/) para prompts y flujos de partida, y [Solución de problemas](/docs/agents/troubleshooting/) cuando algo no funcione.
