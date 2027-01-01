//! The ER model of one PostgreSQL database (or one schema of it) in four `pg_catalog` queries,
//! whatever the number of tables. Reads the catalog directly (not `information_schema`, which only
//! lists what the current role has privileges on, and is slow on big schemas), and stays within
//! what PostgreSQL 9.3 understands: `generate_subscripts` instead of `WITH ORDINALITY`, and
//! partitions are recognised by their parent's `relkind` instead of `relispartition`.

use rustgrid_core::{CatalogColumn, CatalogKeyColumn, CatalogKeyKind, ErModel, Result};
use sqlx::Row;
use sqlx::postgres::PgPool;

use crate::connection::map_query_error;

/// Tables of the user schemas, partitions of a partitioned table left out (the parent stands for
/// them, as in the tree).
const TABLE_FILTER: &str = "c.relkind IN ('r', 'p') \
       AND n.nspname NOT LIKE 'pg\\_%' AND n.nspname <> 'information_schema' \
       AND ($1::text IS NULL OR n.nspname = $1) \
       AND NOT EXISTS (SELECT 1 FROM pg_inherits i JOIN pg_class p ON p.oid = i.inhparent \
                       WHERE i.inhrelid = c.oid AND p.relkind = 'p')";

fn tables_sql() -> String {
    format!(
        "SELECT n.nspname, c.relname, COALESCE(obj_description(c.oid, 'pg_class'), '') \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE {TABLE_FILTER} \
         ORDER BY n.nspname, c.relname"
    )
}

fn columns_sql() -> String {
    format!(
        "SELECT n.nspname, c.relname, a.attname, format_type(a.atttypid, a.atttypmod), \
                NOT a.attnotnull, COALESCE(col_description(c.oid, a.attnum), '') \
         FROM pg_attribute a \
         JOIN pg_class c ON c.oid = a.attrelid \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE a.attnum > 0 AND NOT a.attisdropped AND {TABLE_FILTER} \
         ORDER BY n.nspname, c.relname, a.attnum"
    )
}

/// Primary, unique and foreign-key constraints, one row per constraint column.
fn constraints_sql() -> String {
    format!(
        "SELECT n.nspname, c.relname, con.conname, con.contype::text, a.attname, s.i, \
                COALESCE(fn.nspname, ''), COALESCE(fc.relname, ''), COALESCE(fa.attname, ''), \
                con.confdeltype::text, con.confupdtype::text \
         FROM pg_constraint con \
         JOIN pg_class c ON c.oid = con.conrelid \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         CROSS JOIN LATERAL generate_subscripts(con.conkey, 1) AS s(i) \
         JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = con.conkey[s.i] \
         LEFT JOIN pg_class fc ON fc.oid = con.confrelid \
         LEFT JOIN pg_namespace fn ON fn.oid = fc.relnamespace \
         LEFT JOIN pg_attribute fa ON fa.attrelid = con.confrelid AND fa.attnum = con.confkey[s.i] \
         WHERE con.contype IN ('p', 'u', 'f') AND {TABLE_FILTER}"
    )
}

/// Unique indexes that back no constraint (`CREATE UNIQUE INDEX`), plain columns only: they make
/// a foreign key one-to-one just like a `UNIQUE` constraint does.
fn unique_indexes_sql() -> String {
    format!(
        "SELECT n.nspname, c.relname, ic.relname, a.attname, s.i \
         FROM pg_index x \
         JOIN pg_class c ON c.oid = x.indrelid \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         JOIN pg_class ic ON ic.oid = x.indexrelid \
         CROSS JOIN LATERAL generate_subscripts(x.indkey, 1) AS s(i) \
         JOIN pg_attribute a ON a.attrelid = x.indrelid AND a.attnum = x.indkey[s.i] \
         WHERE x.indisunique AND NOT x.indisprimary \
           AND x.indpred IS NULL AND x.indexprs IS NULL \
           AND NOT EXISTS (SELECT 1 FROM pg_constraint k WHERE k.conindid = x.indexrelid) \
           AND {TABLE_FILTER}"
    )
}

/// `pg_constraint.confdeltype` / `confupdtype` as the designer's rule vocabulary (`NO ACTION`,
/// the default, reads as empty).
pub(crate) fn rule_name(code: &str) -> &'static str {
    match code {
        "r" => "RESTRICT",
        "c" => "CASCADE",
        "n" => "SET NULL",
        "d" => "SET DEFAULT",
        _ => "",
    }
}

