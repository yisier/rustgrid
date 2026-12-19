//! Generated helper statements for a table ("Script As": `SELECT`, `INSERT`, `UPDATE`, `DELETE`).
//!
//! The UI asks for one of these from a table's context menu and opens the result in a new query
//! editor tab. Column names are quoted with the engine's own [`DriverDialect`], so the same
//! generator works for every SQL driver. Values are left as `<column>` placeholders for the user
//! to replace: the point is to save typing the column list of a wide table, not to run as-is.

use crate::dialect::DriverDialect;
use crate::model::ColumnInfo;

/// Which common statement to generate for a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableScript {
    Select,
    Insert,
    Update,
    Delete,
}

/// Build one helper statement for `table` (already quoted and qualified the dialect's way) from
/// the table's column metadata.
pub fn table_script(
    kind: TableScript,
    table: &str,
    columns: &[ColumnInfo],
    dialect: DriverDialect,
) -> String {
    match kind {
        TableScript::Select => {
            if columns.is_empty() {
                format!("SELECT * FROM {table};")
            } else {
                let list = columns
                    .iter()
                    .map(|column| dialect.quote_identifier(&column.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("SELECT {list} FROM {table};")
            }
        }
        TableScript::Insert => {
            // Identity and computed columns cannot be given an explicit value on SQL Server (nor
            // the generated columns of the other engines), so they are left for the server.
            let writable: Vec<&ColumnInfo> = columns
                .iter()
                .filter(|column| !column.generated && !column.auto_increment)
                .collect();
            if writable.is_empty() {
                return insert_defaults(table, columns, dialect);
            }
            let names = writable
                .iter()
                .map(|column| dialect.quote_identifier(&column.name))
                .collect::<Vec<_>>()
                .join(", ");
            let values = writable
                .iter()
                .map(|column| format!("<{}>", column.name))
                .collect::<Vec<_>>()
                .join(", ");
            format!("INSERT INTO {table} ({names}) VALUES ({values});")
        }
        TableScript::Update => {
            let mut writable: Vec<&ColumnInfo> = columns
                .iter()
                .filter(|column| !column.generated && !column.auto_increment)
                .collect();
            if writable.is_empty() {
                writable = columns.iter().filter(|column| !column.generated).collect();
            }
            let keys = key_columns(columns);
            if writable.is_empty() {
                return format!("-- {table}: no updatable columns\n");
            }
            let assignments = writable
                .iter()
                .map(|column| {
                    format!(
                        "{} = <{}>",
                        dialect.quote_identifier(&column.name),
                        column.name
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            update_or_delete(table, Some(&assignments), &keys, dialect)
        }
        TableScript::Delete => {
            let keys = key_columns(columns);
            update_or_delete(table, None, &keys, dialect)
        }
    }
}

/// `INSERT` for a table with no writable columns left (every column is identity/generated).
fn insert_defaults(table: &str, columns: &[ColumnInfo], dialect: DriverDialect) -> String {
    match dialect {
        // MySQL has no `DEFAULT VALUES`; the empty column list inserts one row of defaults.
        DriverDialect::Mysql => format!("INSERT INTO {table} () VALUES ();"),
        // Oracle's `DEFAULT VALUES` only arrived in 23c; a `DEFAULT` on one column is universal.
        DriverDialect::Oracle => match columns.first() {
            Some(column) => format!(
                "INSERT INTO {table} ({}) VALUES (DEFAULT);",
                dialect.quote_identifier(&column.name)
            ),
            None => format!("INSERT INTO {table} DEFAULT VALUES;"),
        },
        _ => format!("INSERT INTO {table} DEFAULT VALUES;"),
    }
}

/// The columns an `UPDATE`/`DELETE` matches on: the primary key when the table has one, else
/// every column.
fn key_columns(columns: &[ColumnInfo]) -> Vec<&ColumnInfo> {
    let primary: Vec<&ColumnInfo> = columns.iter().filter(|column| column.primary_key).collect();
    if primary.is_empty() {
        columns.iter().collect()
    } else {
        primary
    }
}

fn update_or_delete(
    table: &str,
    assignments: Option<&str>,
    keys: &[&ColumnInfo],
    dialect: DriverDialect,
) -> String {
    let condition = keys
        .iter()
        .map(|column| {
            format!(
                "{} = <{}>",
                dialect.quote_identifier(&column.name),
                column.name
            )
        })
        .collect::<Vec<_>>()
        .join(" AND ");
    let head = match assignments {
        Some(assignments) => format!("UPDATE {table} SET {assignments}"),
        None => format!("DELETE FROM {table}"),
    };
    if condition.is_empty() {
        format!("{head};")
    } else {
        format!("{head} WHERE {condition};")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, primary_key: bool, auto_increment: bool) -> ColumnInfo {
        ColumnInfo {
            name: name.to_string(),
            data_type: "nvarchar(100)".to_string(),
            nullable: true,
            primary_key,
            auto_increment,
            generated: false,
            comment: String::new(),
        }
    }

    #[test]
    fn script_as_quotes_each_dialect_and_skips_identity_in_insert() {
        let columns = vec![
            column("id", true, true),
            column("name", false, false),
            ColumnInfo {
                generated: true,
                ..column("total", false, false)
            },
        ];
        assert_eq!(
            table_script(
                TableScript::Select,
                "[dbo].[users]",
                &columns,
                DriverDialect::SqlServer
            ),
            "SELECT [id], [name], [total] FROM [dbo].[users];"
        );
        assert_eq!(
            table_script(
                TableScript::Insert,
                "[dbo].[users]",
                &columns,
                DriverDialect::SqlServer
            ),
            "INSERT INTO [dbo].[users] ([name]) VALUES (<name>);"
        );
        assert_eq!(
            table_script(
                TableScript::Update,
                "[dbo].[users]",
                &columns,
                DriverDialect::SqlServer
            ),
            "UPDATE [dbo].[users] SET [name] = <name> WHERE [id] = <id>;"
        );
        assert_eq!(
            table_script(
                TableScript::Delete,
                "[dbo].[users]",
                &columns,
                DriverDialect::SqlServer
            ),
            "DELETE FROM [dbo].[users] WHERE [id] = <id>;"
        );
    }

    #[test]
    fn script_as_uses_mysql_quoting_and_falls_back_to_all_columns_as_the_key() {
        let columns = vec![column("a", false, false), column("b", false, false)];
        assert_eq!(
            table_script(TableScript::Delete, "`t`", &columns, DriverDialect::Mysql),
            "DELETE FROM `t` WHERE `a` = <a> AND `b` = <b>;"
        );
        assert_eq!(
            table_script(TableScript::Select, "`t`", &columns, DriverDialect::Mysql),
            "SELECT `a`, `b` FROM `t`;"
        );
    }

    #[test]
    fn script_as_handles_tables_with_only_identity_columns() {
        let columns = vec![column("id", true, true)];
        assert_eq!(
            table_script(
                TableScript::Insert,
                "[dbo].[t]",
                &columns,
                DriverDialect::SqlServer
            ),
            "INSERT INTO [dbo].[t] DEFAULT VALUES;"
        );
        assert_eq!(
            table_script(TableScript::Insert, "`t`", &columns, DriverDialect::Mysql),
            "INSERT INTO `t` () VALUES ();"
        );
    }
}
