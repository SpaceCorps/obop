---
title: "El asistente de IA"
description: "El asistente de IA del back office de obop: qué sabe hacer, los cuatro niveles de lo que puede hacer solo, a qué no llega, qué sale de tu instancia y cómo usarlo con tu propia clave."
lead: "Pregunta por tus propios registros con palabras sencillas, o di qué debe cambiar. Tú eliges cuánto puede hacer solo, y solo una persona puede aprobar."
eyebrow: "En el back office"
---

El back office de obop tiene un asistente de IA. Forma parte de la versión gratuita con licencia AGPL-3.0-only, como todo lo demás en obop. Responde cuando la persona que lleva la instancia le ha conectado un modelo de IA: consulta [Úsalo con tu propia clave](#usalo-con-tu-propia-clave).

## Cómo está hoy

- El asistente es nuevo. Lo hemos probado con un script que hace de modelo de IA, todavía no con un modelo real.
- La prueba gratuita no tiene ningún modelo de IA conectado, así que allí el asistente no responde.
- Los planes de alojamiento con una cuota de IA son una propuesta. No están decididos, no se ofrecen y no se cobran; consulta [Precios](/pricing/).

## Qué sabe hacer

Ábrelo con el botón _Asistente de IA_ de la barra superior, o con Ctrl+J (Cmd+J en un Mac), y escribe lo que quieres saber o lo que debe ocurrir.

<figure class="shot">
<img src="/pictures/assistant/chat.es.png" alt="El asistente en el back office. Una persona pregunta qué oportunidades siguen abiertas y recibe una lista de cuatro con su total. Después pide una oportunidad nueva para un café, y una tarjeta dice que ese cambio espera la aprobación." width="640" height="760" loading="lazy">
<figcaption>El back office real con datos de ejemplo. Las respuestas de esta imagen vienen de un script, no de un modelo de IA.</figcaption>
</figure>

- **Responde a partir de tus registros.** Pregunta qué oportunidades siguen abiertas y cuánto valen en total. Ve los nombres y las direcciones de correo solo como tokens marcadores, así que no puede buscar un contacto por su nombre: pregunta por el título de una oportunidad o el número de un pedido. Encima de la respuesta hay una línea que se abre y muestra qué herramientas ha usado.
- **Crea y cambia registros.** Un contacto, una tarea, un presupuesto. Tú decides cuánto de eso ocurre sin preguntarte, míralo más abajo.
- **Usa los mismos comandos que tú.** Cada aplicación trae sus comandos, así que el asistente también puede trabajar con una aplicación nueva.
- **Tiene tus permisos y nunca más.** Una aplicación o un registro que está cerrado para ti también lo está para el asistente cuando trabaja para ti.

## Cuánto puede hacer solo

Un administrador elige uno de cuatro niveles para toda la instancia, en _Personalizar, IA_. Una instancia nueva empieza con _Asistente_.

<div class="levels">

| Nivel                | Ocurre al momento              | Espera a una persona                                                                                                    |
| -------------------- | ------------------------------ | ----------------------------------------------------------------------------------------------------------------------- |
| Solo lectura         | Leer y responder               | Nada. No puede cambiar nada.                                                                                            |
| Lectura y borradores | Leer, crear y editar registros | Nada. No puede confirmar, enviar, pagar ni eliminar, y no puede cambiar un estado.                                      |
| Asistente            | Leer y responder               | Cada cambio                                                                                                             |
| Total                | Leer, crear y editar registros | Cualquier otro paso [a su alcance](#a-que-no-llega), como confirmar un pedido, cambiar un estado o eliminar un registro |

</div>

<figure class="shot">
<img src="/pictures/assistant/levels.es.png" alt="La página de IA de Personalizar: un interruptor que activa el asistente y un control deslizante con las cuatro posiciones Solo lectura, Leer y preparar, Asistente y Total. Está en Asistente." width="688" height="442" loading="lazy">
<figcaption>Los cuatro niveles en Personalizar.</figcaption>
</figure>

## Nunca aprueba sus propios cambios

Un cambio que espera está en tu bandeja de aprobaciones. La solicitud muestra qué cambiaría, quién la hizo y cuándo. Solo una persona puede aprobarla o rechazarla, y solo una que tenga el permiso para ese cambio. El asistente no tiene ninguna forma de aprobar nada, y no puede cambiar su propio nivel.

<figure class="shot">
<img src="/pictures/assistant/approval.es.png" alt="Una solicitud en la bandeja de aprobaciones: un agente pide crear una oportunidad con unos ingresos previstos de 4800.00, la etapa Nuevo y el título Café Nordlicht: mesas nuevas. Debajo están los botones Rechazar y Aprobar y crear." width="448" height="420" loading="lazy">
<figcaption>El cambio de la primera imagen. No se crea nada antes de que una persona pulse el botón.</figcaption>
</figure>

Una solicitud que nadie decide termina a los 7 días, y no ha ocurrido nada.

## A qué no llega

En todos los niveles, y pida quien pida, esto no está entre sus herramientas:

- los usuarios y sus permisos, las contraseñas, las claves, los tokens, los dispositivos conectados y las formas de iniciar sesión
- el registro de seguridad, las conexiones con otros sistemas, y la instalación o actualización de aplicaciones
- la aplicación Recursos humanos, y las nóminas o la evaluación de crédito si algún día una aplicación las añade
- cualquier paso que necesite el permiso de un responsable, de un aprobador o de un administrador, por ejemplo contabilizar una factura

Eso lo haces tú, en el mismo back office. Las aplicaciones Partes de horas, Planificación y Gastos no están en esta lista: ahí el asistente trabaja con tus permisos, como en todas partes.

## Qué sale de tu instancia, y adónde va

Dentro de obop no funciona ningún modelo de IA. Para responderte, tu instancia envía texto al modelo que se le ha conectado.

- **Lo que escribes se envía palabra por palabra**, junto con hasta 30 mensajes anteriores del mismo chat y una descripción de sus herramientas.
- **Lo que devuelve una herramienta también se envía, pero con los datos personales sustituidos.** Un campo marcado como dato personal llega como un token marcador, por ejemplo `CONTACT_NAME_1`. Los campos marcados como sensibles, como los de RR. HH. y de salud, no se envían. Tu instancia vuelve a poner los nombres reales antes de mostrarte la respuesta.
- **El texto libre se envía tal cual.** Un título o una descripción no están marcados como datos personales, así que un nombre que alguien haya escrito ahí no se sustituye. Lo mismo vale para tus propios mensajes: no escribas lo que el modelo no deba ver.
- **En tu propio servidor, tú eliges adónde va el texto.** Va a la única dirección que indicas, y a ninguna otra. SpaceCorps no está en ese camino.

obop guarda tus chats en la base de datos de tu instancia. Las condiciones del proveedor fijan cuánto tiempo guarda lo que ha recibido. En obop solo tú puedes abrir tus chats, ni siquiera un administrador puede; quien lleva la propia base de datos sí puede leerlos. Un administrador ve en el registro de seguridad cuándo y con qué frecuencia has usado el asistente, pero no lo que escribiste. Puedes eliminar un chat en cualquier momento. obop todavía no elimina por sí solo los chats antiguos.

## Úsalo con tu propia clave

En tu propio servidor, el asistente necesita dos ajustes más: la dirección y la clave de un proveedor de modelos. Con Docker, elimina el contenedor antiguo y vuelve a iniciarlo con el mismo comando de antes, la misma imagen y todos los ajustes que tenía. Solo las dos líneas `OBOP_AI` son nuevas:

```bash
docker rm -f obop
docker run -d --name obop -p 8080:8080 \
  -e OBOP_DATABASE_URL=postgres://user:password@host:5432/obop \
  -e OBOP_AI_BASE_URL=https://api.anthropic.com \
  -e OBOP_AI_KEY="$YOUR_KEY" \
  obop
```

`docker rm` elimina el contenedor, no tus registros: están en PostgreSQL. Con Docker Compose, añade los dos ajustes en `docker-compose.yml`, en `environment` del servicio `obop`, y ejecuta `docker compose up -d`.

La dirección debe entender la API Messages de Anthropic; también puede ser un proxy tuyo. Debe empezar por `https://`, tener un certificado válido y llevar a una dirección IP pública: obop rechaza una dirección de una red privada o de la misma máquina. El proveedor te factura directamente, y obop no añade nada. Todos los ajustes están en la documentación, en [Usar el asistente de IA](/docs/assistant/). Si no lo quieres, `OBOP_AI=off` lo quita de la instancia.

¿Prefieres usar un agente que ya tienes? Dale su propio token: consulta [Agentes](/docs/agents/).
