//! Live cross-engine paste tests for [`super::table_transfer`]. Ignored by default; run with
//! real servers and the `RUSTGRID_PASTE_*` variables, for example:
//!
//! ```text
//! cargo test -p rustgrid-app --bin RustGrid table_transfer_live -- --ignored --nocapture
//! ```

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use rustgrid_clickhouse::ClickHouseDriver;
use rustgrid_core::{
    CellValue, Connection, ConnectionConfig, ConnectionOptions, Driver, DriverDialect, DriverId,
    PageRequest, SortColumn,
};
use rustgrid_mysql::MysqlDriver;
use rustgrid_oracle::OracleDriver;
use rustgrid_postgresql::PostgresDriver;
use rustgrid_sqlite::SqliteDriver;
use rustgrid_sqlserver::SqlServerDriver;

use super::table_transfer::{
    CopyContent, ExistingConflict, PasteJobSpec, PasteReport, run_paste_tables,
};
use crate::runtime::Runtime;

fn env(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}

fn required(key: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| panic!("set {key} to run live paste tests"))
}

fn scratch(tag: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!("rgp_{tag}_{:x}", (nanos as u64) & 0xffff_ffff)
}

/// Run a test body on the app's Tokio bridge from a synchronous `#[test]`. The runtime is created
/// and dropped on the test thread (a Tokio runtime must not be dropped on its own worker).
fn block_on<F, Fut>(make: F) -> Fut::Output
where
    F: FnOnce(Arc<Runtime>) -> Fut,
    Fut: Future + Send + 'static,
    Fut::Output: Send + 'static,
{
    let runtime = Arc::new(Runtime::new());
    let (sender, receiver) = std::sync::mpsc::channel();
    let future = make(runtime.clone());
    let task = runtime.spawn(async move {
        let _ = sender.send(future.await);
    });
    let output = receiver.recv().expect("live paste test task panicked");
    drop(task);
    output
}

async fn connect_mysql() -> Arc<dyn Connection> {
    // MySQL 8's default caching_sha2_password needs TLS (or an RSA backend the driver does not
    // bundle) for its full authentication handshake; Preferred also works for MariaDB without TLS.
    let mut settings = ConnectionOptions::default();
    settings.tls.mode = rustgrid_core::TlsMode::Preferred;
    let config = ConnectionConfig {
        driver: DriverId::new("mysql"),
        host: env("RUSTGRID_PASTE_MYSQL_HOST", "127.0.0.1"),
        port: env("RUSTGRID_PASTE_MYSQL_PORT", "13306")
            .parse()
            .expect("RUSTGRID_PASTE_MYSQL_PORT must be a number"),
        username: env("RUSTGRID_PASTE_MYSQL_USER", "root"),
        password: Some(required("RUSTGRID_PASTE_MYSQL_PASSWORD")),
        database: None,
        options: BTreeMap::new(),
        settings,
    };
    Arc::from(
        MysqlDriver::new()
            .connect(&config)
            .await
            .expect("connect MySQL"),
    )
}

async fn connect_postgres(database: &str) -> Arc<dyn Connection> {
    let config = ConnectionConfig {
        driver: DriverId::new("postgresql"),
        host: env("RUSTGRID_PASTE_PG_HOST", "127.0.0.1"),
        port: env("RUSTGRID_PASTE_PG_PORT", "5432")
            .parse()
            .expect("RUSTGRID_PASTE_PG_PORT must be a number"),
        username: env("RUSTGRID_PASTE_PG_USER", "postgres"),
        password: Some(required("RUSTGRID_PASTE_PG_PASSWORD")),
        database: Some(database.to_string()),
        options: BTreeMap::new(),
        settings: ConnectionOptions::default(),
    };
    Arc::from(
        PostgresDriver::new()
            .connect(&config)
            .await
            .expect("connect PostgreSQL"),
    )
}

async fn connect_mssql(database: &str) -> Arc<dyn Connection> {
    let config = ConnectionConfig {
        driver: DriverId::new("sqlserver"),
        host: env("RUSTGRID_PASTE_MSSQL_HOST", "127.0.0.1"),
        port: env("RUSTGRID_PASTE_MSSQL_PORT", "1433")
            .parse()
            .expect("RUSTGRID_PASTE_MSSQL_PORT must be a number"),
        username: env("RUSTGRID_PASTE_MSSQL_USER", "sa"),
        password: Some(required("RUSTGRID_PASTE_MSSQL_PASSWORD")),
        database: Some(database.to_string()),
        options: BTreeMap::new(),
        settings: ConnectionOptions::default(),
    };
    Arc::from(
        SqlServerDriver::new()
            .connect(&config)
            .await
            .expect("connect SQL Server"),
    )
}

async fn connect_oracle() -> Arc<dyn Connection> {
    let config = ConnectionConfig {
        driver: DriverId::new("oracle"),
        host: env("RUSTGRID_PASTE_ORACLE_HOST", "127.0.0.1"),
        port: env("RUSTGRID_PASTE_ORACLE_PORT", "1521")
            .parse()
            .expect("RUSTGRID_PASTE_ORACLE_PORT must be a number"),
        username: env("RUSTGRID_PASTE_ORACLE_USER", "system"),
        password: Some(required("RUSTGRID_PASTE_ORACLE_PASSWORD")),
        database: Some(env("RUSTGRID_PASTE_ORACLE_SERVICE", "FREEPDB1")),
        options: BTreeMap::new(),
        settings: ConnectionOptions::default(),
    };
    Arc::from(
        OracleDriver::new()
            .connect(&config)
            .await
            .expect("connect Oracle"),
    )
}

async fn connect_clickhouse() -> Arc<dyn Connection> {
    let config = ConnectionConfig {
        driver: DriverId::new("clickhouse"),
        host: env("RUSTGRID_PASTE_CLICKHOUSE_HOST", "127.0.0.1"),
        port: env("RUSTGRID_PASTE_CLICKHOUSE_PORT", "18123")
            .parse()
            .expect("RUSTGRID_PASTE_CLICKHOUSE_PORT must be a number"),
        username: env("RUSTGRID_PASTE_CLICKHOUSE_USER", "default"),
        password: Some(env("RUSTGRID_PASTE_CLICKHOUSE_PASSWORD", "")),
        database: Some("default".to_string()),
        options: BTreeMap::new(),
        settings: ConnectionOptions::default(),
    };
    Arc::from(
        ClickHouseDriver::new()
            .connect(&config)
            .await
            .expect("connect ClickHouse"),
    )
}

