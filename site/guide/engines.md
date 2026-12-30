# Supported engines

RustGrid ships native drivers plus one generic ODBC driver, all behind the same UI. Each driver declares what it can do, so actions an engine cannot perform are hidden instead of failing at the end.

![Choose an engine when creating a connection](./assets/en/engines.png)

## Engines and capabilities

| Connection | Server versions | What you get |
| --- | --- | --- |
| **MySQL / MariaDB** | MySQL 5.1+ / MariaDB 10.0+ | Tables, views, stored functions and procedures, accounts and privileges, sequences (MariaDB only), table designer and `.rgbak` backup. |
| **PostgreSQL** | 9.3+ | Schemas, tables, views, functions / procedures, sequences, roles and ACLs, table designer, extension management and backup. Object names are schema-qualified. |
| **SQL Server** | 2008 R2+ | Schemas, tables, views, procedures / functions, sequences (2012+), logins and roles, table designer and backup. Windows authentication is available in Windows builds. |
| **Oracle** | 19c+ (19c / 21c / 26ai tested) | Schemas, tables, views, functions / procedures / packages / triggers, sequences, users and roles, designer and backup. Connect with a service name, SID or TNS alias. |
| **SQLite** | SQLite 3.x; SQLCipher 3–4 | A single database file, including SQLCipher 4 and SQLCipher 3 encryption. No server accounts, routines or events. |
| **ClickHouse** | 23.9+ | Databases, tables and views over the HTTP interface. The grid is read-only; the designer edits fields, defaults and comments. |
| **Redis** | 2.8+ (streams 5.0+, ACL 6.0+) | Numbered databases, key namespaces, strings, hashes, lists, sets, sorted sets and streams. Every key opens its own page with TTL and memory. |
| **MongoDB** | 3.6+ | Databases, collections and documents. One document is one grid row, `_id` is the key, the row form has a JSON view, and a **Table / JSON** switch shows the current page as a whole-page JSON document view. |
| **ODBC** | Depends on the installed driver | Any installed ODBC driver. Db2 and DuckDB specifics are built in (connection attributes, paging, schema-qualified names, primary keys); the table designer and sequences are available for Dameng DM8. |

Version notes:

- **SQL Server** supports **2008 R2 and newer** (engine 10.50+); sequences require 2012+.
  SQL Server 2008 R2 / 2012 only offer TLS 1.0/1.1 by default: with TLS/SSL off, a failed
  login-only TLS handshake automatically falls back to an unencrypted login (the same as choosing
  Encryption → No encryption), so legacy servers connect without extra setup. On servers before
  2012 paging uses `ROW_NUMBER()`, object drops and backup/restore use `OBJECT_ID` guards instead of
  `DROP … IF EXISTS` (SQL Server 2016+ syntax), and spatial result-type probing skips the 2012+ DMV.
- **ClickHouse** 23.9 is the minimum for the designer's table-comment edit
  (`ALTER TABLE … MODIFY COMMENT`). Older servers can still be browsed, queried and exported.
- **Redis** works over RESP2 from 2.8, so that is the floor; streams need 5.0 and ACLs need 6.0.
- **MongoDB** 3.6 is the first release with `OP_MSG` and sessions, which the driver uses.
- **MySQL** 5.1 / **MariaDB** 10.0 are the oldest protocol versions the driver handles; newer
  MySQL 8.x/9.x and MariaDB 11.x are supported.
- **ODBC (Db2)** — tested against Db2 11.5.8.0 with IBM's Data Server Driver for ODBC and CLI
  (Linux x64, unixODBC). Paging uses the SQL:2008 `OFFSET … FETCH NEXT` form (Db2 11.1+ syntax);
  server versions older than 11.5.8.0 were not tested.
- **ODBC (DuckDB)** — tested with the DuckDB ODBC 2.0.1.0 driver: it reads database files with
  storage versions 64–69, covering DuckDB v0.9.2 (verified minimum) through v1.5.6. Files created
  by v0.8.1 and older (storage version 51) are rejected by DuckDB itself.

The generic ODBC driver is a fallback for engines without a native Rust driver — DB2, Dameng (达梦), DuckDB and others. It reads the engine from the connection's `odbc.engine` setting and then uses that engine's quoting, paging and literal rules.

## Spatial fields

- Geometry columns from MySQL/MariaDB, PostGIS, SQL Server (`geometry` / `geography`) and ClickHouse decode into readable WKT (with their SRID) and are shown as WKT in the grid. Spatial-typed columns that store WKT, EWKT or hex EWKB as text — including SQLite and ODBC results — are recognised too.
- The **Edit** panel's **Geometry** tab plots the value natively (no map tiles or embedded browser), auto-fit to its bounds: points, lines, polygons with holes, multi-geometries and collections. It shows the geometry type and SRID, offers **Swap X/Y** and **Copy WKT**, and swaps X/Y automatically for geographic SRIDs whose coordinates use MySQL/MariaDB's latitude/longitude order (a note says when that happened; **Swap X/Y** toggles it).
- `.sql` export and `.rgbak` backup write spatial values with the engine's own spatial constructor (for example `ST_GeomFromText`, `ST_GeomFromEWKT` or `geometry::STGeomFromText`). SQLite BLOBs and Oracle object types are not decoded.

## How the tree differs

- **Schema engines** — SQL Server, PostgreSQL and Oracle show database → schema → tables / views / functions / queries / backups.
- **Schema-less engines** — MySQL, MariaDB and SQLite go straight from database to objects.
- **Redis** replaces SQL categories with namespace folders, and a database row itself is the all-keys view. See [Redis](./redis.html) for the key pages and their editors.
- **MongoDB** names objects **collections** and replaces the SQL designer with a collection dialog.

## Capability-driven UI

The Users, Functions, Sequences, Backups and designer tabs only appear when the current connection's engine supports them (and, for per-database lists such as Functions, when a database is open); unusable main tabs are hidden from the toolbar instead of shown disabled. The same rule hides edit actions on a read-only grid:

- ClickHouse has no unique row key, so update / delete are refused and the edit actions are hidden. Import still works.
- A query result that maps to one table is editable; one that joins several tables is read-only and opens the same Edit panel read-only (double-click opens a read-only in-place field).
- Redis key pages have their own editors instead of the SQL grid; streams and ReJSON keys are read-only.
- PostgreSQL databases offer **Extensions...** in their context menu for installing, updating, relocating, commenting on and dropping database extensions. See [Extensions](./extensions.html).

## Connection fields

Each driver declares its own connection form. The General page carries the standard host / port / user / password fields, and the engine adds what it needs: Oracle's service name, SID or TNS alias; SQL Server authentication and application name; SQLite's file path and encryption mode; Redis's key limit; MongoDB's auth database; ClickHouse's HTTP / HTTPS port.

See [Connections](./connections.html) for the form, TLS and tunnel pages, and [Table designer](./table-designer.html) for the per-engine designer tabs.
