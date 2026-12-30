//! Live SQL Server integration test. Ignored by default because it needs a real server.
//!
//! Enable it by setting `RUSTGRID_SQLSERVER_HOST` (and optionally
//! `RUSTGRID_SQLSERVER_PORT` / `USER` / `PASSWORD` / `DATABASE`) and running:
//!
//! ```text
//! cargo test -p rustgrid-sqlserver -- --ignored
//! ```
//!
//! The test runs in a scratch **user** database (default `rustgrid_live`, created on demand): the
//! driver's `list_databases`/`user_mappings` intentionally hide the system databases, so a
//! `master` default would make the listing assertions fail.

use rustgrid_core::{
    BackupObjectKind, Connection, ConnectionConfig, Driver, DriverId, ObjectKind, PageRequest,
    Result, RowInsert, RowUpdate, UserAccount, UserDetails, UserEdit, ViewEdit,
};
use rustgrid_sqlserver::SqlServerDriver;

fn env(name: &str, fallback: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| fallback.to_string())
}

fn config(database: &str) -> ConnectionConfig {
    ConnectionConfig {
        driver: DriverId::new("sqlserver"),
        host: env("RUSTGRID_SQLSERVER_HOST", "localhost"),
        port: env("RUSTGRID_SQLSERVER_PORT", "1433")
            .parse()
            .expect("RUSTGRID_SQLSERVER_PORT must be a number"),
        username: env("RUSTGRID_SQLSERVER_USER", "sa"),
        password: Some(env("RUSTGRID_SQLSERVER_PASSWORD", "")),
        database: Some(database.to_string()),
        options: Default::default(),
        settings: Default::default(),
    }
}

/// Connect to `master`, create the scratch database when it is missing, and hand back a connection
/// opened on it together with its name.
async fn scratch_database() -> (Box<dyn Connection>, String) {
    let database = env("RUSTGRID_SQLSERVER_DATABASE", "rustgrid_live");
    let admin = SqlServerDriver::new()
        .connect(&config("master"))
        .await
        .expect("connect (master)");
    admin
        .execute_query(
            None,
            &format!("IF DB_ID(N'{database}') IS NULL CREATE DATABASE [{database}]"),
        )
        .await
        .expect("create the scratch database");
    let connection = SqlServerDriver::new()
        .connect(&config(&database))
        .await
        .expect("connect");
    (connection, database)
}

/// The 高级 page's `加密 → 不加密` option advertises `ENCRYPT_NOT_SUP`, so no TLS handshake happens
/// at all (the default `仅登录时加密` is covered by every other test).
#[tokio::test]
#[ignore = "requires a live SQL Server (RUSTGRID_SQLSERVER_*)"]
async fn schema_script_session_resolves_unqualified_objects_and_keeps_session_state() {
    let (connection, database) = scratch_database().await;
    let setup = "IF SCHEMA_ID(N'rg_script_scope') IS NULL EXEC(N'CREATE SCHEMA [rg_script_scope]'); \
        DROP TABLE IF EXISTS [dbo].[rg_script_scope_probe]; \
        DROP TABLE IF EXISTS [rg_script_scope].[rg_script_scope_probe]; \
        CREATE TABLE [dbo].[rg_script_scope_probe] (value int NOT NULL); \
        CREATE TABLE [rg_script_scope].[rg_script_scope_probe] (value int NOT NULL); \
        INSERT INTO [dbo].[rg_script_scope_probe] VALUES (1); \
        INSERT INTO [rg_script_scope].[rg_script_scope_probe] VALUES (2);";
    connection
        .execute_query_many(Some(&database), setup)
        .await
        .expect("create isolated schema and probe tables");

    let mut session = connection
        .script_session_for(Some(&database), Some("rg_script_scope"))
        .await
        .expect("open schema session")
        .expect("SQL Server pins schema sessions");
    let results = session
        .execute_many("SELECT value FROM rg_script_scope_probe")
        .await
        .expect("run unqualified schema-scoped query");
    assert_eq!(results[0].rows[0][0].as_display(), "2");
    let updated = session
        .execute("UPDATE rg_script_scope_probe SET value = 3")
        .await
        .expect("run schema-scoped DML");
    assert_eq!(updated.rows_affected, 1);

    let results = session
        .execute_many("CREATE TABLE #rg_session_probe (value int); INSERT INTO #rg_session_probe VALUES (9); SELECT value FROM #rg_session_probe")
        .await
        .expect("keep temporary table on the pinned session");
    let result = results
        .iter()
        .find(|result| result.has_result_set)
        .expect("temporary table result");
    assert_eq!(result.rows[0][0].as_display(), "9");
    drop(session);

    connection
        .execute_query_many(
            Some(&database),
            "DROP TABLE IF EXISTS [dbo].[rg_script_scope_probe]; DROP TABLE IF EXISTS [rg_script_scope].[rg_script_scope_probe]; DROP SCHEMA [rg_script_scope];",
        )
        .await
        .expect("clean up schema session fixtures");
}