fn sqlite_file(tag: &str) -> String {
    let file = format!("{}.db", scratch(tag));
    let path = std::env::temp_dir().join(file);
    let _ = std::fs::remove_file(&path);
    std::fs::File::create(&path).expect("create SQLite file");
    path.to_string_lossy().into_owned()
}

async fn connect_sqlite(path: &str) -> Arc<dyn Connection> {
    let config = ConnectionConfig {
        driver: DriverId::new("sqlite"),
        host: String::new(),
        port: 0,
        username: String::new(),
        password: None,
        database: Some(path.to_string()),
        options: BTreeMap::new(),
        settings: ConnectionOptions::default(),
    };
    Arc::from(
        SqliteDriver::new()
            .connect(&config)
            .await
            .expect("connect SQLite"),
    )
}

async fn exec(connection: &Arc<dyn Connection>, database: Option<&str>, sql: &str) {
    connection
        .execute_query(database, sql)
        .await
        .unwrap_or_else(|error| panic!("execute `{sql}` failed: {error}"));
}

async fn create_mysql_database(mysql: &Arc<dyn Connection>, database: &str) {
    exec(
        mysql,
        None,
        &format!("DROP DATABASE IF EXISTS `{database}`"),
    )
    .await;
    exec(mysql, None, &format!("CREATE DATABASE `{database}`")).await;
}

async fn drop_mysql_database(mysql: &Arc<dyn Connection>, database: &str) {
    let _ = mysql
        .execute_query(None, &format!("DROP DATABASE IF EXISTS `{database}`"))
        .await;
}

async fn create_postgres_database(postgres: &Arc<dyn Connection>, database: &str) {
    let _ = postgres
        .execute_query(
            None,
            &format!("DROP DATABASE IF EXISTS \"{database}\" WITH (FORCE)"),
        )
        .await;
    exec(postgres, None, &format!("CREATE DATABASE \"{database}\"")).await;
}

async fn drop_postgres_database(postgres: &Arc<dyn Connection>, database: &str) {
    let _ = postgres
        .execute_query(
            None,
            &format!("DROP DATABASE IF EXISTS \"{database}\" WITH (FORCE)"),
        )
        .await;
}

async fn create_mssql_database(admin: &Arc<dyn Connection>, database: &str) {
    exec(
        admin,
        None,
        &format!(
            "IF DB_ID(N'{database}') IS NOT NULL BEGIN ALTER DATABASE [{database}] SET SINGLE_USER WITH ROLLBACK IMMEDIATE; DROP DATABASE [{database}]; END"
        ),
    )
    .await;
    exec(admin, None, &format!("CREATE DATABASE [{database}]")).await;
}

async fn drop_mssql_database(admin: &Arc<dyn Connection>, database: &str) {
    let _ = admin
        .execute_query(
            None,
            &format!("ALTER DATABASE [{database}] SET SINGLE_USER WITH ROLLBACK IMMEDIATE"),
        )
        .await;
    let _ = admin
        .execute_query(None, &format!("DROP DATABASE [{database}]"))
        .await;
}

async fn create_clickhouse_database(clickhouse: &Arc<dyn Connection>, database: &str) {
    exec(
        clickhouse,
        None,
        &format!("DROP DATABASE IF EXISTS `{database}` SYNC"),
    )
    .await;
    exec(clickhouse, None, &format!("CREATE DATABASE `{database}`")).await;
}

async fn drop_clickhouse_database(clickhouse: &Arc<dyn Connection>, database: &str) {
    let _ = clickhouse
        .execute_query(None, &format!("DROP DATABASE IF EXISTS `{database}` SYNC"))
        .await;
}

fn display(value: &CellValue) -> String {
    match value {
        CellValue::Null => "<null>".to_string(),
        other => other.as_display(),
    }
}

/// Every row of `table` ordered by its primary key (all columns when there is none), with NULL
/// rendered as `<null>`.
async fn rows_of(
    connection: &Arc<dyn Connection>,
    database: &str,
    table: &str,
) -> Vec<Vec<String>> {
    let columns = connection
        .columns(database, table)
        .await
        .unwrap_or_else(|error| panic!("columns of {table}: {error}"));
    let keys: Vec<&str> = columns
        .iter()
        .filter(|column| column.primary_key)
        .map(|column| column.name.as_str())
        .collect();
    let order_by: Vec<SortColumn> = columns
        .iter()
        .filter(|column| keys.is_empty() || keys.contains(&column.name.as_str()))
        .map(|column| SortColumn {
            column: column.name.clone(),
            descending: false,
        })
        .collect();
    let page = connection
        .fetch_page(
            database,
            table,
            PageRequest::new(0, 1000).with_order_by(order_by),
        )
        .await
        .unwrap_or_else(|error| panic!("fetch {table}: {error}"));
    page.rows
        .iter()
        .map(|row| row.iter().map(display).collect())
        .collect()
}

async fn paste(runtime: &Arc<Runtime>, spec: PasteJobSpec) -> PasteReport {
    let mut on_progress = |_progress| {};
    run_paste_tables(runtime, spec, &mut on_progress).await
}

fn assert_ok(report: &PasteReport) {
    assert!(report.fatal.is_none(), "fatal: {:?}", report.fatal);
    assert!(
        report.failed.is_empty(),
        "unexpected failures: {:?}",
        report.failed
    );
}

