//! Exercise SQLx's real login path against a small MySQL wire-protocol fixture. This verifies the
//! commands sent before `after_connect` (it is not a StarRocks emulator) and the text-protocol
//! fallback for MySQL-protocol proxies that reject server-side prepares.
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::Duration;

use rustgrid_core::{
    ConnectionConfig, Driver, DriverId, FilterCondition, FilterNode, FilterOperator, ObjectKind,
    PageRequest, RowInsert, RowUpdate, TlsMode,
};
use rustgrid_mysql::{MariaDbDriver, MysqlDriver};

fn read_packet(stream: &mut TcpStream) -> Vec<u8> {
    let mut header = [0; 4];
    stream.read_exact(&mut header).expect("packet header");
    let len = u32::from_le_bytes([header[0], header[1], header[2], 0]) as usize;
    let mut payload = vec![0; len];
    stream.read_exact(&mut payload).expect("packet payload");
    payload
}

fn write_packet(stream: &mut TcpStream, sequence: u8, payload: &[u8]) {
    let len = (payload.len() as u32).to_le_bytes();
    stream
        .write_all(&[len[0], len[1], len[2], sequence])
        .unwrap();
    stream.write_all(payload).unwrap();
}

const OK: &[u8] = &[0, 0, 0, 2, 0, 0, 0];
const EOF: &[u8] = &[0xfe, 0, 0, 2, 0];

/// Whether `sql` is a logged prepare other than the driver's one-shot `SELECT 1`, which
/// `after_connect` sends to recognise MyCat by the way it rejects `COM_STMT_PREPARE`.
fn is_unexpected_prepare(sql: &str) -> bool {
    sql.starts_with("PREPARE") && sql != "PREPARE SELECT 1"
}

fn serve(listener: TcpListener, reject_sql_mode: bool, oceanbase: bool) -> Vec<String> {
    let (mut stream, _) = listener.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    // Protocol 4.1, secure connection, plugin authentication, multi-statements/results.
    // Deliberately omit TLS and DEPRECATE_EOF to keep the fixture small.
    let capabilities: u32 = 1 | 0x200 | 0x8000 | 0x20000 | 0x40000 | 0x80000;
    let mut greeting = b"\x0a8.0.33\0\x01\0\0\0abcdefgh\0".to_vec();
    greeting.extend_from_slice(&(capabilities as u16).to_le_bytes());
    greeting.push(45);
    greeting.extend_from_slice(&[2, 0]);
    greeting.extend_from_slice(&((capabilities >> 16) as u16).to_le_bytes());
    greeting.push(21);
    greeting.extend_from_slice(&[0; 10]);
    greeting.extend_from_slice(b"ijklmnopqrst\0mysql_native_password\0");
    write_packet(&mut stream, 0, &greeting);
    let _login = read_packet(&mut stream);
    write_packet(&mut stream, 2, OK);

    let mut queries = Vec::new();
    loop {
        let packet = read_packet(&mut stream);
        match packet[0] {
            1 => break,                             // COM_QUIT
            14 => write_packet(&mut stream, 1, OK), // COM_PING (pool checkout)
            3 => {
                let sql = String::from_utf8(packet[1..].to_vec()).unwrap();
                if reject_sql_mode {
                    assert!(!sql.contains("sql_mode"), "incompatible login SQL: {sql}");
                }
                if oceanbase && sql.contains("NAMES") && sql.contains("sql_mode") {
                    // OceanBase 3.2.4's parser only accepts `SET NAMES` as a whole statement.
                    write_packet(
                        &mut stream,
                        1,
                        &error_packet(
                            1064,
                            "42000",
                            "You have an error in your SQL syntax; check the manual that \
                             corresponds to your OceanBase version for the right syntax to use \
                             near 'utf8mb4;' at line 1",
                        ),
                    );
                } else if oceanbase && sql.contains("sql_mode") {
                    // OceanBase 3.1.4 rejects the subquery and the NO_ENGINE_SUBSTITUTION mode.
                    write_packet(
                        &mut stream,
                        1,
                        &error_packet(
                            1235,
                            "0A000",
                            "subqueries or stored function calls here not supported",
                        ),
                    );
                } else if sql == "SELECT VERSION()" {
                    // The driver probes once per pool to recognise OceanBase, whose greeting
                    // does not name the engine.
                    write_result_set(&mut stream, &["VERSION()"], &[vec![Some("8.0.33")]], false);
                } else if sql == "SHOW DATABASES" {
                    write_packet(&mut stream, 1, &[1]);
                    // One VAR_STRING column, followed by one text row.
                    let mut column = b"\x03def\x00\x00\x00\x08Database\x00\x0c".to_vec();
                    column.extend_from_slice(&[45, 0, 255, 0, 0, 0, 253, 0, 0, 0, 0, 0]);
                    write_packet(&mut stream, 2, &column);
                    write_packet(&mut stream, 3, EOF);
                    write_packet(&mut stream, 4, b"\x12information_schema");
                    write_packet(&mut stream, 5, EOF);
                } else {
                    assert!(sql.starts_with("SET "), "unexpected command: {sql}");
                    write_packet(&mut stream, 1, OK);
                }
                queries.push(sql);
            }
            // The driver's MyCat probe. Any error not worded like MyCat's keeps the pool as is.
            22 => {
                assert_eq!(&packet[1..], b"SELECT 1", "only the probe may be prepared");
                write_packet(
                    &mut stream,
                    1,
                    &error_packet(1295, "HY000", "Not available in this fixture"),
                );
            }
            command => panic!("unexpected protocol command {command}; SHOW must use COM_QUERY"),
        }
    }
    queries
}

async fn commands(
    driver: &dyn Driver,
    mode: Option<&str>,
    reject_sql_mode: bool,
    oceanbase: bool,
) -> Vec<String> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || serve(listener, reject_sql_mode, oceanbase));
    let mut options = BTreeMap::new();
    if let Some(mode) = mode {
        options.insert("mysql.compatibility".to_string(), mode.to_string());
    }
    let mut config = ConnectionConfig {
        driver: DriverId::new(driver.id().as_str()),
        host: "127.0.0.1".to_string(),
        port,
        username: "root".to_string(),
        password: None,
        database: None,
        options,
        settings: Default::default(),
    };
    config.settings.tls.mode = TlsMode::Disabled;
    config.settings.connect_timeout = Some(2);
    // Confirm session initialization still runs after SQLx's own login commands.
    config.settings.init_sql = "SET @rustgrid_probe = 1".to_string();
    let connection = driver.connect(&config).await.expect("connect to fixture");
    let databases = connection.list_databases().await.expect("list databases");
    assert_eq!(databases[0].name, "information_schema");
    connection.close().await.unwrap();
    server.join().expect("wire-protocol fixture")
}

#[tokio::test]
async fn starrocks_skips_sql_mode_but_keeps_other_initialization() {
    let queries = commands(&MysqlDriver::new(), Some("starrocks"), true, false).await;
    assert_eq!(queries[0], "SET NAMES utf8mb4;");
    assert_eq!(queries[1], "SELECT VERSION()");
    assert_eq!(queries[2], "SET @rustgrid_probe = 1");
    assert_eq!(queries[3], "SHOW DATABASES");
}

