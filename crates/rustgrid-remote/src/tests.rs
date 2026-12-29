//! The client proxy against the real server loop and the real SQLite driver, over in-memory pipes.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use rustgrid_core::*;
use rustgrid_sqlite::SqliteDriver;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::task::AbortHandle;

use crate::client::RemoteConnection;
use crate::link::{Connector, Transport};

/// Starts an in-process server per link and remembers it, together with the task that carries its
/// bytes, so a test can cut the link.
#[derive(Clone, Default)]
struct Loopback {
    servers: Arc<Mutex<Vec<(AbortHandle, AbortHandle)>>>,
    banner: Option<String>,
}

impl Loopback {
    fn opened(&self) -> usize {
        self.servers.lock().unwrap().len()
    }

    fn cut(&self) {
        self.servers.lock().unwrap().last().unwrap().1.abort();
    }
}

#[async_trait]
impl Connector for Loopback {
    async fn open(&self) -> Result<Transport> {
        let (local, mut near) = tokio::io::duplex(64 * 1024);
        let (mut far, remote) = tokio::io::duplex(64 * 1024);
        let wire = tokio::spawn(async move {
            let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
        });
        let mut registry = DriverRegistry::new();
        registry.register_source(&BuiltinDriverSource::new().with(Arc::new(SqliteDriver::new())));
        let (reader, writer) = tokio::io::split(remote);
        let server = tokio::spawn(crate::serve(registry, reader, writer));
        self.servers
            .lock()
            .unwrap()
            .push((server.abort_handle(), wire.abort_handle()));
        let (reader, writer) = tokio::io::split(local);
        let mut reader = BufReader::new(reader);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let banner = line
            .strip_prefix(rustgrid_tunnel::remote::BANNER_PREFIX)
            .unwrap()
            .trim()
            .to_string();
        Ok(Transport {
            reader: Box::new(reader),
            writer: Box::new(writer),
            banner: self.banner.clone().unwrap_or(banner),
            last_error: Box::new(|| None),
        })
    }
}

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "rustgrid-remote-{}-{}.db",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        std::fs::File::create(&path).unwrap();
        Self(path)
    }

    fn config(&self) -> ConnectionConfig {
        ConnectionConfig {
            driver: "sqlite".into(),
            host: String::new(),
            port: 0,
            username: String::new(),
            password: None,
            database: Some(self.0.display().to_string()),
            options: Default::default(),
            settings: Default::default(),
        }
    }

    async fn open(&self) -> (RemoteConnection, Loopback) {
        let loopback = Loopback::default();
        let connection = RemoteConnection::open(&self.config(), Box::new(loopback.clone()))
            .await
            .unwrap();
        (connection, loopback)
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.0.display()));
        }
    }
}

async fn run(connection: &dyn Connection, sql: &str) -> QueryResult {
    connection.execute_query(Some("main"), sql).await.unwrap()
}

const FILL: &str = "INSERT INTO t(name) WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 \
                    FROM n WHERE i<20000) SELECT 'row ' || i FROM n";
/// Runs for some seconds, far longer than any test waits for it.
const SLOW: &str = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<20000000) \
                    SELECT count(*) FROM n";

/// The names of the methods declared in core's `Connection` trait.
fn trait_methods() -> Vec<String> {
    let source = include_str!("../../rustgrid-core/src/driver.rs");
    let (_, body) = source
        .split_once("pub trait Connection: Send + Sync {")
        .unwrap();
    let (body, _) = body.split_once("\n}\n").unwrap_or((body, ""));
    body.lines()
        .filter_map(|line| {
            let line = line.strip_prefix("    ")?;
            let line = line.strip_prefix("async ").unwrap_or(line);
            let (name, _) = line.strip_prefix("fn ")?.split_once('(')?;
            Some(name.to_string())
        })
        .collect()
}

