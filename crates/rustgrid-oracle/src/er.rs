//! The ER model of one Oracle schema (owner) in three `ALL_*` dictionary queries, whatever the
//! number of tables. Oracle has no `ON UPDATE` rule; `DELETE_RULE = NO ACTION` reads as empty.

use rustgrid_core::{CatalogColumn, CatalogKeyColumn, CatalogKeyKind, ErModel, Result};

use crate::connection::{OracleConnection, map_query_error};

/// Real tables of the owner: no recycle-bin, nested, secondary (domain index) or IOT overflow
/// segments.
const TABLES_SQL: &str = "SELECT t.owner, t.table_name, NVL(c.comments, ' ') \
     FROM all_tables t \
     LEFT JOIN all_tab_comments c \
       ON c.owner = t.owner AND c.table_name = t.table_name AND c.table_type = 'TABLE' \
     WHERE t.owner = :1 AND t.dropped = 'NO' AND t.nested = 'NO' AND t.secondary = 'N' \
       AND NVL(t.iot_type, 'X') <> 'IOT_OVERFLOW' \
     ORDER BY t.table_name";

const COLUMNS_SQL: &str = "SELECT c.owner, c.table_name, c.column_name, c.data_type, \
            c.data_length, c.data_precision, c.data_scale, c.char_length, c.char_used, \
            c.nullable, NVL(m.comments, ' ') \
     FROM all_tab_columns c \
     JOIN all_tables t ON t.owner = c.owner AND t.table_name = c.table_name \
     LEFT JOIN all_col_comments m \
       ON m.owner = c.owner AND m.table_name = c.table_name AND m.column_name = c.column_name \
     WHERE c.owner = :1 AND t.dropped = 'NO' \
     ORDER BY c.table_name, c.column_id";

/// Primary, unique and referential constraints, one row per constraint column, each referencing
/// column paired with the referenced key's column at the same position.
const KEYS_SQL: &str = "SELECT c.owner, c.table_name, c.constraint_name, c.constraint_type, \
            cc.column_name, cc.position, r.owner, r.table_name, rc.column_name, c.delete_rule \
     FROM all_constraints c \
     JOIN all_cons_columns cc \
       ON cc.owner = c.owner AND cc.constraint_name = c.constraint_name \
      AND cc.table_name = c.table_name \
     LEFT JOIN all_constraints r \
       ON r.owner = c.r_owner AND r.constraint_name = c.r_constraint_name \
     LEFT JOIN all_cons_columns rc \
       ON rc.owner = r.owner AND rc.constraint_name = r.constraint_name \
      AND rc.position = cc.position \
     WHERE c.owner = :1 AND c.constraint_type IN ('P', 'U', 'R') \
       AND c.table_name NOT LIKE 'BIN$%'";

/// `VARCHAR2(50 CHAR)`, `NUMBER(12,2)`, `RAW(16)`, `DATE`, ... as the designer spells them.
pub(crate) fn column_type(
    data_type: &str,
    data_length: Option<i64>,
    precision: Option<i64>,
    scale: Option<i64>,
    char_length: Option<i64>,
    char_used: &str,
) -> String {
    let upper = data_type.trim().to_ascii_uppercase();
    match upper.as_str() {
        "VARCHAR2" | "CHAR" => {
            let length = char_length.filter(|&n| n > 0).or(data_length).unwrap_or(0);
            if char_used.eq_ignore_ascii_case("C") {
                format!("{upper}({length} CHAR)")
            } else {
                format!("{upper}({length})")
            }
        }
        "NVARCHAR2" | "NCHAR" => {
            let length = char_length.filter(|&n| n > 0).or(data_length).unwrap_or(0);
            format!("{upper}({length})")
        }
        "RAW" => format!("RAW({})", data_length.unwrap_or(0)),
        "NUMBER" => match (precision, scale) {
            (Some(precision), Some(scale)) if scale != 0 => format!("NUMBER({precision},{scale})"),
            (Some(precision), _) => format!("NUMBER({precision})"),
            // `NUMBER(*,0)` is how Oracle stores `INTEGER`.
            (None, Some(0)) => "INTEGER".to_string(),
            _ => "NUMBER".to_string(),
        },
        "FLOAT" => match precision {
            Some(precision) => format!("FLOAT({precision})"),
            None => "FLOAT".to_string(),
        },
        _ => data_type.trim().to_string(),
    }
}

fn delete_rule(rule: &str) -> String {
    let rule = rule.trim();
    if rule.is_empty() || rule.eq_ignore_ascii_case("NO ACTION") {
        String::new()
    } else {
        rule.to_ascii_uppercase()
    }
}

/// The key kind of one `KEYS_SQL` row.
fn key_kind(
    constraint_type: &str,
    referenced_schema: String,
    referenced_table: String,
    referenced_column: String,
    rule: &str,
) -> Option<CatalogKeyKind> {
    match constraint_type {
        "P" => Some(CatalogKeyKind::Primary),
        "U" => Some(CatalogKeyKind::Unique),
        "R" => Some(CatalogKeyKind::Foreign {
            referenced_schema,
            referenced_table,
            referenced_column,
            on_delete: delete_rule(rule),
            on_update: String::new(),
        }),
        _ => None,
    }
}