#[tokio::test]
async fn mysql_defaults_keep_both_sql_modes_and_send_names_alone() {
    for mode in [None, Some("default"), Some("unknown")] {
        let queries = commands(&MysqlDriver::new(), mode, false, false).await;
        assert!(queries[0].contains("sql_mode=(SELECT CONCAT(@@sql_mode"));
        assert!(queries[0].contains("PIPES_AS_CONCAT,NO_ENGINE_SUBSTITUTION"));
        assert!(!queries[0].contains("NAMES"));
        assert_eq!(queries[1], "SET NAMES utf8mb4;");
        // The one-shot OceanBase probe runs on ordinary MySQL too; it finds nothing.
        assert_eq!(queries[2], "SELECT VERSION()");
    }
}

#[tokio::test]
async fn oceanbase_accepts_the_login_statements() {
    // OceanBase 3.2.4 rejects `NAMES` inside the combined `SET` with error 1064, and 3.1.4
    // rejects the optional `sql_mode` item with 1235; both must still allow the login (issue #62).
    let queries = commands(&MysqlDriver::new(), None, false, true).await;
    assert!(queries[0].contains("sql_mode=(SELECT CONCAT(@@sql_mode"));
    assert!(!queries[0].contains("NAMES"));
    assert_eq!(queries[1], "SET NAMES utf8mb4;");
    assert_eq!(queries[2], "SET @rustgrid_probe = 1");
    assert_eq!(queries[3], "SHOW DATABASES");
}

#[tokio::test]
async fn mariadb_ignores_mysql_compatibility_option() {
    let queries = commands(&MariaDbDriver::new(), Some("starrocks"), false, false).await;
    assert!(queries[0].contains("PIPES_AS_CONCAT,NO_ENGINE_SUBSTITUTION"));
    assert_eq!(queries[1], "SET NAMES utf8mb4;");
    assert_eq!(queries[2], "SELECT VERSION()");
    assert!(
        MariaDbDriver::new()
            .descriptor()
            .connection_form
            .options
            .is_empty()
    );
}

// ----- UDAL/TeleDB DBProxy compatibility -----------------------------------------------------
//
// The proxy behaves like the Navicat setup: MariaDB Connector/C talks to it with the text
// protocol, selects the database with COM_INIT_DB (`mysql_select_db`), and lists tables with the
// unqualified `SHOW FULL TABLES`. Two shapes break a generic sqlx client:
//
//   * without a current database it answers `1046 ER_NO_DB_ERROR` to every statement, even a
//     fully qualified `information_schema` query;
//   * after a database is selected it answers `1047 ER_UNKNOWN_COM_ERROR` to
//     `COM_STMT_PREPARE`, rewrites a prepared `information_schema.tables` query to
//     `<database>.tables` (error 3013), and — because it advertises `CLIENT_DEPRECATE_EOF` but
//     still sends a plain OK packet after the column metadata — makes sqlx decode that OK packet
//     as the first text row (`buffer exhausted ... decoded length is 47`).
//
// The fixture emulates all of it: COM_INIT_DB sets the current database, prepared statements get
// 1047/3013, unqualified `SHOW` statements are served, and a client that requests DEPRECATE_EOF
// gets the plain-OK metadata terminator that reproduces issue #56. The patched driver must select
// the database with COM_INIT_DB, keep the catalog on the text protocol with unqualified SHOWs, and
// never negotiate DEPRECATE_EOF.

const FULL_COLUMNS: &[&str] = &[
    "Field",
    "Type",
    "Collation",
    "Null",
    "Key",
    "Default",
    "Extra",
    "Privileges",
    "Comment",
];

fn error_packet(code: u16, state: &str, message: &str) -> Vec<u8> {
    let mut payload = vec![0xff];
    payload.extend_from_slice(&code.to_le_bytes());
    payload.push(b'#');
    payload.extend_from_slice(state.as_bytes());
    payload.extend_from_slice(message.as_bytes());
    payload
}

fn push_lenenc(payload: &mut Vec<u8>, value: &[u8]) {
    assert!(
        value.len() < 251,
        "fixture values stay one-byte length-encoded"
    );
    payload.push(value.len() as u8);
    payload.extend_from_slice(value);
}

fn text_row(values: &[Option<&str>]) -> Vec<u8> {
    let mut payload = Vec::new();
    for value in values {
        match value {
            Some(text) => push_lenenc(&mut payload, text.as_bytes()),
            None => payload.push(0xfb),
        }
    }
    payload
}

fn column_packet(name: &str) -> Vec<u8> {
    let mut payload = Vec::new();
    push_lenenc(&mut payload, b"def");
    push_lenenc(&mut payload, b"");
    push_lenenc(&mut payload, b"");
    push_lenenc(&mut payload, b"");
    push_lenenc(&mut payload, name.as_bytes());
    push_lenenc(&mut payload, b"");
    payload.push(0x0c);
    payload.extend_from_slice(&45u16.to_le_bytes()); // utf8mb4_general_ci
    payload.extend_from_slice(&1024u32.to_le_bytes());
    payload.push(0xfd); // VAR_STRING
    payload.extend_from_slice(&0u16.to_le_bytes());
    payload.push(0);
    payload.extend_from_slice(&[0, 0]);
    payload
}

fn write_result_set(
    stream: &mut TcpStream,
    columns: &[&str],
    rows: &[Vec<Option<&str>>],
    deprecate_eof: bool,
) {
    let mut sequence = 1;
    write_packet(stream, sequence, &[columns.len() as u8]);
    sequence += 1;
    for name in columns {
        write_packet(stream, sequence, &column_packet(name));
        sequence += 1;
    }
    if deprecate_eof {
        // UDAL's DBProxy advertises CLIENT_DEPRECATE_EOF but still sends an OK packet as the
        // metadata terminator instead of omitting it. Upstream sqlx does not read it and then
        // decodes that OK as the first text row (`buffer exhausted ... decoded length is 47, but
        // only 4 bytes remain`, issue #56). `0x2f` is the status-flag byte that becomes the
        // bogus value length.
        write_packet(
            stream,
            sequence,
            &[0x00, 0x00, 0x00, 0x2f, 0x00, 0x00, 0x00],
        );
    } else {
        write_packet(stream, sequence, EOF);
    }
    sequence += 1;
    for row in rows {
        write_packet(stream, sequence, &text_row(row));
        sequence += 1;
    }
    write_packet(stream, sequence, EOF);
}