#[test]
fn every_trait_method_is_forwarded() {
    let methods = trait_methods();
    assert!(methods.len() > 90, "only found {}", methods.len());
    let client = include_str!("client.rs");
    let (_, client) = client
        .split_once("impl Connection for RemoteConnection {")
        .unwrap();
    let server = include_str!("server.rs");
    for method in methods {
        assert!(
            client.contains(&format!("fn {method}(")),
            "the client does not forward `{method}`"
        );
        assert!(
            method == "driver_id" || server.contains(&format!("\"{method}\" =>")),
            "the server does not handle `{method}`"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn behaves_like_the_local_connection() {
    let database = Database::new();
    let (remote, _) = database.open().await;
    run(
        &remote,
        "CREATE TABLE t(id INTEGER PRIMARY KEY, name TEXT, data BLOB, x REAL)",
    )
    .await;
    remote
        .insert_rows(
            "main",
            "t",
            &[RowInsert {
                values: vec![("name".into(), Some("ñandú 数".into())), ("x".into(), None)],
            }],
        )
        .await
        .unwrap();
    run(
        &remote,
        "INSERT INTO t(name, data, x) VALUES (NULL, x'00ff80', 9e999)",
    )
    .await;

    let local = SqliteDriver::new()
        .connect(&database.config())
        .await
        .unwrap();
    let request = PageRequest::new(0, 100);
    let mine = remote
        .fetch_page("main", "t", request.clone())
        .await
        .unwrap();
    let theirs = local.fetch_page("main", "t", request).await.unwrap();
    assert_eq!(mine.rows, theirs.rows);
    assert_eq!(mine.rows.len(), 2);
    assert_eq!(mine.total_rows, theirs.total_rows);
    assert_eq!(mine.rows[1][2], CellValue::Bytes(vec![0, 255, 128]));

    assert_eq!(remote.driver_id(), local.driver_id());
    assert_eq!(remote.column_types(), local.column_types());
    assert_eq!(remote.storage_engines(), local.storage_engines());
    let script = "CREATE TRIGGER a AFTER INSERT ON t BEGIN SELECT 1; END; SELECT ';'";
    assert_eq!(
        remote.split_statements(script),
        local.split_statements(script)
    );
    let schema = remote.table_schema("main", "t").await.unwrap();
    assert_eq!(schema, local.table_schema("main", "t").await.unwrap());
    let mut changed = schema.clone();
    changed.columns[1].name = "title".into();
    let sql = remote.table_schema_script("main", "t", Some(&schema), &changed);
    assert!(sql.contains("title"), "{sql}");
    assert_eq!(
        sql,
        local.table_schema_script("main", "t", Some(&schema), &changed)
    );

    let results = remote
        .execute_query_many(Some("main"), "SELECT 1; SELECT 2")
        .await
        .unwrap();
    assert_eq!(results.len(), 2);
    let error = remote.execute_query(None, "SELEC").await.unwrap_err();
    assert!(matches!(error, Error::Query(_)), "{error:?}");
    remote.close().await.unwrap();
    assert!(
        remote.list_databases().await.is_err(),
        "close must be final"
    );
    local.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn script_sessions_keep_their_state() {
    let database = Database::new();
    let (remote, _) = database.open().await;
    run(&remote, "CREATE TABLE t(id INTEGER PRIMARY KEY, name TEXT)").await;
    let mut session = remote.script_session(Some("main")).await.unwrap().unwrap();
    session.execute("BEGIN").await.unwrap();
    session
        .execute("INSERT INTO t(name) VALUES ('x')")
        .await
        .unwrap();
    let results = session.execute_many("SELECT * FROM t").await.unwrap();
    assert_eq!(results[0].rows.len(), 1);
    session.execute("ROLLBACK").await.unwrap();
    drop(session);
    assert!(run(&remote, "SELECT * FROM t").await.rows.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn streams_rows_and_stops_on_a_callback_error() {
    let database = Database::new();
    let (remote, _) = database.open().await;
    run(&remote, "CREATE TABLE t(id INTEGER PRIMARY KEY, name TEXT)").await;
    run(&remote, FILL).await;
    let mut rows = Vec::new();
    let total = remote
        .stream_table_rows("main", "t", &mut |row| {
            rows.push(row.to_string());
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!((total, rows.len()), (20000, 20000));
    assert!(rows[19999].contains("row 20000"), "{}", rows[19999]);

    let mut seen = 0;
    let error = remote
        .stream_table_rows("main", "t", &mut |_| {
            seen += 1;
            if seen == 300 {
                return Err(Error::Config("disk full".into()));
            }
            Ok(())
        })
        .await
        .unwrap_err();
    assert!(matches!(error, Error::Config(text) if text == "disk full"));
    assert_eq!(seen, 300);
    assert_eq!(run(&remote, "SELECT 1").await.rows.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_a_call_does_not_block_the_connection() {
    let database = Database::new();
    let (remote, loopback) = database.open().await;
    let slow = remote.execute_query(None, SLOW);
    assert!(
        tokio::time::timeout(Duration::from_millis(200), slow)
            .await
            .is_err()
    );
    let answer = tokio::time::timeout(
        Duration::from_secs(5),
        remote.execute_query(None, "SELECT 1"),
    );
    assert_eq!(answer.await.unwrap().unwrap().rows.len(), 1);
    assert_eq!(loopback.opened(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_link_fails_running_calls_and_is_replaced_once() {
    let database = Database::new();
    let (remote, loopback) = database.open().await;
    let mut session = remote.script_session(None).await.unwrap().unwrap();
    let remote = Arc::new(remote);
    let running = {
        let remote = remote.clone();
        tokio::spawn(async move { remote.execute_query(None, SLOW).await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    loopback.cut();
    let error = running.await.unwrap().unwrap_err();
    assert!(matches!(error, Error::Connection(_)), "{error:?}");

    // Synchronous methods answer at once with their fallback instead of reconnecting.
    let started = Instant::now();
    assert_eq!(remote.split_statements("SELECT 1; SELECT 2").len(), 2);
    assert!(remote.column_types().is_empty());
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(loopback.opened(), 1);

    let (a, b) = tokio::join!(remote.list_databases(), remote.server_version());
    a.unwrap();
    b.unwrap();
    assert_eq!(
        loopback.opened(),
        2,
        "concurrent calls must share one new link"
    );
    assert!(!remote.column_types().is_empty());
    assert!(session.execute("SELECT 1").await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn synchronous_methods_work_from_the_ui_thread_and_after_dropping() {
    let database = Database::new();
    let (remote, loopback) = database.open().await;
    let ui = std::thread::spawn(move || {
        let types = remote.column_types();
        assert_eq!(types.as_ptr_range().is_empty(), types.is_empty());
        assert!(
            std::ptr::eq(types[0], remote.column_types()[0]),
            "names leak once"
        );
        drop(remote);
    });
    tokio::task::spawn_blocking(move || ui.join().unwrap())
        .await
        .unwrap();
    let server = loopback.servers.lock().unwrap()[0].0.clone();
    for _ in 0..100 {
        if server.is_finished() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("dropping the connection must end the server");
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_reports_the_original_error_kind() {
    let database = Database::new();
    std::fs::write(&database.0, [7u8; 4096]).unwrap();
    let mut config = database.config();
    config.password = Some("wrong".into());
    config
        .options
        .insert("sqlite.encryption".into(), "sqlcipher4".into());
    let error = RemoteConnection::open(&config, Box::new(Loopback::default()))
        .await
        .err()
        .unwrap();
    assert!(matches!(error, Error::Authentication(_)), "{error:?}");

    config.driver = "nope".into();
    let error = RemoteConnection::open(&config, Box::new(Loopback::default()))
        .await
        .err()
        .unwrap();
    assert!(matches!(error, Error::DriverNotFound(id) if id == "nope"));

    let old = Loopback {
        banner: Some("1 0.0.1".into()),
        ..Default::default()
    };
    let error = RemoteConnection::open(&config, Box::new(old))
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("0.0.1"), "{error}");
}
