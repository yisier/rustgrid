//! Live Dameng (DM8) ODBC table-designer integration test (ignored by default).
//!
//! Requires the DM8 ODBC driver installed and `DM_HOME` pointing at its directory. Set
//! `RUSTGRID_DAMENG_PASSWORD` and optionally `RUSTGRID_DAMENG_HOST`/`PORT`/`USER`/`DRIVER`/`SCHEMA`,
//! then:
//!
//! ```powershell
//! $env:DM_HOME="C:\path\to\dameng_odbc_win"
//! $env:RUSTGRID_DAMENG_PASSWORD="DMdba_123"
//! cargo test -p rustgrid-odbc --test live_dameng_designer -- --ignored --nocapture
//! ```

use std::collections::BTreeMap;

use rustgrid_core::{
    CheckDef, ColumnDef, ConnectionConfig, ConnectionOptions, Driver, DriverId, IndexColumnDef,
    IndexDef, TableOptions, TableSchema, TriggerDef, UniqueKeyDef, ViewEdit,
};
use rustgrid_odbc::OdbcDriver;

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}

fn config(password: String) -> ConnectionConfig {
    ConnectionConfig {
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
    }
}

#[tokio::test]
#[ignore]
async fn live_dameng_table_designer_load_save_create_and_trigger() {
    let Ok(password) = std::env::var("RUSTGRID_DAMENG_PASSWORD") else {
        eprintln!("RUSTGRID_DAMENG_PASSWORD not set; skipping");
        return;
    };
    let schema = env_or("RUSTGRID_DAMENG_SCHEMA", "SYSDBA");
    let driver = OdbcDriver::new();
    let connection = driver
        .connect(&config(password))
        .await
        .expect("connect DM8 through ODBC");

    let cleanup = [
        format!("DROP VIEW IF EXISTS {schema}.RG_D_VIEW"),
        format!("DROP TRIGGER IF EXISTS {schema}.RG_D_TRG"),
        format!("DROP TABLE IF EXISTS {schema}.RG_D_CHILD"),
        format!("DROP TABLE IF EXISTS {schema}.RG_D_NEW"),
        format!("DROP TABLE IF EXISTS {schema}.RG_D_MAIN"),
        format!("DROP TABLE IF EXISTS {schema}.RG_D_PARENT"),
    ];
    for statement in &cleanup {
        let _ = connection.execute_query(None, statement).await;
    }

    // --- Setup a table that exercises every designer feature ---------------------------------
    let setup = [
        format!(
            "CREATE TABLE {schema}.RG_D_PARENT (\
               \"PID\" INT PRIMARY KEY, \"LABEL\" VARCHAR(20))"
        ),
        format!(
            "CREATE TABLE {schema}.RG_D_MAIN (\
               \"ID\" INT IDENTITY(100, 5) NOT NULL, \
               \"CODE\" VARCHAR(20) NOT NULL, \
               \"NAME\" VARCHAR(50), \
               \"CALC\" VARCHAR(80) GENERATED ALWAYS AS ((\"CODE\" || '-' || \"NAME\")) VIRTUAL, \
               \"CREATED\" TIMESTAMP DEFAULT CURRENT_TIMESTAMP, \
               CONSTRAINT \"PK_RG_D_MAIN\" PRIMARY KEY (\"ID\"), \
               CONSTRAINT \"UQ_RG_D_MAIN_CODE\" UNIQUE (\"CODE\"), \
               CONSTRAINT \"CK_RG_D_MAIN_CODE\" CHECK (\"CODE\" <> ''))"
        ),
        format!("COMMENT ON TABLE {schema}.RG_D_MAIN IS 'main table'"),
        format!("COMMENT ON COLUMN {schema}.RG_D_MAIN.\"NAME\" IS 'display name'"),
        format!(
            "CREATE INDEX {schema}.\"IDX_RG_D_MAIN_NAME\" \
             ON {schema}.RG_D_MAIN (\"NAME\" DESC)"
        ),
        format!(
            "CREATE UNIQUE INDEX {schema}.\"UIDX_RG_D_MAIN_CODE\" \
             ON {schema}.RG_D_MAIN (\"CODE\")"
        ),
        format!(
            "CREATE OR REPLACE TRIGGER {schema}.RG_D_TRG BEFORE INSERT ON {schema}.RG_D_MAIN \
             FOR EACH ROW BEGIN NULL; END;"
        ),
        format!(
            "CREATE TABLE {schema}.RG_D_CHILD (\
               \"CID\" INT PRIMARY KEY, \"MID\" INT, \"PID\" INT, \
               CONSTRAINT \"FK_RG_D_CHILD_MAIN\" FOREIGN KEY (\"MID\") \
                 REFERENCES {schema}.RG_D_MAIN (\"ID\") ON DELETE CASCADE, \
               CONSTRAINT \"FK_RG_D_CHILD_PARENT\" FOREIGN KEY (\"PID\") \
                 REFERENCES {schema}.RG_D_PARENT (\"PID\"))"
        ),
    ];
    for statement in &setup {
        connection
            .execute_query(None, statement)
            .await
            .unwrap_or_else(|error| panic!("setup statement failed: {error}\n{statement}"));
    }

    // --- Load the table schema ----------------------------------------------------------------
    let table = format!("{schema}.RG_D_MAIN");
    let original = connection
        .table_schema(&schema, &table)
        .await
        .expect("load RG_D_MAIN");
    eprintln!("loaded columns: {:#?}", original.columns);
    eprintln!("loaded indexes: {:#?}", original.indexes);
    eprintln!("loaded constraints: {:#?}", original.unique_keys);
    eprintln!("loaded triggers: {:#?}", original.triggers);

    let find_column = |name: &str| {
        original
            .columns
            .iter()
            .find(|column| column.name == name)
            .unwrap_or_else(|| panic!("column {name} missing"))
    };
    let id = find_column("ID");
    assert!(id.auto_increment);
    assert!(id.primary_key);
    assert!(!id.nullable);
    assert_eq!(id.identity_start, "100");
    assert_eq!(id.identity_increment, "5");

    let code = find_column("CODE");
    assert!(!code.nullable);
    assert_eq!(code.length, "20");

    let name = find_column("NAME");
    assert_eq!(name.length, "50");
    assert_eq!(name.comment, "display name");

    let calc = find_column("CALC");
    assert!(!calc.generated.is_empty(), "{calc:?}");
    assert!(calc.generated.contains("CODE"), "{calc:?}");
    assert!(calc.default.is_empty(), "{calc:?}");

    let created = find_column("CREATED");
    assert_eq!(created.length, "6");
    assert_eq!(created.default, "CURRENT_TIMESTAMP");

    let index = original
        .indexes
        .iter()
        .find(|index| index.name == "IDX_RG_D_MAIN_NAME")
        .expect("user index loaded");
    assert!(!index.unique);
    assert_eq!(index.index_type, "NORMAL");
    assert_eq!(index.columns.len(), 1);
    assert_eq!(index.columns[0].name, "NAME");
    assert!(index.columns[0].descending);
    let unique_index = original
        .indexes
        .iter()
        .find(|index| index.name == "UIDX_RG_D_MAIN_CODE")
        .expect("unique index loaded");
    assert!(unique_index.unique);
    assert!(
        original
            .indexes
            .iter()
            .all(|index| !index.name.starts_with("INDEX")),
        "generated indexes must be hidden: {:?}",
        original.indexes
    );

    assert!(
        original.unique_keys.iter().any(|key| {
            key.name == "UQ_RG_D_MAIN_CODE" && key.columns == vec!["CODE".to_string()]
        }),
        "{:?}",
        original.unique_keys
    );
    assert!(
        original
            .checks
            .iter()
            .any(|check| check.name == "CK_RG_D_MAIN_CODE" && check.expression.contains("CODE")),
        "{:?}",
        original.checks
    );
    assert!(
        original.triggers.iter().any(
            |trigger| trigger.name == "RG_D_TRG" && trigger.statement.contains("BEFORE INSERT")
        ),
        "{:?}",
        original.triggers
    );
    assert_eq!(original.options.comment, "main table");

    let child = connection
        .table_schema(&schema, &format!("{schema}.RG_D_CHILD"))
        .await
        .expect("load RG_D_CHILD");
    eprintln!("child foreign keys: {:#?}", child.foreign_keys);
    let fk_main = child
        .foreign_keys
        .iter()
        .find(|key| key.name == "FK_RG_D_CHILD_MAIN")
        .expect("FK to main");
    assert_eq!(fk_main.columns, vec!["MID".to_string()]);
    assert_eq!(fk_main.referenced_schema, schema);
    assert_eq!(fk_main.referenced_table, "RG_D_MAIN");
    assert_eq!(fk_main.referenced_columns, vec!["ID".to_string()]);
    assert_eq!(fk_main.on_delete, "CASCADE");
    let fk_parent = child
        .foreign_keys
        .iter()
        .find(|key| key.name == "FK_RG_D_CHILD_PARENT")
        .expect("FK to parent");
    assert_eq!(fk_parent.on_delete, "");

    // Table DDL uses DM's own `DBMS_METADATA.GET_DDL` when available.
    let ddl = connection
        .object_ddl(&schema, &table, false)
        .await
        .expect("table ddl")
        .unwrap_or_default();
    eprintln!("object ddl:\n{ddl}");
    assert!(ddl.contains("RG_D_MAIN"), "{ddl}");

    // --- Modify the schema and save -----------------------------------------------------------
    let mut modified = original.clone();
    modified.columns.push(ColumnDef {
        name: "NOTE".to_string(),
        data_type: "VARCHAR".to_string(),
        length: "30".to_string(),
        nullable: true,
        default: "''".to_string(),
        comment: "note".to_string(),
        ..Default::default()
    });
    modified
        .columns
        .iter_mut()
        .find(|column| column.name == "NAME")
        .expect("name column")
        .length = "80".to_string();
    modified
        .columns
        .iter_mut()
        .find(|column| column.name == "NAME")
        .expect("name column")
        .comment = "updated display name".to_string();
    modified
        .columns
        .iter_mut()
        .find(|column| column.name == "CREATED")
        .expect("created column")
        .default
        .clear();
    // Modify an existing index, drop a unique index and add a new index.
    modified
        .indexes
        .iter_mut()
        .find(|index| index.name == "IDX_RG_D_MAIN_NAME")
        .expect("name index")
        .columns[0]
        .descending = false;
    modified
        .indexes
        .retain(|index| index.name != "UIDX_RG_D_MAIN_CODE");
    modified.indexes.push(IndexDef {
        name: "IDX_RG_D_MAIN_NOTE".to_string(),
        columns: vec![IndexColumnDef::new("NOTE")],
        index_type: "NORMAL".to_string(),
        ..Default::default()
    });
    modified.unique_keys.push(UniqueKeyDef {
        name: "UQ_RG_D_MAIN_NAME".to_string(),
        columns: vec!["NAME".to_string()],
    });
    modified.checks.push(CheckDef {
        name: "CK_RG_D_MAIN_NAME".to_string(),
        expression: "\"NAME\" <> ''".to_string(),
    });
    modified.options.comment = "main table updated".to_string();
    modified.triggers[0].statement = format!(
        "CREATE OR REPLACE TRIGGER {schema}.RG_D_TRG AFTER INSERT ON {schema}.RG_D_MAIN \
             FOR EACH ROW BEGIN NULL; END;"
    );

    let preview = connection.table_schema_script(&schema, &table, Some(&original), &modified);
    eprintln!("preview script:\n{preview}");
    assert!(preview.contains("DROP COLUMN \"CALC\""), "{preview}");
    assert!(preview.contains("ADD (\"CALC\""), "{preview}");
    assert!(
        preview.contains("DROP TRIGGER \"SYSDBA\".\"RG_D_TRG\""),
        "{preview}"
    );

    connection
        .save_table_schema(&schema, &table, Some(&original), &modified)
        .await
        .expect("save designer changes");

    let saved = connection
        .table_schema(&schema, &table)
        .await
        .expect("reload RG_D_MAIN");
    eprintln!("saved columns: {:#?}", saved.columns);
    eprintln!("saved indexes: {:#?}", saved.indexes);
    eprintln!("saved triggers: {:#?}", saved.triggers);
    let saved_column = |name: &str| {
        saved
            .columns
            .iter()
            .find(|column| column.name == name)
            .unwrap_or_else(|| panic!("saved column {name} missing"))
    };
    assert_eq!(saved_column("NAME").length, "80");
    assert_eq!(saved_column("NAME").comment, "updated display name");
    assert_eq!(saved_column("CREATED").default, "");
    let note = saved_column("NOTE");
    assert_eq!(note.length, "30");
    assert_eq!(note.default, "''");
    assert_eq!(note.comment, "note");
    assert!(!saved_column("CALC").generated.is_empty());
    assert!(saved_column("CALC").generated.contains("CODE"));
    assert_eq!(saved.options.comment, "main table updated");
    let saved_index = saved
        .indexes
        .iter()
        .find(|index| index.name == "IDX_RG_D_MAIN_NAME")
        .expect("saved name index");
    assert!(!saved_index.columns[0].descending);
    assert!(
        saved
            .indexes
            .iter()
            .any(|index| index.name == "IDX_RG_D_MAIN_NOTE")
    );
    assert!(
        saved
            .indexes
            .iter()
            .all(|index| index.name != "UIDX_RG_D_MAIN_CODE"),
        "{:?}",
        saved.indexes
    );
    assert!(
        saved
            .unique_keys
            .iter()
            .any(|key| key.name == "UQ_RG_D_MAIN_NAME")
    );
    assert!(
        saved
            .checks
            .iter()
            .any(|check| check.name == "CK_RG_D_MAIN_NAME")
    );
    assert!(
        saved
            .triggers
            .iter()
            .any(|trigger| trigger.name == "RG_D_TRG"
                && trigger.statement.contains("AFTER INSERT")),
        "{:?}",
        saved.triggers
    );

    // Remove the trigger and save again.
    let mut without_trigger = saved.clone();
    without_trigger.triggers.clear();
    connection
        .save_table_schema(&schema, &table, Some(&saved), &without_trigger)
        .await
        .expect("drop trigger through designer");
    let reloaded = connection
        .table_schema(&schema, &table)
        .await
        .expect("reload without trigger");
    assert!(reloaded.triggers.is_empty(), "{:?}", reloaded.triggers);

    // Modify and drop foreign keys on RG_D_CHILD.
    let mut child_modified = child.clone();
    child_modified
        .foreign_keys
        .iter_mut()
        .find(|key| key.name == "FK_RG_D_CHILD_MAIN")
        .expect("FK main")
        .on_delete
        .clear();
    child_modified
        .foreign_keys
        .retain(|key| key.name != "FK_RG_D_CHILD_PARENT");
    connection
        .save_table_schema(
            &schema,
            &format!("{schema}.RG_D_CHILD"),
            Some(&child),
            &child_modified,
        )
        .await
        .expect("save foreign key changes");
    let child_saved = connection
        .table_schema(&schema, &format!("{schema}.RG_D_CHILD"))
        .await
        .expect("reload child");
    assert_eq!(
        child_saved.foreign_keys.len(),
        1,
        "{:?}",
        child_saved.foreign_keys
    );
    assert_eq!(child_saved.foreign_keys[0].name, "FK_RG_D_CHILD_MAIN");
    assert_eq!(child_saved.foreign_keys[0].on_delete, "");

    // Adding a new identity column to an existing table (DM allows `ADD ... IDENTITY`, but never
    // `MODIFY` on an existing identity column).
    let parent_table = format!("{schema}.RG_D_PARENT");
    let parent = connection
        .table_schema(&schema, &parent_table)
        .await
        .expect("load RG_D_PARENT");
    let mut parent_modified = parent.clone();
    parent_modified.columns.push(ColumnDef {
        name: "SEQ".to_string(),
        data_type: "INT".to_string(),
        nullable: false,
        auto_increment: true,
        ..Default::default()
    });
    connection
        .save_table_schema(&schema, &parent_table, Some(&parent), &parent_modified)
        .await
        .expect("add identity column");
    let parent_saved = connection
        .table_schema(&schema, &parent_table)
        .await
        .expect("reload RG_D_PARENT");
    let seq = parent_saved
        .columns
        .iter()
        .find(|column| column.name == "SEQ")
        .expect("added SEQ column");
    assert!(seq.auto_increment, "{seq:?}");
    assert_eq!(seq.identity_start, "1");
    assert_eq!(seq.identity_increment, "1");

    // --- Create a brand-new table through the designer path -----------------------------------
    let new_table = format!("{schema}.RG_D_NEW");
    let new_schema = TableSchema {
        columns: vec![
            ColumnDef {
                name: "ID".to_string(),
                data_type: "INT".to_string(),
                nullable: false,
                primary_key: true,
                auto_increment: true,
                ..Default::default()
            },
            ColumnDef {
                name: "NAME".to_string(),
                data_type: "VARCHAR".to_string(),
                length: "40".to_string(),
                nullable: true,
                default: "''".to_string(),
                comment: "new table name".to_string(),
                ..Default::default()
            },
            ColumnDef {
                name: "AMOUNT".to_string(),
                data_type: "DECIMAL".to_string(),
                length: "12".to_string(),
                decimals: "3".to_string(),
                nullable: true,
                ..Default::default()
            },
            ColumnDef {
                name: "UPPER_NAME".to_string(),
                data_type: "VARCHAR".to_string(),
                length: "40".to_string(),
                nullable: true,
                generated: "UPPER(\"NAME\")".to_string(),
                ..Default::default()
            },
        ],
        indexes: vec![IndexDef {
            name: "IDX_RG_D_NEW_NAME".to_string(),
            columns: vec![IndexColumnDef::new("NAME")],
            index_type: "NORMAL".to_string(),
            ..Default::default()
        }],
        unique_keys: vec![UniqueKeyDef {
            name: "UQ_RG_D_NEW_NAME".to_string(),
            columns: vec!["NAME".to_string()],
        }],
        triggers: vec![TriggerDef {
            name: "RG_D_NEW_TRG".to_string(),
            statement: format!(
                "CREATE OR REPLACE TRIGGER {schema}.RG_D_NEW_TRG BEFORE INSERT ON {schema}.RG_D_NEW \
                 FOR EACH ROW BEGIN NULL; END;"
            ),
            ..Default::default()
        }],
        options: TableOptions {
            comment: "new table comment".to_string(),
            ..Default::default()
        },
        ..Default::default()
    };
    connection
        .save_table_schema(&schema, "RG_D_NEW", None, &new_schema)
        .await
        .expect("create RG_D_NEW");
    let created = connection
        .table_schema(&schema, &new_table)
        .await
        .expect("reload RG_D_NEW");
    eprintln!("created table schema: {:#?}", created);
    let created_id = created
        .columns
        .iter()
        .find(|column| column.name == "ID")
        .expect("created ID");
    assert!(created_id.auto_increment);
    assert!(created_id.primary_key);
    assert!(!created_id.nullable);
    let created_generated = created
        .columns
        .iter()
        .find(|column| column.name == "UPPER_NAME")
        .expect("created generated column");
    assert!(
        created_generated
            .generated
            .to_ascii_uppercase()
            .contains("UPPER"),
        "{created_generated:?}"
    );
    assert_eq!(
        created
            .columns
            .iter()
            .find(|column| column.name == "NAME")
            .expect("created NAME")
            .comment,
        "new table name"
    );
    let amount = created
        .columns
        .iter()
        .find(|column| column.name == "AMOUNT")
        .expect("created AMOUNT");
    assert_eq!(amount.data_type, "DECIMAL");
    assert_eq!(amount.length, "12");
    assert_eq!(amount.decimals, "3");
    assert_eq!(created.options.comment, "new table comment");
    assert!(
        created
            .indexes
            .iter()
            .any(|index| index.name == "IDX_RG_D_NEW_NAME")
    );
    assert!(
        created
            .unique_keys
            .iter()
            .any(|key| key.name == "UQ_RG_D_NEW_NAME")
    );
    assert!(
        created
            .triggers
            .iter()
            .any(|trigger| trigger.name == "RG_D_NEW_TRG")
    );

    // --- View designer load and save ----------------------------------------------------------
    let view = format!("{schema}.RG_D_VIEW");
    connection
        .execute_query(
            None,
            &format!(
                "CREATE OR REPLACE VIEW {view} AS \
                 SELECT \"ID\", \"NAME\" FROM {schema}.RG_D_MAIN"
            ),
        )
        .await
        .expect("create view");
    let details = connection
        .view_details(&schema, &view)
        .await
        .expect("view details");
    eprintln!("view definition:\n{}", details.definition);
    assert!(
        details
            .definition
            .to_ascii_uppercase()
            .contains("CREATE OR REPLACE")
    );
    let edit = ViewEdit {
        name: "RG_D_VIEW".to_string(),
        definition: format!(
            "CREATE OR REPLACE VIEW {view} AS \
             SELECT \"ID\", \"NAME\", \"NOTE\" FROM {schema}.RG_D_MAIN"
        ),
    };
    connection
        .save_view(&schema, Some(&view), &edit)
        .await
        .expect("save view");
    let details = connection
        .view_details(&schema, &view)
        .await
        .expect("reload view details");
    assert!(
        details.definition.contains("\"NOTE\""),
        "{}",
        details.definition
    );

    // --- Cleanup ------------------------------------------------------------------------------
    for statement in [
        format!("DROP TRIGGER IF EXISTS {schema}.RG_D_NEW_TRG"),
        format!("DROP VIEW IF EXISTS {schema}.RG_D_VIEW"),
        format!("DROP TABLE IF EXISTS {schema}.RG_D_CHILD"),
        format!("DROP TABLE IF EXISTS {schema}.RG_D_NEW"),
        format!("DROP TABLE IF EXISTS {schema}.RG_D_MAIN"),
        format!("DROP TABLE IF EXISTS {schema}.RG_D_PARENT"),
    ] {
        let _ = connection.execute_query(None, &statement).await;
    }
    connection.close().await.expect("close");
}