/// The catalog key kind of one `constraints_sql` row, `None` for a type the diagram ignores.
fn key_kind(
    contype: &str,
    referenced_schema: String,
    referenced_table: String,
    referenced_column: String,
    delete_code: &str,
    update_code: &str,
) -> Option<CatalogKeyKind> {
    match contype {
        "p" => Some(CatalogKeyKind::Primary),
        "u" => Some(CatalogKeyKind::Unique),
        "f" => Some(CatalogKeyKind::Foreign {
            referenced_schema,
            referenced_table,
            referenced_column,
            on_delete: rule_name(delete_code).to_string(),
            on_update: rule_name(update_code).to_string(),
        }),
        _ => None,
    }
}

pub(crate) async fn er_model(pool: &PgPool, schema: Option<&str>) -> Result<ErModel> {
    let schema = schema.map(str::trim).filter(|schema| !schema.is_empty());
    let query = |sql: String| async move {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(schema)
            .fetch_all(pool)
            .await
            .map_err(map_query_error)
    };
    let text = |row: &sqlx::postgres::PgRow, index: usize| -> String {
        row.try_get::<Option<String>, _>(index)
            .ok()
            .flatten()
            .unwrap_or_default()
    };

    let tables = query(tables_sql())
        .await?
        .iter()
        .map(|row| (text(row, 0), text(row, 1), text(row, 2)))
        .collect();
    let columns = query(columns_sql())
        .await?
        .iter()
        .map(|row| CatalogColumn {
            schema: text(row, 0),
            table: text(row, 1),
            name: text(row, 2),
            data_type: text(row, 3),
            nullable: row.try_get::<bool, _>(4).unwrap_or(true),
            comment: text(row, 5),
        })
        .collect();
    let mut keys: Vec<CatalogKeyColumn> = query(constraints_sql())
        .await?
        .iter()
        .filter_map(|row| {
            let kind = key_kind(
                &text(row, 3),
                text(row, 6),
                text(row, 7),
                text(row, 8),
                &text(row, 9),
                &text(row, 10),
            )?;
            Some(CatalogKeyColumn {
                schema: text(row, 0),
                table: text(row, 1),
                constraint: text(row, 2),
                kind,
                column: text(row, 4),
                position: row.try_get::<i32, _>(5).map(i64::from).unwrap_or(0),
            })
        })
        .collect();
    keys.extend(
        query(unique_indexes_sql())
            .await?
            .iter()
            .map(|row| CatalogKeyColumn {
                schema: text(row, 0),
                table: text(row, 1),
                // Index and constraint names share one namespace per schema, but keep them apart
                // anyway so a group never mixes the two.
                constraint: format!("index:{}", text(row, 2)),
                kind: CatalogKeyKind::Unique,
                column: text(row, 3),
                position: row.try_get::<i32, _>(4).map(i64::from).unwrap_or(0),
            }),
    );
    Ok(ErModel::from_catalog(tables, columns, keys))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_codes_map_to_designer_rules() {
        assert_eq!(rule_name("a"), "");
        assert_eq!(rule_name("r"), "RESTRICT");
        assert_eq!(rule_name("c"), "CASCADE");
        assert_eq!(rule_name("n"), "SET NULL");
        assert_eq!(rule_name("d"), "SET DEFAULT");
        assert_eq!(rule_name(" "), "");
    }

    #[test]
    fn constraint_types_map_to_key_kinds() {
        let foreign = key_kind("f", "app".into(), "users".into(), "id".into(), "c", "a").unwrap();
        assert_eq!(
            foreign,
            CatalogKeyKind::Foreign {
                referenced_schema: "app".into(),
                referenced_table: "users".into(),
                referenced_column: "id".into(),
                on_delete: "CASCADE".into(),
                on_update: String::new(),
            }
        );
        assert_eq!(
            key_kind("p", String::new(), String::new(), String::new(), "", ""),
            Some(CatalogKeyKind::Primary)
        );
        assert_eq!(
            key_kind("u", String::new(), String::new(), String::new(), "", ""),
            Some(CatalogKeyKind::Unique)
        );
        assert!(key_kind("c", String::new(), String::new(), String::new(), "", "").is_none());
    }

    #[test]
    fn every_query_filters_by_the_same_schema_parameter() {
        for sql in [
            tables_sql(),
            columns_sql(),
            constraints_sql(),
            unique_indexes_sql(),
        ] {
            assert!(
                sql.contains("($1::text IS NULL OR n.nspname = $1)"),
                "{sql}"
            );
            assert!(
                sql.contains("p.relkind = 'p'"),
                "partitions excluded: {sql}"
            );
            assert!(
                !sql.contains("WITH ORDINALITY"),
                "PostgreSQL 9.3 floor: {sql}"
            );
        }
    }
}
