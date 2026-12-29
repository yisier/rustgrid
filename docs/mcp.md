# Servidor MCP de RustGrid: análisis y propuesta

Estado: propuesta para aprobación. Todavía no hay código.

## Caso de uso

Los agentes de IA (Claude Code, Codex y otros) se ejecutan en un servidor RedHat. Las bases de datos
solo son alcanzables desde ese servidor. RustGrid, en el equipo de escritorio, ya instala allí
`rustgrid-server` y ejecuta los drivers por SSH. Se busca que los agentes consulten esas mismas bases
sin depender de que el escritorio esté encendido.

```
Escritorio                         Servidor RedHat
RustGrid ──── SSH ────►  rustgrid-server stdio ──┐
                                                 ├──► bases de datos
             Claude Code / Codex                 │
                    └─ stdio ─► rustgrid-server mcp
```

## Alternativas

| Opción | Ventaja | Inconveniente |
|---|---|---|
| **A. `rustgrid-server mcp` en el servidor, por stdio** | Mismo binario y drivers; sin puertos; funciona con el escritorio apagado | Necesita su propia configuración y credenciales en el servidor |
| B. MCP en el escritorio | Reutiliza las conexiones guardadas | Los agentes del servidor tendrían que llegar al escritorio; inviable si está apagado |
| C. Servicio HTTP permanente en el servidor | Varios clientes; aísla las credenciales del agente | Puerto, autenticación, servicio del sistema y permisos de administración |

**Recomendación: A**, con un diseño que permita pasar a C. La especificación MCP define los
transportes stdio y Streamable HTTP, y los agentes que corren en el servidor pueden iniciar un proceso
local. El mismo modo sirve en el escritorio para agentes locales.

El modo `stdio` actual **no** sirve como MCP: usa un protocolo propio, exige la misma versión en ambos
extremos y expone todas las operaciones, incluidas las de escritura. MCP será un modo separado.

## Riesgo principal: el agente y las credenciales

Un agente con terminal que corre con el mismo usuario de Linux que el MCP puede leer cualquier archivo
de ese usuario. Permisos `0600` y cifrado con la llave al lado **no** lo impiden. El agente también
podría conectarse a la base por su cuenta y saltarse los controles del MCP.

Por orden de eficacia:

1. **Cuenta de base de datos propia para agentes, solo lectura** y limitada a los esquemas necesarios.
   Es la única protección que se mantiene aunque el agente obtenga la contraseña. Requisito para
   producción.
2. Ejecutar el MCP con otro usuario de Linux (opción C, o una regla `sudo` limitada a ese comando).
3. Controles dentro del MCP (siguiente sección): evitan errores, no a un agente malintencionado.

La comprobación existente `rustgrid_core::read_only` acepta solo sentencias que el analizador reconoce
como lectura. Su propia documentación aclara que no es un aislamiento de seguridad: una consulta puede
invocar funciones con efectos, y en SQL Server `OPENQUERY`/`OPENROWSET` alcanzan otros servidores. El
modo MCP debe rechazar además esas funciones.

## Herramientas propuestas (versión 1, solo lectura)

| Herramienta | Uso |
|---|---|
| `list_connections` | Nombres y motor; nunca host, usuario ni contraseña |
| `list_schemas`, `list_tables` | Navegar por base y esquema |
| `describe_table` | Columnas, tipos, llaves, índices y comentarios |
| `query` | Una sentencia de lectura, con base y esquema opcionales |
| `explain` | Plan de ejecución, sin ejecutar la consulta |

- Sin herramientas de escritura en la versión 1. Si se agregan, serán herramientas distintas,
  desactivadas por conexión y con confirmación humana.
- Límites por defecto: 100 filas (máximo 1.000), 30 segundos y 40.000 caracteres por respuesta, con
  aviso cuando se recorta. Claude Code limita por defecto cada resultado a 25.000 tokens.
