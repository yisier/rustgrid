# MCP de RustGrid: análisis y propuesta

Estado: fase 1 implementada. RustGrid conecta por SSH las conexiones remotas habilitadas y muestra
su estado y los comandos de instalación en la barra inferior.

## Objetivo

Que un agente de IA (Claude Code, Codex u otro cliente MCP) use **RustGrid**: crear consultas,
ejecutarlas, leer el resultado y organizarlas. El usuario ve en la aplicación lo que hace el agente.
No es un acceso independiente a la base de datos.

## Caso de uso

RustGrid corre en el escritorio. Los agentes corren en un servidor RedHat, con el mismo usuario de Linux
que RustGrid usa por SSH. El agente necesita alcanzar la aplicación desde el servidor.

```
Escritorio                             Servidor RedHat
┌──────────────┐    SSH (saliente)    ┌───────────────────────────┐
│ RustGrid     │ ───────────────────► │ rustgrid-server bridge    │
│ (atiende MCP)│                      │        │ socket Unix 0600 │
└──────────────┘                      │ rustgrid-server mcp       │
                                      │        │ stdio            │
                                      │ Claude Code / Codex       │
                                      └───────────────────────────┘
```

1. Al activar **Permitir agentes de IA**, RustGrid abre por SSH un proceso `bridge`, que crea un
   socket Unix solo accesible para ese usuario.
2. El agente inicia `rustgrid-server mcp`, que une su entrada y salida estándar con ese socket.
3. Las peticiones llegan a RustGrid, que las ejecuta con sus conexiones y devuelve el resultado.

No se abren puertos en ningún equipo y no se guardan contraseñas nuevas en el servidor. El canal local
para agentes en el mismo escritorio queda fuera de esta fase.

**Limitación:** RustGrid debe estar abierto y conectado. Si no lo está, `rustgrid-server mcp` responde
con un error que lo explica. Funcionar con la aplicación cerrada exigiría guardar en el servidor las
consultas y las credenciales; queda fuera de esta propuesta.

## Herramientas

| Herramienta | Acción en RustGrid |
|---|---|
| `list_workspaces`, `list_connections` | Lo que el usuario habilitó para agentes; sin host, usuario ni contraseña |
| `list_schemas`, `list_tables`, `describe_table` | Navegar la estructura |
| `list_queries`, `read_query` | Consultar la biblioteca de consultas |
| `create_query`, `update_query` | Crear o modificar una consulta y mostrarla en una pestaña |
| `check_query` | Errores de sintaxis en `SELECT`, `WITH`, `INSERT`, `UPDATE` y `DELETE`, sin ejecutar, y si requerirá aprobación |
| `run_query` | Ejecutar en una pestaña visible, con conexión, base y esquema |
| `read_result` | Leer el resultado por páginas, o esperar una ejecución pendiente |
| `cancel_query` | Detener una ejecución |

`update_query` no sobrescribe cambios sin guardar del usuario ni un archivo modificado después de que
el agente lo leyó. No hay herramienta para borrar consultas en la primera versión.

## Controles

- **Desactivado por defecto.** Se habilita por conexión; las demás no son visibles para el agente.
- **Lecturas simples**: se ejecutan directamente. Deben superar `rustgrid_core::read_only` y un control
  más estricto (`app/mcp/access.rs`): solo funciones conocidas sin efectos y sin construcciones que los
  motores interpretan de forma distinta (barras invertidas, comentarios `/* */`, `$$`).
- **Todo lo demás**, incluido lo que no se puede clasificar: RustGrid muestra la sentencia y la conexión,
  y espera la aprobación del usuario. Sin respuesta en 120 segundos, se rechaza. Se ejecuta exactamente el
  texto mostrado, y solo si el permiso y la conexión siguen siendo los mismos.
- Las consultas del agente se abren en una pestaña visible sin quitar el foco al usuario.
- Límites: 100 filas por página (máximo 1000), 10.000 filas legibles por resultado y 40.000 caracteres
  por respuesta, con aviso si se recorta. Una llamada espera 30 segundos (máximo 50); si la consulta no
  terminó, el agente recibe un identificador para seguir esperando o cancelarla. Cancelar descarta el
  resultado y detiene las sentencias siguientes; el servidor puede terminar la que estaba en curso.