#[test]
#[ignore = "requires live MySQL and PostgreSQL (RUSTGRID_PASTE_MYSQL_* / RUSTGRID_PASTE_PG_*)"]
fn live_mysql_to_postgres_and_conflict_policies() {
    block_on(|runtime| async move {
        let mysql = connect_mysql().await;
        let postgres = connect_postgres("postgres").await;
        let source_db = scratch("m2p_src");
        let target_db = scratch("m2p_dst");
        let target_db2 = scratch("m2p_dst2");
        let target_db3 = scratch("m2p_dst3");
        create_mysql_database(&mysql, &source_db).await;
        for database in [&target_db, &target_db2, &target_db3] {
            create_postgres_database(&postgres, database).await;
        }

        exec(
            &mysql,
            Some(&source_db),
            "CREATE TABLE customers (\
                id INT NOT NULL AUTO_INCREMENT, \
                name VARCHAR(50) NOT NULL, \
                email VARCHAR(100) NULL DEFAULT 'none@example.com', \
                active TINYINT(1) NOT NULL DEFAULT 1, \
                balance DECIMAL(10,2) NULL, \
                created_at DATETIME NULL, \
                PRIMARY KEY (id))",
        )
        .await;
        exec(
            &mysql,
            Some(&source_db),
            "CREATE TABLE orders (\
                id BIGINT NOT NULL, \
                customer_id INT NOT NULL, \
                note VARCHAR(200) NULL, \
                PRIMARY KEY (id), \
                CONSTRAINT fk_orders_customers FOREIGN KEY (customer_id) REFERENCES customers (id))",
        )
        .await;
        exec(
            &mysql,
            Some(&source_db),
            "INSERT INTO customers (name, email, active, balance, created_at) VALUES \
                ('alice', 'alice@example.com', 1, 10.50, '2024-01-02 03:04:05'), \
                ('bob', NULL, 0, NULL, NULL), \
                ('张三', 'zhang@example.com', 1, 99.99, '2025-06-07 08:09:10')",
        )
        .await;
        exec(
            &mysql,
            Some(&source_db),
            "INSERT INTO orders (id, customer_id, note) VALUES \
                (1, 1, 'first'), (2, 2, NULL), (3, 3, '订单')",
        )
        .await;

        // "orders" comes first so the copy has to reorder by the foreign key.
        let source_names = vec!["orders".to_string(), "customers".to_string()];
        let spec = PasteJobSpec {
            source: mysql.clone(),
            source_database: source_db.clone(),
            source_names: source_names.clone(),
            source_dialect: DriverDialect::Mysql,
            target: postgres.clone(),
            target_database: target_db.clone(),
            target_schema: "public".to_string(),
            target_has_schemas: true,
            target_dialect: DriverDialect::Postgres,
            content: CopyContent::StructureAndData,
            conflict: ExistingConflict::Rename,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, spec).await;
        assert_ok(&report);
        assert_eq!(report.copied.len(), 2, "{report:?}");
        assert_eq!(report.rows, 6, "{report:?}");

        let tables = postgres.list_tables(&target_db).await.expect("list tables");
        let names: Vec<&str> = tables.iter().map(|table| table.name.as_str()).collect();
        assert!(names.contains(&"public.customers"), "{names:?}");
        assert!(names.contains(&"public.orders"), "{names:?}");
        let orders_schema = postgres
            .table_schema(&target_db, "public.orders")
            .await
            .expect("orders schema");
        assert!(
            orders_schema
                .foreign_keys
                .iter()
                .any(|key| key.referenced_table.to_lowercase().contains("customers")),
            "missing mapped foreign key: {:?}",
            orders_schema.foreign_keys
        );

        let customers = rows_of(&postgres, &target_db, "public.customers").await;
        assert_eq!(customers.len(), 3, "{customers:?}");
        assert_eq!(customers[0][1], "alice");
        assert_eq!(customers[0][2], "alice@example.com");
        // A NULL in a column that has a target default must stay NULL, not fall back to 'none@example.com'.
        assert_eq!(customers[1][1], "bob");
        assert_eq!(customers[1][2], "<null>");
        assert_eq!(customers[2][1], "张三");
        let orders = rows_of(&postgres, &target_db, "public.orders").await;
        assert_eq!(orders.len(), 3, "{orders:?}");
        assert_eq!(orders[1][2], "<null>");
        assert_eq!(orders[2][2], "订单");

        // Cross-engine overwrite keeps the existing target structure and replaces its rows.
        exec(
            &mysql,
            Some(&source_db),
            "UPDATE customers SET name = 'alice2' WHERE id = 1",
        )
        .await;
        let overwrite = PasteJobSpec {
            source: mysql.clone(),
            source_database: source_db.clone(),
            source_names: source_names.clone(),
            source_dialect: DriverDialect::Mysql,
            target: postgres.clone(),
            target_database: target_db.clone(),
            target_schema: "public".to_string(),
            target_has_schemas: true,
            target_dialect: DriverDialect::Postgres,
            content: CopyContent::StructureAndData,
            conflict: ExistingConflict::Overwrite,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, overwrite).await;
        assert_ok(&report);
        assert_eq!(report.copied.len(), 2, "{report:?}");
        let customers = rows_of(&postgres, &target_db, "public.customers").await;
        assert_eq!(customers.len(), 3, "{customers:?}");
        assert_eq!(customers[0][1], "alice2");

        // Rename creates `<name>-copy` next to the existing tables.
        let rename = PasteJobSpec {
            source: mysql.clone(),
            source_database: source_db.clone(),
            source_names: source_names.clone(),
            source_dialect: DriverDialect::Mysql,
            target: postgres.clone(),
            target_database: target_db.clone(),
            target_schema: "public".to_string(),
            target_has_schemas: true,
            target_dialect: DriverDialect::Postgres,
            content: CopyContent::StructureAndData,
            conflict: ExistingConflict::Rename,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, rename).await;
        assert_ok(&report);
        assert_eq!(report.copied.len(), 2, "{report:?}");
        let tables = postgres.list_tables(&target_db).await.expect("list tables");
        let names: Vec<String> = tables.iter().map(|table| table.name.clone()).collect();
        assert!(
            names.contains(&"public.customers-copy".to_string()),
            "{names:?}"
        );
        assert!(
            names.contains(&"public.orders-copy".to_string()),
            "{names:?}"
        );
        let copied = rows_of(&postgres, &target_db, "public.customers-copy").await;
        assert_eq!(copied.len(), 3, "{copied:?}");
        assert_eq!(copied[0][1], "alice2");

        // Skip leaves existing tables untouched.
        exec(
            &mysql,
            Some(&source_db),
            "UPDATE customers SET name = 'alice3' WHERE id = 1",
        )
        .await;
        let skip = PasteJobSpec {
            source: mysql.clone(),
            source_database: source_db.clone(),
            source_names: source_names.clone(),
            source_dialect: DriverDialect::Mysql,
            target: postgres.clone(),
            target_database: target_db.clone(),
            target_schema: "public".to_string(),
            target_has_schemas: true,
            target_dialect: DriverDialect::Postgres,
            content: CopyContent::StructureAndData,
            conflict: ExistingConflict::Skip,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, skip).await;
        assert_ok(&report);
        assert_eq!(report.skipped.len(), 2, "{report:?}");
        assert_eq!(report.copied.len(), 0, "{report:?}");
        let customers = rows_of(&postgres, &target_db, "public.customers").await;
        assert_eq!(customers[0][1], "alice2");

        // Structure-only into a fresh database creates empty tables and copies no rows.
        let structure = PasteJobSpec {
            source: mysql.clone(),
            source_database: source_db.clone(),
            source_names: source_names.clone(),
            source_dialect: DriverDialect::Mysql,
            target: postgres.clone(),
            target_database: target_db2.clone(),
            target_schema: "public".to_string(),
            target_has_schemas: true,
            target_dialect: DriverDialect::Postgres,
            content: CopyContent::StructureOnly,
            conflict: ExistingConflict::Rename,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, structure).await;
        assert_ok(&report);
        assert_eq!(report.copied.len(), 2, "{report:?}");
        assert_eq!(report.rows, 0, "{report:?}");
        let structure_customers = rows_of(&postgres, &target_db2, "public.customers").await;
        assert!(structure_customers.is_empty(), "{structure_customers:?}");

        // A missing source table is reported per table without stopping the others.
        let partial = PasteJobSpec {
            source: mysql.clone(),
            source_database: source_db.clone(),
            source_names: vec!["customers".to_string(), "does_not_exist".to_string()],
            source_dialect: DriverDialect::Mysql,
            target: postgres.clone(),
            target_database: target_db3.clone(),
            target_schema: "public".to_string(),
            target_has_schemas: true,
            target_dialect: DriverDialect::Postgres,
            content: CopyContent::StructureAndData,
            conflict: ExistingConflict::Rename,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, partial).await;
        assert_eq!(report.copied.len(), 1, "{report:?}");
        assert_eq!(report.failed.len(), 1, "{report:?}");
        assert_eq!(report.failed[0].0, "does_not_exist");

        drop_mysql_database(&mysql, &source_db).await;
        for database in [&target_db, &target_db2, &target_db3] {
            drop_postgres_database(&postgres, database).await;
        }
    });
}