fn respond(
    stream: &mut TcpStream,
    sql: &str,
    deprecate_eof: bool,
    backend_version: Option<&'static str>,
) {
    if sql.starts_with("SHOW FULL TABLES") {
        write_result_set(
            stream,
            &["Tables_in_shop", "Table_type"],
            &[
                vec![Some("users"), Some("BASE TABLE")],
                vec![Some("v"), Some("VIEW")],
            ],
            deprecate_eof,
        );
    } else if sql.starts_with("SHOW FULL COLUMNS FROM") {
        if sql.contains("`flags`") {
            write_result_set(
                stream,
                FULL_COLUMNS,
                &[
                    vec![
                        Some("id"),
                        Some("int(11)"),
                        None,
                        Some("NO"),
                        Some("PRI"),
                        None,
                        Some(""),
                        Some("select,insert,update,references"),
                        Some(""),
                    ],
                    vec![
                        Some("deleted"),
                        Some("bit(1)"),
                        None,
                        Some("NO"),
                        Some(""),
                        Some("b'0'"),
                        Some(""),
                        Some("select,insert,update,references"),
                        Some(""),
                    ],
                ],
                deprecate_eof,
            );
        } else {
            write_result_set(
                stream,
                FULL_COLUMNS,
                &[
                    vec![
                        Some("id"),
                        Some("int(11)"),
                        None,
                        Some("NO"),
                        Some("PRI"),
                        None,
                        Some("auto_increment"),
                        Some("select,insert,update,references"),
                        Some(""),
                    ],
                    vec![
                        Some("name"),
                        Some("varchar(64)"),
                        Some("utf8mb4_general_ci"),
                        Some("YES"),
                        Some(""),
                        None,
                        Some(""),
                        Some("select,insert,update,references"),
                        Some("display name"),
                    ],
                ],
                deprecate_eof,
            );
        }
    } else if sql.starts_with("SHOW TABLE STATUS") {
        write_result_set(
            stream,
            &[
                "Name",
                "Engine",
                "Rows",
                "Auto_increment",
                "Update_time",
                "Data_length",
                "Comment",
            ],
            &[vec![
                Some("users"),
                Some("InnoDB"),
                Some("42"),
                Some("7"),
                None,
                Some("16384"),
                Some("account table"),
            ]],
            deprecate_eof,
        );
    } else if sql.starts_with("SHOW CREATE DATABASE") {
        write_result_set(
            stream,
            &["Database", "Create Database"],
            &[vec![
                Some("shop"),
                Some(
                    "CREATE DATABASE `shop` /*!40100 DEFAULT CHARACTER SET utf8mb4 \
                     COLLATE utf8mb4_0900_ai_ci */",
                ),
            ]],
            deprecate_eof,
        );
    } else if sql.starts_with("SHOW FUNCTION STATUS") {
        write_result_set(
            stream,
            &["Db", "Name"],
            &[vec![Some("shop"), Some("calc_total")]],
            deprecate_eof,
        );
    } else if sql.starts_with("SHOW PROCEDURE STATUS") {
        write_result_set(stream, &["Db", "Name"], &[], deprecate_eof);
    } else if sql.starts_with("SHOW EVENTS") {
        write_result_set(
            stream,
            &["Db", "Name"],
            &[vec![Some("shop"), Some("nightly_cleanup")]],
            deprecate_eof,
        );
    } else if sql.starts_with("SELECT routine_name FROM information_schema.routines") {
        write_result_set(
            stream,
            &["routine_name"],
            &[vec![Some("calc_total")]],
            deprecate_eof,
        );
    } else if sql.starts_with("SELECT event_name FROM information_schema.events") {
        write_result_set(
            stream,
            &["event_name"],
            &[vec![Some("nightly_cleanup")]],
            deprecate_eof,
        );
    } else if sql.starts_with("SELECT table_name, is_updatable FROM information_schema.views") {
        write_result_set(
            stream,
            &["table_name", "is_updatable"],
            &[vec![Some("v"), Some("YES")]],
            deprecate_eof,
        );
    } else if sql.starts_with("SELECT default_character_set_name, default_collation_name") {
        write_result_set(
            stream,
            &["default_character_set_name", "default_collation_name"],
            &[vec![Some("utf8mb4"), Some("utf8mb4_0900_ai_ci")]],
            deprecate_eof,
        );
    } else if sql == "SELECT VERSION()"
        && let Some(version) = backend_version
    {
        write_result_set(
            stream,
            &["VERSION()"],
            &[vec![Some(version)]],
            deprecate_eof,
        );
    } else if sql.starts_with("SET ")
        || sql.starts_with("SELECT ")
        || sql.starts_with("UPDATE ")
        || sql.starts_with("INSERT ")
        || sql.starts_with("DELETE ")
    {
        // Session setup or one of the text-protocol writes.
        write_packet(stream, 1, OK);
    } else {
        panic!("unexpected command: {sql}");
    }
}

fn read_packet_opt(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut header = [0; 4];
    stream.read_exact(&mut header).ok()?;
    let len = u32::from_le_bytes([header[0], header[1], header[2], 0]) as usize;
    let mut payload = vec![0; len];
    stream.read_exact(&mut payload).ok()?;
    Some(payload)
}

fn serve_connection(
    mut stream: TcpStream,
    queries: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    version: &'static str,
    deny_information_schema: bool,
    backend_version: Option<&'static str>,
) {
    // Windows may hand an accepted socket the listener's non-blocking mode down to it.
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let capabilities: u32 = 1 | 0x200 | 0x8000 | 0x20000 | 0x40000 | 0x80000 | 0x1000000;
    let mut greeting = format!("\x0a{version}\0\x01\0\0\0abcdefgh\0").into_bytes();
    greeting.extend_from_slice(&(capabilities as u16).to_le_bytes());
    greeting.push(45);
    greeting.extend_from_slice(&[2, 0]);
    greeting.extend_from_slice(&((capabilities >> 16) as u16).to_le_bytes());
    greeting.push(21);
    greeting.extend_from_slice(&[0; 10]);
    greeting.extend_from_slice(b"ijklmnopqrst\0mysql_native_password\0");
    write_packet(&mut stream, 0, &greeting);
    let Some(login) = read_packet_opt(&mut stream) else {
        return;
    };
    let mut deprecate_eof = false;
    if login.len() >= 4 {
        let flags = u32::from_le_bytes([login[0], login[1], login[2], login[3]]);
        deprecate_eof = flags & 0x0100_0000 != 0;
        queries
            .lock()
            .unwrap()
            .push(format!("LOGIN_FLAGS {flags:#x}"));
    }
    write_packet(&mut stream, 2, OK);

    // UDAL's DBProxy refuses every statement — including a fully qualified
    // `information_schema` query — with `1046 No database selected` while the session has no
    // current database. `mysql_select_db` (COM_INIT_DB) fixes it; prepared statements are then
    // rejected with 1047 (or, for an `information_schema` query, rewritten to `<db>.tables`).
    let mut current_database: Option<String> = None;
    while let Some(packet) = read_packet_opt(&mut stream) {
        match packet[0] {
            1 => break,                             // COM_QUIT
            14 => write_packet(&mut stream, 1, OK), // COM_PING
            2 => {
                // COM_INIT_DB: the command MariaDB Connector/C's mysql_select_db sends.
                let database = String::from_utf8(packet[1..].to_vec()).unwrap();
                current_database = Some(database.clone());
                write_packet(&mut stream, 1, OK);
                queries.lock().unwrap().push(format!("INIT_DB {database}"));
            }
            3 => {
                let sql = String::from_utf8(packet[1..].to_vec()).unwrap();
                if let Some(database) = sql.strip_prefix("USE ") {
                    current_database = Some(database.trim().trim_matches('`').to_string());
                    write_packet(&mut stream, 1, OK);
                } else if deny_information_schema && sql.contains("information_schema") {
                    write_packet(
                        &mut stream,
                        1,
                        &error_packet(1049, "42000", "Unknown database 'information_schema'"),
                    );
                } else if !deny_information_schema
                    && current_database.is_none()
                    && requires_database(&sql)
                {
                    write_packet(
                        &mut stream,
                        1,
                        &error_packet(
                            1046,
                            "HY000",
                            &format!("UDAL - No database selected : {sql}"),
                        ),
                    );
                } else {
                    respond(&mut stream, &sql, deprecate_eof, backend_version);
                }
                queries.lock().unwrap().push(sql);
            }
            0x16 => {
                let sql = String::from_utf8(packet[1..].to_vec()).unwrap();
                let error = if deny_information_schema && sql.contains("information_schema") {
                    // A MySQL-compatible middleware (OceanBase/MyCat) or a restricted cloud
                    // account that has no information_schema catalog at all (issue #91).
                    error_packet(1049, "42000", "Unknown database 'information_schema'")
                } else if current_database.is_none() {
                    error_packet(
                        1046,
                        "HY000",
                        &format!("UDAL - No database selected : {sql}"),
                    )
                } else if sql.contains("information_schema.tables") {
                    // UDAL rewrites `information_schema.tables` to `<current_db>.tables`.
                    error_packet(
                        3013,
                        "HY000",
                        &format!(
                            "Table '{}.tables' doesn't exist.",
                            current_database
                                .as_deref()
                                .unwrap_or_default()
                                .to_lowercase()
                        ),
                    )
                } else {
                    error_packet(1047, "08S01", "UDAL - Unknown command")
                };
                write_packet(&mut stream, 1, &error);
                queries.lock().unwrap().push(format!("PREPARE {sql}"));
            }
            command => panic!("unexpected protocol command {command}"),
        }
    }
}

