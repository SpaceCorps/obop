---
title: "Plataforma"
description: "Cómo funciona la plataforma obop: instancias con una base de datos por empresa, módulos y mercado, grupos de permisos, clases de datos y enmascaramiento, aprobaciones y el acceso por MCP, REST y CLI."
lead: "Un programa, un modelo de datos y cuatro formas de acceder. Esta página explica cómo encajan las piezas."
eyebrow: "Cómo funciona"
---

## Una instancia por empresa

Cada empresa funciona en su propia **instancia**, con su propia base de datos, sus propios usuarios y su propia dirección. El programa lo ejecutas tú: un `obop serve` es una instancia. El mismo programa tiene un segundo modo, un plano de control (`obop platform serve`), donde las personas se registran y crean sus propias instancias; quien crea una instancia es su primer administrador. SpaceCorps ejecuta uno para la prueba gratuita («Pruébalo gratis» en la parte superior de la página); el alojamiento de pago aún no se ofrece. Consulta [Instancias](/docs/concepts/instances/).

El almacenamiento es SQLite para probar y PostgreSQL para un uso real. Por ahora, los registros se guardan como documentos JSON; la capa de comandos comprueba los tipos de los campos y está previsto un gestor de esquemas.

## Los módulos son aplicaciones

Una aplicación es un **módulo**: una descripción de modelos, campos, grupos de permisos y acciones de flujo de trabajo. Seis aplicaciones integradas tienen una página en este sitio (Contactos, Productos, CRM, Ventas, Facturación y Conectores). Otras 24 se distribuyen como paquetes, y 22 de ellas también tienen página. Puedes añadir aplicaciones desde el mercado con un clic o subir tu propio archivo.

Como todos los módulos pasan por un único registro, un contacto es el mismo contacto en CRM, Ventas y Facturación, y cada módulo obtiene la misma API, las mismas pantallas, los mismos permisos y las mismas reglas de privacidad. Consulta [Aplicaciones y módulos](/docs/concepts/apps-and-modules/) y la [lista de aplicaciones](/apps/).

## Mercado

El mercado es un host estático que ofrece un `index.json` y un `obop.toml` por paquete. El catálogo incluido viene dentro del programa; también puedes apuntar una instancia a tu propio host. Cada descarga se valida igual que una subida. Consulta [Mercado](/marketplace/).

## Permisos

Los grupos de permisos, como `crm.user` o `invoicing.manager`, se asignan a modelos, campos y acciones. Las personas pertenecen a grupos; los tokens de agente tienen un subconjunto de los grupos de su propietario. Consulta [Grupos de permisos](/docs/concepts/permission-groups/).

## Clases de datos y enmascaramiento

Cada campo declara una clase de datos (ninguna, directorio público, interna, RR. HH. confidencial, categoría especial, financiera, secreta) y si es un dato personal. Las personas ven los valores según sus permisos, salvo los campos de clase secreta, que nunca se devuelven. Los agentes ven marcadores (tokens) en lugar de los datos personales y no ven en absoluto las clases sensibles; pueden devolver un marcador para referirse a un valor sin verlo. Consulta [Clases de datos y enmascaramiento](/docs/concepts/data-classes-and-masking/).

## Flujos de trabajo y aprobaciones

Los cambios de estado son acciones con nombre. Una acción puede requerir un grupo más estricto y puede requerir aprobación. Un agente solo puede proponer una acción que requiera aprobación: el servidor devuelve un plan y no cambia nada hasta que una persona lo aprueba. Tampoco puede eliminar registros por su cuenta: solo puede proponerlo. Consulta [Flujos de trabajo y aprobaciones](/docs/concepts/workflows-and-approvals/).

## Cuatro formas de acceder, los mismos comandos

| Acceso         | Para                        | Cómo                                                                                                                |
| -------------- | --------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| Aplicación web | Personas                    | Generada a partir de las descripciones de los módulos: listas, tableros, formularios.                               |
| REST           | Scripts, servicios, agentes | `POST /api/{model}/{command}` con un bearer token. [Referencia REST](/docs/reference/rest-api/)                     |
| MCP            | Agentes de IA               | `obop mcp` sobre stdio o `/mcp` sobre HTTP, una herramienta por comando. [Conectar mediante MCP](/docs/agents/mcp/) |
| CLI            | Shells y cron               | `obop call model command key=value`. [Referencia de la CLI](/docs/reference/cli/)                                   |

Todas llaman al mismo despachador, por lo que las comprobaciones de permisos, el enmascaramiento y las aprobaciones son idénticos.

## Antes de la puesta en marcha

Comprueba los permisos, el almacenamiento y la configuración.

- Los paquetes pueden validar un entero con WebAssembly o enviar campos seleccionados a una aplicación remota mediante un webhook HTTPS firmado. El operador debe autorizar cada comando para esa versión del paquete. Los componentes requieren un entorno aislado.
- En CRM, Ventas y Facturación, el propietario y los roles de gestión determinan quién ve cada registro. Las líneas heredan el acceso del pedido o la factura. Los directorios y libros contables se comparten por rol. Asigna los registros antiguos al actualizar.
- El historial indica quién cambió qué campos y cuándo. Necesitas permisos de lectura vigentes para el registro y cada campo. Solo se guardan y muestran los valores anteriores y nuevos de campos almacenados de selección, sí/no o números enteros de clase `none` sin datos personales. De los demás campos solo se muestra el nombre. Los agentes no ven valores en el historial. Se omiten las lecturas ordinarias. El registro de seguridad recoge los eventos de cuenta por separado.
- Con `api.export_owner`, el propietario puede exportar registros y archivos tras volver a iniciar sesión. Protege el archivo. Cada lista admite hasta 20 000 filas en CSV. Usa copias cifradas para restaurar los datos. Sin `OBOP_SECRET_KEY`, `obop backup --plain` puede incluir la clave generada.
- El plano de control programa copias diarias cuando el operador define `OBOP_INSTANCE_BACKUP_DIR`. Usa almacenamiento persistente, guarda las claves por separado y prueba la restauración.

La [hoja de ruta](/roadmap/) indica qué está hecho y qué no.