#[test]
#[ignore = "requires live MySQL and PostgreSQL (RUSTGRID_PASTE_MYSQL_* / RUSTGRID_PASTE_PG_*)"]
fn live_postgres_to_mysql() {
    block_on(|runtime| async move {
        let mysql = connect_mysql().await;
        let postgres = connect_postgres("postgres").await;
        let source_db = scratch("p2m_src");
        let target_db = scratch("p2m_dst");
        create_postgres_database(&postgres, &source_db).await;
        create_mysql_database(&mysql, &target_db).await;

        exec(
            &postgres,
            Some(&source_db),
            "CREATE TABLE public.departments (\
                id serial PRIMARY KEY, \
                name varchar(60) NOT NULL)",
        )
        .await;
        exec(
            &postgres,
            Some(&source_db),
            "CREATE TABLE public.employees (\
                id integer GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, \
                department_id integer NOT NULL, \
                full_name text NOT NULL, \
                active boolean NOT NULL DEFAULT true, \
                salary numeric(10,2), \
                joined_at timestamp with time zone, \
                CONSTRAINT fk_employees_department FOREIGN KEY (department_id) REFERENCES public.departments(id), \
                CONSTRAINT uq_employees_name UNIQUE (full_name))",
        )
        .await;
        exec(
            &postgres,
            Some(&source_db),
            "INSERT INTO public.departments (id, name) VALUES (1, '研发'), (2, 'sales')",
        )
        .await;
        exec(
            &postgres,
            Some(&source_db),
            "INSERT INTO public.employees (id, department_id, full_name, active, salary, joined_at) VALUES \
                (10, 1, 'Ann', true, 1234.50, '2024-05-06 07:08:09+00'), \
                (11, 2, '张三', false, NULL, NULL), \
                (12, 1, 'Bob', true, 0.01, '2025-01-01 00:00:00+00')",
        )
        .await;

        let spec = PasteJobSpec {
            source: postgres.clone(),
            source_database: source_db.clone(),
            source_names: vec![
                "public.employees".to_string(),
                "public.departments".to_string(),
            ],
            source_dialect: DriverDialect::Postgres,
            target: mysql.clone(),
            target_database: target_db.clone(),
            target_schema: String::new(),
            target_has_schemas: false,
            target_dialect: DriverDialect::Mysql,
            content: CopyContent::StructureAndData,
            conflict: ExistingConflict::Rename,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, spec).await;
        assert_ok(&report);
        assert_eq!(report.copied.len(), 2, "{report:?}");
        assert_eq!(report.rows, 5, "{report:?}");

        let tables = mysql.list_tables(&target_db).await.expect("list tables");
        let names: Vec<&str> = tables.iter().map(|table| table.name.as_str()).collect();
        assert!(names.contains(&"departments"), "{names:?}");
        assert!(names.contains(&"employees"), "{names:?}");
        let employees = rows_of(&mysql, &target_db, "employees").await;
        assert_eq!(employees.len(), 3, "{employees:?}");
        assert_eq!(employees[0][0], "10");
        assert_eq!(employees[0][2], "Ann");
        assert_eq!(employees[1][2], "张三");
        assert_eq!(employees[1][4], "<null>");
        assert_eq!(employees[2][2], "Bob");

        let schema = mysql
            .table_schema(&target_db, "employees")
            .await
            .expect("employees schema");
        assert!(
            schema
                .columns
                .iter()
                .any(|column| column.name == "id" && column.auto_increment),
            "identity did not map to auto_increment: {:?}",
            schema.columns
        );
        assert!(
            schema
                .foreign_keys
                .iter()
                .any(|key| key.referenced_table.to_lowercase().contains("departments")),
            "missing foreign key: {:?}",
            schema.foreign_keys
        );
        // The identity keeps advancing after explicit ids were copied.
        exec(
            &mysql,
            Some(&target_db),
            "INSERT INTO employees (department_id, full_name) VALUES (1, 'New')",
        )
        .await;
        let employees = rows_of(&mysql, &target_db, "employees").await;
        assert_eq!(employees.len(), 4, "{employees:?}");
        assert_eq!(employees[3][2], "New");

        drop_postgres_database(&postgres, &source_db).await;
        drop_mysql_database(&mysql, &target_db).await;
    });
}