/// Whether UDAL's DBProxy needs a current database to accept `sql`.
fn requires_database(sql: &str) -> bool {
    if sql == "SELECT VERSION()" {
        // The driver's one-shot backend version probe is sent before any database is selected.
        return false;
    }
    sql.starts_with("SHOW FULL")
        || sql.starts_with("SHOW TABLE STATUS")
        || sql.starts_with("SELECT ")
        || sql.starts_with("UPDATE ")
        || sql.starts_with("INSERT ")
        || sql.starts_with("DELETE ")
}

/// A proxy fixture that rejects every prepared statement with `1047 ER_UNKNOWN_COM_ERROR` and
/// serves the text protocol. The pool may open a second connection while the first one is still
/// being returned, so every accepted stream gets its own thread.
struct Proxy {
    port: u16,
    queries: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl Proxy {
    fn start() -> Self {
        Self::start_with_version("8.0.33-fixture")
    }

    fn start_denying_information_schema() -> Self {
        Self::start_with("8.0.33-fixture", true)
    }

    fn start_with_version(version: &'static str) -> Self {
        Self::start_with(version, false)
    }

    fn start_with(version: &'static str, deny_information_schema: bool) -> Self {
        Self::start_with_backend(version, deny_information_schema, None)
    }

    /// A proxy that greets with `greeting` while the real backend answers `SELECT VERSION()`
    /// with `backend_version` (a proxy hiding an older backend behind an emulated 8.x greeting).
    fn start_masquerading(greeting: &'static str, backend_version: &'static str) -> Self {
        Self::start_with_backend(greeting, false, Some(backend_version))
    }

    fn start_with_backend(
        version: &'static str,
        deny_information_schema: bool,
        backend_version: Option<&'static str>,
    ) -> Self {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let queries = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let accept_queries = Arc::clone(&queries);
        let accept_stop = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            let mut workers = Vec::new();
            loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let queries = Arc::clone(&accept_queries);
                        workers.push(thread::spawn(move || {
                            serve_connection(
                                stream,
                                queries,
                                version,
                                deny_information_schema,
                                backend_version,
                            )
                        }));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        let stopped = accept_stop.load(Ordering::Relaxed);
                        if stopped && workers.iter().all(thread::JoinHandle::is_finished) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("accept: {error}"),
                }
            }
            for worker in workers {
                worker.join().unwrap();
            }
        });
        Self {
            port,
            queries,
            stop,
            handle: Some(handle),
        }
    }

    fn stop(mut self) -> Vec<String> {
        use std::sync::atomic::Ordering;

        self.stop.store(true, Ordering::Relaxed);
        self.handle.take().unwrap().join().unwrap();
        self.queries.lock().unwrap().clone()
    }
}

async fn proxy_connection(port: u16) -> Box<dyn rustgrid_core::Connection> {
    let mut config = ConnectionConfig {
        driver: DriverId::new("mysql"),
        host: "127.0.0.1".to_string(),
        port,
        username: "root".to_string(),
        password: None,
        database: None,
        options: BTreeMap::new(),
        settings: Default::default(),
    };
    config.settings.tls.mode = TlsMode::Disabled;
    config.settings.connect_timeout = Some(2);
    MysqlDriver::new()
        .connect(&config)
        .await
        .expect("connect to the proxy fixture")
}

/// A server or account with no usable `INFORMATION_SCHEMA` — OceanBase/MyCat style MySQL-protocol
/// middlewares, a few restricted cloud accounts — answers `1049 Unknown database
/// 'information_schema'`. The catalog must then use the classic `SHOW` statements, exactly as
/// Navicat browses the same server, instead of failing the table/view list (issue #91).
#[tokio::test]
async fn catalog_falls_back_to_show_when_information_schema_is_hidden() {
    let proxy = Proxy::start_denying_information_schema();
    let connection = proxy_connection(proxy.port).await;

    let tables = connection.list_tables("shop").await.expect("list tables");
    assert_eq!(tables.len(), 2);
    assert_eq!(tables[0].name, "users");
    assert_eq!(tables[1].name, "v");
    assert_eq!(tables[1].kind, ObjectKind::View);

    let columns = connection.columns("shop", "users").await.expect("columns");
    assert_eq!(columns.len(), 2);
    assert_eq!(columns[0].name, "id");
    assert_eq!(columns[0].data_type, "int(11)");
    assert!(columns[0].primary_key);

    let statuses = connection
        .table_statuses("shop")
        .await
        .expect("table statuses");
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].0, "users");
    assert_eq!(statuses[0].1.engine.as_deref(), Some("InnoDB"));

    let routines = connection.list_routines("shop").await.expect("routines");
    assert_eq!(routines, ["calc_total"]);
    let events = connection.list_events("shop").await.expect("events");
    assert_eq!(events, ["nightly_cleanup"]);
    let infos = connection
        .list_routine_infos("shop")
        .await
        .expect("routine infos");
    assert_eq!(infos.len(), 1);
    assert_eq!(infos[0].name, "calc_total");

    let options = connection
        .database_options("shop")
        .await
        .expect("database options");
    assert_eq!(options.charset, "utf8mb4");
    assert_eq!(options.collation, "utf8mb4_0900_ai_ci");

    connection.close().await.unwrap();
    let queries = proxy.stop();
    assert!(
        queries
            .iter()
            .any(|sql| sql == "SHOW FULL TABLES FROM `shop`"),
        "the table list must fall back to the qualified SHOW: {queries:#?}"
    );
    assert!(
        queries
            .iter()
            .any(|sql| sql == "SHOW FULL COLUMNS FROM `shop`.`users`"),
        "the columns must fall back to SHOW FULL COLUMNS: {queries:#?}"
    );
    assert!(
        queries
            .iter()
            .any(|sql| sql == "SHOW TABLE STATUS FROM `shop`"),
        "the overview must fall back to SHOW TABLE STATUS: {queries:#?}"
    );
    assert!(
        queries
            .iter()
            .any(|sql| sql == "SHOW CREATE DATABASE `shop`"),
        "the database settings must fall back to SHOW CREATE DATABASE: {queries:#?}"
    );
    assert_eq!(
        queries
            .iter()
            .filter(|sql| sql.starts_with("PREPARE") && sql.contains("information_schema"))
            .count(),
        1,
        "only the first catalog read tries INFORMATION_SCHEMA: {queries:#?}"
    );
}

