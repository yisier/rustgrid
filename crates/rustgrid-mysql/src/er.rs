//! The ER model of one MySQL/MariaDB database in four `information_schema` queries (tables,
//! columns, key columns, referential rules), whatever the number of tables.
//!
//! Sessions that already fell back to `SHOW` catalogs (UDAL/DBProxy, MyCat, servers without a
//! readable `INFORMATION_SCHEMA`) and StarRocks (no foreign keys) use the engine-agnostic
//! per-table path instead, which goes through the same `SHOW` fallbacks as the designer. A
//! batched read that fails for any other reason falls back the same way, so the diagram never
//! depends on one catalog quirk.

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use rustgrid_core::er::collect_from_table_schemas;
use rustgrid_core::{CatalogColumn, CatalogKeyColumn, CatalogKeyKind, ErModel, Result};
use sqlx::Row;
use sqlx::mysql::MySqlRow;

use crate::connection::{MysqlConnection, normalize_rule};
use crate::engine::Engine;

const TABLES_SQL: &str = "SELECT table_name, table_comment \
     FROM information_schema.tables \
     WHERE table_schema = ? AND table_type = 'BASE TABLE' \
     ORDER BY table_name";

const COLUMNS_SQL: &str = "SELECT table_name, column_name, column_type, is_nullable, column_comment \
     FROM information_schema.columns \
     WHERE table_schema = ? \
     ORDER BY table_name, ordinal_position";

const KEYS_SQL: &str = "SELECT k.table_name, k.constraint_name, c.constraint_type, k.column_name, \
            k.ordinal_position, k.referenced_table_schema, k.referenced_table_name, \
            k.referenced_column_name \
     FROM information_schema.key_column_usage AS k \
     JOIN information_schema.table_constraints AS c \
       ON c.constraint_schema = k.constraint_schema \
      AND c.table_name = k.table_name \
      AND c.constraint_name = k.constraint_name \
     WHERE k.table_schema = ? \
       AND c.constraint_type IN ('PRIMARY KEY', 'UNIQUE', 'FOREIGN KEY')";

const RULES_SQL: &str = "SELECT table_name, constraint_name, update_rule, delete_rule \
     FROM information_schema.referential_constraints \
     WHERE constraint_schema = ?";

pub(crate) async fn er_model(
    connection: &MysqlConnection,
    database: &str,
    schema: Option<&str>,
) -> Result<ErModel> {
    let batched = connection.engine != Engine::StarRocks
        && !connection.text_protocol()
        && !connection.catalog_via_show();
    if batched && let Ok(model) = read(connection, database).await {
        return Ok(model);
    }
    collect_from_table_schemas(connection, database, schema).await
}

fn text(row: &MySqlRow, index: usize) -> String {
    // MySQL 8 reports some catalog columns as binary strings; decode both shapes.
    row.try_get::<Option<String>, _>(index)
        .ok()
        .flatten()
        .or_else(|| {
            row.try_get::<Option<Vec<u8>>, _>(index)
                .ok()
                .flatten()
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        })
        .unwrap_or_default()
}

fn number(row: &MySqlRow, index: usize) -> i64 {
    row.try_get::<Option<i64>, _>(index)
        .ok()
        .flatten()
        .or_else(|| {
            row.try_get::<Option<u64>, _>(index)
                .ok()
                .flatten()
                .map(|value| value as i64)
        })
        .or_else(|| text(row, index).trim().parse().ok())
        .unwrap_or(0)
}