#[test]
#[ignore = "requires live MySQL and SQLite (RUSTGRID_PASTE_MYSQL_*)"]
fn live_mysql_and_sqlite_both_directions() {
    block_on(|runtime| async move {
        let mysql = connect_mysql().await;
        let source_db = scratch("m2s_src");
        create_mysql_database(&mysql, &source_db).await;
        exec(
            &mysql,
            Some(&source_db),
            "CREATE TABLE authors (\
                id INT NOT NULL AUTO_INCREMENT, \
                name VARCHAR(50) NOT NULL, \
                PRIMARY KEY (id))",
        )
        .await;
        exec(
            &mysql,
            Some(&source_db),
            "CREATE TABLE books (\
                id INT NOT NULL AUTO_INCREMENT, \
                author_id INT NULL, \
                title VARCHAR(120) NOT NULL, \
                rating DECIMAL(3,1) NULL, \
                PRIMARY KEY (id), \
                CONSTRAINT fk_books_author FOREIGN KEY (author_id) REFERENCES authors (id))",
        )
        .await;
        exec(
            &mysql,
            Some(&source_db),
            "INSERT INTO authors (name) VALUES ('Ann'), ('Bob')",
        )
        .await;
        exec(
            &mysql,
            Some(&source_db),
            "INSERT INTO books (author_id, title, rating) VALUES (1, 'Rust', 4.5), (2, 'SQL', NULL)",
        )
        .await;

        let sqlite_target = sqlite_file("m2s_dst");
        let sqlite = connect_sqlite(&sqlite_target).await;
        let spec = PasteJobSpec {
            source: mysql.clone(),
            source_database: source_db.clone(),
            source_names: vec!["books".to_string(), "authors".to_string()],
            source_dialect: DriverDialect::Mysql,
            target: sqlite.clone(),
            target_database: sqlite_target.clone(),
            target_schema: String::new(),
            target_has_schemas: false,
            target_dialect: DriverDialect::Sqlite,
            content: CopyContent::StructureAndData,
            conflict: ExistingConflict::Rename,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, spec).await;
        assert_ok(&report);
        assert_eq!(report.copied.len(), 2, "{report:?}");
        assert_eq!(report.rows, 4, "{report:?}");
        let books = rows_of(&sqlite, &sqlite_target, "books").await;
        assert_eq!(books.len(), 2, "{books:?}");
        assert_eq!(books[0][2], "Rust");
        assert_eq!(books[1][3], "<null>");
        let sqlite_books = sqlite
            .table_schema(&sqlite_target, "books")
            .await
            .expect("sqlite books schema");
        assert!(
            sqlite_books
                .columns
                .iter()
                .any(|column| column.name == "id" && column.auto_increment),
            "SQLite integer primary key should stay auto-incrementing: {:?}",
            sqlite_books.columns
        );

        // SQLite -> PostgreSQL.
        let sqlite_source = sqlite_file("s2p_src");
        let sqlite2 = connect_sqlite(&sqlite_source).await;
        exec(
            &sqlite2,
            None,
            "CREATE TABLE events (\
                id INTEGER PRIMARY KEY AUTOINCREMENT, \
                label TEXT NOT NULL, \
                score REAL NULL, \
                flag INTEGER NOT NULL DEFAULT 0)",
        )
        .await;
        exec(
            &sqlite2,
            None,
            "INSERT INTO events (label, score, flag) VALUES ('opened', 1.5, 1), ('closed', NULL, 0)",
        )
        .await;
        let pg_target = scratch("s2p_dst");
        let postgres = connect_postgres("postgres").await;
        create_postgres_database(&postgres, &pg_target).await;
        let spec = PasteJobSpec {
            source: sqlite2.clone(),
            source_database: sqlite_source.clone(),
            source_names: vec!["events".to_string()],
            source_dialect: DriverDialect::Sqlite,
            target: postgres.clone(),
            target_database: pg_target.clone(),
            target_schema: "public".to_string(),
            target_has_schemas: true,
            target_dialect: DriverDialect::Postgres,
            content: CopyContent::StructureAndData,
            conflict: ExistingConflict::Rename,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, spec).await;
        assert_ok(&report);
        assert_eq!(report.copied.len(), 1, "{report:?}");
        assert_eq!(report.rows, 2, "{report:?}");
        let events = rows_of(&postgres, &pg_target, "public.events").await;
        assert_eq!(events.len(), 2, "{events:?}");
        assert_eq!(events[0][1], "opened");
        assert_eq!(events[1][2], "<null>");
        let schema = postgres
            .table_schema(&pg_target, "public.events")
            .await
            .expect("pg events schema");
        assert!(
            schema
                .columns
                .iter()
                .any(|column| column.name == "id" && column.auto_increment),
            "SQLite rowid alias should map to an identity: {:?}",
            schema.columns
        );

        drop_mysql_database(&mysql, &source_db).await;
        drop_postgres_database(&postgres, &pg_target).await;
        let _ = std::fs::remove_file(&sqlite_target);
        let _ = std::fs::remove_file(&sqlite_source);
    });
}

#[test]
#[ignore = "requires live MySQL and MySQL (RUSTGRID_PASTE_MYSQL_*)"]
fn live_mysql_to_other_mysql_database() {
    block_on(|runtime| async move {
        let mysql = connect_mysql().await;
        let source_db = scratch("m2m_src");
        let target_db = scratch("m2m_dst");
        create_mysql_database(&mysql, &source_db).await;
        create_mysql_database(&mysql, &target_db).await;
        exec(
            &mysql,
            Some(&source_db),
            "CREATE TABLE departments (\
                id INT NOT NULL AUTO_INCREMENT, \
                name VARCHAR(50) NOT NULL, \
                PRIMARY KEY (id), \
                UNIQUE KEY uq_departments_name (name)) ENGINE=InnoDB",
        )
        .await;
        exec(
            &mysql,
            Some(&source_db),
            "CREATE TABLE employees (\
                id INT NOT NULL AUTO_INCREMENT, \
                department_id INT NULL, \
                salary DECIMAL(10,2) NULL, \
                PRIMARY KEY (id), \
                KEY ix_employees_department (department_id), \
                CONSTRAINT fk_employees_department FOREIGN KEY (department_id) REFERENCES departments (id)) ENGINE=InnoDB",
        )
        .await;
        exec(
            &mysql,
            Some(&source_db),
            "INSERT INTO departments (name) VALUES ('eng'), ('ops')",
        )
        .await;
        exec(
            &mysql,
            Some(&source_db),
            "INSERT INTO employees (department_id, salary) VALUES (1, 100.00), (2, NULL), (1, 250.50)",
        )
        .await;

        let spec = PasteJobSpec {
            source: mysql.clone(),
            source_database: source_db.clone(),
            source_names: vec!["employees".to_string(), "departments".to_string()],
            source_dialect: DriverDialect::Mysql,
            target: mysql.clone(),
            target_database: target_db.clone(),
            target_schema: String::new(),
            target_has_schemas: false,
            target_dialect: DriverDialect::Mysql,
            content: CopyContent::StructureAndData,
            conflict: ExistingConflict::Rename,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, spec).await;
        assert_ok(&report);
        assert_eq!(report.copied.len(), 2, "{report:?}");
        assert_eq!(report.rows, 5, "{report:?}");
        let schema = mysql
            .table_schema(&target_db, "employees")
            .await
            .expect("employees schema");
        assert!(
            schema
                .columns
                .iter()
                .any(|column| column.name == "id" && column.auto_increment),
            "auto_increment lost: {:?}",
            schema.columns
        );
        assert!(
            schema
                .foreign_keys
                .iter()
                .any(|key| key.referenced_table.to_lowercase().contains("departments")),
            "foreign key lost: {:?}",
            schema.foreign_keys
        );
        assert!(
            schema.indexes.iter().any(|index| index
                .columns
                .iter()
                .any(|column| column.name == "department_id")),
            "index lost: {:?}",
            schema.indexes
        );
        let rows = rows_of(&mysql, &target_db, "employees").await;
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert_eq!(rows[1][2], "<null>");

        // Same-engine overwrite drops and recreates the table from the source definition.
        exec(
            &mysql,
            Some(&source_db),
            "UPDATE employees SET salary = 999.99 WHERE id = 1",
        )
        .await;
        let overwrite = PasteJobSpec {
            source: mysql.clone(),
            source_database: source_db.clone(),
            source_names: vec!["employees".to_string(), "departments".to_string()],
            source_dialect: DriverDialect::Mysql,
            target: mysql.clone(),
            target_database: target_db.clone(),
            target_schema: String::new(),
            target_has_schemas: false,
            target_dialect: DriverDialect::Mysql,
            content: CopyContent::StructureAndData,
            conflict: ExistingConflict::Overwrite,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, overwrite).await;
        assert_ok(&report);
        assert_eq!(report.copied.len(), 2, "{report:?}");
        let rows = rows_of(&mysql, &target_db, "employees").await;
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert_eq!(rows[0][2], "999.99");

        drop_mysql_database(&mysql, &source_db).await;
        drop_mysql_database(&mysql, &target_db).await;
    });
}