#[tokio::test]
#[ignore = "requires a live SQL Server (RUSTGRID_SQLSERVER_*)"]
async fn connects_with_the_login_handshake_disabled() {
    let mut config = config("master");
    config
        .options
        .insert("sqlserver.encryption".to_string(), "none".to_string());
    let connection = SqlServerDriver::new()
        .connect(&config)
        .await
        .expect("connect with login encryption off");
    let result = connection
        .execute_query(None, "SELECT @@VERSION AS version")
        .await
        .expect("run a query on the unencrypted session");
    assert!(result.has_result_set);
    assert_eq!(result.rows.len(), 1);
}

#[tokio::test]
#[ignore = "requires a live SQL Server (RUSTGRID_SQLSERVER_*)"]
async fn dbcc_and_set_report_only_the_result_sets_the_server_sent() {
    let (connection, database) = scratch_database().await;

    // `DBCC USEROPTIONS` does not start with a keyword the driver classifies as a query, but it
    // does send a result set; the metadata the server returned must reach the grid.
    let results = connection
        .execute_query_many(Some(&database), "DBCC USEROPTIONS;")
        .await
        .expect("run DBCC USEROPTIONS");
    assert_eq!(results.len(), 1);
    assert!(results[0].has_result_set, "{results:?}");
    assert_eq!(results[0].columns.len(), 2);
    assert_eq!(results[0].columns[0].name, "Set Option");
    assert_eq!(results[0].columns[1].name, "Value");
    assert!(!results[0].rows.is_empty());

    // A `SET` statement sends no result set, so it must not open an empty result tab.
    let results = connection
        .execute_query_many(Some(&database), "SET NOCOUNT ON; SELECT 1 AS a")
        .await
        .expect("run SET then SELECT");
    assert_eq!(results.len(), 2);
    assert!(!results[0].has_result_set, "{results:?}");
    assert!(results[1].has_result_set, "{results:?}");
    assert_eq!(results[1].rows.len(), 1);
}