pub(crate) async fn er_model(
    connection: &OracleConnection,
    schema: Option<&str>,
) -> Result<ErModel> {
    let owner = schema
        .map(str::trim)
        .filter(|schema| !schema.is_empty())
        .unwrap_or(connection.default_schema_name())
        .to_string();
    connection
        .with_conn(move |session| {
            let text = |row: &oracledb::Row, index: usize| -> String {
                row.get::<Option<String>>(index)
                    .ok()
                    .flatten()
                    .map(|value| value.trim().to_string())
                    .unwrap_or_default()
            };
            let number = |row: &oracledb::Row, index: usize| -> Option<i64> {
                row.get::<Option<i64>>(index).ok().flatten()
            };
            let owner_bind: &dyn oracledb::ToDbValue = &owner;

            let mut tables = Vec::new();
            for row in session
                .query(TABLES_SQL, &[owner_bind])
                .map_err(map_query_error)?
            {
                let row = row.map_err(map_query_error)?;
                tables.push((text(&row, 0), text(&row, 1), text(&row, 2)));
            }

            let mut columns = Vec::new();
            for row in session
                .query(COLUMNS_SQL, &[owner_bind])
                .map_err(map_query_error)?
            {
                let row = row.map_err(map_query_error)?;
                columns.push(CatalogColumn {
                    schema: text(&row, 0),
                    table: text(&row, 1),
                    name: text(&row, 2),
                    data_type: column_type(
                        &text(&row, 3),
                        number(&row, 4),
                        number(&row, 5),
                        number(&row, 6),
                        number(&row, 7),
                        &text(&row, 8),
                    ),
                    nullable: !text(&row, 9).eq_ignore_ascii_case("N"),
                    comment: text(&row, 10),
                });
            }

            let mut keys = Vec::new();
            for row in session
                .query(KEYS_SQL, &[owner_bind])
                .map_err(map_query_error)?
            {
                let row = row.map_err(map_query_error)?;
                let Some(kind) = key_kind(
                    &text(&row, 3),
                    text(&row, 6),
                    text(&row, 7),
                    text(&row, 8),
                    &text(&row, 9),
                ) else {
                    continue;
                };
                keys.push(CatalogKeyColumn {
                    schema: text(&row, 0),
                    table: text(&row, 1),
                    constraint: text(&row, 2),
                    kind,
                    column: text(&row, 4),
                    position: number(&row, 5).unwrap_or(0),
                });
            }
            Ok(ErModel::from_catalog(tables, columns, keys))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_dictionary_types() {
        assert_eq!(
            column_type("VARCHAR2", Some(200), None, None, Some(50), "C"),
            "VARCHAR2(50 CHAR)"
        );
        assert_eq!(
            column_type("VARCHAR2", Some(50), None, None, Some(50), "B"),
            "VARCHAR2(50)"
        );
        assert_eq!(
            column_type("NVARCHAR2", Some(40), None, None, Some(20), ""),
            "NVARCHAR2(20)"
        );
        assert_eq!(
            column_type("NUMBER", Some(22), Some(12), Some(2), None, ""),
            "NUMBER(12,2)"
        );
        assert_eq!(
            column_type("NUMBER", Some(22), Some(10), Some(0), None, ""),
            "NUMBER(10)"
        );
        assert_eq!(
            column_type("NUMBER", Some(22), None, Some(0), None, ""),
            "INTEGER"
        );
        assert_eq!(
            column_type("NUMBER", Some(22), None, None, None, ""),
            "NUMBER"
        );
        assert_eq!(
            column_type("RAW", Some(16), None, None, None, ""),
            "RAW(16)"
        );
        assert_eq!(
            column_type("TIMESTAMP(6)", Some(11), None, Some(6), None, ""),
            "TIMESTAMP(6)"
        );
        assert_eq!(column_type("DATE", Some(7), None, None, None, ""), "DATE");
    }

    #[test]
    fn maps_constraint_types_and_rules() {
        assert_eq!(
            key_kind("P", String::new(), String::new(), String::new(), ""),
            Some(CatalogKeyKind::Primary)
        );
        assert_eq!(
            key_kind("U", String::new(), String::new(), String::new(), ""),
            Some(CatalogKeyKind::Unique)
        );
        assert!(key_kind("C", String::new(), String::new(), String::new(), "").is_none());
        assert_eq!(
            key_kind("R", "HR".into(), "DEPT".into(), "ID".into(), "CASCADE"),
            Some(CatalogKeyKind::Foreign {
                referenced_schema: "HR".into(),
                referenced_table: "DEPT".into(),
                referenced_column: "ID".into(),
                on_delete: "CASCADE".into(),
                on_update: String::new(),
            })
        );
        assert_eq!(delete_rule("NO ACTION"), "");
        assert_eq!(delete_rule("set null"), "SET NULL");
    }

    #[test]
    fn queries_bind_the_owner_once() {
        for sql in [TABLES_SQL, COLUMNS_SQL, KEYS_SQL] {
            assert!(sql.contains(".owner = :1"), "{sql}");
            assert!(!sql.contains(":2"), "{sql}");
        }
    }
}