#[test]
#[ignore = "requires live MySQL and SQL Server (RUSTGRID_PASTE_MYSQL_* / RUSTGRID_PASTE_MSSQL_*)"]
fn live_mysql_to_sqlserver() {
    block_on(|runtime| async move {
        let mysql = connect_mysql().await;
        let admin = connect_mssql("master").await;
        let source_db = scratch("m2ss_src");
        let target_db = scratch("m2ss_dst");
        create_mysql_database(&mysql, &source_db).await;
        create_mssql_database(&admin, &target_db).await;
        let mssql = connect_mssql(&target_db).await;

        exec(
            &mysql,
            Some(&source_db),
            "CREATE TABLE customers (\
                id INT NOT NULL AUTO_INCREMENT, \
                name VARCHAR(50) NOT NULL, \
                email VARCHAR(100) NULL DEFAULT 'none@example.com', \
                active TINYINT(1) NOT NULL DEFAULT 1, \
                created_at DATETIME NULL, \
                PRIMARY KEY (id))",
        )
        .await;
        exec(
            &mysql,
            Some(&source_db),
            "CREATE TABLE orders (\
                id BIGINT NOT NULL, \
                customer_id INT NOT NULL, \
                note VARCHAR(200) NULL, \
                PRIMARY KEY (id), \
                CONSTRAINT fk_orders_customers FOREIGN KEY (customer_id) REFERENCES customers (id))",
        )
        .await;
        exec(
            &mysql,
            Some(&source_db),
            "INSERT INTO customers (name, email, active, created_at) VALUES \
                ('alice', 'alice@example.com', 1, '2024-01-02 03:04:05'), \
                ('bob', NULL, 0, NULL), \
                ('张三', 'zhang@example.com', 1, '2025-06-07 08:09:10')",
        )
        .await;
        exec(
            &mysql,
            Some(&source_db),
            "INSERT INTO orders (id, customer_id, note) VALUES (1, 1, 'first'), (2, 2, NULL)",
        )
        .await;

        let spec = PasteJobSpec {
            source: mysql.clone(),
            source_database: source_db.clone(),
            source_names: vec!["orders".to_string(), "customers".to_string()],
            source_dialect: DriverDialect::Mysql,
            target: mssql.clone(),
            target_database: target_db.clone(),
            target_schema: "dbo".to_string(),
            target_has_schemas: true,
            target_dialect: DriverDialect::SqlServer,
            content: CopyContent::StructureAndData,
            conflict: ExistingConflict::Rename,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, spec).await;
        assert_ok(&report);
        assert_eq!(report.copied.len(), 2, "{report:?}");
        assert_eq!(report.rows, 5, "{report:?}");
        let tables = mssql.list_tables(&target_db).await.expect("list tables");
        let names: Vec<&str> = tables.iter().map(|table| table.name.as_str()).collect();
        assert!(names.contains(&"dbo.customers"), "{names:?}");
        assert!(names.contains(&"dbo.orders"), "{names:?}");
        let customers = rows_of(&mssql, &target_db, "dbo.customers").await;
        assert_eq!(customers.len(), 3, "{customers:?}");
        assert_eq!(customers[0][1], "alice");
        assert_eq!(customers[1][1], "bob");
        assert_eq!(customers[1][2], "<null>");
        assert_eq!(customers[2][1], "张三");
        let orders_schema = mssql
            .table_schema(&target_db, "dbo.orders")
            .await
            .expect("orders schema");
        assert!(
            orders_schema
                .foreign_keys
                .iter()
                .any(|key| key.referenced_table.to_lowercase().contains("customers")),
            "missing foreign key: {:?}",
            orders_schema.foreign_keys
        );
        let customers_schema = mssql
            .table_schema(&target_db, "dbo.customers")
            .await
            .expect("customers schema");
        assert!(
            customers_schema
                .columns
                .iter()
                .any(|column| column.name == "id" && column.auto_increment),
            "identity lost: {:?}",
            customers_schema.columns
        );

        // Cross-engine overwrite empties the children before the referenced table and refills.
        exec(
            &mysql,
            Some(&source_db),
            "UPDATE customers SET name = 'alice2' WHERE id = 1",
        )
        .await;
        let overwrite = PasteJobSpec {
            source: mysql.clone(),
            source_database: source_db.clone(),
            source_names: vec!["orders".to_string(), "customers".to_string()],
            source_dialect: DriverDialect::Mysql,
            target: mssql.clone(),
            target_database: target_db.clone(),
            target_schema: "dbo".to_string(),
            target_has_schemas: true,
            target_dialect: DriverDialect::SqlServer,
            content: CopyContent::StructureAndData,
            conflict: ExistingConflict::Overwrite,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, overwrite).await;
        assert_ok(&report);
        assert_eq!(report.copied.len(), 2, "{report:?}");
        let customers = rows_of(&mssql, &target_db, "dbo.customers").await;
        assert_eq!(customers.len(), 3, "{customers:?}");
        assert_eq!(customers[0][1], "alice2");

        drop(mssql);
        drop_mssql_database(&admin, &target_db).await;
        drop_mysql_database(&mysql, &source_db).await;
    });
}

