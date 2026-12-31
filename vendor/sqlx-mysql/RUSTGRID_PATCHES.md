# sqlx-mysql 0.9.0, patched for RustGrid

This is the published `sqlx-mysql` 0.9.0 crate (crates.io checksum
`90b8020fe17c5f2c245bfa2505d7ef59c5604839527c740266ad2214acebea27`), wired in through
`[patch.crates-io]` in the root `Cargo.toml`. The first commit that added this directory imports
it verbatim; every change since is listed here. Licence: MIT OR Apache-2.0 (the files alongside).

## Changes

1. **Login to servers without pluggable authentication** (`src/connection/establish.rs`).
   MySQL before 5.5.7 names no auth plugin in its handshake. Upstream then sends an empty auth
   response even when a password is set, and the server answers
   `Access denied ... (using password: NO)`. When the server supports
   `CLIENT_SECURE_CONNECTION` (4.1+), the handshake now falls back to the `mysql_native_password`
   scramble those servers expect.
2. **A clear error for pre-4.1 password hashes** (same file). A lone `0xfe` reply is the server
   asking for the insecure `mysql_old_password` scheme; it is reported as such instead of as an
   undecodable auth-switch packet.
3. **`utf8` instead of `utf8mb4` on servers older than 5.5** (`src/options/connect.rs`). The
   post-connect `SET NAMES utf8mb4` fails there with "Unknown character set". Only the default
   charset is replaced, only when no collation was chosen, and only by major.minor (MariaDB 10+
   reports `5.5.5-10.x.y-MariaDB`).
4. A decode test for a MySQL 5.1-style handshake (`src/protocol/connect/handshake.rs`).
5. **Multiple statements on servers older than 5.5** (`src/connection/establish.rs`). Their
   greeting carries only the lower 16 capability bits, so masking the client's flags with it
   dropped `CLIENT_MULTI_STATEMENTS` / `CLIENT_MULTI_RESULTS` (which every 4.1+ server supports)
   and a two-statement script failed with error 1064. They are kept for such greetings.
6. **Never negotiate `CLIENT_DEPRECATE_EOF`** (`src/connection/stream.rs`). MySQL-protocol
   middlewares such as UDAL/TeleDB's DBProxy advertise the capability but still terminate a
   result set's column metadata with a plain OK packet. sqlx assumes the terminator is omitted
   under that capability, reads the OK packet as the first text row, and fails with
   `buffer exhausted when reading data for column ...` (issue #56). MariaDB Connector/C, which
   Navicat uses, does not implement this capability and always reads classic EOF packets, so the
   proxy works with it. Classic EOF is supported by every MySQL/MariaDB version; the only loss is
   a one-packet optimization.
7. **`COM_INIT_DB` for selecting the database** (`src/connection/mod.rs`,
   `src/protocol/text/query.rs::InitDb`). `mysql_select_db` (MariaDB Connector/C, used by
   Navicat) sends this command; a `USE` statement goes through a middleware's SQL parser, which
   can rewrite catalog statements (`information_schema.tables` becomes `<database>.tables`, error
   3013). `MySqlConnection::select_database` exposes the command to the driver.
8. **The greeting's full version string** (`src/connection/{stream,establish,tls,mod}.rs`). sqlx
   parses the greeting into a `(major, minor, patch)` tuple and drops the vendor suffix.
   `MySqlConnection::server_version_string` keeps the whole string (`5.7.21-UDAL-DBPROXY-...`) so
   a driver can recognise a middleware without a `SELECT VERSION()` round trip. RustGrid uses it
   in `after_connect` to put UDAL/TeleDB's DBProxy on the text protocol before the first
   statement: the DBProxy never clears its session-wide `prepared` flag, and after one
   `COM_STMT_PREPARE` every later text query comes back as binary rows (`buffer exhausted ...`,
   issue #56). Not negotiating `CLIENT_DEPRECATE_EOF` (change 6) is necessary but not sufficient.
9. **`SET NAMES` in a statement of its own** (`src/options/connect.rs`). OceanBase 3.2.4's
   parser accepts `SET NAMES ...` only as a whole statement, not as one item of the login's
   comma-separated `SET sql_mode=...,NAMES utf8mb4`, and rejects it with
   `1064 (42000) ... near 'utf8mb4;'` (issue #62). The other session options keep their combined
   statement; the login is one round trip longer.
10. **Optional login settings may be rejected without failing the connection** (same file, plus
    `src/connection/{mod,establish}.rs`). OceanBase 3.x also rejects the `sql_mode` item itself —
    no subquery and no `NO_ENGINE_SUBSTITUTION` mode — with `1235`/`1064`. A server-side error from
    that statement is now logged and skipped; the `SET NAMES` statement that follows is still
    required, so a dead connection still fails the login. `MySqlConnection::session_settings_rejected`
    exposes the rejection, and RustGrid uses it to put the pool on the text protocol: such a server
    (OceanBase 3.x) also disables `COM_STMT_PREPARE` (issue #62).
11. **Auth-switch nonce is kept for the follow-up exchange** (`src/connection/establish.rs`,
    upstream sqlx 0.9.1). An `AuthSwitchRequest` carries a fresh 20-byte nonce; the old code only
    used it for the switch response's scramble and shadowed the binding, so a later
    `caching_sha2_password` full authentication (non-TLS RSA exchange) XOR-encrypted the password
    with the greeting's stale nonce and the server rejected the password (issue #165).
12. **Empty passwords and malformed plugin packets** (`src/connection/auth.rs`, upstream sqlx
    0.9.1). `mysql_native_password` / `caching_sha2_password` now answer an empty password with an
    empty auth response (including after an auth switch), and a `caching_sha2_password` packet
    shorter than two bytes is rejected as a protocol error instead of panicking. The same file
    also accepts plugin data that is not wrapped in the MySQL `AuthMoreData` `0x01` prefix
    (MariaDB's `caching_sha2_password` and some proxies send a bare `0x03`/`0x04` status and an
    unprefixed PEM public key).

## Removing it

Once an sqlx release contains equivalent fixes, delete this directory, the `[patch.crates-io]`
entry and the `exclude` line in the root `Cargo.toml`, and run `cargo update -p sqlx-mysql`.
