//! Live PostgreSQL integration test. Ignored by default because it needs a real server.
//!
//! Enable it by setting `RUSTGRID_PG_PASSWORD` (and optionally
//! `RUSTGRID_PG_HOST` / `PORT` / `USER` / `DATABASE`) and running:
//!
//! ```text
//! cargo test -p rustgrid-postgresql -- --ignored
//! ```
//!
//! A throwaway server:
//!
//! ```text
//! docker run -d --name rg-pg -e POSTGRES_PASSWORD=postgres -p 5432:5432 postgres:17
//! ```

use rustgrid_core::{
    BackupObjectKind, ConnectionConfig, Driver, DriverId, ExtensionChange, FilterCondition,
    FilterNode, FilterOperator, ObjectKind, PageRequest, RowInsert, RowUpdate, SortColumn,
};
use rustgrid_postgresql::PostgresDriver;

fn env(name: &str, fallback: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| fallback.to_string())
}

fn config() -> ConnectionConfig {
    ConnectionConfig {
        driver: DriverId::new("postgresql"),
        host: env("RUSTGRID_PG_HOST", "localhost"),
        port: env("RUSTGRID_PG_PORT", "5432")
            .parse()
            .expect("RUSTGRID_PG_PORT must be a number"),
        username: env("RUSTGRID_PG_USER", "postgres"),
        password: Some(env("RUSTGRID_PG_PASSWORD", "")),
        database: Some(env("RUSTGRID_PG_DATABASE", "postgres")),
        options: Default::default(),
        settings: Default::default(),
    }
}