#[tokio::test]
#[ignore = "requires a live SQL Server (RUSTGRID_SQLSERVER_*)"]
async fn round_trips_a_live_sql_server() {
    let (connection, database) = scratch_database().await;

    let table = "rustgrid_live_users";
    let _ = connection
        .execute_query(
            Some(&database),
            &format!(
                "IF OBJECT_ID(N'[dbo].[{table}]', N'U') IS NOT NULL DROP TABLE [dbo].[{table}]"
            ),
        )
        .await;
    connection
        .execute_query(
            Some(&database),
            &format!(
                "CREATE TABLE [dbo].[{table}] (\
                    [id] INT IDENTITY(1,1) PRIMARY KEY, \
                    [name] NVARCHAR(100) NOT NULL, \
                    [age] INT NULL, \
                    [created] DATETIME2 NULL)"
            ),
        )
        .await
        .expect("create table");
    connection
        .execute_query(
            Some(&database),
            &format!(
                "INSERT INTO [dbo].[{table}] ([name], [age]) VALUES (N'ann', 30), (N'bob', 25)"
            ),
        )
        .await
        .expect("insert rows");

    // Catalog.
    let databases = connection.list_databases().await.unwrap();
    assert!(databases.iter().any(|entry| entry.name == database));
    // SQL Server object names are schema-qualified in the listing (`dbo.users`).
    let tables = connection.list_tables(&database).await.unwrap();
    assert!(
        tables
            .iter()
            .any(|entry| entry.name == format!("dbo.{table}") && entry.kind == ObjectKind::Table)
    );
    let columns = connection.columns(&database, table).await.unwrap();
    assert_eq!(columns.len(), 4);
    assert!(columns[0].primary_key);
    assert!(!columns[0].nullable);

    let page = connection
        .fetch_page(&database, table, PageRequest::new(0, 10))
        .await
        .unwrap();
    assert_eq!(page.rows.len(), 2);
    assert_eq!(page.total_rows, Some(2));

    // A schema-qualified name (as the tree shows it) works the same way.
    let page = connection
        .fetch_page(&database, &format!("dbo.{table}"), PageRequest::new(0, 10))
        .await
        .unwrap();
    assert_eq!(page.rows.len(), 2);

    // Editing.
    connection
        .update_rows(
            &database,
            table,
            &[RowUpdate {
                set: vec![("age".to_string(), Some("31".to_string()))],
                keys: vec![("id".to_string(), Some("1".to_string()))],
            }],
        )
        .await
        .unwrap();
    connection
        .insert_rows(
            &database,
            table,
            &[RowInsert {
                values: vec![
                    ("name".to_string(), Some("cy".to_string())),
                    ("age".to_string(), Some("40".to_string())),
                ],
            }],
        )
        .await
        .unwrap();
    // A transferred row carries an explicit identity value; `insert_rows` must wrap it in
    // `SET IDENTITY_INSERT` when (and only when) the batch names the identity column.
    connection
        .insert_rows(
            &database,
            table,
            &[RowInsert {
                values: vec![
                    ("id".to_string(), Some("100".to_string())),
                    ("name".to_string(), Some("zoe".to_string())),
                ],
            }],
        )
        .await
        .unwrap();
    connection
        .delete_rows(
            &database,
            table,
            &[vec![("id".to_string(), Some("2".to_string()))]],
        )
        .await
        .unwrap();

    let page = connection
        .fetch_page(&database, table, PageRequest::new(0, 10))
        .await
        .unwrap();
    assert_eq!(page.total_rows, Some(3));
    assert!(page.rows.iter().any(|row| row[0].as_display() == "100"));

    // Multi-statement script: one result per statement.
    let results = connection
        .execute_query_many(Some(&database), "SELECT 1 AS a; SELECT 2 AS b")
        .await
        .unwrap();
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|result| result.has_result_set));

    // Schema introspection.
    let schema = connection.table_schema(&database, table).await.unwrap();
    assert_eq!(schema.columns.len(), 4);
    assert!(schema.columns[0].auto_increment);

    // The info pane's DDL view rebuilds a table's CREATE script from the catalog. Identity and
    // default must not be swapped, and a descending index column must keep its direction.
    connection
        .execute_query(
            Some(&database),
            &format!("CREATE INDEX [ix_{table}_age] ON [dbo].[{table}] ([age] DESC, [name])"),
        )
        .await
        .unwrap();
    let ddl = connection
        .object_ddl(&database, &format!("dbo.{table}"), false)
        .await
        .unwrap()
        .expect("the table's DDL");
    assert!(ddl.contains("CREATE TABLE"), "{ddl}");
    assert!(ddl.contains("[id] int IDENTITY(1,1)"), "{ddl}");
    assert!(
        !ddl.contains("DEFAULT"),
        "a column default was invented: {ddl}"
    );
    assert!(ddl.contains("[age] DESC"), "{ddl}");

    // Backup metadata + row streaming + restore.
    let mut dump = connection
        .backup_object_metadata(&database, BackupObjectKind::Table, table)
        .await
        .unwrap();
    assert!(dump.ddl.to_ascii_uppercase().contains("CREATE TABLE"));
    assert_eq!(dump.fields.len(), 4);

    let mut collected: Vec<String> = Vec::new();
    let count = {
        let mut sink = |tuple: &str| -> Result<()> {
            collected.push(tuple.to_string());
            Ok(())
        };
        connection
            .stream_table_rows(&database, table, &mut sink)
            .await
            .unwrap()
    };
    assert_eq!(count, 3);
    dump.rows = collected;
    connection.restore_object(&database, &dump).await.unwrap();
    let page = connection
        .fetch_page(&database, table, PageRequest::new(0, 10))
        .await
        .unwrap();
    assert_eq!(page.total_rows, Some(3));

    // Views.
    let view = "rustgrid_live_adults";
    let _ = connection
        .execute_query(
            Some(&database),
            &format!("IF OBJECT_ID(N'[dbo].[{view}]', N'V') IS NOT NULL DROP VIEW [dbo].[{view}]"),
        )
        .await;
    connection
        .execute_query(
            Some(&database),
            &format!(
                "CREATE VIEW [dbo].[{view}] AS SELECT [name] FROM [dbo].[{table}] WHERE [age] >= 18"
            ),
        )
        .await
        .unwrap();
    let tables = connection.list_tables(&database).await.unwrap();
    assert!(
        tables
            .iter()
            .any(|entry| entry.name == format!("dbo.{view}") && entry.kind == ObjectKind::View)
    );
    let details = connection.view_details(&database, view).await.unwrap();
    assert!(
        details
            .definition
            .to_ascii_uppercase()
            .contains("CREATE VIEW")
    );
    let view_ddl = connection
        .object_ddl(&database, &format!("dbo.{view}"), true)
        .await
        .unwrap()
        .expect("the view's DDL");
    assert!(
        view_ddl.to_ascii_uppercase().contains("CREATE VIEW"),
        "{view_ddl}"
    );
    connection
        .save_view(
            &database,
            Some(view),
            &ViewEdit {
                name: view.to_string(),
                definition: format!(
                    "CREATE VIEW [dbo].[{view}] AS SELECT [name] FROM [dbo].[{table}] WHERE [age] >= 21"
                ),
            },
        )
        .await
        .unwrap();
    let details = connection.view_details(&database, view).await.unwrap();
    assert!(details.definition.contains("21"));
    connection.drop_view(&database, view).await.unwrap();

    let _ = connection
        .execute_query(
            Some(&database),
            &format!(
                "IF OBJECT_ID(N'[dbo].[{table}]', N'U') IS NOT NULL DROP TABLE [dbo].[{table}]"
            ),
        )
        .await;
    connection.close().await.unwrap();
}

