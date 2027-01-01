//! The ER model of one SQL Server database (or one schema of it) in four `sys.*` catalog queries,
//! whatever the number of tables. Every query stays within SQL Server 2008 R2 (the driver's
//! compatibility floor) and is database-qualified, like the rest of the driver's catalog reads.

use rustgrid_core::er::collect_from_table_schemas;
use rustgrid_core::{CatalogColumn, CatalogKeyColumn, CatalogKeyKind, CellValue, ErModel, Result};

use crate::connection::{
    SqlServerConnection, bool_cell, int_cell, normalize_action, parse_sys_type, text_cell,
};
use crate::helpers::quote_identifier;

fn tables_sql(db: &str) -> String {
    format!(
        "SELECT s.name, t.name, CAST(ISNULL(ep.value, '') AS nvarchar(4000)) \
         FROM {db}.sys.tables t \
         JOIN {db}.sys.schemas s ON s.schema_id = t.schema_id \
         LEFT JOIN {db}.sys.extended_properties ep \
           ON ep.class = 1 AND ep.major_id = t.object_id AND ep.minor_id = 0 \
          AND ep.name = 'MS_Description' \
         WHERE t.is_ms_shipped = 0 AND (@P1 = '' OR s.name = @P1) \
         ORDER BY s.name, t.name"
    )
}

fn columns_sql(db: &str) -> String {
    format!(
        "SELECT s.name, t.name, c.name, ty.name, c.max_length, c.precision, c.scale, \
                c.is_nullable, CAST(ISNULL(ep.value, '') AS nvarchar(4000)) \
         FROM {db}.sys.columns c \
         JOIN {db}.sys.tables t ON t.object_id = c.object_id \
         JOIN {db}.sys.schemas s ON s.schema_id = t.schema_id \
         JOIN {db}.sys.types ty ON ty.user_type_id = c.user_type_id \
         LEFT JOIN {db}.sys.extended_properties ep \
           ON ep.class = 1 AND ep.major_id = c.object_id AND ep.minor_id = c.column_id \
          AND ep.name = 'MS_Description' \
         WHERE t.is_ms_shipped = 0 AND (@P1 = '' OR s.name = @P1) \
         ORDER BY s.name, t.name, c.column_id"
    )
}

/// Primary keys and unique constraints/indexes (unfiltered, key columns only).
fn unique_sql(db: &str) -> String {
    format!(
        "SELECT s.name, t.name, i.name, \
                CASE WHEN i.is_primary_key = 1 THEN 'p' ELSE 'u' END, c.name, ic.key_ordinal \
         FROM {db}.sys.indexes i \
         JOIN {db}.sys.index_columns ic ON ic.object_id = i.object_id AND ic.index_id = i.index_id \
         JOIN {db}.sys.columns c ON c.object_id = ic.object_id AND c.column_id = ic.column_id \
         JOIN {db}.sys.tables t ON t.object_id = i.object_id \
         JOIN {db}.sys.schemas s ON s.schema_id = t.schema_id \
         WHERE (i.is_primary_key = 1 OR i.is_unique = 1) AND i.has_filter = 0 \
           AND ic.is_included_column = 0 AND ic.key_ordinal > 0 \
           AND t.is_ms_shipped = 0 AND (@P1 = '' OR s.name = @P1)"
    )
}

fn foreign_keys_sql(db: &str) -> String {
    format!(
        "SELECT s.name, t.name, fk.name, pc.name, fkc.constraint_column_id, \
                rs.name, ro.name, rc.name, \
                fk.delete_referential_action_desc, fk.update_referential_action_desc \
         FROM {db}.sys.foreign_key_columns fkc \
         JOIN {db}.sys.foreign_keys fk ON fk.object_id = fkc.constraint_object_id \
         JOIN {db}.sys.tables t ON t.object_id = fkc.parent_object_id \
         JOIN {db}.sys.schemas s ON s.schema_id = t.schema_id \
         JOIN {db}.sys.columns pc \
           ON pc.object_id = fkc.parent_object_id AND pc.column_id = fkc.parent_column_id \
         JOIN {db}.sys.objects ro ON ro.object_id = fkc.referenced_object_id \
         JOIN {db}.sys.schemas rs ON rs.schema_id = ro.schema_id \
         JOIN {db}.sys.columns rc \
           ON rc.object_id = fkc.referenced_object_id AND rc.column_id = fkc.referenced_column_id \
         WHERE t.is_ms_shipped = 0 AND (@P1 = '' OR s.name = @P1)"
    )
}

/// `nvarchar(50)`, `decimal(12,2)`, `varchar(max)`, `int` from `sys.columns`/`sys.types`.
pub(crate) fn column_type(type_name: &str, max_length: i64, precision: i64, scale: i64) -> String {
    let (base, length, decimals) = parse_sys_type(type_name, max_length, precision, scale);
    match (length.as_str(), decimals.as_str()) {
        ("", _) => base,
        (length, "" | "0") => format!("{base}({length})"),
        (length, decimals) => format!("{base}({length},{decimals})"),
    }
}

fn column_row(row: &[CellValue]) -> CatalogColumn {
    CatalogColumn {
        schema: text_cell(row, 0),
        table: text_cell(row, 1),
        name: text_cell(row, 2),
        data_type: column_type(
            &text_cell(row, 3),
            int_cell(row, 4).unwrap_or(0),
            int_cell(row, 5).unwrap_or(0),
            int_cell(row, 6).unwrap_or(0),
        ),
        nullable: bool_cell(row, 7),
        comment: text_cell(row, 8),
    }
}