#[tokio::test]
#[ignore = "requires a live PostgreSQL (RUSTGRID_PG_*)"]
async fn round_trips_a_live_postgresql() {
    let config = config();
    let database = config
        .database
        .clone()
        .unwrap_or_else(|| "postgres".to_string());
    let connection = PostgresDriver::new()
        .connect(&config)
        .await
        .expect("connect");

    // Catalog: databases and schemas.
    let databases = connection.list_databases().await.unwrap();
    assert!(databases.iter().any(|entry| entry.name == database));
    let schemas = connection.list_schemas(&database).await.unwrap();
    assert!(schemas.contains(&"public".to_string()));
    assert!(!schemas.iter().any(|name| name.starts_with("pg_")));

    // Strong typing table with the tricky column types.
    let table = "public.rustgrid_live_users";
    let _ = connection
        .execute_query(
            Some(&database),
            &format!("DROP TABLE IF EXISTS {table} CASCADE"),
        )
        .await;
    connection
        .execute_query(
            Some(&database),
            &format!(
                "CREATE TABLE {table} (\
                    id serial PRIMARY KEY, \
                    name varchar(100) NOT NULL, \
                    age integer NULL, \
                    active boolean NULL, \
                    amount numeric(12,2) NULL, \
                    created timestamptz NULL, \
                    tags text[] NULL, \
                    doc jsonb NULL)"
            ),
        )
        .await
        .expect("create table");
    connection
        .execute_query(
            Some(&database),
            &format!(
                "INSERT INTO {table} (name, age, active, amount, created, tags, doc) VALUES \
                 ('ann', 30, true, 12.30, '2024-01-02 03:04:05+00', ARRAY['a','b'], '{{\"k\":1}}'), \
                 ('bob', 25, false, 99.99, NULL, NULL, NULL)"
            ),
        )
        .await
        .expect("insert rows");

    let tables = connection.list_tables(&database).await.unwrap();
    assert!(
        tables
            .iter()
            .any(|entry| entry.name == table && entry.kind == ObjectKind::Table)
    );
    let columns = connection.columns(&database, table).await.unwrap();
    assert!(
        columns
            .iter()
            .any(|column| column.name == "id" && column.primary_key)
    );
    assert!(
        columns
            .iter()
            .any(|column| column.name == "amount" && column.data_type.contains("numeric"))
    );

    // Paging with a filter on a strongly-typed column (binary protocol path).
    let page = connection
        .fetch_page(
            &database,
            table,
            PageRequest::new(0, 10)
                .with_order_by(vec![SortColumn {
                    column: "id".to_string(),
                    descending: false,
                }])
                .with_filter(vec![FilterNode::Condition(FilterCondition {
                    column: "age".to_string(),
                    operator: FilterOperator::GreaterOrEqual,
                    value: "26".to_string(),
                    value2: String::new(),
                    conjunction: Default::default(),
                    enabled: true,
                })]),
        )
        .await
        .unwrap();
    assert_eq!(page.total_rows, Some(1));
    assert_eq!(page.rows.len(), 1);
    // `numeric`/array/json values stay readable text on the binary path.
    let amount_index = columns.iter().position(|c| c.name == "amount").unwrap();
    assert_eq!(page.rows[0][amount_index].as_display(), "12.30");

    // Editing across the strongly-typed columns.
    connection
        .update_rows(
            &database,
            table,
            &[RowUpdate {
                set: vec![
                    ("age".to_string(), Some("31".to_string())),
                    ("active".to_string(), Some("false".to_string())),
                    ("amount".to_string(), Some("1000.50".to_string())),
                    (
                        "created".to_string(),
                        Some("2024-06-07 08:09:10+00".to_string()),
                    ),
                ],
                keys: vec![("id".to_string(), Some("1".to_string()))],
            }],
        )
        .await
        .expect("update rows");
    connection
        .insert_rows(
            &database,
            table,
            &[RowInsert {
                values: vec![
                    ("name".to_string(), Some("carol".to_string())),
                    ("age".to_string(), Some("40".to_string())),
                    ("active".to_string(), Some("true".to_string())),
                    ("amount".to_string(), Some("7.25".to_string())),
                ],
            }],
        )
        .await
        .expect("insert rows");

    // Arbitrary SQL: multi-statement, a dollar-quoted function and a real transaction.
    let many = connection
        .execute_query_many(
            Some(&database),
            "BEGIN; INSERT INTO public.rustgrid_live_users (name) VALUES ('dave'); COMMIT;",
        )
        .await
        .unwrap();
    assert!(many.len() >= 3);
    let count: i64 = connection
        .execute_query(
            Some(&database),
            "SELECT count(*) FROM public.rustgrid_live_users",
        )
        .await
        .unwrap()
        .rows[0][0]
        .as_display()
        .parse()
        .unwrap();
    // Two initial rows, the `carol` insert and the transaction's `dave`.
    assert_eq!(count, 4);

    connection
        .execute_query(
            Some(&database),
            "CREATE OR REPLACE FUNCTION public.rustgrid_live_add(a integer, b integer) \
             RETURNS integer LANGUAGE sql AS $$ SELECT a + b; $$",
        )
        .await
        .expect("create function");
    let sum = connection
        .execute_query(Some(&database), "SELECT public.rustgrid_live_add(2, 3)")
        .await
        .unwrap();
    assert_eq!(sum.rows[0][0].as_display(), "5");

    // A zero-row SELECT still reports its columns (prepare fallback).
    let empty = connection
        .execute_query(
            Some(&database),
            "SELECT id, name FROM public.rustgrid_live_users WHERE id = -1",
        )
        .await
        .unwrap();
    assert!(empty.has_result_set);
    assert_eq!(empty.columns.len(), 2);

    // Schema management.
    let _ = connection
        .execute_query(
            Some(&database),
            "DROP SCHEMA IF EXISTS rustgrid_live_schema",
        )
        .await;
    connection
        .create_schema(&database, "rustgrid_live_schema")
        .await
        .expect("create schema");
    assert!(
        connection
            .list_schemas(&database)
            .await
            .unwrap()
            .contains(&"rustgrid_live_schema".to_string())
    );
    connection
        .drop_schema(&database, "rustgrid_live_schema")
        .await
        .expect("drop schema");

    // Table designer read + a view.
    let schema = connection.table_schema(&database, table).await.unwrap();
    assert!(
        schema
            .columns
            .iter()
            .any(|column| column.name == "id" && column.auto_increment)
    );
    let table_ddl = connection
        .object_ddl(&database, table, false)
        .await
        .unwrap()
        .expect("the table's DDL");
    assert!(
        table_ddl.to_ascii_uppercase().contains("CREATE TABLE"),
        "{table_ddl}"
    );
    let _ = connection
        .execute_query(
            Some(&database),
            "DROP VIEW IF EXISTS public.rustgrid_live_view",
        )
        .await;
    connection
        .execute_query(
            Some(&database),
            "CREATE VIEW public.rustgrid_live_view AS SELECT id, name FROM public.rustgrid_live_users",
        )
        .await
        .expect("create view");
    let views = connection.list_tables(&database).await.unwrap();
    assert!(
        views.iter().any(
            |entry| entry.name == "public.rustgrid_live_view" && entry.kind == ObjectKind::View
        )
    );
    let view_ddl = connection
        .object_ddl(&database, "public.rustgrid_live_view", true)
        .await
        .unwrap()
        .expect("the view's DDL");
    assert!(
        view_ddl.to_ascii_uppercase().contains("CREATE VIEW"),
        "{view_ddl}"
    );
    // Opening a view must not fail on the missing `ctid`.
    connection
        .fetch_page(
            &database,
            "public.rustgrid_live_view",
            PageRequest::new(0, 10),
        )
        .await
        .expect("page a view");

    // Routines and roles.
    let routines = connection.list_routine_infos(&database).await.unwrap();
    assert!(
        routines
            .iter()
            .any(|routine| routine.name.starts_with("public.rustgrid_live_add("))
    );
    let users = connection.list_users().await.unwrap();
    assert!(!users.is_empty());

    // The view depends on the table, so drop it before the table is restored (PostgreSQL refuses
    // to drop a table another object depends on).
    let _ = connection
        .execute_query(
            Some(&database),
            "DROP VIEW IF EXISTS public.rustgrid_live_view",
        )
        .await;

    // Backup metadata + restore (including sequence reset).
    let dump = connection
        .backup_object_metadata(&database, BackupObjectKind::Table, table)
        .await
        .unwrap();
    let mut rows: Vec<String> = Vec::new();
    connection
        .stream_table_rows(&database, table, &mut |row| {
            rows.push(row.to_string());
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(rows.len(), 4);
    let mut restored = dump;
    restored.rows = rows;
    connection
        .restore_object(&database, &restored)
        .await
        .unwrap();
    // A subsequent insert must not collide with the restored sequence.
    connection
        .insert_rows(
            &database,
            table,
            &[RowInsert {
                values: vec![("name".to_string(), Some("erin".to_string()))],
            }],
        )
        .await
        .expect("insert after restore");

    let _ = connection
        .execute_query(
            Some(&database),
            "DROP VIEW IF EXISTS public.rustgrid_live_view",
        )
        .await;
    let _ = connection
        .execute_query(
            Some(&database),
            "DROP FUNCTION IF EXISTS public.rustgrid_live_add(integer, integer)",
        )
        .await;
    let _ = connection
        .execute_query(
            Some(&database),
            "DROP TABLE IF EXISTS public.rustgrid_live_users CASCADE",
        )
        .await;
    connection.close().await.unwrap();
}

/// The table designer's write path: create a table from a `TableSchema`, read it back, alter it and
/// read it again — including a per-column `DESC` in the index.
#[tokio::test]
#[ignore = "requires a live PostgreSQL (RUSTGRID_PG_*)"]
async fn designer_round_trips_a_table() {
    use rustgrid_core::{ColumnDef, IndexColumnDef, IndexDef, TableSchema};

    let config = config();
    let database = config
        .database
        .clone()
        .unwrap_or_else(|| "postgres".to_string());
    let connection = PostgresDriver::new()
        .connect(&config)
        .await
        .expect("connect");

    let table = "public.rustgrid_designer";
    let _ = connection.drop_table(&database, table).await;

    let mut schema = TableSchema {
        columns: vec![
            ColumnDef {
                name: "id".to_string(),
                data_type: "bigint".to_string(),
                nullable: false,
                primary_key: true,
                auto_increment: true,
                identity: "ALWAYS".to_string(),
                identity_start: "1000".to_string(),
                identity_increment: "2".to_string(),
                ..ColumnDef::default()
            },
            ColumnDef {
                name: "code".to_string(),
                data_type: "character varying".to_string(),
                length: "64".to_string(),
                nullable: true,
                ..ColumnDef::default()
            },
            ColumnDef {
                name: "amount".to_string(),
                data_type: "numeric".to_string(),
                length: "10".to_string(),
                decimals: "2".to_string(),
                nullable: true,
                comment: "the amount".to_string(),
                ..ColumnDef::default()
            },
        ],
        ..TableSchema::default()
    };
    schema.indexes.push(IndexDef {
        name: "ix_code".to_string(),
        columns: vec![
            IndexColumnDef {
                name: "code".to_string(),
                descending: true,
                prefix_length: String::new(),
            },
            IndexColumnDef::new("amount"),
        ],
        unique: false,
        primary: false,
        index_type: String::new(),
        comment: String::new(),
    });
    connection
        .save_table_schema(&database, table, None, &schema)
        .await
        .expect("create the table");

    let loaded = connection
        .table_schema(&database, table)
        .await
        .expect("read the table back");
    assert!(
        loaded.columns.iter().any(|column| {
            column.name == "id"
                && column.primary_key
                && column.auto_increment
                && column.identity == "ALWAYS"
                && column.identity_start == "1000"
                && column.identity_increment == "2"
        }),
        "the identity column did not round trip: {:?}",
        loaded.columns
    );
    assert!(
        loaded
            .columns
            .iter()
            .any(|column| column.name == "amount" && column.comment == "the amount"),
        "the column comment did not round trip: {:?}",
        loaded.columns
    );
    let index = loaded
        .indexes
        .iter()
        .find(|index| index.name == "ix_code")
        .unwrap_or_else(|| panic!("ix_code is missing: {:?}", loaded.indexes));
    assert_eq!(index.columns.len(), 2, "{:?}", index.columns);
    assert!(
        index.columns[0].descending,
        "the descending sort did not round trip: {:?}",
        index.columns
    );
    assert_eq!(index.columns[1].name, "amount");

    // Alter: a new column, and the index back to an ascending list.
    let mut modified = loaded.clone();
    modified.columns.push(ColumnDef {
        name: "note".to_string(),
        data_type: "character varying".to_string(),
        length: "50".to_string(),
        nullable: true,
        ..ColumnDef::default()
    });
    let index = modified
        .indexes
        .iter_mut()
        .find(|index| index.name == "ix_code")
        .expect("ix_code");
    index.columns = vec![IndexColumnDef::new("code"), IndexColumnDef::new("amount")];
    connection
        .save_table_schema(&database, table, Some(&loaded), &modified)
        .await
        .expect("alter the table");

    let reloaded = connection
        .table_schema(&database, table)
        .await
        .expect("read the altered table back");
    assert!(reloaded.columns.iter().any(|column| column.name == "note"));
    let index = reloaded
        .indexes
        .iter()
        .find(|index| index.name == "ix_code")
        .expect("ix_code after the alter");
    assert!(
        !index.columns[0].descending,
        "the ascending sort did not round trip: {:?}",
        index.columns
    );

    connection
        .drop_table(&database, table)
        .await
        .expect("drop the scratch table");
    connection.close().await.unwrap();
}

/// The designer no longer models PostgreSQL rules or exclusion constraints. A table carrying both
/// must still load, and saving another property must leave the rule and constraint untouched.
#[tokio::test]
#[ignore = "requires a live PostgreSQL (RUSTGRID_PG_*)"]
async fn designer_preserves_existing_rules_and_exclusions() {
    let config = config();
    let database = config
        .database
        .clone()
        .unwrap_or_else(|| "postgres".to_string());
    let connection = PostgresDriver::new()
        .connect(&config)
        .await
        .expect("connect");
    let table = "public.rustgrid_legacy_objects";
    let _ = connection
        .execute_query(
            Some(&database),
            &format!("DROP TABLE IF EXISTS {table} CASCADE"),
        )
        .await;
    connection
        .execute_query(
            Some(&database),
            &format!(
                "CREATE TABLE {table} (\
                 id integer PRIMARY KEY, code text NOT NULL, during tsrange NOT NULL, \
                 CONSTRAINT ex_no_overlap EXCLUDE USING gist (during WITH &&))"
            ),
        )
        .await
        .expect("create table with an exclusion constraint");
    connection
        .execute_query(
            Some(&database),
            &format!("CREATE RULE r_no_delete AS ON DELETE TO {table} DO INSTEAD NOTHING"),
        )
        .await
        .expect("create a rewrite rule");

    let loaded = connection
        .table_schema(&database, table)
        .await
        .expect("load a table with a rule and exclusion constraint");
    assert!(loaded.columns.iter().any(|column| column.name == "code"));
    let mut modified = loaded.clone();
    modified.options.comment = "edited".to_string();
    connection
        .save_table_schema(&database, table, Some(&loaded), &modified)
        .await
        .expect("save the table comment");

    let reloaded = connection
        .table_schema(&database, table)
        .await
        .expect("reload the table");
    assert_eq!(reloaded.options.comment, "edited");
    let exclusions: i64 = connection
        .execute_query(
            Some(&database),
            &format!(
                "SELECT count(*) FROM pg_constraint \
                 WHERE conrelid = '{table}'::regclass \
                   AND conname = 'ex_no_overlap' AND contype = 'x'"
            ),
        )
        .await
        .expect("query the exclusion constraint")
        .rows[0][0]
        .as_display()
        .parse()
        .expect("count");
    assert_eq!(exclusions, 1, "the exclusion constraint must be preserved");
    let rules: i64 = connection
        .execute_query(
            Some(&database),
            &format!(
                "SELECT count(*) FROM pg_rewrite r JOIN pg_class c ON c.oid = r.ev_class \
                 WHERE c.oid = '{table}'::regclass AND r.rulename = 'r_no_delete'"
            ),
        )
        .await
        .expect("query the rewrite rule")
        .rows[0][0]
        .as_display()
        .parse()
        .expect("count");
    assert_eq!(rules, 1, "the rewrite rule must be preserved");
    let _ = connection
        .execute_query(Some(&database), &format!("DROP TABLE {table} CASCADE"))
        .await;
    connection.close().await.unwrap();
}

/// Regression for the query editor showing no result grid on PostgreSQL: the pinned script
/// session must report result sets, not only row counts.
#[tokio::test]
#[ignore = "requires a live PostgreSQL (RUSTGRID_PG_*)"]
async fn script_session_returns_result_sets() {
    let config = config();
    let database = config
        .database
        .clone()
        .unwrap_or_else(|| "postgres".to_string());
    let connection = PostgresDriver::new()
        .connect(&config)
        .await
        .expect("connect");
    let mut session = connection
        .script_session(Some(&database))
        .await
        .expect("open the script session")
        .expect("pin a connection");

    let results = session
        .execute_many("SELECT 1 AS n, 'x'::text AS t")
        .await
        .expect("run the select");
    assert_eq!(results.len(), 1);
    assert!(
        results[0].has_result_set,
        "a SELECT produced no result set: {results:?}"
    );
    assert_eq!(results[0].columns.len(), 2);
    assert_eq!(results[0].rows.len(), 1);
    assert_eq!(results[0].statement, "SELECT 1 AS n, 'x'::text AS t");

    // A zero-row result set still exposes its columns, so the grid can show an empty table.
    let empty = session
        .execute_many("SELECT 1 AS n WHERE false")
        .await
        .expect("run the empty select");
    assert_eq!(empty.len(), 1);
    assert!(empty[0].has_result_set);
    assert_eq!(empty[0].columns.len(), 1);
    assert!(empty[0].rows.is_empty());

    // Return the pinned connection before closing the pool; `close` waits for checked-out ones.
    drop(session);
    connection.close().await.unwrap();
}

/// The query editor's 模式 dropdown must point the pinned session's `search_path` at that schema,
/// so `SELECT * FROM orders` finds the table the dropdown shows.
#[tokio::test]
#[ignore = "requires a live PostgreSQL (RUSTGRID_PG_*)"]
async fn script_session_uses_the_selected_schema() {
    let config = config();
    let database = config
        .database
        .clone()
        .unwrap_or_else(|| "postgres".to_string());
    let connection = PostgresDriver::new()
        .connect(&config)
        .await
        .expect("connect");

    let schema = "rustgrid_live_search_schema";
    let table = "rustgrid_live_search_items";
    let _ = connection
        .execute_query(
            Some(&database),
            &format!("DROP SCHEMA IF EXISTS {schema} CASCADE"),
        )
        .await;
    connection
        .execute_query(Some(&database), &format!("CREATE SCHEMA {schema}"))
        .await
        .expect("create the schema");
    connection
        .execute_query(
            Some(&database),
            &format!("CREATE TABLE {schema}.{table} (id integer PRIMARY KEY)"),
        )
        .await
        .expect("create the table");

    let mut session = connection
        .script_session_for(Some(&database), Some(schema))
        .await
        .expect("open the selected schema's session")
        .expect("pin a connection");
    session
        .execute(&format!("SELECT count(*) FROM {table}"))
        .await
        .expect("an unqualified name resolves in the selected schema");
    drop(session);

    // The same unqualified name does not resolve from another schema.
    let mut public = connection
        .script_session_for(Some(&database), Some("public"))
        .await
        .expect("open the public session")
        .expect("pin a connection");
    assert!(
        public
            .execute(&format!("SELECT count(*) FROM {table}"))
            .await
            .is_err(),
        "the table must not be visible from public"
    );
    drop(public);

    connection
        .execute_query(Some(&database), &format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .expect("drop the schema");
    connection.close().await.unwrap();
}

#[tokio::test]
#[ignore = "requires a live PostgreSQL (RUSTGRID_PG_*)"]
async fn manages_extensions_on_a_live_postgresql() {
    let config = config();
    let database = config
        .database
        .clone()
        .unwrap_or_else(|| "postgres".to_string());
    let connection = PostgresDriver::new()
        .connect(&config)
        .await
        .expect("connect");

    let schema = "rustgrid_live_ext_schema";
    for name in ["earthdistance", "cube", "hstore", "intarray", "citext"] {
        let _ = connection
            .apply_extension(
                &database,
                &ExtensionChange::Drop {
                    name: name.to_string(),
                    cascade: true,
                },
            )
            .await;
    }
    let _ = connection
        .execute_query(
            Some(&database),
            &format!("DROP SCHEMA IF EXISTS {schema} CASCADE"),
        )
        .await;
    connection
        .create_schema(&database, schema)
        .await
        .expect("create the extension test schema");

    let extensions = connection
        .list_extensions(&database)
        .await
        .expect("list extensions");
    let plpgsql = extensions
        .iter()
        .find(|extension| extension.name == "plpgsql")
        .expect("plpgsql is listed");
    assert!(plpgsql.is_installed(), "plpgsql is installed by default");
    assert!(
        !plpgsql.versions.is_empty(),
        "plpgsql exposes its available versions"
    );

    let hstore = extensions
        .iter()
        .find(|extension| extension.name == "hstore")
        .expect("hstore is available")
        .clone();
    assert!(!hstore.is_installed());
    assert!(!hstore.versions.is_empty());
    let hstore_default = hstore.default_version.clone();

    connection
        .apply_extension(
            &database,
            &ExtensionChange::Install {
                name: "hstore".to_string(),
                schema: Some("public".to_string()),
                version: Some(hstore_default.clone()),
                cascade: false,
                comment: Some("rustgrid live hstore".to_string()),
            },
        )
        .await
        .expect("install hstore");
    let installed = connection
        .list_extensions(&database)
        .await
        .unwrap()
        .into_iter()
        .find(|extension| extension.name == "hstore")
        .expect("hstore stays listed");
    assert_eq!(
        installed.installed_version.as_deref(),
        Some(hstore_default.as_str())
    );
    assert_eq!(installed.schema.as_deref(), Some("public"));
    assert_eq!(installed.comment, "rustgrid live hstore");
    assert!(!installed.owner.is_empty());

    connection
        .apply_extension(
            &database,
            &ExtensionChange::Comment {
                name: "hstore".to_string(),
                comment: Some("edited by rustgrid".to_string()),
            },
        )
        .await
        .expect("edit the extension comment");
    let commented = connection
        .list_extensions(&database)
        .await
        .unwrap()
        .into_iter()
        .find(|extension| extension.name == "hstore")
        .unwrap();
    assert_eq!(commented.comment, "edited by rustgrid");
    connection
        .apply_extension(
            &database,
            &ExtensionChange::Comment {
                name: "hstore".to_string(),
                comment: None,
            },
        )
        .await
        .expect("clear the extension comment");
    let cleared = connection
        .list_extensions(&database)
        .await
        .unwrap()
        .into_iter()
        .find(|extension| extension.name == "hstore")
        .unwrap();
    assert_ne!(cleared.comment, "edited by rustgrid");

    assert!(installed.relocatable);
    connection
        .apply_extension(
            &database,
            &ExtensionChange::SetSchema {
                name: "hstore".to_string(),
                schema: schema.to_string(),
            },
        )
        .await
        .expect("move hstore to another schema");
    let moved = connection
        .list_extensions(&database)
        .await
        .unwrap()
        .into_iter()
        .find(|extension| extension.name == "hstore")
        .unwrap();
    assert_eq!(moved.schema.as_deref(), Some(schema));

    // earthdistance depends on cube: CASCADE installs both and `requires` reports the dependency.
    // PostgreSQL 9.3-9.5 has no CREATE EXTENSION ... CASCADE, so install the dependency first there.
    if !connection.supports_extension_cascade() {
        connection
            .apply_extension(
                &database,
                &ExtensionChange::Install {
                    name: "cube".to_string(),
                    schema: None,
                    version: None,
                    cascade: false,
                    comment: None,
                },
            )
            .await
            .expect("install cube before earthdistance on a pre-9.6 server");
    }
    connection
        .apply_extension(
            &database,
            &ExtensionChange::Install {
                name: "earthdistance".to_string(),
                schema: None,
                version: None,
                cascade: true,
                comment: None,
            },
        )
        .await
        .expect("install earthdistance with cascade");
    let with_dependency = connection.list_extensions(&database).await.unwrap();
    let earthdistance = with_dependency
        .iter()
        .find(|extension| extension.name == "earthdistance")
        .expect("earthdistance listed");
    assert!(earthdistance.is_installed());
    assert!(
        earthdistance
            .requires
            .iter()
            .any(|required| required == "cube")
    );
    assert!(
        with_dependency
            .iter()
            .any(|extension| extension.name == "cube" && extension.is_installed()),
        "CASCADE installed cube"
    );
    connection
        .apply_extension(
            &database,
            &ExtensionChange::Drop {
                name: "earthdistance".to_string(),
                cascade: false,
            },
        )
        .await
        .expect("drop earthdistance");
    let after_drop = connection.list_extensions(&database).await.unwrap();
    assert!(
        !after_drop
            .iter()
            .any(|extension| extension.name == "earthdistance" && extension.is_installed())
    );
    assert!(
        after_drop
            .iter()
            .any(|extension| extension.name == "cube" && extension.is_installed()),
        "dropping earthdistance left cube installed"
    );
    connection
        .apply_extension(
            &database,
            &ExtensionChange::Drop {
                name: "cube".to_string(),
                cascade: true,
            },
        )
        .await
        .expect("drop cube");

    // Pick an extension with more than one installable version to exercise installing an older
    // version and `ALTER EXTENSION ... UPDATE`. Old PostgreSQL releases have fewer versions, so
    // the update part is conditional on the server offering a path.
    let candidates: Vec<_> = connection
        .list_extensions(&database)
        .await
        .unwrap()
        .into_iter()
        .filter(|extension| {
            !extension.is_installed()
                && ["intarray", "citext", "hstore"].contains(&extension.name.as_str())
                && extension.versions.len() > 1
        })
        .collect();
    if let Some(candidate) = candidates.into_iter().next() {
        let old_version = candidate
            .versions
            .iter()
            .find(|version| version.version != candidate.default_version)
            .map(|version| version.version.clone())
            .expect("a non-default version exists");
        connection
            .apply_extension(
                &database,
                &ExtensionChange::Install {
                    name: candidate.name.clone(),
                    schema: None,
                    version: Some(old_version.clone()),
                    cascade: true,
                    comment: None,
                },
            )
            .await
            .expect("install an older extension version");
        let installed = connection
            .list_extensions(&database)
            .await
            .unwrap()
            .into_iter()
            .find(|extension| extension.name == candidate.name)
            .expect("candidate stays listed");
        assert_eq!(
            installed.installed_version.as_deref(),
            Some(old_version.as_str())
        );
        if let Some(target) = installed.update_versions.first().cloned() {
            connection
                .apply_extension(
                    &database,
                    &ExtensionChange::Update {
                        name: candidate.name.clone(),
                        version: Some(target.clone()),
                    },
                )
                .await
                .expect("update the extension");
            let updated = connection
                .list_extensions(&database)
                .await
                .unwrap()
                .into_iter()
                .find(|extension| extension.name == candidate.name)
                .unwrap();
            assert_eq!(updated.installed_version.as_deref(), Some(target.as_str()));
        }
        connection
            .apply_extension(
                &database,
                &ExtensionChange::Drop {
                    name: candidate.name.clone(),
                    cascade: true,
                },
            )
            .await
            .expect("drop the candidate extension");
    }

    let error = connection
        .apply_extension(
            &database,
            &ExtensionChange::Install {
                name: "rustgrid_missing_extension".to_string(),
                schema: None,
                version: None,
                cascade: false,
                comment: None,
            },
        )
        .await
        .expect_err("a missing extension is rejected");
    assert!(
        error.to_string().contains("rustgrid_missing_extension"),
        "the server error names the extension: {error}"
    );

    connection
        .apply_extension(
            &database,
            &ExtensionChange::Drop {
                name: "hstore".to_string(),
                cascade: true,
            },
        )
        .await
        .expect("drop hstore");
    connection
        .execute_query(Some(&database), &format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .expect("drop the extension test schema");
    connection.close().await.unwrap();
}

#[tokio::test]
#[ignore = "requires a live PostgreSQL (RUSTGRID_PG_*)"]
async fn sequences_round_trip() {
    let config = config();
    let database = config
        .database
        .clone()
        .unwrap_or_else(|| "postgres".to_string());
    let connection = PostgresDriver::new()
        .connect(&config)
        .await
        .expect("connect");
    let name = "public.rustgrid_live_seq";
    let _ = connection
        .execute_query(Some(&database), &format!("DROP SEQUENCE IF EXISTS {name}"))
        .await;
    connection
        .execute_query(
            Some(&database),
            &format!(
                "CREATE SEQUENCE {name} AS integer INCREMENT BY 3 MINVALUE 10 MAXVALUE 1000 \
                 START WITH 20 CACHE 5 CYCLE"
            ),
        )
        .await
        .expect("create sequence");

    let list = connection
        .list_sequences(&database)
        .await
        .expect("list sequences");
    let listed = list
        .iter()
        .find(|sequence| sequence.name == name)
        .expect("created sequence is listed")
        .clone();
    assert_eq!(listed.data_type, "integer");
    assert_eq!(listed.start, Some(20));
    assert_eq!(listed.minimum, Some(10));
    assert_eq!(listed.maximum, Some(1000));
    assert_eq!(listed.increment, Some(3));
    assert_eq!(listed.cache, Some(5));
    assert!(listed.cycle);

    let details = connection
        .sequence_details(&database, name)
        .await
        .expect("sequence details");
    assert_eq!(details.last_value, Some(20));
    assert_eq!(details.is_called, Some(false));
    assert!(details.ddl.contains("CREATE SEQUENCE"));
    assert!(details.ddl.contains("INCREMENT BY 3"));

    let mut modified = details.clone();
    modified.increment = Some(4);
    modified.minimum = Some(10);
    modified.maximum = Some(2000);
    modified.start = Some(25);
    modified.cache = Some(2);
    modified.cycle = false;
    connection
        .save_sequence(&database, &details, &modified, true)
        .await
        .expect("save sequence");
    let after = connection
        .sequence_details(&database, name)
        .await
        .expect("details after save");
    assert_eq!(after.increment, Some(4));
    assert_eq!(after.maximum, Some(2000));
    assert_eq!(after.start, Some(25));
    assert_eq!(after.cache, Some(2));
    assert!(!after.cycle);
    assert_eq!(after.is_called, Some(false));

    connection
        .execute_query(Some(&database), &format!("SELECT nextval('{name}')"))
        .await
        .expect("nextval");
    let called = connection
        .sequence_details(&database, name)
        .await
        .expect("details after nextval");
    assert_eq!(called.is_called, Some(true));

    let _ = connection
        .execute_query(Some(&database), &format!("DROP SEQUENCE {name}"))
        .await;
    connection.close().await.unwrap();
}

/// The ER model comes from four `pg_catalog` queries scoped to one schema: partitions fold into
/// their parent, unique indexes count as unique keys, cross-schema references keep their schema.
#[tokio::test]
#[ignore = "requires a live PostgreSQL (RUSTGRID_PG_*)"]
async fn er_model_reads_a_schema_in_batches() {
    let config = config();
    let database = config
        .database
        .clone()
        .unwrap_or_else(|| "postgres".to_string());
    let connection = PostgresDriver::new()
        .connect(&config)
        .await
        .expect("connect");
    let script = "DROP SCHEMA IF EXISTS rg_er CASCADE; DROP SCHEMA IF EXISTS rg_er_ref CASCADE; \
        CREATE SCHEMA rg_er_ref; CREATE TABLE rg_er_ref.tenants (id int PRIMARY KEY); \
        CREATE SCHEMA rg_er; \
        CREATE TABLE rg_er.customers (id int PRIMARY KEY, email text NOT NULL); \
        CREATE UNIQUE INDEX customers_email_uq ON rg_er.customers (email); \
        COMMENT ON TABLE rg_er.customers IS 'people who buy'; \
        CREATE TABLE rg_er.orders (id int PRIMARY KEY, \
            customer_id int NOT NULL REFERENCES rg_er.customers(id) ON DELETE CASCADE, \
            tenant_id int REFERENCES rg_er_ref.tenants(id), \
            amount numeric(12,2)); \
        COMMENT ON COLUMN rg_er.orders.amount IS 'gross'; \
        CREATE TABLE rg_er.profiles (customer_id int UNIQUE REFERENCES rg_er.customers(id), bio text); \
        CREATE TABLE rg_er.events (id int, at date NOT NULL, order_id int REFERENCES rg_er.orders(id), \
            PRIMARY KEY (id, at)) PARTITION BY RANGE (at); \
        CREATE TABLE rg_er.events_2026 PARTITION OF rg_er.events \
            FOR VALUES FROM ('2026-01-01') TO ('2027-01-01'); \
        CREATE VIEW rg_er.recent AS SELECT * FROM rg_er.orders;";
    connection
        .execute_query_many(Some(&database), script)
        .await
        .expect("create the ER fixture");

    let model = connection
        .er_model(&database, Some("rg_er"))
        .await
        .expect("er model");
    let names: Vec<&str> = model.tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, vec!["customers", "events", "orders", "profiles"]);
    assert!(model.tables.iter().all(|t| t.schema == "rg_er"));
    assert_eq!(model.tables[0].comment, "people who buy");
    assert_eq!(model.tables[0].unique_keys, vec![vec!["email".to_string()]]);
    assert_eq!(model.tables[1].primary_key(), vec!["id", "at"]);
    let amount = model.tables[2].column("amount").unwrap();
    assert_eq!(amount.data_type, "numeric(12,2)");
    assert_eq!(amount.comment, "gross");

    let graph = rustgrid_core::ErGraph::build(model);
    assert_eq!(graph.relations.len(), 3, "{:?}", graph.relations);
    assert_eq!(graph.unresolved.len(), 1);
    assert_eq!(graph.unresolved[0].referenced_schema, "rg_er_ref");
    let orders = graph
        .relations
        .iter()
        .find(|r| graph.tables[r.child].name == "orders")
        .unwrap();
    assert_eq!(orders.on_delete, "CASCADE");
    assert_eq!(orders.parent_end, rustgrid_core::Multiplicity::ExactlyOne);
    let profiles = graph
        .relations
        .iter()
        .find(|r| graph.tables[r.child].name == "profiles")
        .unwrap();
    assert_eq!(profiles.cardinality(), rustgrid_core::Cardinality::OneToOne);

    // Without a schema the whole database is read, both schemas included.
    let all = connection
        .er_model(&database, None)
        .await
        .expect("er model");
    assert!(
        all.tables
            .iter()
            .any(|t| t.schema == "rg_er_ref" && t.name == "tenants")
    );
    assert!(ErGraphExt::resolves(&all, "tenants"));

    connection
        .execute_query_many(
            Some(&database),
            "DROP SCHEMA rg_er CASCADE; DROP SCHEMA rg_er_ref CASCADE;",
        )
        .await
        .expect("cleanup");
}

struct ErGraphExt;
impl ErGraphExt {
    /// Whether some relation of `model` points at the table `name`.
    fn resolves(model: &rustgrid_core::ErModel, name: &str) -> bool {
        let graph = rustgrid_core::ErGraph::build(model.clone());
        graph
            .relations
            .iter()
            .any(|r| graph.tables[r.parent].name == name)
    }
}

/// A schema that keeps its references by convention only (no FOREIGN KEY at all, as in an
/// application-managed or SQLite-imported database) still gets lines: inferred from the column
/// names and PostgreSQL's own type names (`bigint`, `text`, `character varying`).
#[tokio::test]
#[ignore = "requires a live PostgreSQL (RUSTGRID_PG_*)"]
async fn er_model_without_foreign_keys_infers_links_from_column_names() {
    let config = config();
    let database = config
        .database
        .clone()
        .unwrap_or_else(|| "postgres".to_string());
    let connection = PostgresDriver::new()
        .connect(&config)
        .await
        .expect("connect");
    let script = "DROP SCHEMA IF EXISTS rg_er_virtual CASCADE; CREATE SCHEMA rg_er_virtual; \
        CREATE TABLE rg_er_virtual.clans (id bigint PRIMARY KEY, name text); \
        CREATE TABLE rg_er_virtual.players (id text PRIMARY KEY, name text, clan_id bigint); \
        CREATE TABLE rg_er_virtual.player_telegram (player_id text PRIMARY KEY, \
            chat_id bigint, telegram_id bigint); \
        CREATE TABLE rg_er_virtual.raids (id bigint PRIMARY KEY, clan_id bigint, \
            leader_player_id character varying(64)); \
        CREATE TABLE rg_er_virtual.reminders (id bigint PRIMARY KEY, chat_id bigint);";
    connection
        .execute_query_many(Some(&database), script)
        .await
        .expect("create the fixture");

    let model = connection
        .er_model(&database, Some("rg_er_virtual"))
        .await
        .expect("er model");
    assert!(model.foreign_keys.is_empty());
    let graph = rustgrid_core::ErGraph::build(model).with_inferred();
    let mut links: Vec<String> = graph
        .relations
        .iter()
        .map(|r| {
            assert!(r.inferred);
            format!(
                "{}.{}->{}",
                graph.tables[r.child].name, r.child_columns[0], graph.tables[r.parent].name
            )
        })
        .collect();
    links.sort();
    assert_eq!(
        links,
        [
            "player_telegram.player_id->players",
            "players.clan_id->clans",
            "raids.clan_id->clans",
            "raids.leader_player_id->players",
        ]
    );

    connection
        .execute_query_many(Some(&database), "DROP SCHEMA rg_er_virtual CASCADE;")
        .await
        .expect("cleanup");
}

/// A schema of 400 tables in a chain loads in a handful of queries: far faster than walking the
/// designer schema table by table, and with the same tables and relations.
#[tokio::test]
#[ignore = "requires a live PostgreSQL (RUSTGRID_PG_*)"]
async fn er_model_scales_to_hundreds_of_tables() {
    let config = config();
    let database = config
        .database
        .clone()
        .unwrap_or_else(|| "postgres".to_string());
    let connection = PostgresDriver::new()
        .connect(&config)
        .await
        .expect("connect");
    let mut script =
        String::from("DROP SCHEMA IF EXISTS rg_er_big CASCADE; CREATE SCHEMA rg_er_big;");
    for index in 0..400 {
        script.push_str(&format!(
            "CREATE TABLE rg_er_big.t{index} (id int PRIMARY KEY, name text, created timestamptz{});",
            if index > 0 {
                format!(", prev_id int REFERENCES rg_er_big.t{}(id)", index - 1)
            } else {
                String::new()
            }
        ));
    }
    connection
        .execute_query_many(Some(&database), &script)
        .await
        .expect("create the big schema");

    let started = std::time::Instant::now();
    let batched = connection
        .er_model(&database, Some("rg_er_big"))
        .await
        .expect("batched model");
    let batched_time = started.elapsed();
    let started = std::time::Instant::now();
    let walked = rustgrid_core::er::collect_from_table_schemas(
        connection.as_ref(),
        &database,
        Some("rg_er_big"),
    )
    .await
    .expect("per-table model");
    let walked_time = started.elapsed();
    eprintln!("batched {batched_time:?}, per table {walked_time:?}");

    assert_eq!(batched.tables.len(), 400);
    assert_eq!(walked.tables.len(), 400);
    let batched_graph = rustgrid_core::ErGraph::build(batched);
    let walked_graph = rustgrid_core::ErGraph::build(walked);
    assert_eq!(batched_graph.relations.len(), 399);
    assert_eq!(walked_graph.relations.len(), 399);
    assert!(
        batched_time < walked_time,
        "{batched_time:?} vs {walked_time:?}"
    );

    connection
        .execute_query_many(Some(&database), "DROP SCHEMA rg_er_big CASCADE;")
        .await
        .expect("cleanup");
}