/// A `UserEdit` that carries the account's loaded state unchanged, so only what the caller sets
/// afterwards is written.
fn edit_from(details: &UserDetails) -> UserEdit {
    let mut edit = empty_edit(details.account.clone());
    edit.original = Some(details.clone());
    edit.server_privileges = details.server_privileges.clone();
    edit.denied_server_privileges = details.denied_server_privileges.clone();
    edit.grant_option_server_privileges = details.grant_option_server_privileges.clone();
    edit.grants = details.grants.clone();
    edit.default_privileges = details.default_privileges.clone();
    edit.roles = details
        .roles
        .iter()
        .map(|edge| {
            (
                edge.role_user.clone(),
                edge.role_host.clone(),
                edge.admin_option,
            )
        })
        .collect();
    edit.members = details
        .members
        .iter()
        .map(|edge| {
            (
                edge.member_user.clone(),
                edge.member_host.clone(),
                edge.admin_option,
            )
        })
        .collect();
    edit
}

/// A `UserEdit` with every field except the account left empty.
fn empty_edit(account: UserAccount) -> UserEdit {
    use std::collections::BTreeSet;
    UserEdit {
        original: None,
        account,
        password: None,
        server_privileges: BTreeSet::new(),
        denied_server_privileges: BTreeSet::new(),
        grant_option_server_privileges: BTreeSet::new(),
        grants: Vec::new(),
        default_privileges: Vec::new(),
        roles: Vec::new(),
        members: Vec::new(),
        mappings: Vec::new(),
        original_mappings: Vec::new(),
        old_password: None,
        securables: Vec::new(),
        original_securables: Vec::new(),
    }
}