async fn read(connection: &MysqlConnection, database: &str) -> Result<ErModel> {
    let mut session = connection.database_connection(database).await?;
    let tables = connection
        .metadata_rows(&mut session, database, TABLES_SQL, &[database])
        .await?
        .iter()
        .map(|row| (String::new(), text(row, 0), text(row, 1)))
        .collect();
    let columns = connection
        .metadata_rows(&mut session, database, COLUMNS_SQL, &[database])
        .await?
        .iter()
        .map(|row| CatalogColumn {
            schema: String::new(),
            table: text(row, 0),
            name: text(row, 1),
            data_type: text(row, 2),
            nullable: text(row, 3).eq_ignore_ascii_case("YES"),
            comment: text(row, 4),
        })
        .collect();
    let key_rows = connection
        .metadata_rows(&mut session, database, KEYS_SQL, &[database])
        .await?;
    let rules = if connection.referential_constraints.load(Ordering::Relaxed) {
        // Older servers without `REFERENTIAL_CONSTRAINTS` simply show no rules.
        match connection
            .metadata_rows(&mut session, database, RULES_SQL, &[database])
            .await
        {
            Ok(rows) => rows
                .iter()
                .map(|row| {
                    (
                        (text(row, 0), text(row, 1)),
                        (normalize_rule(&text(row, 2)), normalize_rule(&text(row, 3))),
                    )
                })
                .collect(),
            Err(_) => HashMap::new(),
        }
    } else {
        HashMap::new()
    };
    let keys = key_rows
        .iter()
        .filter_map(|row| {
            key_column(
                database,
                KeyRow {
                    table: text(row, 0),
                    constraint: text(row, 1),
                    constraint_type: text(row, 2),
                    column: text(row, 3),
                    position: number(row, 4),
                    referenced_schema: text(row, 5),
                    referenced_table: text(row, 6),
                    referenced_column: text(row, 7),
                },
                &rules,
            )
        })
        .collect();
    Ok(ErModel::from_catalog(tables, columns, keys))
}

/// One row of [`KEYS_SQL`].
#[derive(Debug, Clone, Default)]
struct KeyRow {
    table: String,
    constraint: String,
    constraint_type: String,
    column: String,
    position: i64,
    referenced_schema: String,
    referenced_table: String,
    referenced_column: String,
}

type Rules = HashMap<(String, String), (String, String)>;

/// The catalog key column of `row`, or `None` for a constraint type the diagram ignores.
fn key_column(database: &str, row: KeyRow, rules: &Rules) -> Option<CatalogKeyColumn> {
    let kind = match row.constraint_type.to_ascii_uppercase().as_str() {
        "PRIMARY KEY" => CatalogKeyKind::Primary,
        "UNIQUE" => CatalogKeyKind::Unique,
        "FOREIGN KEY" => {
            let (on_update, on_delete) = rules
                .get(&(row.table.clone(), row.constraint.clone()))
                .cloned()
                .unwrap_or_default();
            CatalogKeyKind::Foreign {
                // MySQL has no schema layer: a reference into the same database is local, one into
                // another database keeps its name and stays unresolved in the diagram.
                referenced_schema: if row.referenced_schema.is_empty()
                    || row.referenced_schema == database
                {
                    String::new()
                } else {
                    row.referenced_schema
                },
                referenced_table: row.referenced_table,
                referenced_column: row.referenced_column,
                on_delete,
                on_update,
            }
        }
        _ => return None,
    };
    Some(CatalogKeyColumn {
        schema: String::new(),
        table: row.table,
        constraint: row.constraint,
        kind,
        column: row.column,
        position: row.position,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(constraint_type: &str, referenced_schema: &str) -> KeyRow {
        KeyRow {
            table: "orders".into(),
            constraint: "fk".into(),
            constraint_type: constraint_type.into(),
            column: "customer_id".into(),
            position: 1,
            referenced_schema: referenced_schema.into(),
            referenced_table: "customers".into(),
            referenced_column: "id".into(),
        }
    }

    #[test]
    fn maps_constraint_types() {
        let rules = Rules::new();
        assert_eq!(
            key_column("shop", row("PRIMARY KEY", ""), &rules)
                .unwrap()
                .kind,
            CatalogKeyKind::Primary
        );
        assert_eq!(
            key_column("shop", row("unique", ""), &rules).unwrap().kind,
            CatalogKeyKind::Unique
        );
        assert!(key_column("shop", row("CHECK", ""), &rules).is_none());
    }

    #[test]
    fn local_references_drop_the_database_and_rules_attach() {
        let mut rules = Rules::new();
        rules.insert(
            ("orders".into(), "fk".into()),
            ("".into(), "CASCADE".into()),
        );
        let key = key_column("shop", row("FOREIGN KEY", "shop"), &rules).unwrap();
        assert_eq!(
            key.kind,
            CatalogKeyKind::Foreign {
                referenced_schema: String::new(),
                referenced_table: "customers".into(),
                referenced_column: "id".into(),
                on_delete: "CASCADE".into(),
                on_update: String::new(),
            }
        );
        let remote = key_column("shop", row("FOREIGN KEY", "crm"), &rules).unwrap();
        assert!(matches!(
            remote.kind,
            CatalogKeyKind::Foreign { ref referenced_schema, .. } if referenced_schema == "crm"
        ));
    }
}