#[tokio::test]
async fn catalog_selects_the_database_then_falls_back_after_unknown_command() {
    let proxy = Proxy::start();
    let connection = proxy_connection(proxy.port).await;

    let tables = connection.list_tables("shop").await.expect("list tables");
    assert_eq!(tables.len(), 2);
    assert_eq!(tables[0].name, "users");
    assert_eq!(tables[0].kind, ObjectKind::Table);
    assert_eq!(tables[1].name, "v");
    assert_eq!(tables[1].kind, ObjectKind::View);

    // The session remembered the proxy, so these do not try to prepare again.
    let columns = connection.columns("shop", "users").await.expect("columns");
    assert_eq!(columns.len(), 2);
    assert_eq!(columns[0].name, "id");
    assert_eq!(columns[0].data_type, "int(11)");
    assert!(!columns[0].nullable);
    assert!(columns[0].primary_key);
    assert!(columns[0].auto_increment);
    assert_eq!(columns[1].comment, "display name");
    assert!(columns[1].nullable);

    let statuses = connection
        .table_statuses("shop")
        .await
        .expect("table statuses");
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].0, "users");
    assert_eq!(statuses[0].1.engine.as_deref(), Some("InnoDB"));
    assert_eq!(statuses[0].1.rows, Some(42));
    assert_eq!(statuses[0].1.comment.as_deref(), Some("account table"));

    connection.close().await.unwrap();
    let queries = proxy.stop();
    let prepared = queries
        .iter()
        .position(|sql| sql.starts_with("PREPARE SELECT t.table_name, t.table_type"))
        .expect("the information_schema query is tried first");
    // The first prepare answers `1046 No database selected` (UDAL). The driver must not retry
    // the prepared `information_schema` query — UDAL rewrites it to `<db>.tables` (3013). It
    // selects the database with COM_INIT_DB (what Navicat's mysql_select_db sends) and uses the
    // unqualified SHOW FULL TABLES, exactly like Navicat.
    let selected = queries
        .iter()
        .position(|sql| sql == "INIT_DB shop")
        .expect("the session selects the database with COM_INIT_DB after 1046");
    let shown = queries
        .iter()
        .position(|sql| sql == "SHOW FULL TABLES")
        .expect("the unqualified SHOW FULL TABLES is the fallback");
    assert!(prepared < selected);
    assert!(selected < shown);
    assert!(
        queries
            .iter()
            .any(|sql| sql == "SHOW FULL COLUMNS FROM `users`"),
        "the columns use the unqualified SHOW form on a proxy: {queries:#?}"
    );
    assert!(
        queries.iter().any(|sql| sql == "SHOW TABLE STATUS"),
        "the overview uses the unqualified SHOW form on a proxy: {queries:#?}"
    );
    assert_eq!(
        queries
            .iter()
            .filter(|sql| is_unexpected_prepare(sql))
            .count(),
        1,
        "the prepared catalog query is not retried after selecting the database: {queries:#?}"
    );
    let flags = queries
        .iter()
        .find_map(|sql| sql.strip_prefix("LOGIN_FLAGS "))
        .expect("the fixture records the client handshake capabilities");
    let flags = u32::from_str_radix(flags.trim_start_matches("0x"), 16).unwrap();
    assert_eq!(
        flags & 0x0100_0000,
        0,
        "CLIENT_DEPRECATE_EOF must not be negotiated (UDAL leaves its metadata terminator in place)"
    );
}

/// A greeting that names UDAL must switch the session to the text protocol **before** the first
/// statement: UDAL's DBProxy never clears its session-wide prepared flag, and every later text
/// query then returns binary rows (issue #56). The version string is already in the handshake, so
/// the driver must not send a `SELECT VERSION()` probe to discover it.
#[tokio::test]
async fn udaul_greeting_uses_text_without_any_prepare() {
    let proxy = Proxy::start_with_version("5.7.21-UDAL-DBPROXY-2.7.5");
    let connection = proxy_connection(proxy.port).await;

    let tables = connection.list_tables("shop").await.expect("list tables");
    assert_eq!(tables.len(), 2);

    connection.close().await.unwrap();
    let queries = proxy.stop();
    assert!(
        queries.iter().all(|sql| !sql.starts_with("PREPARE")),
        "UDAL must never see COM_STMT_PREPARE: {queries:#?}"
    );
    assert!(
        queries
            .iter()
            .any(|sql| sql.starts_with("SHOW FULL TABLES")),
        "the catalog must use the text SHOW directly: {queries:#?}"
    );
}

/// MySQL 5.7's `INFORMATION_SCHEMA` only restricts a catalog read to one schema when the schema
/// name is a literal in the statement. A prepared `WHERE table_schema = ?` opens every schema on
/// the server, which never finishes on an instance with thousands of schemas (issue #139). The
/// 5.7 catalog path must therefore use the text `SHOW` statements (as Navicat does) and never
/// send a `COM_STMT_PREPARE`.
#[tokio::test]
async fn mysql_5_7_catalog_uses_show_and_text_without_prepares() {
    let proxy = Proxy::start_with_version("5.7.44-log");
    let connection = proxy_connection(proxy.port).await;

    let tables = connection.list_tables("shop").await.expect("list tables");
    assert_eq!(tables.len(), 2);
    assert_eq!(tables[0].name, "users");
    assert_eq!(tables[1].name, "v");
    assert_eq!(tables[1].kind, ObjectKind::View);
    assert!(tables[1].updatable);

    let columns = connection.columns("shop", "users").await.expect("columns");
    assert_eq!(columns[0].name, "id");
    assert_eq!(columns[1].comment, "display name");

    let statuses = connection
        .table_statuses("shop")
        .await
        .expect("table statuses");
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].0, "users");
    assert_eq!(statuses[0].1.engine.as_deref(), Some("InnoDB"));

    let routines = connection.list_routines("shop").await.expect("routines");
    assert_eq!(routines, ["calc_total"]);
    let events = connection.list_events("shop").await.expect("events");
    assert_eq!(events, ["nightly_cleanup"]);

    connection.close().await.unwrap();
    let queries = proxy.stop();
    assert!(
        queries.iter().all(|sql| !is_unexpected_prepare(sql)),
        "MySQL 5.7 must not prepare catalog reads: {queries:#?}"
    );
    assert!(
        queries
            .iter()
            .any(|sql| sql == "SHOW FULL TABLES FROM `shop`"),
        "{queries:#?}"
    );
    assert!(
        queries.iter().any(|sql| {
            sql == "SELECT table_name, is_updatable FROM information_schema.views \
                   WHERE table_schema = 'shop'"
        }),
        "the views' updatability uses a literal schema filter: {queries:#?}"
    );
    assert!(
        queries.iter().any(
            |sql| sql.starts_with("SHOW FULL COLUMNS FROM `shop`.`users`")
                || sql == "SHOW FULL COLUMNS FROM `users`"
        ),
        "{queries:#?}"
    );
    assert!(
        queries
            .iter()
            .any(|sql| sql.starts_with("SHOW TABLE STATUS FROM `shop`")
                || sql == "SHOW TABLE STATUS"),
        "{queries:#?}"
    );
    assert!(
        queries
            .iter()
            .any(|sql| sql == "SHOW FUNCTION STATUS WHERE Db = 'shop'"),
        "{queries:#?}"
    );
}