/// Exercises the SQL Server account features added for the Navicat-parity work: the full login
/// attribute set, 用户映射 (database user + database role) and 登录权限 (a securable grant).
#[tokio::test]
#[ignore = "requires a live SQL Server (RUSTGRID_SQLSERVER_*)"]
async fn manages_a_login_with_mapping_and_securables() {
    use rustgrid_core::PrivilegeId;
    use std::collections::BTreeSet;

    let (connection, database) = scratch_database().await;
    let login = "rustgrid_live_login";

    // Clean any leftovers from a previous run.
    let _ = connection
        .execute_query(
            Some(&database),
            &format!(
                "IF EXISTS (SELECT 1 FROM sys.database_principals WHERE name = N'{login}') \
                 DROP USER [{login}]"
            ),
        )
        .await;
    let _ = connection
        .execute_query(
            None,
            &format!("IF SUSER_ID(N'{login}') IS NOT NULL DROP LOGIN [{login}]"),
        )
        .await;

    // Create the login with the new attributes, then read them back.
    let account = UserAccount {
        user: login.to_string(),
        login_type: "SQL Server".to_string(),
        default_database: database.clone(),
        check_policy: false,
        check_expiration: false,
        ..Default::default()
    };
    let mut edit = empty_edit(account);
    edit.password = Some("Str0ng!passw0rd".to_string());
    connection.save_user(&edit).await.expect("create login");

    let details = connection
        .user_details(login, "")
        .await
        .expect("load login");
    assert_eq!(details.account.login_type, "SQL Server");
    assert_eq!(details.account.default_database, database);
    assert!(!details.account.check_policy);
    assert!(details.account.password_set);

    // 用户映射: map the login into the database with db_datareader.
    let before = connection.user_mappings(login, "").await.expect("mappings");
    assert!(before.iter().any(|mapping| mapping.database == database));
    let mut after = before.clone();
    for mapping in &mut after {
        if mapping.database == database {
            mapping.mapped = true;
            mapping.user_name = login.to_string();
            mapping.default_schema = "dbo".to_string();
            mapping.roles = ["db_datareader".to_string()].into_iter().collect();
        }
    }
    let mut edit = edit_from(&details);
    edit.mappings = after;
    edit.original_mappings = before;
    connection.save_user(&edit).await.expect("map login");

    let mapped = connection
        .user_mappings(login, "")
        .await
        .expect("mappings after");
    let row = mapped
        .iter()
        .find(|mapping| mapping.database == database)
        .expect("the mapped database");
    assert!(row.mapped);
    assert_eq!(row.user_name, login);
    assert!(row.roles.contains("db_datareader"), "{:?}", row.roles);

    // 登录权限: grant IMPERSONATE on the sa login.
    let before = connection
        .user_securables(login, "")
        .await
        .expect("securables");
    assert!(before.iter().any(|entry| entry.class == "ENDPOINT"));
    assert!(
        before
            .iter()
            .any(|entry| entry.class == "LOGIN" && entry.name == "sa")
    );
    let mut after = before.clone();
    for entry in &mut after {
        if entry.class == "LOGIN" && entry.name == "sa" {
            entry.privileges.insert(PrivilegeId::new("IMPERSONATE"));
        }
    }
    let details = connection
        .user_details(login, "")
        .await
        .expect("reload login");
    let mut edit = edit_from(&details);
    edit.securables = after;
    edit.original_securables = before;
    connection
        .save_user(&edit)
        .await
        .expect("grant impersonate");

    let after = connection
        .user_securables(login, "")
        .await
        .expect("securables after");
    let sa = after
        .iter()
        .find(|entry| entry.class == "LOGIN" && entry.name == "sa")
        .expect("the sa login row");
    assert!(
        sa.privileges.contains(&PrivilegeId::new("IMPERSONATE")),
        "{:?}",
        sa.privileges
    );

    // 服务器权限: grant VIEW SERVER STATE (also requires the master context).
    let details = connection
        .user_details(login, "")
        .await
        .expect("reload for server privilege");
    let mut edit = edit_from(&details);
    edit.server_privileges
        .insert(PrivilegeId::new("VIEW SERVER STATE"));
    connection
        .save_user(&edit)
        .await
        .expect("grant server privilege");
    let details = connection
        .user_details(login, "")
        .await
        .expect("reload after server privilege");
    assert!(
        details
            .server_privileges
            .contains(&PrivilegeId::new("VIEW SERVER STATE")),
        "{:?}",
        details.server_privileges
    );

    // 含授予选项: the 'W' state round-trips.
    let mut edit = edit_from(&details);
    edit.grant_option_server_privileges
        .insert(PrivilegeId::new("VIEW SERVER STATE"));
    connection
        .save_user(&edit)
        .await
        .expect("grant with grant option");
    let details = connection
        .user_details(login, "")
        .await
        .expect("reload after grant option");
    assert!(
        details
            .grant_option_server_privileges
            .contains(&PrivilegeId::new("VIEW SERVER STATE")),
        "{:?}",
        details.grant_option_server_privileges
    );

    // Cleanup: unmap, then drop the login (its securable grants go with it).
    let details = connection
        .user_details(login, "")
        .await
        .expect("reload cleanup");
    let before = connection
        .user_mappings(login, "")
        .await
        .expect("mappings cleanup");
    let mut after = before.clone();
    for mapping in &mut after {
        if mapping.database == database {
            mapping.mapped = false;
            mapping.roles = BTreeSet::new();
        }
    }
    let mut edit = edit_from(&details);
    edit.mappings = after;
    edit.original_mappings = before;
    connection.save_user(&edit).await.expect("unmap login");
    connection.drop_user(login, "").await.expect("drop login");

    connection.close().await.unwrap();
}