- La cancelación debe detener la consulta en la base, no solo dejar de esperar.
- Los datos devueltos pueden contener texto que intente dar órdenes al agente. Se entregan
  delimitados como datos, y por eso conviene no combinar lectura y escritura en la misma sesión.

## Datos personales

Lo que devuelve una consulta sale hacia el proveedor del modelo de IA. Por conexión habrá:

- Lista de esquemas y tablas permitidos. Vacía significa **ninguno**.
- Columnas bloqueadas (teléfono, correo, dirección) y enmascaradas (documento: `…1234`), configurables
  por nombre o patrón.
- `SELECT *` devuelve la columna enmascarada.

El enmascaramiento por nombre de columna no es infalible: un alias, una concatenación o una función
puede ocultar el origen. Por eso, con reglas activas, `query` se limitará a columnas cuyo origen se
pueda determinar y rechazará el resto. La protección sólida son vistas en la base que ya excluyan esos
datos, con permisos solo sobre ellas.

Registro de auditoría local: fecha, conexión, sentencia, filas y duración. No guarda resultados; los
literales de las sentencias se omiten porque pueden contener datos personales.

## Configuración

Archivo propio en el servidor, `~/.config/rustgrid/mcp.json`, independiente del escritorio. Las
contraseñas no van en ese archivo ni en la configuración del agente.

1. En RustGrid, menú de la conexión → **Disponible para agentes de IA…**
2. Elegir nombre, cuenta de solo lectura, esquemas permitidos y columnas protegidas.
3. RustGrid copia por la sesión SSH existente la definición y la contraseña de **esa** cuenta, y
   muestra el comando que registra el servidor en cada agente.

Nunca se copian automáticamente las demás conexiones ni sus contraseñas. **Retirar acceso** borra la
entrada del servidor.

El binario se instala hoy con un nombre que incluye versión y huella. El MCP necesita una ruta estable:
un enlace `~/.rustgrid_server/rustgrid-mcp` que se actualiza al instalar. En equipos con `noexec` o
fapolicyd, un administrador lo ubica en una ruta permitida, igual que el servidor actual.

Registro en los agentes:

```bash
claude mcp add --transport stdio rustgrid -- ~/.rustgrid_server/rustgrid-mcp mcp
```

```toml
# ~/.codex/config.toml
[mcp_servers.rustgrid]
command = "/home/USUARIO/.rustgrid_server/rustgrid-mcp"
args = ["mcp"]
```

## Implementación

- Crate `rustgrid-mcp` sobre `rustgrid_core::{Driver, Connection}`, sin código por motor, con el SDK
  oficial de Rust (`rmcp`). Antes de adoptarlo hay que confirmar licencia, versión y aumento de tamaño.
- `rustgrid-server mcp` lo inicia. Stdout solo lleva mensajes MCP; los registros van a stderr. El
  proceso termina al cerrarse stdin.
- Conexiones abiertas al primer uso y cerradas por inactividad.
- Depende de `camilogato/feature-remote-ssh-server`, que contiene `rustgrid-server`.

| Fase | Entrega |
|---|---|
| 1 | Modo `mcp` de solo lectura, configuración manual, límites, listas de permitidos, auditoría |
| 2 | Alta y retiro desde RustGrid por SSH |
| 3 | Columnas protegidas y enmascaradas |
| 4 | Opcional: servicio con usuario separado (opción C) y escritura con aprobación |

Hasta la fase 3, usar solo bases de desarrollo o vistas sin datos personales.

## Decisiones pendientes

1. ¿Existe o se puede crear una cuenta de solo lectura para agentes en SQL Server?
2. ¿Los agentes corren con el mismo usuario de Linux con el que se conecta RustGrid?
3. ¿Qué proveedores de IA están autorizados para recibir datos de estas bases?

## Fuentes

- Especificación MCP, revisión 2026-07-28: https://modelcontextprotocol.io/specification/latest
- SDK de Rust: https://github.com/modelcontextprotocol/rust-sdk
- Claude Code: https://code.claude.com/docs/en/mcp
- Codex: https://developers.openai.com/codex/mcp
