//! Live PostgreSQL regressions for dropping databases whose cached driver pool is still around.
//!
//! Enable these by setting `RUSTGRID_PG_PASSWORD` (and optionally `RUSTGRID_PG_HOST` /
//! `RUSTGRID_PG_PORT` / `RUSTGRID_PG_USER` / `RUSTGRID_PG_DATABASE`) and running:
//!
//! ```text
//! cargo test -p rustgrid-postgresql --test live_database_management -- --ignored
//! ```

use rustgrid_core::{Connection, ConnectionConfig, DatabaseOptions, Driver, DriverId};
use rustgrid_postgresql::PostgresDriver;

fn env(name: &str, fallback: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| fallback.to_string())
}

fn config(database: Option<&str>) -> ConnectionConfig {
    ConnectionConfig {
        driver: DriverId::new("postgresql"),
        host: env("RUSTGRID_PG_HOST", "localhost"),
        port: env("RUSTGRID_PG_PORT", "5432")
            .parse()
            .expect("RUSTGRID_PG_PORT must be a number"),
        username: env("RUSTGRID_PG_USER", "postgres"),
        password: Some(env("RUSTGRID_PG_PASSWORD", "")),
        database: Some(
            database
                .map(str::to_string)
                .unwrap_or_else(|| env("RUSTGRID_PG_DATABASE", "postgres")),
        ),
        options: Default::default(),
        settings: Default::default(),
    }
}

fn temp_name(suffix: &str) -> String {
    format!("rg_drop_{}_{}", std::process::id(), suffix)
}

async fn drop_if_exists(connection: &dyn Connection, name: &str) {
    let _ = connection.drop_database(name).await;
}

#[tokio::test]
#[ignore = "requires a live PostgreSQL (RUSTGRID_PG_*)"]
async fn drops_a_database_after_its_cached_pool_was_used() {
    let connection = PostgresDriver::new()
        .connect(&config(None))
        .await
        .expect("connect");
    let name = temp_name("used");
    drop_if_exists(connection.as_ref(), &name).await;
    connection
        .create_database(&name, &DatabaseOptions::default())
        .await
        .expect("create database");

    // Expanding/opening the database in the tree runs these against a lazily-created pool.
    let schemas = connection.list_schemas(&name).await.expect("list schemas");
    assert!(schemas.iter().any(|schema| schema == "public"));
    let _ = connection.list_tables(&name).await.expect("list tables");
    connection
        .execute_query(Some(&name), "SELECT 1")
        .await
        .expect("query target database");

    // Regression (issue #138): the cached pool for `name` used to keep sessions connected, so
    // PostgreSQL rejected DROP DATABASE with SQLSTATE 55006 ("is being accessed by other users").
    connection
        .drop_database(&name)
        .await
        .expect("drop database after its pool was used");

    let databases = connection.list_databases().await.expect("list databases");
    assert!(!databases.iter().any(|entry| entry.name == name));
    connection.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires a live PostgreSQL (RUSTGRID_PG_*)"]
async fn drops_the_connections_default_database_and_remains_usable() {
    let main = PostgresDriver::new()
        .connect(&config(None))
        .await
        .expect("connect");
    let name = temp_name("default");
    drop_if_exists(main.as_ref(), &name).await;
    main.create_database(&name, &DatabaseOptions::default())
        .await
        .expect("create database");

    let db_connection = PostgresDriver::new()
        .connect(&config(Some(name.as_str())))
        .await
        .expect("connect to temp database");
    // Make sure the connection's default pool has been used before dropping that database.
    let schemas = db_connection
        .list_schemas(&name)
        .await
        .expect("list schemas");
    assert!(schemas.iter().any(|schema| schema == "public"));

    db_connection
        .drop_database(&name)
        .await
        .expect("drop the connection's default database");

    // The driver must retarget its default pool at the maintenance database so catalog calls
    // (which use `pool(None)` / `default_database_name()`) keep working on the same connection.
    let databases = db_connection
        .list_databases()
        .await
        .expect("list databases after dropping the default database");
    assert!(!databases.iter().any(|entry| entry.name == name));
    assert!(databases.iter().any(|entry| entry.name == "postgres"));
    let _ = db_connection
        .list_users()
        .await
        .expect("list users after dropping the default database");

    db_connection.close().await.expect("close temp connection");
    main.close().await.expect("close main connection");
}

#[tokio::test]
#[ignore = "requires a live PostgreSQL (RUSTGRID_PG_*)"]
async fn another_connection_still_blocks_drop_until_closed() {
    let main = PostgresDriver::new()
        .connect(&config(None))
        .await
        .expect("connect");
    let name = temp_name("inuse");
    drop_if_exists(main.as_ref(), &name).await;
    main.create_database(&name, &DatabaseOptions::default())
        .await
        .expect("create database");

    let other = PostgresDriver::new()
        .connect(&config(Some(name.as_str())))
        .await
        .expect("connect second session");
    let _ = other.list_schemas(&name).await.expect("use second session");

    // Releasing our own cached pool must not silently terminate other sessions; PostgreSQL still
    // reports the concurrent connection as the reason the database is in use.
    let error = main
        .drop_database(&name)
        .await
        .expect_err("second connection holds the database");
    assert!(
        error.to_string().contains("55006"),
        "expected SQLSTATE 55006, got: {error}"
    );

    other.close().await.expect("close second session");
    let mut last_error = None;
    for _ in 0..20 {
        match main.drop_database(&name).await {
            Ok(()) => {
                last_error = None;
                break;
            }
            Err(error) if error.to_string().contains("55006") => {
                last_error = Some(error);
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            Err(error) => panic!("unexpected drop error after closing second session: {error}"),
        }
    }
    assert!(
        last_error.is_none(),
        "second session stayed connected after close: {last_error:?}"
    );
    main.close().await.expect("close main connection");
}