/// JumpServer's Magnus proxy terminates the client session and greets with its own emulated
/// MySQL 8 version (`8.0.46-magnus-server`) even when the backend is MySQL 5.7 with thousands of
/// schemas. It must still take the SHOW/literal catalog path, or opening a database hangs on the
/// prepared `INFORMATION_SCHEMA` join (issue #139).
#[tokio::test]
async fn magnus_proxy_greeting_uses_the_show_catalog_path() {
    let proxy = Proxy::start_with_version("8.0.46-magnus-server");
    let connection = proxy_connection(proxy.port).await;

    let tables = connection.list_tables("shop").await.expect("list tables");
    assert_eq!(tables.len(), 2);
    assert_eq!(tables[0].name, "users");
    assert_eq!(tables[1].name, "v");
    assert_eq!(tables[1].kind, ObjectKind::View);

    let statuses = connection
        .table_statuses("shop")
        .await
        .expect("table statuses");
    assert_eq!(statuses.len(), 1);

    connection.close().await.unwrap();
    let queries = proxy.stop();
    assert!(
        queries.iter().all(|sql| !is_unexpected_prepare(sql)),
        "a Magnus-fronted catalog must never prepare: {queries:#?}"
    );
    assert!(
        queries
            .iter()
            .any(|sql| sql == "SHOW FULL TABLES FROM `shop`"),
        "{queries:#?}"
    );
    assert!(
        queries
            .iter()
            .any(|sql| sql.starts_with("SHOW TABLE STATUS FROM `shop`")
                || sql == "SHOW TABLE STATUS"),
        "{queries:#?}"
    );
}

/// Any proxy that greets with an emulated 8.x version can hide a MySQL 5.7 backend; the
/// one-shot backend `VERSION()` probe must switch the catalog to the SHOW/literal path even when
/// the greeting does not name the proxy (issue #139).
#[tokio::test]
async fn proxy_hiding_mysql_57_behind_8_x_greeting_uses_show_catalog_path() {
    let proxy = Proxy::start_masquerading("8.0.33-other-proxy", "5.7.44-log");
    let connection = proxy_connection(proxy.port).await;

    let tables = connection.list_tables("shop").await.expect("list tables");
    assert_eq!(tables.len(), 2);
    assert_eq!(tables[1].kind, ObjectKind::View);

    connection.close().await.unwrap();
    let queries = proxy.stop();
    assert!(
        queries.iter().any(|sql| sql == "SELECT VERSION()"),
        "the backend version probe runs once: {queries:#?}"
    );
    assert!(
        queries
            .iter()
            .any(|sql| sql == "SHOW FULL TABLES FROM `shop`"),
        "the catalog must use SHOW after the backend reports 5.7: {queries:#?}"
    );
    assert!(
        queries.iter().all(|sql| !is_unexpected_prepare(sql)),
        "the legacy backend must not be prepared: {queries:#?}"
    );
}

#[tokio::test]
async fn page_runs_as_one_text_statement_after_the_proxy_fallback() {
    let proxy = Proxy::start();
    let connection = proxy_connection(proxy.port).await;

    // The catalog fallback marks the session, so the page must not try to prepare either.
    connection.list_tables("shop").await.expect("list tables");
    let mut condition = FilterCondition::new("name");
    condition.operator = FilterOperator::Equal;
    condition.value = "o'ne".to_string();
    let page = PageRequest::new(0, 10);
    let page = PageRequest {
        filter: vec![FilterNode::Condition(condition)],
        ..page
    };
    let page = connection
        .fetch_page("shop", "users", page)
        .await
        .expect("page through the text protocol");
    assert!(page.rows.is_empty());
    connection.close().await.unwrap();

    let queries = proxy.stop();
    let statement = queries
        .iter()
        .find(|sql| sql.starts_with("SELECT * FROM `users`"))
        .expect("the page is a text statement");
    assert!(
        !statement.contains('?'),
        "bound values are inlined: {statement}"
    );
    assert!(statement.contains("`name` = 'o''ne'"), "{statement}");
    assert!(statement.contains("LIMIT 10 OFFSET 0"), "{statement}");
    assert_eq!(
        queries
            .iter()
            .filter(|sql| is_unexpected_prepare(sql))
            .count(),
        1,
        "only the catalog probe is prepared (the database is selected with COM_INIT_DB): {queries:#?}"
    );
}

#[tokio::test]
async fn numeric_filter_is_inlined_as_a_bare_number_in_text_protocol() {
    let proxy = Proxy::start();
    let connection = proxy_connection(proxy.port).await;

    // The catalog fallback marks the session, so the page runs as one text statement.
    connection.list_tables("shop").await.expect("list tables");
    let mut id = FilterCondition::new("id");
    id.operator = FilterOperator::Equal;
    id.value = "34160273".to_string();
    let mut name = FilterCondition::new("name");
    name.operator = FilterOperator::Equal;
    name.value = "o'ne".to_string();
    let filter = vec![FilterNode::Condition(id), FilterNode::Condition(name)];
    let page = PageRequest {
        filter: filter.clone(),
        ..PageRequest::new(0, 10)
    };
    connection
        .fetch_page("shop", "users", page)
        .await
        .expect("numeric filter through the text protocol");
    // The fixture answers every SELECT with an OK packet, so the count only needs to reach the
    // wire as the same standard filter statement.
    let _ = connection.count_rows("shop", "users", &filter).await;
    connection.close().await.unwrap();

    let queries = proxy.stop();
    let statement = queries
        .iter()
        .find(|sql| sql.starts_with("SELECT * FROM `users`"))
        .expect("the page is a text statement");
    assert!(
        statement.contains("`id` = 34160273"),
        "numeric filter must be a bare number: {statement}"
    );
    assert!(
        statement.contains("`name` = 'o''ne'"),
        "string filter must be a standard SQL literal: {statement}"
    );
    let counts: Vec<&String> = queries
        .iter()
        .filter(|sql| sql.starts_with("SELECT COUNT(*) FROM `users`"))
        .collect();
    assert_eq!(counts.len(), 2, "{queries:#?}");
    for count in counts {
        assert!(
            count.contains("`id` = 34160273"),
            "the count uses the same filter literal: {count}"
        );
    }
    for sql in &queries {
        if sql.starts_with("SELECT") || sql.starts_with("SHOW") {
            assert!(
                !sql.contains("_utf8mb4") && !sql.contains("0x"),
                "Doris cannot parse charset-introduced hex literals: {sql}"
            );
        }
    }
}

#[tokio::test]
async fn backup_object_lists_use_the_text_protocol() {
    let proxy = Proxy::start();
    let connection = proxy_connection(proxy.port).await;

    connection.list_tables("shop").await.expect("list tables");
    let routines = connection.list_routines("shop").await.expect("routines");
    let events = connection.list_events("shop").await.expect("events");
    let options = connection
        .database_options("shop")
        .await
        .expect("database options");
    assert_eq!(routines, ["calc_total"]);
    assert_eq!(events, ["nightly_cleanup"]);
    assert_eq!(options.charset, "utf8mb4");
    assert_eq!(options.collation, "utf8mb4_0900_ai_ci");
    connection.close().await.unwrap();

    let queries = proxy.stop();
    assert!(
        queries
            .iter()
            .any(|sql| sql == "SHOW FUNCTION STATUS WHERE Db = 'shop'"),
        "{queries:#?}"
    );
    assert!(
        queries
            .iter()
            .any(|sql| sql == "SHOW PROCEDURE STATUS WHERE Db = 'shop'"),
        "{queries:#?}"
    );
    assert!(
        queries
            .iter()
            .any(|sql| sql == "SHOW EVENTS WHERE Db = 'shop'"),
        "{queries:#?}"
    );
    assert_eq!(
        queries
            .iter()
            .filter(|sql| is_unexpected_prepare(sql))
            .count(),
        1,
        "only the catalog probe is prepared (the database is selected with COM_INIT_DB): {queries:#?}"
    );
}