- Indicador visible en la barra inferior mientras la función está habilitada, panel con estado por
  servidor SSH, cantidad de agentes y controles para reintentar o desconectar. El panel incluye
  comandos copiables para Claude Code y Codex.
- El contenido de las tablas se entrega como datos: puede incluir texto que intente dar órdenes al
  agente. La aprobación de escrituras limita ese riesgo.

## Riesgos

- `read_only` evita escrituras accidentales; no es un aislamiento. Una lectura puede invocar funciones
  con efectos. Para bases de producción se recomienda una cuenta de base de datos de solo lectura.
- Agente y RustGrid comparten usuario de Linux. Cualquier proceso de ese usuario puede usar el socket, y
  podría inspeccionar los procesos `rustgrid-server` que reciben credenciales. La aprobación en el
  escritorio protege las operaciones hechas por MCP, no ese acceso directo.
- Los resultados que lee el agente se envían a su proveedor de IA. Por conexión se podrán bloquear
  columnas (teléfono, correo, dirección) y enmascarar otras (documento: `…1234`). El control por nombre
  de columna no es infalible ante alias o expresiones; las vistas sin esos datos son más seguras.

## Registro en los agentes

El binario se instala con un nombre que incluye versión y huella, así que se añadirá un enlace estable:

```bash
claude mcp add --transport stdio rustgrid -- ~/.rustgrid_server/rustgrid-mcp mcp
```

```toml
# ~/.codex/config.toml
[mcp_servers.rustgrid]
command = "/home/USUARIO/.rustgrid_server/rustgrid-mcp"
args = ["mcp"]
```

RustGrid mostrará estos comandos listos para copiar.

## Estado de implementación

- `rustgrid-server bridge` crea `~/.rustgrid_server/rustgrid-mcp.sock` con permisos privados,
  rechaza enlaces simbólicos y transporta tramas versionadas de hasta 1 MiB. Un bridge nuevo reemplaza
  al anterior, que tras un corte de red puede seguir vivo en el servidor; el reemplazado no se reconecta.
- Un agente solo ve las conexiones habilitadas que se ejecutan en su mismo servidor SSH.
- `rustgrid-server mcp` conecta stdio MCP al socket. Si no existe, responde con un error JSON-RPC
  explicando que RustGrid debe estar abierto. `stdio` conserva su comportamiento anterior.
- Para conexiones remotas con **Permitir agentes de IA** activado, RustGrid mantiene un bridge SSH
  por destino remoto compartido. Al cerrar la última conexión del destino, lo cierra; si se pierde,
  vuelve a intentar con pausas crecientes. Un fallo inicial queda visible y requiere reintento manual.
- El panel inferior muestra destinos, errores y cantidad de agentes. **Desconectar** cierra el bridge
  de ese destino. Copia uno de los comandos del panel y úsalo en el servidor donde corre el agente.
- RustGrid publica las 13 herramientas mediante `rmcp` 3.17.1 (Apache-2.0, MSRV 1.88), con permiso por
  conexión. Las pruebas usan un cliente MCP real contra la aplicación y SQLite.
- La fase depende de `camilogato/feature-remote-ssh-server`, `-sql-editor`, `-query-library` y
  `-workspaces`.

| Fase | Entrega |
|---|---|
| 1 | Canal por SSH, permisos por conexión, crear, revisar, ejecutar y leer; aprobación de escrituras |
| 2 | Columnas bloqueadas y enmascaradas, registro de actividad consultable |
| 3 | Agentes en el mismo escritorio |

Hasta la fase 2, usar bases de desarrollo o vistas sin datos personales.

## Alternativa descartada

Un MCP autónomo en el servidor, con sus propias conexiones, funcionaría con el escritorio apagado. Se
descarta porque no controla la aplicación, y porque obliga a guardar credenciales donde el agente, con
el mismo usuario, puede leerlas.

## Fuentes

- Especificación MCP, revisión 2026-07-28: https://modelcontextprotocol.io/specification/latest
- SDK de Rust: https://github.com/modelcontextprotocol/rust-sdk
- Claude Code: https://code.claude.com/docs/en/mcp
- Codex: https://developers.openai.com/codex/mcp
