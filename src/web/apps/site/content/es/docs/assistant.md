---
title: "Usar el asistente de IA"
description: "Cómo usar el asistente de IA del back office de obop y cómo ponerlo en marcha: preguntar, aprobar lo que propone, elegir su nivel, conectar un modelo con tu propia clave, y qué significan sus mensajes."
lead: "Para todas las personas que trabajan con el asistente, y para la que lo pone en marcha."
---

Qué sabe hacer el asistente, a qué no llega y qué sale de tu instancia está en la página [El asistente de IA](/assistant/). Esta página es el manual.

## Pregúntale algo

1. Elige _Asistente de IA_ en la barra superior, o pulsa Ctrl+J (Cmd+J en un Mac). Se abre un panel junto a la página en la que estás. En un teléfono muy estrecho, el botón está en el menú de la cuenta.
2. Escribe una pregunta o un encargo y pulsa Intro. Mayús+Intro empieza una línea nueva.
3. Lee la respuesta. La línea _Se usó 1 herramienta_ se abre y muestra qué comando se ejecutó, qué recibió y qué devolvió.

Mientras el asistente trabaja, el botón de enviar dice _Detener_. Púlsalo para detener la respuesta: el asistente no empieza nada más. Lo que ya ha cambiado sigue cambiado, y el chat dice que lo detuviste y qué se había hecho hasta entonces.