#[tokio::test]
async fn writes_use_the_text_protocol_after_the_proxy_fallback() {
    let proxy = Proxy::start();
    let connection = proxy_connection(proxy.port).await;

    connection.list_tables("shop").await.expect("list tables");
    connection
        .update_rows(
            "shop",
            "users",
            &[RowUpdate {
                set: vec![("name".to_string(), Some("a'b".to_string()))],
                keys: vec![("id".to_string(), Some("1".to_string()))],
            }],
        )
        .await
        .expect("update");
    connection
        .insert_rows(
            "shop",
            "users",
            &[RowInsert {
                values: vec![
                    ("id".to_string(), Some("2".to_string())),
                    ("name".to_string(), None),
                ],
            }],
        )
        .await
        .expect("insert");
    connection
        .delete_rows(
            "shop",
            "users",
            &[vec![("id".to_string(), Some("1".to_string()))]],
        )
        .await
        .expect("delete");
    connection.close().await.unwrap();

    let queries = proxy.stop();
    let update = queries
        .iter()
        .find(|sql| sql.starts_with("UPDATE "))
        .expect("the update is a text statement");
    assert_eq!(
        update, "UPDATE `users` SET `name` = 'a\\'b' WHERE `id` = '1'",
        "{queries:#?}"
    );
    assert!(
        queries
            .iter()
            .any(|sql| sql == "INSERT INTO `users` (`id`, `name`) VALUES ('2', NULL)"),
        "{queries:#?}"
    );
    assert!(
        queries
            .iter()
            .any(|sql| sql == "DELETE FROM `users` WHERE `id` = '1' LIMIT 1"),
        "{queries:#?}"
    );
    assert_eq!(
        queries
            .iter()
            .filter(|sql| is_unexpected_prepare(sql))
            .count(),
        1,
        "only the catalog probe is prepared (the database is selected with COM_INIT_DB): {queries:#?}"
    );
}

#[tokio::test]
async fn bit_column_edits_write_numbers_on_the_text_protocol() {
    let proxy = Proxy::start();
    let connection = proxy_connection(proxy.port).await;

    // The catalog fallback marks the session, so writes run as text statements.
    connection.list_tables("shop").await.expect("list tables");
    connection
        .update_rows(
            "shop",
            "flags",
            &[RowUpdate {
                set: vec![("deleted".to_string(), Some("b'1'".to_string()))],
                keys: vec![("id".to_string(), Some("1".to_string()))],
            }],
        )
        .await
        .expect("update the bit column");
    connection
        .insert_rows(
            "shop",
            "flags",
            &[RowInsert {
                values: vec![
                    ("id".to_string(), Some("2".to_string())),
                    ("deleted".to_string(), Some("0".to_string())),
                ],
            }],
        )
        .await
        .expect("insert the bit column");
    connection
        .delete_rows(
            "shop",
            "flags",
            &[vec![("id".to_string(), Some("2".to_string()))]],
        )
        .await
        .expect("delete by an ordinary key");
    connection.close().await.unwrap();

    let queries = proxy.stop();
    assert!(
        queries
            .iter()
            .any(|sql| sql == "UPDATE `flags` SET `deleted` = 1 WHERE `id` = '1'"),
        "a BIT edit must be a bare number, not a quoted string (error 1406): {queries:#?}"
    );
    assert!(
        queries
            .iter()
            .any(|sql| sql == "INSERT INTO `flags` (`id`, `deleted`) VALUES ('2', 0)"),
        "{queries:#?}"
    );
    assert!(
        queries
            .iter()
            .any(|sql| sql == "DELETE FROM `flags` WHERE `id` = '2' LIMIT 1"),
        "{queries:#?}"
    );
}

#[tokio::test]
async fn columns_fall_back_on_their_own() {
    let proxy = Proxy::start();
    let connection = proxy_connection(proxy.port).await;

    let columns = connection
        .columns("shop", "users")
        .await
        .expect("columns through SHOW FULL COLUMNS");
    assert_eq!(columns[0].name, "id");
    connection.close().await.unwrap();

    let queries = proxy.stop();
    assert!(
        queries
            .iter()
            .any(|sql| sql.starts_with("PREPARE SELECT column_name"))
    );
    assert!(
        queries
            .iter()
            .any(|sql| sql == "SHOW FULL COLUMNS FROM `users`")
    );
}

#[tokio::test]
async fn table_statuses_fall_back_on_their_own() {
    let proxy = Proxy::start();
    let connection = proxy_connection(proxy.port).await;

    let statuses = connection
        .table_statuses("shop")
        .await
        .expect("statuses through SHOW TABLE STATUS");
    assert_eq!(statuses[0].1.rows, Some(42));
    connection.close().await.unwrap();

    let queries = proxy.stop();
    assert!(
        queries
            .iter()
            .any(|sql| sql.starts_with("PREPARE SELECT table_name, engine"))
    );
    assert!(queries.iter().any(|sql| sql == "SHOW TABLE STATUS"));
    assert!(
        !queries
            .iter()
            .any(|sql| sql.to_uppercase().contains("COUNT(*)")),
        "table_statuses must not run per-table COUNT(*) statements that hold metadata locks"
    );
}

/// Serve a MySQL protocol session whose account uses `caching_sha2_password` while the server's
/// greeting advertises `mysql_native_password`: the client must follow the `AuthSwitchRequest`
/// (seq 2), answer the switch nonce (seq 3), then complete `caching_sha2_password` full
/// authentication without TLS (seq 4..7). The RSA-encrypted password at seq 7 is decrypted with
/// the fixture's private key and must equal the password XOR the **switch** nonce (issue #165).
fn serve_caching_sha2_full_auth(listener: TcpListener) {
    use rsa::pkcs1::DecodeRsaPrivateKey;
    use rsa::{Oaep, RsaPrivateKey};
    use sha1::Sha1;

    let (mut stream, _) = listener.accept().unwrap();
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();

    let capabilities: u32 = 1 | 0x200 | 0x8000 | 0x20000 | 0x40000 | 0x80000;
    let mut greeting = b"\x0a8.0.33\0\x01\0\0\0abcdefgh\0".to_vec();
    greeting.extend_from_slice(&(capabilities as u16).to_le_bytes());
    greeting.push(45);
    greeting.extend_from_slice(&[2, 0]);
    greeting.extend_from_slice(&((capabilities >> 16) as u16).to_le_bytes());
    greeting.push(21);
    greeting.extend_from_slice(&[0; 10]);
    greeting.extend_from_slice(b"ijklmnopqrst\0mysql_native_password\0");
    write_packet(&mut stream, 0, &greeting);

    let _login = read_packet(&mut stream); // client HandshakeResponse, seq 1

    // AuthSwitchRequest to caching_sha2_password with a fresh 20-byte nonce.
    const SWITCH_NONCE: &[u8] = b"ABCDEFGHIJKLMNOPQRST";
    let mut switch = b"\xfecaching_sha2_password\0".to_vec();
    switch.extend_from_slice(SWITCH_NONCE);
    switch.push(0);
    write_packet(&mut stream, 2, &switch);

    let switch_response = read_packet(&mut stream); // scramble, seq 3
    assert_eq!(switch_response.len(), 32, "caching_sha2 scramble length");

    // Full authentication without TLS.
    write_packet(&mut stream, 4, &[0x01, 0x04]);
    let request = read_packet(&mut stream); // public key request, seq 5
    assert_eq!(request, vec![0x02], "expected request_public_key");

    let mut public_key = vec![0x01];
    public_key.extend_from_slice(FIXTURE_PUBLIC_KEY.as_bytes());
    write_packet(&mut stream, 6, &public_key);

    let encrypted = read_packet(&mut stream); // RSA-OAEP ciphertext, seq 7
    let private_key = RsaPrivateKey::from_pkcs1_pem(FIXTURE_PRIVATE_KEY).unwrap();
    let plain = private_key
        .decrypt(Oaep::<Sha1>::new(), &encrypted)
        .expect("decrypt the client's RSA-OAEP password");
    let password: Vec<u8> = plain
        .into_iter()
        .enumerate()
        .map(|(index, byte)| byte ^ SWITCH_NONCE[index % SWITCH_NONCE.len()])
        .collect();
    assert_eq!(
        password, b"Rsa!Passw0rd\0",
        "the RSA password must be XORed with the auth-switch nonce, not the greeting nonce"
    );

    write_packet(&mut stream, 8, OK);

    // Statements sent right after authentication (login SETs, the one-shot catalog probe and
    // the prepare probe).
    while let Some(packet) = read_packet_opt(&mut stream) {
        match packet.first().copied() {
            Some(1) => break,                             // COM_QUIT
            Some(14) => write_packet(&mut stream, 1, OK), // COM_PING
            Some(3) => write_packet(&mut stream, 1, OK),  // COM_QUERY: SET / SELECT VERSION()
            Some(0x16) => write_packet(
                &mut stream,
                1,
                &error_packet(1047, "08S01", "fixture: prepare unsupported"),
            ),
            other => panic!("unexpected command {other:?}"),
        }
    }
}

