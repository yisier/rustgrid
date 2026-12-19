//! Live Dameng (DM8) ODBC integration test (ignored by default).
//!
//! Requires the DM8 ODBC driver installed and `DM_HOME` pointing at its directory (without
//! `DM_HOME` the driver fails login with `加密模块加载失败`). Set `RUSTGRID_DAMENG_PASSWORD` and
//! optionally `RUSTGRID_DAMENG_HOST`/`PORT`/`USER`/`DRIVER`/`SCHEMA`, then:
//!
//! ```powershell
//! $env:DM_HOME="C:\path\to\dameng_odbc_win"
//! $env:RUSTGRID_DAMENG_PASSWORD="DMdba_123"
//! cargo test -p rustgrid-odbc --test live_dameng -- --ignored --nocapture
//! ```

use std::collections::BTreeMap;

use rustgrid_core::{
    CellValue, ConnectionConfig, ConnectionOptions, Driver, DriverId, FilterCondition, FilterNode,
    FilterOperator, ObjectKind, PageRequest, RowInsert, RowUpdate, SortColumn,
};
use rustgrid_odbc::OdbcDriver;

#[tokio::test]
#[ignore]
async fn live_dameng_browse_query_and_edit() {
    let Ok(password) = std::env::var("RUSTGRID_DAMENG_PASSWORD") else {
        eprintln!("RUSTGRID_DAMENG_PASSWORD not set; skipping");
        return;
    };
    let env_or =
        |key: &str, default: &str| std::env::var(key).unwrap_or_else(|_| default.to_string());
    let config = ConnectionConfig {
        driver: DriverId::new("odbc"),
        host: env_or("RUSTGRID_DAMENG_HOST", "127.0.0.1"),
        port: env_or("RUSTGRID_DAMENG_PORT", "5236")
            .parse()
            .unwrap_or(5236),
        username: env_or("RUSTGRID_DAMENG_USER", "SYSDBA"),
        password: Some(password),
        database: None,
        options: BTreeMap::from([(
            "odbc.driver".to_string(),
            env_or("RUSTGRID_DAMENG_DRIVER", "DM8 ODBC DRIVER"),
        )]),
        settings: ConnectionOptions::default(),
    };
    let driver = OdbcDriver::new();
    let connection = driver
        .connect(&config)
        .await
        .expect("connect DM8 through ODBC");

    let databases = connection.list_databases().await.expect("list databases");
    let names = databases
        .iter()
        .map(|database| database.name.as_str())
        .collect::<Vec<_>>();
    eprintln!("databases: {names:?}");
    assert!(names.contains(&"SYSDBA"), "expected SYSDBA among {names:?}");
    let schema = env_or("RUSTGRID_DAMENG_SCHEMA", "SYSDBA");
    let table = "RG_ODBC_LIVE";
    let qualified = format!("{schema}.{table}");

    connection
        .execute_query(None, &format!("DROP TABLE IF EXISTS {qualified}"))
        .await
        .expect("drop stale probe table");
    connection
        .execute_query(
            None,
            &format!(
                "CREATE TABLE {qualified} (\
                   ID INT PRIMARY KEY, \
                   NAME VARCHAR(50), \
                   NOTE VARCHAR(100), \
                   CREATED TIMESTAMP DEFAULT CURRENT_TIMESTAMP)"
            ),
        )
        .await
        .expect("create probe table");

    let tables = connection.list_tables(&schema).await.expect("list tables");
    eprintln!(
        "tables: {:?}",
        tables
            .iter()
            .map(|table| (table.name.as_str(), table.kind))
            .collect::<Vec<_>>()
    );
    assert!(
        tables
            .iter()
            .any(|table| table.name == qualified && table.kind == ObjectKind::Table),
        "probe table missing from {tables:?}"
    );
    assert!(
        !tables.iter().any(|table| table
            .name
            .rsplit('.')
            .next()
            .unwrap_or("")
            .starts_with("##")),
        "internal ## tables should be hidden: {tables:?}"
    );

    let columns = connection
        .columns(&schema, &qualified)
        .await
        .expect("columns");
    eprintln!(
        "columns: {:?}",
        columns
            .iter()
            .map(|column| (
                column.name.as_str(),
                column.data_type.as_str(),
                column.nullable,
                column.primary_key
            ))
            .collect::<Vec<_>>()
    );
    assert_eq!(columns.len(), 4);
    assert!(
        columns
            .iter()
            .any(|column| column.name == "ID" && column.primary_key)
    );

    connection
        .insert_rows(
            &schema,
            &qualified,
            &[
                RowInsert {
                    values: vec![
                        ("ID".to_string(), Some("1".to_string())),
                        ("NAME".to_string(), Some("alpha".to_string())),
                        ("NOTE".to_string(), Some("first".to_string())),
                    ],
                },
                RowInsert {
                    values: vec![
                        ("ID".to_string(), Some("2".to_string())),
                        ("NAME".to_string(), Some("beta".to_string())),
                        ("NOTE".to_string(), None),
                    ],
                },
                RowInsert {
                    values: vec![
                        ("ID".to_string(), Some("3".to_string())),
                        ("NAME".to_string(), Some("中文".to_string())),
                        ("NOTE".to_string(), Some("third".to_string())),
                    ],
                },
            ],
        )
        .await
        .expect("insert rows");

    let page = connection
        .fetch_page(
            &schema,
            &qualified,
            PageRequest::new(0, 10).with_order_by(vec![SortColumn {
                column: "ID".to_string(),
                descending: false,
            }]),
        )
        .await
        .expect("fetch page");
    eprintln!(
        "page columns: {:?}",
        page.columns.iter().map(|c| &c.name).collect::<Vec<_>>()
    );
    eprintln!("page rows: {:?}", page.rows);
    assert_eq!(page.rows.len(), 3);
    assert_eq!(page.total_rows, Some(3));
    assert!(page.rows.iter().any(|row| {
        row.iter()
            .any(|cell| matches!(cell, CellValue::Text(text) if text == "中文"))
    }));

    let mut condition = FilterCondition::new("NAME");
    condition.operator = FilterOperator::Contains;
    condition.value = "alp".to_string();
    let filtered = connection
        .fetch_page(
            &schema,
            &qualified,
            PageRequest {
                filter: vec![FilterNode::Condition(condition)],
                ..PageRequest::new(0, 10)
            },
        )
        .await
        .expect("filtered page");
    eprintln!("filtered rows: {:?}", filtered.rows);
    assert_eq!(filtered.rows.len(), 1);

    connection
        .update_rows(
            &schema,
            &qualified,
            &[RowUpdate {
                set: vec![("NAME".to_string(), Some("updated".to_string()))],
                keys: vec![("ID".to_string(), Some("2".to_string()))],
            }],
        )
        .await
        .expect("update row");
    connection
        .delete_rows(
            &schema,
            &qualified,
            &[vec![("ID".to_string(), Some("3".to_string()))]],
        )
        .await
        .expect("delete row");

    let page = connection
        .fetch_page(&schema, &qualified, PageRequest::new(0, 10))
        .await
        .expect("fetch page after edits");
    eprintln!("rows after edits: {:?}", page.rows);
    assert_eq!(page.rows.len(), 2);
    assert!(page.rows.iter().any(|row| {
        row.iter()
            .any(|cell| matches!(cell, CellValue::Text(text) if text == "updated"))
    }));

    let quoted = connection
        .execute_query(None, "SELECT COUNT(*) AS N FROM SYSDBA.RG_ODBC_LIVE")
        .await
        .expect("ad-hoc query");
    eprintln!("query result: {:?}", quoted.rows);

    let ddl = connection
        .object_ddl(&schema, &qualified, false)
        .await
        .expect("table ddl");
    eprintln!("table ddl: {ddl:?}");

    // Identity/virtual flags and comments come from DM's data dictionary.
    let flags = format!("{schema}.RG_ODBC_LIVE_FLAGS");
    let _ = connection
        .execute_query(None, &format!("DROP TABLE IF EXISTS {flags}"))
        .await;
    connection
        .execute_query(
            None,
            &format!(
                "CREATE TABLE {flags} (\
                   ID INT IDENTITY(1,1) PRIMARY KEY, \
                   NAME VARCHAR(20), \
                   FULL_NAME AS (NAME || '!'))"
            ),
        )
        .await
        .expect("create flags table");
    connection
        .execute_query(
            None,
            &format!("COMMENT ON COLUMN {flags}.NAME IS 'display name'"),
        )
        .await
        .expect("comment a column");
    let flag_columns = connection
        .columns(&schema, &flags)
        .await
        .expect("flag columns");
    eprintln!(
        "flag columns: {:?}",
        flag_columns
            .iter()
            .map(|column| (
                column.name.as_str(),
                column.comment.as_str(),
                column.auto_increment,
                column.generated
            ))
            .collect::<Vec<_>>()
    );
    let id = flag_columns.iter().find(|c| c.name == "ID").expect("id");
    assert!(
        id.auto_increment,
        "identity column should be auto_increment"
    );
    let name = flag_columns
        .iter()
        .find(|c| c.name == "NAME")
        .expect("name");
    assert_eq!(name.comment, "display name");
    let full_name = flag_columns
        .iter()
        .find(|c| c.name == "FULL_NAME")
        .expect("generated column");
    assert!(full_name.generated, "virtual column should be generated");
    drop(flag_columns);
    connection
        .drop_table(&schema, &flags)
        .await
        .expect("drop flags table");

    let view = format!("{schema}.RG_ODBC_LIVE_VIEW");
    let _ = connection
        .execute_query(None, &format!("DROP VIEW IF EXISTS {view}"))
        .await;
    connection
        .execute_query(
            None,
            &format!("CREATE VIEW {view} AS SELECT ID, NAME FROM {qualified}"),
        )
        .await
        .expect("create probe view");
    let tables = connection
        .list_tables(&schema)
        .await
        .expect("list tables 2");
    assert!(
        tables
            .iter()
            .any(|table| table.name == view && table.kind == ObjectKind::View),
        "probe view missing from {tables:?}"
    );
    let view_ddl = connection
        .object_ddl(&schema, &view, true)
        .await
        .expect("view ddl");
    eprintln!("view ddl: {view_ddl:?}");
    assert!(
        view_ddl
            .unwrap_or_default()
            .to_ascii_uppercase()
            .contains("VIEW")
    );

    connection
        .execute_query(None, &format!("DROP VIEW IF EXISTS {view}"))
        .await
        .expect("drop probe view");
    connection
        .drop_table(&schema, &qualified)
        .await
        .expect("drop probe table");
    connection.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires a live Dameng (DM8) ODBC server"]
async fn live_dameng_sequences_round_trip() {
    use rustgrid_core::SequenceStartEdit;

    let Ok(password) = std::env::var("RUSTGRID_DAMENG_PASSWORD") else {
        eprintln!("RUSTGRID_DAMENG_PASSWORD not set; skipping");
        return;
    };
    let env_or =
        |key: &str, default: &str| std::env::var(key).unwrap_or_else(|_| default.to_string());
    let config = ConnectionConfig {
        driver: DriverId::new("odbc"),
        host: env_or("RUSTGRID_DAMENG_HOST", "127.0.0.1"),
        port: env_or("RUSTGRID_DAMENG_PORT", "5236")
            .parse()
            .unwrap_or(5236),
        username: env_or("RUSTGRID_DAMENG_USER", "SYSDBA"),
        password: Some(password),
        database: None,
        options: BTreeMap::from([
            (
                "odbc.driver".to_string(),
                env_or("RUSTGRID_DAMENG_DRIVER", "DM8 ODBC DRIVER"),
            ),
            ("odbc.engine".to_string(), "dameng".to_string()),
        ]),
        settings: ConnectionOptions::default(),
    };
    let driver = OdbcDriver::new();
    let connection = driver
        .connect(&config)
        .await
        .expect("connect DM8 through ODBC");
    let schema = env_or("RUSTGRID_DAMENG_SCHEMA", "SYSDBA");
    let qualified = format!("{schema}.RG_SEQ_LIVE");
    let _ = connection
        .execute_query(None, &format!("DROP SEQUENCE {qualified}"))
        .await;
    connection
        .execute_query(
            None,
            &format!(
                "CREATE SEQUENCE {qualified} START WITH 500 INCREMENT BY 5 \
                 MINVALUE 100 MAXVALUE 10000 CYCLE CACHE 20"
            ),
        )
        .await
        .expect("create sequence");

    let list = connection
        .list_sequences(&schema)
        .await
        .expect("list sequences");
    let listed = list
        .iter()
        .find(|sequence| sequence.name == qualified)
        .expect("created sequence is listed")
        .clone();
    assert_eq!(listed.data_type, "NUMBER");
    assert_eq!(listed.start_edit, SequenceStartEdit::Unsupported);
    assert_eq!(listed.start, Some(500));
    assert_eq!(listed.minimum, Some(100));
    assert_eq!(listed.maximum, Some(10000));
    assert_eq!(listed.increment, Some(5));
    assert_eq!(listed.cache, Some(20));
    assert!(listed.cycle);
    assert_eq!(listed.last_value, Some(500));

    let details = connection
        .sequence_details(&schema, &qualified)
        .await
        .expect("sequence details");
    assert!(details.ddl.to_ascii_uppercase().contains("CREATE SEQUENCE"));
    assert_eq!(details.start, Some(500));

    connection
        .execute_query(None, &format!("SELECT {qualified}.NEXTVAL FROM DUAL"))
        .await
        .expect("nextval");
    let used = connection
        .sequence_details(&schema, &qualified)
        .await
        .expect("details after nextval");
    assert_eq!(used.last_value, Some(600));

    let mut modified = used.clone();
    modified.increment = Some(7);
    modified.minimum = Some(150);
    modified.maximum = Some(12000);
    modified.start = Some(700);
    modified.cache = Some(5);
    modified.cycle = false;
    connection
        .save_sequence(&schema, &used, &modified, true)
        .await
        .expect("save sequence");
    let after = connection
        .sequence_details(&schema, &qualified)
        .await
        .expect("details after save");
    assert_eq!(after.increment, Some(7));
    assert_eq!(after.minimum, Some(150));
    assert_eq!(after.maximum, Some(12000));
    assert_eq!(after.cache, Some(5));
    assert!(!after.cycle);
    assert_eq!(after.last_value, Some(700));

    let _ = connection
        .execute_query(None, &format!("DROP SEQUENCE {qualified}"))
        .await;
    connection.close().await.expect("close");
}