#[test]
#[ignore = "requires live MySQL (RUSTGRID_PASTE_MYSQL_*) and ClickHouse (RUSTGRID_PASTE_CLICKHOUSE_*)"]
fn live_mysql_to_clickhouse() {
    block_on(|runtime| async move {
        let mysql = connect_mysql().await;
        let clickhouse = connect_clickhouse().await;
        let source_db = scratch("m2ch_src");
        let target_db = scratch("m2ch_dst");
        create_mysql_database(&mysql, &source_db).await;
        create_clickhouse_database(&clickhouse, &target_db).await;
        exec(
            &mysql,
            Some(&source_db),
            "CREATE TABLE metrics (\
                id INT NOT NULL, \
                name VARCHAR(50) NOT NULL, \
                active TINYINT(1) NOT NULL DEFAULT 1, \
                amount DECIMAL(10,2) NULL, \
                created_at DATETIME NULL, \
                PRIMARY KEY (id))",
        )
        .await;
        exec(
            &mysql,
            Some(&source_db),
            "INSERT INTO metrics (id, name, active, amount, created_at) VALUES \
                (1, 'cpu', 1, 12.50, '2024-01-02 03:04:05'), \
                (2, 'mem', 0, NULL, NULL), \
                (3, '网络', 1, 0.00, '2024-05-06 07:08:09')",
        )
        .await;
        let spec = PasteJobSpec {
            source: mysql.clone(),
            source_database: source_db.clone(),
            source_names: vec!["metrics".to_string()],
            source_dialect: DriverDialect::Mysql,
            target: clickhouse.clone(),
            target_database: target_db.clone(),
            target_schema: String::new(),
            target_has_schemas: false,
            target_dialect: DriverDialect::ClickHouse,
            content: CopyContent::StructureAndData,
            conflict: ExistingConflict::Rename,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, spec).await;
        assert_ok(&report);
        assert_eq!(report.copied.len(), 1, "{report:?}");
        assert_eq!(report.rows, 3, "{report:?}");
        let rows = rows_of(&clickhouse, &target_db, "metrics").await;
        assert_eq!(rows.len(), 3, "{rows:?}");
        assert_eq!(rows[0][1], "cpu");
        assert_eq!(rows[1][3], "<null>");
        assert_eq!(rows[2][1], "网络");

        drop_clickhouse_database(&clickhouse, &target_db).await;
        drop_mysql_database(&mysql, &source_db).await;
    });
}

#[test]
#[ignore = "requires live MySQL (RUSTGRID_PASTE_MYSQL_*) and Oracle (RUSTGRID_PASTE_ORACLE_*)"]
fn live_mysql_to_oracle() {
    block_on(|runtime| async move {
        let mysql = connect_mysql().await;
        let oracle = connect_oracle().await;
        let source_db = scratch("m2o_src");
        let table = scratch("orap");
        let schema = env("RUSTGRID_PASTE_ORACLE_USER", "system").to_uppercase();
        create_mysql_database(&mysql, &source_db).await;
        let drop_oracle = format!("DROP TABLE \"{schema}\".\"{table}\" PURGE");
        let _ = oracle.execute_query(None, &drop_oracle).await;
        exec(
            &mysql,
            Some(&source_db),
            &format!(
                "CREATE TABLE {table} (\
                    id INT NOT NULL AUTO_INCREMENT, \
                    name VARCHAR(50) NOT NULL, \
                    email VARCHAR(100) NULL, \
                    amount DECIMAL(10,2) NULL, \
                    created_at DATETIME NULL, \
                    PRIMARY KEY (id))"
            ),
        )
        .await;
        exec(
            &mysql,
            Some(&source_db),
            &format!(
                "INSERT INTO {table} (name, email, amount, created_at) VALUES \
                    ('alice', 'alice@example.com', 12.50, '2024-01-02 03:04:05'), \
                    ('bob', NULL, NULL, NULL), \
                    ('张三', 'zhang@example.com', 0.00, '2024-05-06 07:08:09')"
            ),
        )
        .await;
        let spec = PasteJobSpec {
            source: mysql.clone(),
            source_database: source_db.clone(),
            source_names: vec![table.clone()],
            source_dialect: DriverDialect::Mysql,
            target: oracle.clone(),
            target_database: String::new(),
            target_schema: schema.clone(),
            target_has_schemas: true,
            target_dialect: DriverDialect::Oracle,
            content: CopyContent::StructureAndData,
            conflict: ExistingConflict::Rename,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, spec).await;
        assert_ok(&report);
        assert_eq!(report.copied.len(), 1, "{report:?}");
        assert_eq!(report.rows, 3, "{report:?}");
        let qualified = format!("{schema}.{table}");
        let totals = rows_of(&oracle, "", &qualified).await;
        assert_eq!(totals.len(), 3, "{totals:?}");
        assert_eq!(totals[0][1], "alice");
        assert_eq!(totals[1][2], "<null>");
        assert_eq!(totals[2][1], "张三");
        let table_schema = oracle
            .table_schema("", &qualified)
            .await
            .expect("oracle table schema");
        assert!(
            table_schema
                .columns
                .iter()
                .any(|column| column.name.eq_ignore_ascii_case("id") && column.auto_increment),
            "identity lost: {:?}",
            table_schema.columns
        );

        let _ = oracle.execute_query(None, &drop_oracle).await;
        drop_mysql_database(&mysql, &source_db).await;
    });
}