/// The table designer's write path: create a table from a `TableSchema`, read it back, alter it and
/// read it again — including SQL Server's per-column `DESC` and its unique/check constraints.
#[tokio::test]
#[ignore = "requires a live SQL Server (RUSTGRID_SQLSERVER_*)"]
async fn designer_round_trips_a_table() {
    use rustgrid_core::{CheckDef, ColumnDef, IndexColumnDef, IndexDef, TableSchema, UniqueKeyDef};

    let (connection, database) = scratch_database().await;
    let table = "dbo.rustgrid_designer";
    let _ = connection.drop_table(&database, table).await;

    let mut schema = TableSchema {
        columns: vec![
            ColumnDef {
                name: "id".to_string(),
                data_type: "int".to_string(),
                nullable: false,
                primary_key: true,
                auto_increment: true,
                ..ColumnDef::default()
            },
            ColumnDef {
                name: "code".to_string(),
                data_type: "nvarchar".to_string(),
                length: "64".to_string(),
                nullable: true,
                collation: "Latin1_General_CI_AS".to_string(),
                ..ColumnDef::default()
            },
            ColumnDef {
                name: "amount".to_string(),
                data_type: "decimal".to_string(),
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
        index_type: "NONCLUSTERED".to_string(),
        comment: String::new(),
    });
    schema.unique_keys.push(UniqueKeyDef {
        name: "uq_code".to_string(),
        columns: vec!["code".to_string()],
    });
    schema.checks.push(CheckDef {
        name: "ck_amount".to_string(),
        expression: "[amount]>(0)".to_string(),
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
        loaded
            .columns
            .iter()
            .any(|column| column.name == "id" && column.primary_key && column.auto_increment),
        "the identity column did not round trip: {:?}",
        loaded.columns
    );
    assert!(
        loaded.columns.iter().any(|column| column.name == "code"
            && column
                .collation
                .eq_ignore_ascii_case("Latin1_General_CI_AS")),
        "the column collation did not round trip: {:?}",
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
    assert!(
        loaded
            .unique_keys
            .iter()
            .any(|key| key.name == "uq_code" && key.columns == ["code".to_string()]),
        "the unique key did not round trip: {:?}",
        loaded.unique_keys
    );
    assert!(
        loaded
            .checks
            .iter()
            .any(|check| check.name == "ck_amount" && !check.expression.trim().is_empty()),
        "the check constraint did not round trip: {:?}",
        loaded.checks
    );

    // Alter: a new column, the index back to ascending, the unique key widened and the check
    // constraint dropped (by leaving it out of the modified schema).
    let mut modified = loaded.clone();
    modified.columns.push(ColumnDef {
        name: "note".to_string(),
        data_type: "nvarchar".to_string(),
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
    modified.unique_keys = vec![UniqueKeyDef {
        name: "uq_code".to_string(),
        columns: vec!["code".to_string(), "amount".to_string()],
    }];
    modified.checks.clear();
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
    assert!(
        reloaded
            .unique_keys
            .iter()
            .any(|key| key.name == "uq_code" && key.columns.len() == 2),
        "the widened unique key did not round trip: {:?}",
        reloaded.unique_keys
    );
    assert!(
        !reloaded
            .checks
            .iter()
            .any(|check| check.name == "ck_amount"),
        "the dropped check constraint is still there: {:?}",
        reloaded.checks
    );

    connection
        .drop_table(&database, table)
        .await
        .expect("drop the scratch table");
    connection.close().await.unwrap();
}

#[tokio::test]
#[ignore = "requires a live SQL Server (RUSTGRID_SQLSERVER_*)"]
async fn sequences_round_trip() {
    use rustgrid_core::SequenceStartEdit;

    let (connection, database) = scratch_database().await;
    let name = "dbo.rg_seq_live";
    let _ = connection
        .execute_query(
            Some(&database),
            &format!("IF OBJECT_ID(N'{name}', N'SO') IS NOT NULL DROP SEQUENCE {name}"),
        )
        .await;
    connection
        .execute_query(
            Some(&database),
            &format!(
                "CREATE SEQUENCE {name} AS int START WITH 500 INCREMENT BY 5 \
                 MINVALUE 100 MAXVALUE 10000 CYCLE CACHE 20"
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
    assert_eq!(listed.data_type, "int");
    assert_eq!(listed.start_edit, SequenceStartEdit::Restarts);
    assert_eq!(listed.start, Some(500));
    assert_eq!(listed.minimum, Some(100));
    assert_eq!(listed.maximum, Some(10000));
    assert_eq!(listed.increment, Some(5));
    assert_eq!(listed.cache, Some(20));
    assert!(listed.cycle);
    assert_eq!(listed.is_called, Some(false));

    let details = connection
        .sequence_details(&database, name)
        .await
        .expect("sequence details");
    assert!(details.ddl.contains("CREATE SEQUENCE"));
    assert_eq!(details.last_value, Some(500));
    assert_eq!(details.is_called, Some(false));

    connection
        .execute_query(Some(&database), &format!("SELECT NEXT VALUE FOR {name}"))
        .await
        .expect("next value");
    let used = connection
        .sequence_details(&database, name)
        .await
        .expect("details after next value");
    assert_eq!(used.is_called, Some(true));
    assert_eq!(used.last_value, Some(500));

    let mut modified = used.clone();
    modified.increment = Some(7);
    modified.minimum = Some(150);
    modified.maximum = Some(12000);
    modified.start = Some(700);
    modified.cache = Some(5);
    modified.cycle = false;
    connection
        .save_sequence(&database, &used, &modified, true)
        .await
        .expect("save sequence");
    let after = connection
        .sequence_details(&database, name)
        .await
        .expect("details after save");
    assert_eq!(after.increment, Some(7));
    assert_eq!(after.minimum, Some(150));
    assert_eq!(after.maximum, Some(12000));
    assert_eq!(after.start, Some(700));
    assert_eq!(after.cache, Some(5));
    assert!(!after.cycle);
    assert_eq!(after.is_called, Some(false));
    assert_eq!(after.last_value, Some(700));

    let _ = connection
        .execute_query(
            Some(&database),
            &format!("IF OBJECT_ID(N'{name}', N'SO') IS NOT NULL DROP SEQUENCE {name}"),
        )
        .await;
    connection.close().await.expect("close");
}

/// The selected schema applies to the shapes people write, and leaves alone what is not its own.
#[tokio::test]
#[ignore = "requires a live SQL Server (RUSTGRID_SQLSERVER_*)"]
async fn a_selected_schema_covers_everyday_queries() {
    let (connection, database) = scratch_database().await;
    connection
        .execute_query_many(
            Some(&database),
            "IF SCHEMA_ID(N'rg_ventas') IS NULL EXEC(N'CREATE SCHEMA [rg_ventas]'); \
             DROP SYNONYM IF EXISTS [rg_ventas].[rg_alias]; \
             DROP VIEW IF EXISTS [rg_ventas].[rg_vista]; \
             DROP TABLE IF EXISTS [rg_ventas].[rg_pedidos]; \
             DROP TABLE IF EXISTS [rg_ventas].[rg_clientes]; \
             DROP TABLE IF EXISTS [dbo].[rg_solo_dbo]; \
             CREATE TABLE [rg_ventas].[rg_clientes] (id int PRIMARY KEY, nombre nvarchar(50)); \
             CREATE TABLE [rg_ventas].[rg_pedidos] (id int PRIMARY KEY, cliente int, total int); \
             CREATE TABLE [dbo].[rg_solo_dbo] (id int); \
             EXEC(N'CREATE VIEW [rg_ventas].[rg_vista] AS SELECT id FROM [rg_ventas].[rg_pedidos]'); \
             CREATE SYNONYM [rg_ventas].[rg_alias] FOR [rg_ventas].[rg_pedidos]; \
             INSERT INTO [rg_ventas].[rg_clientes] VALUES (1, N'Ñandú'); \
             INSERT INTO [rg_ventas].[rg_pedidos] VALUES (10, 1, 5), (11, 1, 7); \
             INSERT INTO [dbo].[rg_solo_dbo] VALUES (42);",
        )
        .await
        .expect("create the probe objects");
    for (sql, expected) in [
        ("SELECT TOP 1 * FROM rg_pedidos ORDER BY id DESC", "11"),
        (
            "SELECT TOP (1) p.total FROM [rg_pedidos] AS p WITH (NOLOCK) ORDER BY p.id",
            "5",
        ),
        (
            "SELECT c.nombre FROM RG_PEDIDOS p\n JOIN rg_clientes c ON c.id = p.cliente -- rg_pedidos\n WHERE p.id = 10",
            "Ñandú",
        ),
        (
            "WITH t AS (SELECT total FROM rg_pedidos) SELECT SUM(total) FROM t",
            "12",
        ),
        (
            "SELECT COUNT(*) FROM rg_clientes c WHERE EXISTS (SELECT 1 FROM rg_pedidos p WHERE p.cliente = c.id)",
            "1",
        ),
        ("SELECT COUNT(*) FROM rg_vista", "2"),
        ("SELECT COUNT(*) FROM rg_alias", "2"),
        ("SELECT id FROM rg_solo_dbo", "42"),
        ("SELECT COUNT(*) FROM rg_ventas.rg_pedidos", "2"),
        (
            "DECLARE @n int = 10; SELECT total FROM rg_pedidos WHERE id = @n",
            "5",
        ),
        (
            "SELECT rg_pedidos.total FROM rg_pedidos WHERE rg_pedidos.id = 11",
            "7",
        ),
    ] {
        let mut session = connection
            .script_session_for(Some(&database), Some("rg_ventas"))
            .await
            .expect("open schema session")
            .expect("SQL Server pins schema sessions");
        let results = session
            .execute_many(sql)
            .await
            .unwrap_or_else(|error| panic!("{sql}: {error}"));
        let result = results
            .iter()
            .find(|result| result.has_result_set)
            .unwrap_or_else(|| panic!("{sql}: no result set"));
        assert_eq!(result.rows[0][0].as_display(), expected, "{sql}");
    }
    connection
        .execute_query_many(
            Some(&database),
            "DROP SYNONYM [rg_ventas].[rg_alias]; DROP VIEW [rg_ventas].[rg_vista]; \
             DROP TABLE [rg_ventas].[rg_pedidos]; DROP TABLE [rg_ventas].[rg_clientes]; \
             DROP TABLE [dbo].[rg_solo_dbo]; DROP SCHEMA [rg_ventas];",
        )
        .await
        .expect("drop the probe objects");
}