fn unique_row(row: &[CellValue]) -> CatalogKeyColumn {
    CatalogKeyColumn {
        schema: text_cell(row, 0),
        table: text_cell(row, 1),
        constraint: text_cell(row, 2),
        kind: if text_cell(row, 3) == "p" {
            CatalogKeyKind::Primary
        } else {
            CatalogKeyKind::Unique
        },
        column: text_cell(row, 4),
        position: int_cell(row, 5).unwrap_or(0),
    }
}

fn foreign_key_row(row: &[CellValue]) -> CatalogKeyColumn {
    CatalogKeyColumn {
        schema: text_cell(row, 0),
        table: text_cell(row, 1),
        constraint: text_cell(row, 2),
        kind: CatalogKeyKind::Foreign {
            referenced_schema: text_cell(row, 5),
            referenced_table: text_cell(row, 6),
            referenced_column: text_cell(row, 7),
            on_delete: normalize_action(&text_cell(row, 8)),
            on_update: normalize_action(&text_cell(row, 9)),
        },
        column: text_cell(row, 3),
        position: int_cell(row, 4).unwrap_or(0),
    }
}

async fn read(
    connection: &SqlServerConnection,
    database: &str,
    schema: Option<&str>,
) -> Result<ErModel> {
    let db = quote_identifier(database);
    let params = [Some(schema.unwrap_or("").trim().to_string())];
    let tables = connection
        .run(None, &tables_sql(&db), &params)
        .await?
        .rows
        .iter()
        .map(|row| (text_cell(row, 0), text_cell(row, 1), text_cell(row, 2)))
        .collect();
    let columns = connection
        .run(None, &columns_sql(&db), &params)
        .await?
        .rows
        .iter()
        .map(|row| column_row(row))
        .collect();
    let mut keys: Vec<CatalogKeyColumn> = connection
        .run(None, &unique_sql(&db), &params)
        .await?
        .rows
        .iter()
        .map(|row| unique_row(row))
        .collect();
    keys.extend(
        connection
            .run(None, &foreign_keys_sql(&db), &params)
            .await?
            .rows
            .iter()
            .map(|row| foreign_key_row(row)),
    );
    Ok(ErModel::from_catalog(tables, columns, keys))
}

pub(crate) async fn er_model(
    connection: &SqlServerConnection,
    database: &str,
    schema: Option<&str>,
) -> Result<ErModel> {
    match read(connection, database, schema).await {
        Ok(model) => Ok(model),
        // An account that cannot read the catalog views still gets the per-table path.
        Err(_) => collect_from_table_schemas(connection, database, schema).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> CellValue {
        CellValue::Text(value.into())
    }

    #[test]
    fn formats_sys_types() {
        assert_eq!(column_type("int", 4, 10, 0), "int");
        assert_eq!(column_type("nvarchar", 100, 0, 0), "nvarchar(50)");
        assert_eq!(column_type("nvarchar", -1, 0, 0), "nvarchar(max)");
        assert_eq!(column_type("varchar", 20, 0, 0), "varchar(20)");
        assert_eq!(column_type("decimal", 9, 12, 2), "decimal(12,2)");
        assert_eq!(column_type("decimal", 9, 12, 0), "decimal(12)");
    }

    #[test]
    fn maps_column_rows() {
        let column = column_row(&[
            text("dbo"),
            text("orders"),
            text("amount"),
            text("decimal"),
            CellValue::Int(9),
            CellValue::Int(12),
            CellValue::Int(2),
            CellValue::Bool(true),
            text("gross"),
        ]);
        assert_eq!(column.schema, "dbo");
        assert_eq!(column.data_type, "decimal(12,2)");
        assert!(column.nullable);
        assert_eq!(column.comment, "gross");
    }

    #[test]
    fn maps_key_rows() {
        let primary = unique_row(&[
            text("dbo"),
            text("orders"),
            text("PK_orders"),
            text("p"),
            text("id"),
            CellValue::Int(1),
        ]);
        assert_eq!(primary.kind, CatalogKeyKind::Primary);
        assert_eq!(primary.position, 1);
        let unique = unique_row(&[
            text("dbo"),
            text("orders"),
            text("UQ_code"),
            text("u"),
            text("code"),
            CellValue::Int(1),
        ]);
        assert_eq!(unique.kind, CatalogKeyKind::Unique);

        let foreign = foreign_key_row(&[
            text("sales"),
            text("orders"),
            text("FK_orders_customers"),
            text("customer_id"),
            CellValue::Int(2),
            text("crm"),
            text("customers"),
            text("id"),
            text("CASCADE"),
            text("NO_ACTION"),
        ]);
        assert_eq!(foreign.position, 2);
        assert_eq!(foreign.column, "customer_id");
        assert_eq!(
            foreign.kind,
            CatalogKeyKind::Foreign {
                referenced_schema: "crm".into(),
                referenced_table: "customers".into(),
                referenced_column: "id".into(),
                on_delete: "CASCADE".into(),
                on_update: String::new(),
            }
        );
    }

    #[test]
    fn queries_are_database_qualified_and_schema_scoped() {
        let db = quote_identifier("shop");
        for sql in [
            tables_sql(&db),
            columns_sql(&db),
            unique_sql(&db),
            foreign_keys_sql(&db),
        ] {
            assert!(sql.contains("[shop].sys."), "{sql}");
            assert!(sql.contains("(@P1 = '' OR s.name = @P1)"), "{sql}");
            assert!(!sql.contains("IF EXISTS"), "2008 R2 floor: {sql}");
        }
    }
}
