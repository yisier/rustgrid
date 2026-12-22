//! Live Db2 (LUW) ODBC integration test (ignored by default).
//!
//! Requires an IBM Db2 ODBC/CLI driver registered with the ODBC driver manager and a reachable
//! Db2 server. Set `RUSTGRID_DB2_PASSWORD` and optionally
//! `RUSTGRID_DB2_HOST`/`PORT`/`USER`/`DATABASE`/`DRIVER`/`SCHEMA`, then:
//!
//! ```powershell
//! $env:RUSTGRID_DB2_PASSWORD="..."
//! cargo test -p rustgrid-odbc --test live_db2 -- --ignored --nocapture
//! ```

use std::collections::BTreeMap;

use rustgrid_core::{
    ConnectionConfig, ConnectionOptions, Driver, DriverId, FilterCondition, FilterConjunction,
    FilterNode, FilterOperator, PageRequest, RowInsert, RowUpdate, SortColumn,
};
use rustgrid_odbc::OdbcDriver;

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}

#[tokio::test]
#[ignore]
async fn live_db2_browse_query_and_edit() {
    let password =
        std::env::var("RUSTGRID_DB2_PASSWORD").expect("RUSTGRID_DB2_PASSWORD not set; skipping");
    let driver = OdbcDriver::new();
    let config = ConnectionConfig {
        driver: DriverId::new("odbc"),
        host: env_or("RUSTGRID_DB2_HOST", "127.0.0.1"),
        port: env_or("RUSTGRID_DB2_PORT", "50000")
            .parse()
            .unwrap_or(50000),
        username: env_or("RUSTGRID_DB2_USER", "db2inst1"),
        password: Some(password),
        database: std::env::var("RUSTGRID_DB2_DATABASE").ok(),
        options: BTreeMap::from([(
            "odbc.driver".to_string(),
            env_or("RUSTGRID_DB2_DRIVER", "IBM DB2 ODBC DRIVER"),
        )]),
        settings: ConnectionOptions::default(),
    };
    let connection = driver
        .connect(&config)
        .await
        .expect("connect Db2 through ODBC");

    let databases = connection.list_databases().await.expect("list databases");
    let database_names: Vec<&str> = databases.iter().map(|db| db.name.as_str()).collect();
    eprintln!("databases: {database_names:?}");
    assert!(!database_names.is_empty(), "expected at least one database");
    let database = database_names[0].to_string();

    let schema = env_or("RUSTGRID_DB2_SCHEMA", "DB2INST1").to_uppercase();
    let table = "RG_ODBC_LIVE";
    let qualified = format!("{schema}.{table}");
    connection
        .execute_query(None, &format!("DROP TABLE {qualified}"))
        .await
        .ok();
    connection
        .execute_query(
            None,
            &format!(
                "CREATE TABLE {qualified} (ID INT NOT NULL PRIMARY KEY, NAME VARCHAR(50), \
                 NOTE VARCHAR(100), AMOUNT DECIMAL(12, 2))"
            ),
        )
        .await
        .expect("create probe table");

    let tables = connection
        .list_tables(&database)
        .await
        .expect("list tables");
    let table_names: Vec<&str> = tables.iter().map(|t| t.name.as_str()).collect();
    eprintln!("tables: {table_names:?}");
    assert!(
        table_names.iter().any(|name| name.ends_with(table)),
        "expected {table} among {table_names:?}"
    );
    let listed = tables
        .iter()
        .find(|t| t.name.ends_with(table))
        .map(|t| t.name.clone())
        .expect("probe table listed");

    let columns = connection
        .columns(&database, &listed)
        .await
        .expect("columns");
    eprintln!(
        "columns: {:?}",
        columns
            .iter()
            .map(|c| (&c.name, &c.data_type, c.primary_key))
            .collect::<Vec<_>>()
    );
    assert_eq!(columns.len(), 4);
    assert!(
        columns
            .iter()
            .any(|c| c.name.eq_ignore_ascii_case("ID") && c.primary_key),
        "ID primary key must come from SQLPrimaryKeys: {columns:?}"
    );

    connection
        .insert_rows(
            &database,
            &listed,
            &[
                RowInsert {
                    values: vec![
                        ("ID".to_string(), Some("1".to_string())),
                        ("NAME".to_string(), Some("alpha".to_string())),
                        ("NOTE".to_string(), Some("first".to_string())),
                        ("AMOUNT".to_string(), Some("12.50".to_string())),
                    ],
                },
                RowInsert {
                    values: vec![
                        ("ID".to_string(), Some("2".to_string())),
                        ("NAME".to_string(), Some("beta".to_string())),
                        ("NOTE".to_string(), None),
                        ("AMOUNT".to_string(), Some("99.95".to_string())),
                    ],
                },
                RowInsert {
                    values: vec![
                        ("ID".to_string(), Some("3".to_string())),
                        ("NAME".to_string(), Some("中文".to_string())),
                        ("NOTE".to_string(), Some("third".to_string())),
                        ("AMOUNT".to_string(), None),
                    ],
                },
            ],
        )
        .await
        .expect("insert rows");

    let total = connection
        .count_rows(&database, &listed, &[])
        .await
        .expect("count rows");
    eprintln!("count_rows: {total:?}");
    assert_eq!(total, Some(3));

    // Paged reads with 1 row per page exercise DB2's OFFSET/FETCH syntax.
    for page_index in 0..3u64 {
        let page = connection
            .fetch_page(
                &database,
                &listed,
                PageRequest::new(page_index, 1).with_order_by(vec![SortColumn {
                    column: "ID".to_string(),
                    descending: false,
                }]),
            )
            .await
            .unwrap_or_else(|error| panic!("fetch page {page_index}: {error}"));
        eprintln!(
            "page {page_index}: rows={} total={:?}",
            page.rows.len(),
            page.total_rows
        );
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.total_rows, Some(3));
    }

    // A page without an explicit sort relies on the driver accepting OFFSET/FETCH without ORDER BY.
    let page = connection
        .fetch_page(&database, &listed, PageRequest::new(1, 2))
        .await
        .expect("unsorted page");
    assert_eq!(page.rows.len(), 1);

    let filter = vec![FilterNode::Condition(FilterCondition {
        column: "NAME".to_string(),
        operator: FilterOperator::Equal,
        value: "alpha".to_string(),
        value2: String::new(),
        conjunction: FilterConjunction::And,
        enabled: true,
    })];
    let filtered = connection
        .fetch_page(
            &database,
            &listed,
            PageRequest {
                filter,
                ..PageRequest::new(0, 10)
            },
        )
        .await
        .expect("filtered fetch");
    eprintln!("filtered rows: {:?}", filtered.rows);
    assert_eq!(filtered.rows.len(), 1);

    connection
        .update_rows(
            &database,
            &listed,
            &[RowUpdate {
                set: vec![("NAME".to_string(), Some("updated".to_string()))],
                keys: vec![("ID".to_string(), Some("2".to_string()))],
            }],
        )
        .await
        .expect("update row");
    connection
        .delete_rows(
            &database,
            &listed,
            &[vec![("ID".to_string(), Some("3".to_string()))]],
        )
        .await
        .expect("delete row");
    let after = connection
        .fetch_page(
            &database,
            &listed,
            PageRequest::new(0, 10).with_order_by(vec![SortColumn {
                column: "ID".to_string(),
                descending: false,
            }]),
        )
        .await
        .expect("fetch after edits");
    eprintln!("rows after edits: {:?}", after.rows);
    assert_eq!(after.rows.len(), 2);

    let query = connection
        .execute_query(None, &format!("SELECT COUNT(*) FROM {listed}"))
        .await
        .expect("arbitrary query");
    eprintln!("query rows: {:?}", query.rows);
    assert_eq!(query.rows.len(), 1);

    connection
        .execute_query(None, &format!("DROP TABLE {listed}"))
        .await
        .expect("drop probe table");
    connection.close().await.expect("close");
}