#[test]
#[ignore = "requires live MySQL and SQL Server (RUSTGRID_PASTE_MYSQL_* / RUSTGRID_PASTE_MSSQL_*)"]
fn live_sqlserver_to_mysql() {
    block_on(|runtime| async move {
        let admin = connect_mssql("master").await;
        let source_db = scratch("ss2m_src");
        create_mssql_database(&admin, &source_db).await;
        let mssql = connect_mssql(&source_db).await;
        exec(
            &mssql,
            None,
            "CREATE TABLE dbo.accounts (\
                id INT IDENTITY(1,1) NOT NULL PRIMARY KEY, \
                name NVARCHAR(50) NOT NULL, \
                active BIT NOT NULL DEFAULT 1, \
                created_at DATETIME2 NULL)",
        )
        .await;
        exec(
            &mssql,
            None,
            "INSERT INTO dbo.accounts (name, active, created_at) VALUES \
                (N'Ann', 1, '2024-01-02 03:04:05'), (N'张三', 0, NULL)",
        )
        .await;
        let mysql = connect_mysql().await;
        let target_db = scratch("ss2m_dst");
        create_mysql_database(&mysql, &target_db).await;

        let spec = PasteJobSpec {
            source: mssql.clone(),
            source_database: source_db.clone(),
            source_names: vec!["dbo.accounts".to_string()],
            source_dialect: DriverDialect::SqlServer,
            target: mysql.clone(),
            target_database: target_db.clone(),
            target_schema: String::new(),
            target_has_schemas: false,
            target_dialect: DriverDialect::Mysql,
            content: CopyContent::StructureAndData,
            conflict: ExistingConflict::Rename,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, spec).await;
        assert_ok(&report);
        assert_eq!(report.copied.len(), 1, "{report:?}");
        assert_eq!(report.rows, 2, "{report:?}");
        let rows = rows_of(&mysql, &target_db, "accounts").await;
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0][1], "Ann");
        assert_eq!(rows[1][1], "张三");
        let schema = mysql
            .table_schema(&target_db, "accounts")
            .await
            .expect("accounts schema");
        assert!(
            schema
                .columns
                .iter()
                .any(|column| column.name == "id" && column.auto_increment),
            "identity did not map to auto_increment: {:?}",
            schema.columns
        );

        drop(mssql);
        drop_mssql_database(&admin, &source_db).await;
        drop_mysql_database(&mysql, &target_db).await;
    });
}

#[test]
#[ignore = "requires live MySQL (RUSTGRID_PASTE_MYSQL_*) and ClickHouse (RUSTGRID_PASTE_CLICKHOUSE_*)"]
fn live_clickhouse_to_mysql() {
    block_on(|runtime| async move {
        let clickhouse = connect_clickhouse().await;
        let source_db = scratch("ch2m_src");
        create_clickhouse_database(&clickhouse, &source_db).await;
        exec(
            &clickhouse,
            Some(&source_db),
            "CREATE TABLE src_metrics (\
                id Int32, \
                name String, \
                active UInt8, \
                amount Nullable(Decimal(10,2)), \
                created_at Nullable(DateTime)) ENGINE = MergeTree ORDER BY tuple()",
        )
        .await;
        exec(
            &clickhouse,
            Some(&source_db),
            "INSERT INTO src_metrics VALUES \
                (1, 'cpu', 1, 12.50, '2024-01-02 03:04:05'), \
                (2, 'mem', 0, NULL, NULL)",
        )
        .await;
        let mysql = connect_mysql().await;
        let target_db = scratch("ch2m_dst");
        create_mysql_database(&mysql, &target_db).await;

        let spec = PasteJobSpec {
            source: clickhouse.clone(),
            source_database: source_db.clone(),
            source_names: vec!["src_metrics".to_string()],
            source_dialect: DriverDialect::ClickHouse,
            target: mysql.clone(),
            target_database: target_db.clone(),
            target_schema: String::new(),
            target_has_schemas: false,
            target_dialect: DriverDialect::Mysql,
            content: CopyContent::StructureAndData,
            conflict: ExistingConflict::Rename,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, spec).await;
        assert_ok(&report);
        assert_eq!(report.copied.len(), 1, "{report:?}");
        assert_eq!(report.rows, 2, "{report:?}");
        let rows = rows_of(&mysql, &target_db, "src_metrics").await;
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0][1], "cpu");
        assert_eq!(rows[1][3], "<null>");

        drop_clickhouse_database(&clickhouse, &source_db).await;
        drop_mysql_database(&mysql, &target_db).await;
    });
}

#[test]
#[ignore = "requires live MySQL (RUSTGRID_PASTE_MYSQL_*) and Oracle (RUSTGRID_PASTE_ORACLE_*)"]
fn live_oracle_to_mysql() {
    block_on(|runtime| async move {
        let oracle = connect_oracle().await;
        let mysql = connect_mysql().await;
        let schema = env("RUSTGRID_PASTE_ORACLE_USER", "system").to_uppercase();
        let table = scratch("oa").to_uppercase();
        let target_db = scratch("o2m_dst");
        create_mysql_database(&mysql, &target_db).await;
        let drop_oracle = format!("DROP TABLE \"{schema}\".\"{table}\" PURGE");
        let _ = oracle.execute_query(None, &drop_oracle).await;
        exec(
            &oracle,
            None,
            &format!(
                "CREATE TABLE \"{schema}\".\"{table}\" (\
                    id NUMBER(10) GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, \
                    name VARCHAR2(50) NOT NULL, \
                    amount NUMBER(10,2) NULL)"
            ),
        )
        .await;
        exec(
            &oracle,
            None,
            &format!(
                "INSERT INTO \"{schema}\".\"{table}\" (name, amount) VALUES \
                    ('alice', 12.50), ('张三', NULL)"
            ),
        )
        .await;

        let spec = PasteJobSpec {
            source: oracle.clone(),
            source_database: String::new(),
            source_names: vec![format!("{schema}.{table}")],
            source_dialect: DriverDialect::Oracle,
            target: mysql.clone(),
            target_database: target_db.clone(),
            target_schema: String::new(),
            target_has_schemas: false,
            target_dialect: DriverDialect::Mysql,
            content: CopyContent::StructureAndData,
            conflict: ExistingConflict::Rename,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let report = paste(&runtime, spec).await;
        assert_ok(&report);
        assert_eq!(report.copied.len(), 1, "{report:?}");
        assert_eq!(report.rows, 2, "{report:?}");
        let rows = rows_of(&mysql, &target_db, &table).await;
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0][1], "alice");
        assert_eq!(rows[1][1], "张三");
        assert_eq!(rows[1][2], "<null>");
        let schema = mysql
            .table_schema(&target_db, &table)
            .await
            .expect("mysql table schema");
        assert!(
            schema
                .columns
                .iter()
                .any(|column| column.name.eq_ignore_ascii_case("id") && column.auto_increment),
            "identity did not map to auto_increment: {:?}",
            schema.columns
        );

        let _ = oracle.execute_query(None, &drop_oracle).await;
        drop_mysql_database(&mysql, &target_db).await;
    });
}