En lo que lee de tus registros, el asistente ve los nombres, las direcciones de correo y los demás campos marcados como datos personales solo como tokens marcadores. Por eso no puede buscar un contacto por su nombre: dale otra pista, como el título de una oportunidad o el número de un pedido. En la respuesta vuelves a ver los nombres reales. Lo que escribes, y el texto libre como títulos y descripciones, lo ve tal cual: consulta [Qué sale de tu instancia](/assistant/#que-sale-de-tu-instancia-y-adonde-va).

_Abrir como página completa_ muestra el mismo chat en una página propia, con tus chats anteriores al lado.

## Decide lo que propone

En el nivel _Asistente_, cada cambio se convierte en una solicitud.

1. En el chat, una tarjeta dice _Esperando tu aprobación_. Elige _Revisar_.
2. La solicitud muestra qué cambiaría. _Aprobar y crear_ (o _Aprobar y guardar_, _Aprobar y eliminar_) lo ejecuta. _Rechazar_ lo descarta, con un motivo si quieres darlo; el asistente puede leer ese motivo.

Las mismas solicitudes están en la página _Aprobaciones_, detrás del botón con la marca de verificación de la barra superior. El número que lleva es el de las solicitudes que te esperan. Consulta [El ciclo de aprobación](/docs/agents/approvals/).

## Tus chats

Abre _Chats_ en la parte superior del panel para buscar, renombrar o archivar conversaciones. Para eliminar una, selecciona la papelera junto a ella y confirma.

- En obop solo tú puedes abrir tus chats.
- _Eliminar_ quita un chat y sus mensajes de la base de datos para siempre. Una copia de seguridad hecha antes todavía los contiene.
- obop no elimina los chats por sí solo. Todavía no tiene un plazo de conservación para ellos.

## Elige cuánto puede hacer solo

Necesitas el permiso de un administrador (`platform.admin`). Abre _Personalizar, Agentes de IA_, mueve el control deslizante y elige _Guardar_. El botón junto al campo del mensaje abre el mismo control; lo que elijas ahí vale cuando pulsas _Establecer para todos_. Antes de _Total_ se pide confirmación en los dos sitios.

Hay un solo nivel para toda la instancia, así que vale para todo el mundo. Un cambio hecho con el control deslizante se anota en el registro de seguridad.

## Conecta un modelo

El asistente necesita la dirección y la clave de un servicio que entienda la API Messages de Anthropic. Indica las dos en el servidor y vuelve a iniciar obop; [Úsalo con tu propia clave](/assistant/#usalo-con-tu-propia-clave) muestra cómo con Docker:

```bash
OBOP_AI_BASE_URL=https://api.anthropic.com
OBOP_AI_KEY=your-key
```

| Variable               | Qué hace                                                                                                                                                                                                                                                                               | Cuando no está definida                                     |
| ---------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------- |
| `OBOP_AI_BASE_URL`     | La dirección del proveedor de modelos, o de un proxy tuyo. Debe empezar por `https`, tener un certificado válido y llevar a una dirección IP pública: se rechaza una dirección de una red privada o de la misma máquina. obop envía sus preguntas a `/v1/messages` por debajo de ella. | El asistente dice _La IA no está configurada_.              |
| `OBOP_AI_KEY`          | La clave para esa dirección. obop no la muestra nunca ni la escribe en ningún registro.                                                                                                                                                                                                | El asistente dice _La IA no está configurada_.              |
| `OBOP_AI_EU`           | `1` indica que el servicio del modelo, y todo lo que haya detrás, conserva los datos en la UE. obop no puede comprobarlo: es una declaración tuya. Solo importa cuando _Solo UE_ está activado en la aplicación _Conectores_.                                                          | Con _Solo UE_, el asistente no envía nada.                  |
| `OBOP_AI_MODEL`        | El nombre del modelo.                                                                                                                                                                                                                                                                  | El primero de `OBOP_AI_MODELS`, y si no `claude-sonnet-5-6` |
| `OBOP_AI_MODELS`       | Una lista de nombres de modelos separados por comas, 16 como máximo. Un administrador puede entonces elegir uno de ellos en _Personalizar, Agentes de IA_.                                                                                                                             | Solo ese modelo                                             |
| `OBOP_AI_AUTONOMY`     | El nivel hasta que un administrador elija uno: `0` Solo lectura, `1` Lectura y borradores, `2` Asistente, `3` Total.                                                                                                                                                                   | `2`                                                         |
| `OBOP_AI`              | `off` quita el asistente de la instancia. Ninguna pantalla puede volver a activarlo.                                                                                                                                                                                                   | El asistente está ahí.                                      |
| `OBOP_AI_TURNS`        | En cuántas respuestas trabaja a la vez toda la instancia, de 1 a 64. Una pregunta sin hueco libre espera uno como máximo 30 segundos.                                                                                                                                                  | `32`                                                        |
| `OBOP_AI_PROMPT_CACHE` | `off` quita las marcas con las que el proveedor guarda unos minutos la parte repetida de una petición y la vuelve a leer a menor precio. Para una dirección que rechaza las marcas.                                                                                                    | Activado                                                    |

- **Pon un límite de gasto en el proveedor.** obop limita el tamaño de una respuesta (mira más abajo), pero no el dinero que gastas.
- **Permite la dirección.** Si un administrador lleva una lista de hosts permitidos en la aplicación _Conectores_, el host de la dirección debe estar en ella. Si los flujos de datos están desactivados ahí, el asistente también lo está.

## Desactívalo

Un administrador lo desactiva para todo el mundo en _Personalizar, Agentes de IA_ con _Activar el asistente de IA_. Entonces desaparece el botón de la barra superior. En el servidor, `OBOP_AI=off` hace lo mismo.

## Límites

- Una respuesta puede llevar 120 segundos, 8 preguntas al modelo y 80 000 tokens. Puede cambiar 25 registros al momento.
- Una persona puede enviar 20 mensajes por minuto, y 3 chats pueden responder al mismo tiempo.
- Con cada pregunta, el asistente recibe los mensajes anteriores del chat: 30 como máximo y 24 000 caracteres como máximo. En un chat que crece más, se deja fuera la mitad más antigua.
- Una solicitud que nadie decide termina a los 7 días.

## Qué significan los mensajes

Los mensajes están en el idioma del back office.

| Mensaje                                                                                          | Qué significa                                                                                                                                                                                                           |
| ------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| La IA no está configurada                                                                        | Falta la dirección o la clave, o falta `https://` delante de la dirección. Consulta [Conecta un modelo](#conecta-un-modelo).                                                                                            |
| La clave de IA fue rechazada. Un administrador debe revisarla.                                   | El proveedor no acepta `OBOP_AI_KEY`.                                                                                                                                                                                   |
| El servicio de IA no conoce el modelo ...                                                        | `OBOP_AI_MODEL` nombra un modelo que el proveedor no tiene.                                                                                                                                                             |
| El servicio de IA no está disponible. Inténtalo más tarde.                                       | El proveedor está saturado o no se puede contactar con él, o la cuenta allí ha llegado a un límite o se ha quedado sin saldo. O bien obop rechaza la dirección, porque empieza por `http://` o lleva a una red privada. |
| Me detuve antes de terminar: ...                                                                 | La respuesta llegó a uno de los límites de arriba. El mensaje dice qué se había cambiado hasta entonces. Pide menos cosas a la vez.                                                                                     |
| Los flujos de datos están desactivados en esta instancia.                                        | Un administrador ha desactivado todos los flujos de datos en _Conectores_.                                                                                                                                              |
| La dirección del servicio de IA no está en la lista de hosts permitidos de esta instancia.       | Añade el host de `OBOP_AI_BASE_URL` a la lista de _Conectores_.                                                                                                                                                         |
| Muchas personas están usando el asistente en este momento y no pudo atender tu mensaje a tiempo. | Durante todo el tiempo que tu mensaje podía esperar, la instancia ya estaba trabajando en tantas respuestas como admite a la vez (`OBOP_AI_TURNS`). No se guardó ni cambió nada: envíalo de nuevo dentro de un momento. |