/// A fresh `caching_sha2_password` login without TLS against a server whose greeting names
/// `mysql_native_password` (so the account's plugin is reached through an auth switch) must use
/// the switch nonce for the RSA-encrypted password exchange (issue #165).
#[tokio::test]
async fn caching_sha2_full_auth_after_auth_switch_uses_switch_nonce() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || serve_caching_sha2_full_auth(listener));

    let mut config = ConnectionConfig {
        driver: DriverId::new("mysql"),
        host: "127.0.0.1".to_string(),
        port,
        username: "rsauser".to_string(),
        password: Some("Rsa!Passw0rd".to_string()),
        database: None,
        options: BTreeMap::new(),
        settings: Default::default(),
    };
    config.settings.tls.mode = TlsMode::Disabled;
    config.settings.connect_timeout = Some(5);

    let connected = MysqlDriver::new().connect(&config).await;
    match connected {
        Ok(connection) => {
            connection.close().await.expect("close");
            drop(connection);
            server.join().unwrap();
        }
        Err(error) => panic!("auth switch + RSA full auth without TLS must connect: {error}"),
    }
}

const FIXTURE_PRIVATE_KEY: &str = "-----BEGIN RSA PRIVATE KEY-----
MIIEpAIBAAKCAQEA8d1saMMM3jsWn4oArchso0qe9rR4hVEcs63puxipr6fCSAK+
RvmWNSSvgRw77gmbcDw8LG35hVd2KAYyeg3JX4T4iyXOKtjUX57+QRnD8+jhmI1G
dNSi97f+AeWBs09AJ5IKRyIf6Mi99dFW8Rtizi1xsHtOnkM1N9PRPat+VKr2G6bO
/w45mxCZhavZBkE/vvkcPg1+yEzf4zPVuJe2KGPfNvYeCU1PiuylUoqB8JbcFv/R
plzU/t0uay4g98QAaHzgXhUsJdctMeF8q4/+3vVDfJGeHQsA6gOMJ8rR7hxvshBW
LHe+9/M1xxW1Jm3YadcU5pd3ryINs0A14bKPmwIDAQABAoIBAQDC2QwmFcS/H8Ep
A+dqGUYUAuCvhVJ2rJK/2gKrPMIvBapJkxQxX473/zb4f4N0T/8OWyhq7qoPFxfU
RLHTjFnHfvswNmOyNv5YjmDsl1I6pEliOaYiJs+nW23hn0Bu8RCREGEBT2d/hIEs
kNpG4TYnPYsSjzQV4bT05crysL7Ue1lVVzxFSc6IO8zQ7O0aGvgfmZxhyIb0SVYA
2WdpXIbDiGqSgsLcv5G0GcfzTsKHxKfarMI/ds/XAbEbYdZb8okFWRnDb/WMqBoy
I6RC0rvMDBakP5A3Qm2OcNUxnWqoyLxYY/Fgz77WWtf32BjadFQnzgQRHC1n00sb
zVXpW7IZAoGBAPwcCbuXhIKHj+NZhJSbuJzog0EVMaIITHUCCCXxDxooZkMTgVZF
g1RJlrt0sjuUGznPx4FE+e5RoE5vusbfE7JQwVfc5jwPh86/azNtIZgz92i7Q87l
omQEdck9PyGP82r3JL3NRocd9gRV8HQ9IrGF8M0bg46/ekE1lace5rXFAoGBAPWY
6gDWBD6C9anZJ0+NuIkvXlgzzsqT59U3grODnMyLo5Fjn4A+PMxEeanHs7JTd9vJ
qce7SDUJ1P1cSlFxRDAC9bo9l81SylHVlgdsrwC/gJ9LCW4Sh9vzWzXBxPxDtVTO
i/MeGhYgvmK09v41hl8o0ajHDpVeJUe5/M3AreXfAoGAJqBBGX3AbqNId2PKvV4S
be/t1DXkEdhFppO2HeIOF0rjSBmf8lDaKzrPHk9l010Awt3DylmAFXRqJDpYGoop
IWPgC48rsz4J57JKQWnSANjNaj1uyS9DryFDzp5UotbES7or5eyihqcff1CPc6++
Nga4eyRhBqjtmToVgLJqVKUCgYBtKtJhGsB6NOYT4HWr0/gB6q9KD4VM4J+9U9Zi
Cw+IkE1dk+XTMFcACTP3NtB2ZMmzRZmVMXcwNDWbhQl32BwSJ06owTYXy0QpSgJN
PI8xiu4WYFlJtyzypOKXK5Fu/H2+u6zTnT7FNTrLT1s2tf4LkG5ZUln2JQn3LwHj
R1FFCwKBgQCbHXMehSdCSxlFlUMS04aT7JD2KXLxZ1NArSlXspZJoRwlMHSFKYBw
LIR3MKv6UqEJq88yH5kVuzWS/rzXT6dEiKzfrDuePXuctul9vlklFuhwJfiV+Bcl
auWBc2vNrqHMuAbtsW0Q6spis69Ndlr+yTGhQyWVqQE7JBtysVTGBQ==
-----END RSA PRIVATE KEY-----
";

const FIXTURE_PUBLIC_KEY: &str = "-----BEGIN PUBLIC KEY-----
MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA8d1saMMM3jsWn4oArchs
o0qe9rR4hVEcs63puxipr6fCSAK+RvmWNSSvgRw77gmbcDw8LG35hVd2KAYyeg3J
X4T4iyXOKtjUX57+QRnD8+jhmI1GdNSi97f+AeWBs09AJ5IKRyIf6Mi99dFW8Rti
zi1xsHtOnkM1N9PRPat+VKr2G6bO/w45mxCZhavZBkE/vvkcPg1+yEzf4zPVuJe2
KGPfNvYeCU1PiuylUoqB8JbcFv/RplzU/t0uay4g98QAaHzgXhUsJdctMeF8q4/+
3vVDfJGeHQsA6gOMJ8rR7hxvshBWLHe+9/M1xxW1Jm3YadcU5pd3ryINs0A14bKP
mwIDAQAB
-----END PUBLIC KEY-----
";
