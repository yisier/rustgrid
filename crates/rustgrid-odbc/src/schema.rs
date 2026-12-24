//! Dameng (DM8) table introspection and DDL generation for the table designer.
//!
//! Dameng's data dictionary is Oracle-compatible (`ALL_TAB_COLS`, `ALL_CONSTRAINTS`,
//! `ALL_INDEXES`, `ALL_TRIGGERS`, ...), with two differences that matter here: identity columns
//! are marked by `SYS.SYSCOLUMNS.INFO2` (there is no `IDENTITY_COLUMN` on `ALL_TAB_COLUMNS`) and
//! generated columns are flagged by `ALL_TAB_COLS.VIRTUAL_COLUMN`. The designer also executes
//! each statement separately because DM's ODBC driver rejects a multi-statement `SQLExecDirect`.

use std::collections::{HashMap, HashSet};

use rustgrid_core::{
    AutoIncrementRule, CellValue, CheckDef, ColumnDef, DefaultSuggestion, DesignerColumnOption,
    DesignerFieldColumn, DesignerIndexColumn, DesignerIndexKind, DesignerTab, ForeignKeyDef,
    IndexColumnDef, IndexDef, Result, TableDesignerSpec, TableOptions, TableSchema, TriggerDef,
    TriggerDefinition, UniqueKeyDef,
};

use crate::connection::{OdbcConnection, catalog_parts};

/// The Dameng types offered by the table designer's type list. The first entry is the default for
/// a newly added column. Every entry was checked against DM8's `CREATE TABLE` parser (`BOOLEAN`
/// and `XML` are rejected by DM8; `JSON` is stored as `JSONB`).
pub(crate) const DAMENG_COLUMN_TYPES: [&str; 26] = [
    "INT",
    "BIGINT",
    "SMALLINT",
    "TINYINT",
    "DECIMAL",
    "NUMERIC",
    "NUMBER",
    "FLOAT",
    "DOUBLE",
    "REAL",
    "VARCHAR",
    "VARCHAR2",
    "CHAR",
    "NCHAR",
    "NVARCHAR",
    "TEXT",
    "CLOB",
    "BLOB",
    "BINARY",
    "VARBINARY",
    "BIT",
    "DATE",
    "TIME",
    "TIMESTAMP",
    "DATETIME",
    "JSON",
];

/// The designer shape for Dameng connections. Mirrors Oracle's schema-first designer: generated
/// columns are display-only (`虚拟`), identity is an `IDENTITY(seed, increment)` column and can
/// only be set on a new table or newly added column (DM rejects `MODIFY` on an identity column).
pub(crate) fn table_designer_spec() -> TableDesignerSpec {
    TableDesignerSpec {
        tabs: vec![
            DesignerTab::Fields,
            DesignerTab::Indexes,
            DesignerTab::ForeignKeys,
            DesignerTab::UniqueKeys,
            DesignerTab::Checks,
            DesignerTab::Triggers,
            DesignerTab::Comment,
            DesignerTab::Ddl,
            DesignerTab::Sql,
        ],
        column_options: vec![
            DesignerColumnOption::Default,
            DesignerColumnOption::AutoIncrement,
        ],
        field_columns: vec![
            DesignerFieldColumn::Length,
            DesignerFieldColumn::Decimals,
            DesignerFieldColumn::NotNull,
            DesignerFieldColumn::Default,
            DesignerFieldColumn::Generated,
            DesignerFieldColumn::Key,
            DesignerFieldColumn::Comment,
        ],
        option_fields: Vec::new(),
        default_suggestions: vec![
            DefaultSuggestion::for_types("CURRENT_TIMESTAMP", &["timestamp", "datetime"]),
            DefaultSuggestion::for_types("CURRENT_DATE", &["date"]),
            DefaultSuggestion::for_types(
                "0",
                &[
                    "tinyint", "smallint", "int", "integer", "bigint", "decimal", "numeric",
                    "number", "float", "double", "real", "bit",
                ],
            ),
            DefaultSuggestion::for_types(
                "''",
                &[
                    "char", "varchar", "varchar2", "nchar", "nvarchar", "text", "clob",
                ],
            ),
            DefaultSuggestion::every("NULL"),
        ],
        on_update: None,
        // `VARCHAR`/`CHAR`/`VARBINARY` are valid without a length in DM (they get DM's defaults),
        // so the designer leaves a blank 长度 cell blank instead of forcing Oracle's 255.
        length_default: None,
        // `IDENTITY` accepts INT/BIGINT/DECIMAL/NUMERIC/NUMBER only, one per table, and DM rejects
        // `ALTER TABLE ... MODIFY` on an identity column (or adding identity to an existing one).
        auto_increment: AutoIncrementRule {
            types: vec!["int", "integer", "bigint", "decimal", "numeric", "number"],
            one_per_table: true,
            change_existing: false,
        },
        index_columns: vec![DesignerIndexColumn::Sort],
        index_kinds: vec![
            DesignerIndexKind {
                label: "NORMAL",
                unique: false,
                types: Some(&["NORMAL"]),
            },
            DesignerIndexKind {
                label: "UNIQUE",
                unique: true,
                types: Some(&["NORMAL"]),
            },
            DesignerIndexKind {
                label: "BITMAP",
                unique: false,
                types: Some(&["BITMAP"]),
            },
        ],
        index_comment: false,
        trigger_definition: TriggerDefinition::Full,
    }
}

fn quote_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn qualify(schema: &str, name: &str) -> String {
    if schema.is_empty() {
        quote_identifier(name)
    } else {
        format!("{}.{}", quote_identifier(schema), quote_identifier(name))
    }
}

fn quote_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn table_identity(database: &str, table: &str) -> (String, String) {
    let (_, schema, bare) = catalog_parts("dameng", database, table);
    (schema, bare)
}

// ----- Introspection ---------------------------------------------------------------------------

fn cell_string(row: &[CellValue], index: usize) -> String {
    match row.get(index) {
        Some(CellValue::Text(text)) => text.clone(),
        Some(CellValue::Null) | None => String::new(),
        Some(value) => value.as_display(),
    }
}

fn cell_int(row: &[CellValue], index: usize) -> Option<i64> {
    match row.get(index) {
        Some(CellValue::Int(value)) => Some(*value),
        Some(CellValue::Uint(value)) => i64::try_from(*value).ok(),
        Some(CellValue::Float(value)) => Some(*value as i64),
        Some(CellValue::Text(text)) => text.trim().parse().ok(),
        _ => None,
    }
}

fn upper_type(data_type: &str) -> String {
    data_type.trim().to_ascii_uppercase()
}

fn is_char_type(upper: &str) -> bool {
    matches!(
        upper,
        "CHAR"
            | "CHARACTER"
            | "VARCHAR"
            | "VARCHAR2"
            | "NCHAR"
            | "NVARCHAR"
            | "NVARCHAR2"
            | "NCHARACTER"
    )
}

fn is_binary_length_type(upper: &str) -> bool {
    matches!(upper, "BINARY" | "VARBINARY" | "RAW")
}

fn is_decimal_type(upper: &str) -> bool {
    matches!(upper, "DECIMAL" | "DEC" | "NUMERIC" | "NUMBER")
}

fn is_temporal_precision_type(upper: &str) -> bool {
    matches!(upper, "TIMESTAMP" | "DATETIME" | "TIME")
}

fn column_is_generated(column: &ColumnDef) -> bool {
    !column.generated.trim().is_empty()
}

/// Load one table's complete definition for the designer.
pub(crate) fn table_schema(
    connection: &OdbcConnection,
    database: &str,
    table: &str,
) -> Result<TableSchema> {
    let (schema, bare) = table_identity(database, table);
    let schema_literal = quote_literal(&schema);
    let table_literal = quote_literal(&bare);

    // `ALL_TAB_COLS` carries `VIRTUAL_COLUMN`/`HIDDEN_COLUMN`; an older DM without it falls back to
    // `ALL_TAB_COLUMNS` (no virtual columns to report there).
    let columns_sql = format!(
        "SELECT c.COLUMN_NAME, c.DATA_TYPE, c.DATA_LENGTH, c.DATA_PRECISION, c.DATA_SCALE, \
                c.NULLABLE, c.DATA_DEFAULT, c.CHAR_LENGTH, c.VIRTUAL_COLUMN, \
                NVL(m.COMMENTS, '') AS COLUMN_COMMENT \
         FROM ALL_TAB_COLS c \
         LEFT JOIN ALL_COL_COMMENTS m \
           ON m.OWNER = c.OWNER AND m.TABLE_NAME = c.TABLE_NAME \
          AND m.COLUMN_NAME = c.COLUMN_NAME \
         WHERE c.OWNER = {schema_literal} AND c.TABLE_NAME = {table_literal} \
           AND NVL(c.HIDDEN_COLUMN, 'NO') = 'NO' \
         ORDER BY c.COLUMN_ID"
    );
    let fallback_columns_sql = format!(
        "SELECT c.COLUMN_NAME, c.DATA_TYPE, c.DATA_LENGTH, c.DATA_PRECISION, c.DATA_SCALE, \
                c.NULLABLE, c.DATA_DEFAULT, c.CHAR_LENGTH, 'NO' AS VIRTUAL_COLUMN, \
                NVL(m.COMMENTS, '') AS COLUMN_COMMENT \
         FROM ALL_TAB_COLUMNS c \
         LEFT JOIN ALL_COL_COMMENTS m \
           ON m.OWNER = c.OWNER AND m.TABLE_NAME = c.TABLE_NAME \
          AND m.COLUMN_NAME = c.COLUMN_NAME \
         WHERE c.OWNER = {schema_literal} AND c.TABLE_NAME = {table_literal} \
         ORDER BY c.COLUMN_ID"
    );
    let (_, rows, _) = match connection.run(&columns_sql) {
        Ok(result) => result,
        Err(_) => connection.run(&fallback_columns_sql)?,
    };

    let mut columns = Vec::with_capacity(rows.len());
    for row in &rows {
        let name = cell_string(row, 0);
        if name.is_empty() {
            continue;
        }
        let data_type = cell_string(row, 1).trim().to_string();
        let upper = upper_type(&data_type);
        let data_length = cell_int(row, 2);
        let precision = cell_int(row, 3);
        let scale = cell_int(row, 4);
        let nullable = cell_string(row, 5).eq_ignore_ascii_case("Y");
        let default_text = cell_string(row, 6).trim().to_string();
        let char_length = cell_int(row, 7);
        let virtual_column = cell_string(row, 8).eq_ignore_ascii_case("YES");
        let comment = cell_string(row, 9);

        let (length, decimals) = if is_char_type(&upper) {
            (
                char_length
                    .filter(|value| *value > 0)
                    .or(data_length.filter(|value| *value > 0))
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                String::new(),
            )
        } else if is_binary_length_type(&upper) {
            (
                data_length
                    .filter(|value| *value > 0)
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                String::new(),
            )
        } else if is_decimal_type(&upper) {
            let length = precision
                .filter(|value| *value > 0)
                .map(|value| value.to_string())
                .unwrap_or_default();
            let decimals = if length.is_empty() {
                String::new()
            } else {
                scale
                    .filter(|value| *value > 0)
                    .map(|value| value.to_string())
                    .unwrap_or_default()
            };
            (length, decimals)
        } else if is_temporal_precision_type(&upper) {
            // DM stores `TIMESTAMP(6)` as DATA_TYPE TIMESTAMP + DATA_SCALE 6; keep the precision
            // in the length cell so the DDL renders `TIMESTAMP(6)` again.
            (
                scale
                    .filter(|value| *value > 0)
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
                String::new(),
            )
        } else {
            (String::new(), String::new())
        };

        let generated = if virtual_column && !default_text.is_empty() {
            default_text.clone()
        } else {
            String::new()
        };
        let default = if generated.is_empty() && !default_text.eq_ignore_ascii_case("NULL") {
            default_text
        } else {
            String::new()
        };

        columns.push(ColumnDef {
            name,
            data_type,
            length,
            decimals,
            nullable,
            default,
            comment,
            generated,
            stored: false,
            ..Default::default()
        });
    }

    // Primary key columns.
    let pk_sql = format!(
        "SELECT cc.COLUMN_NAME \
         FROM ALL_CONSTRAINTS c \
         JOIN ALL_CONS_COLUMNS cc \
           ON cc.OWNER = c.OWNER AND cc.CONSTRAINT_NAME = c.CONSTRAINT_NAME \
          AND cc.TABLE_NAME = c.TABLE_NAME \
         WHERE c.CONSTRAINT_TYPE = 'P' AND c.OWNER = {schema_literal} \
           AND c.TABLE_NAME = {table_literal} \
         ORDER BY cc.POSITION"
    );
    let (_, pk_rows, _) = connection.run(&pk_sql)?;
    for row in &pk_rows {
        let name = cell_string(row, 0);
        if let Some(column) = columns.iter_mut().find(|column| column.name == name) {
            column.primary_key = true;
        }
    }

    // Identity columns and their sequence start/increment. `SYS.SYSCOLUMNS` requires access to the
    // system schema; failing the optional lookup leaves plain columns rather than failing the load.
    let identity_sql = format!(
        "SELECT c.NAME \
         FROM SYS.SYSCOLUMNS c \
         JOIN SYS.SYSOBJECTS o ON o.ID = c.ID \
         JOIN SYS.SYSOBJECTS sc ON sc.ID = o.SCHID \
         WHERE o.NAME = {table_literal} AND o.TYPE$ = 'SCHOBJ' AND o.SUBTYPE$ = 'UTAB' \
           AND sc.NAME = {schema_literal} AND c.INFO2 = 1 \
         ORDER BY c.COLID"
    );
    if let Ok((_, identity_rows, _)) = connection.run(&identity_sql) {
        let identity_names: Vec<String> = identity_rows
            .iter()
            .map(|row| cell_string(row, 0))
            .filter(|name| !name.is_empty())
            .collect();
        if !identity_names.is_empty() {
            let qualified = quote_literal(&format!("{schema}.{bare}"));
            let (start, increment) = match connection.run(&format!(
                "SELECT IDENT_SEED({qualified}) AS IDENT_SEED, \
                        IDENT_INCR({qualified}) AS IDENT_INCR FROM DUAL"
            )) {
                Ok((_, seed_rows, _)) => seed_rows
                    .first()
                    .map(|row| {
                        (
                            cell_string(row, 0).trim().to_string(),
                            cell_string(row, 1).trim().to_string(),
                        )
                    })
                    .unwrap_or_default(),
                Err(_) => (String::new(), String::new()),
            };
            for column in &mut columns {
                if identity_names.iter().any(|name| name == &column.name) {
                    column.auto_increment = true;
                    column.default.clear();
                    column.identity_start = start.clone();
                    column.identity_increment = increment.clone();
                }
            }
        }
    }

    // Secondary indexes the user created. DM marks the indexes behind primary/unique constraints
    // and the internal cluster/FK indexes as generated, so `GENERATED = 'N'` leaves exactly the
    // editable indexes.
    let index_sql = format!(
        "SELECT i.INDEX_NAME, i.UNIQUENESS, i.INDEX_TYPE, ic.COLUMN_NAME, ic.DESCEND \
         FROM ALL_INDEXES i \
         JOIN ALL_IND_COLUMNS ic \
           ON ic.INDEX_OWNER = i.OWNER AND ic.INDEX_NAME = i.INDEX_NAME \
          AND ic.TABLE_OWNER = i.TABLE_OWNER AND ic.TABLE_NAME = i.TABLE_NAME \
         WHERE i.TABLE_OWNER = {schema_literal} AND i.TABLE_NAME = {table_literal} \
           AND i.GENERATED = 'N' AND i.INDEX_TYPE NOT IN ('CLUSTER', 'VIRTUAL') \
         ORDER BY i.INDEX_NAME, ic.COLUMN_POSITION"
    );
    let (_, index_rows, _) = connection.run(&index_sql)?;
    let mut indexes: Vec<IndexDef> = Vec::new();
    for row in &index_rows {
        let name = cell_string(row, 0);
        let unique = cell_string(row, 1).eq_ignore_ascii_case("UNIQUE");
        let index_type = {
            let value = cell_string(row, 2).trim().to_string();
            if value.is_empty() {
                "NORMAL".to_string()
            } else {
                value
            }
        };
        let column = IndexColumnDef {
            name: cell_string(row, 3),
            descending: cell_string(row, 4).eq_ignore_ascii_case("DESC"),
            prefix_length: String::new(),
        };
        match indexes.iter_mut().find(|index| index.name == name) {
            Some(existing) => existing.columns.push(column),
            None => indexes.push(IndexDef {
                name,
                columns: vec![column],
                unique,
                primary: false,
                index_type,
                comment: String::new(),
            }),
        }
    }

    // Unique constraints.
    let unique_sql = format!(
        "SELECT c.CONSTRAINT_NAME, cc.COLUMN_NAME \
         FROM ALL_CONSTRAINTS c \
         JOIN ALL_CONS_COLUMNS cc \
           ON cc.OWNER = c.OWNER AND cc.CONSTRAINT_NAME = c.CONSTRAINT_NAME \
          AND cc.TABLE_NAME = c.TABLE_NAME \
         WHERE c.CONSTRAINT_TYPE = 'U' AND c.OWNER = {schema_literal} \
           AND c.TABLE_NAME = {table_literal} \
         ORDER BY c.CONSTRAINT_NAME, cc.POSITION"
    );
    let (_, unique_rows, _) = connection.run(&unique_sql)?;
    let mut unique_keys: Vec<UniqueKeyDef> = Vec::new();
    for row in &unique_rows {
        let name = cell_string(row, 0);
        let column = cell_string(row, 1);
        match unique_keys.iter_mut().find(|key| key.name == name) {
            Some(existing) => existing.columns.push(column),
            None => unique_keys.push(UniqueKeyDef {
                name,
                columns: vec![column],
            }),
        }
    }

    // Check constraints. DM does not report NOT NULL columns as `C` constraints, but guard the
    // implicit system-named `... IS NOT NULL` rows some versions may add.
    let check_sql = format!(
        "SELECT c.CONSTRAINT_NAME, c.SEARCH_CONDITION \
         FROM ALL_CONSTRAINTS c \
         WHERE c.CONSTRAINT_TYPE = 'C' AND c.OWNER = {schema_literal} \
           AND c.TABLE_NAME = {table_literal} \
           AND NOT (c.CONSTRAINT_NAME LIKE 'CONS%' \
                    AND UPPER(c.SEARCH_CONDITION) LIKE '% IS NOT NULL') \
         ORDER BY c.CONSTRAINT_NAME"
    );
    let (_, check_rows, _) = connection.run(&check_sql)?;
    let mut checks = Vec::new();
    for row in &check_rows {
        let expression = cell_string(row, 1).trim().to_string();
        if expression.is_empty() {
            continue;
        }
        checks.push(CheckDef {
            name: cell_string(row, 0),
            expression,
        });
    }

    // Foreign keys.
    let fk_sql = format!(
        "SELECT c.CONSTRAINT_NAME, cc.COLUMN_NAME, rc.OWNER, rc.TABLE_NAME, \
                rcc.COLUMN_NAME, c.DELETE_RULE \
         FROM ALL_CONSTRAINTS c \
         JOIN ALL_CONS_COLUMNS cc \
           ON cc.OWNER = c.OWNER AND cc.CONSTRAINT_NAME = c.CONSTRAINT_NAME \
          AND cc.TABLE_NAME = c.TABLE_NAME \
         JOIN ALL_CONSTRAINTS rc \
           ON rc.OWNER = c.R_OWNER AND rc.CONSTRAINT_NAME = c.R_CONSTRAINT_NAME \
         JOIN ALL_CONS_COLUMNS rcc \
           ON rcc.OWNER = rc.OWNER AND rcc.CONSTRAINT_NAME = rc.CONSTRAINT_NAME \
          AND rcc.TABLE_NAME = rc.TABLE_NAME AND rcc.POSITION = cc.POSITION \
         WHERE c.CONSTRAINT_TYPE = 'R' AND c.OWNER = {schema_literal} \
           AND c.TABLE_NAME = {table_literal} \
         ORDER BY c.CONSTRAINT_NAME, cc.POSITION"
    );
    let (_, fk_rows, _) = connection.run(&fk_sql)?;
    let mut foreign_keys: Vec<ForeignKeyDef> = Vec::new();
    for row in &fk_rows {
        let name = cell_string(row, 0);
        let column = cell_string(row, 1);
        let ref_schema = cell_string(row, 2);
        let ref_table = cell_string(row, 3);
        let ref_column = cell_string(row, 4);
        let delete_rule = cell_string(row, 5);
        match foreign_keys
            .iter_mut()
            .find(|foreign_key| foreign_key.name == name)
        {
            Some(existing) => {
                existing.columns.push(column);
                existing.referenced_columns.push(ref_column);
            }
            None => foreign_keys.push(ForeignKeyDef {
                name,
                columns: vec![column],
                referenced_schema: ref_schema,
                referenced_table: ref_table,
                referenced_columns: vec![ref_column],
                on_delete: normalize_action(&delete_rule),
                on_update: String::new(),
            }),
        }
    }

    // Triggers. DM's `ALL_TRIGGERS.TRIGGER_BODY` holds the complete `CREATE OR REPLACE TRIGGER`
    // statement; `DBMS_METADATA.GET_DDL` is the fallback when the body is not populated.
    let trigger_sql = format!(
        "SELECT TRIGGER_NAME, TRIGGER_BODY FROM ALL_TRIGGERS \
         WHERE TABLE_OWNER = {schema_literal} AND TABLE_NAME = {table_literal} \
         ORDER BY TRIGGER_NAME"
    );
    let (_, trigger_rows, _) = connection.run(&trigger_sql)?;
    let mut triggers = Vec::new();
    for row in &trigger_rows {
        let name = cell_string(row, 0);
        if name.is_empty() {
            continue;
        }
        let body = cell_string(row, 1).trim().to_string();
        let statement = if body.is_empty() {
            let sql = format!(
                "SELECT DBMS_METADATA.GET_DDL('TRIGGER', {}, {}) AS DDL FROM DUAL",
                quote_literal(&name),
                quote_literal(&schema)
            );
            match connection.run(&sql) {
                Ok((_, ddl_rows, _)) => ddl_rows
                    .first()
                    .map(|row| cell_string(row, 0).trim().to_string())
                    .unwrap_or_default(),
                Err(_) => String::new(),
            }
        } else {
            body
        };
        triggers.push(TriggerDef {
            name,
            statement,
            ..Default::default()
        });
    }

    let comment = match connection.run(&format!(
        "SELECT COMMENTS FROM ALL_TAB_COMMENTS \
         WHERE OWNER = {schema_literal} AND TABLE_NAME = {table_literal}"
    )) {
        Ok((_, comment_rows, _)) => comment_rows
            .first()
            .map(|row| cell_string(row, 0))
            .unwrap_or_default(),
        Err(_) => String::new(),
    };

    Ok(TableSchema {
        columns,
        indexes,
        unique_keys,
        checks,
        excludes: Vec::new(),
        rules: Vec::new(),
        foreign_keys,
        triggers,
        partitioning: String::new(),
        options: TableOptions {
            comment,
            ..Default::default()
        },
    })
}

// ----- DDL generation --------------------------------------------------------------------------

fn normalize_action(rule: &str) -> String {
    match rule.trim().to_ascii_uppercase().as_str() {
        "CASCADE" => "CASCADE".to_string(),
        "SET NULL" => "SET NULL".to_string(),
        _ => String::new(),
    }
}

fn identity_clause(column: &ColumnDef) -> String {
    let start = column.identity_start.trim();
    let increment = column.identity_increment.trim();
    let start = if start.is_empty() { "1" } else { start };
    let increment = if increment.is_empty() { "1" } else { increment };
    format!("IDENTITY({start}, {increment})")
}

/// Render one column definition for `CREATE TABLE` / `ADD` / `MODIFY`.
fn column_sql(column: &ColumnDef) -> String {
    let mut sql = quote_identifier(&column.name);
    let data_type = column.data_type.trim();
    let data_type = if data_type.is_empty() {
        "VARCHAR"
    } else {
        data_type
    };
    let upper = upper_type(data_type);
    sql.push(' ');
    sql.push_str(data_type);

    let length = column.length.trim();
    let decimals = column.decimals.trim();
    if !length.is_empty() && length != "0" {
        sql.push('(');
        sql.push_str(length);
        if is_decimal_type(&upper) && !decimals.is_empty() && decimals != "0" {
            sql.push(',');
            sql.push_str(decimals);
        }
        sql.push(')');
    }

    let generated = column.generated.trim();
    if !generated.is_empty() {
        sql.push_str(" GENERATED ALWAYS AS (");
        sql.push_str(generated);
        sql.push_str(") VIRTUAL");
    } else if column.auto_increment {
        sql.push(' ');
        sql.push_str(&identity_clause(column));
    } else if !column.default.trim().is_empty() {
        sql.push_str(" DEFAULT ");
        sql.push_str(column.default.trim());
    }
    if !column.nullable && generated.is_empty() {
        sql.push_str(" NOT NULL");
    }
    sql
}

fn comment_on_column(qualified_table: &str, column: &str, comment: &str) -> String {
    let literal = if comment.trim().is_empty() {
        "''".to_string()
    } else {
        quote_literal(comment.trim())
    };
    format!(
        "COMMENT ON COLUMN {qualified_table}.{} IS {literal}",
        quote_identifier(column)
    )
}

fn index_sql(schema: &str, table: &str, index: &IndexDef) -> String {
    let columns = index
        .columns
        .iter()
        .map(|column| {
            let mut sql = quote_identifier(&column.name);
            if column.descending {
                sql.push_str(" DESC");
            }
            sql
        })
        .collect::<Vec<_>>()
        .join(", ");
    let kind = if index.unique {
        "UNIQUE "
    } else if index.index_type.trim().eq_ignore_ascii_case("BITMAP") {
        "BITMAP "
    } else {
        ""
    };
    format!(
        "CREATE {kind}INDEX {} ON {} ({columns})",
        qualify(schema, &index.name),
        qualify(schema, table)
    )
}

fn unique_key_clause(key: &UniqueKeyDef) -> String {
    let body = format!(
        "UNIQUE ({})",
        key.columns
            .iter()
            .map(|column| quote_identifier(column))
            .collect::<Vec<_>>()
            .join(", ")
    );
    if key.name.trim().is_empty() {
        body
    } else {
        format!("CONSTRAINT {} {body}", quote_identifier(&key.name))
    }
}

fn check_clause(check: &CheckDef) -> String {
    let body = format!("CHECK ({})", check.expression.trim());
    if check.name.trim().is_empty() {
        body
    } else {
        format!("CONSTRAINT {} {body}", quote_identifier(&check.name))
    }
}

fn foreign_key_clause(foreign_key: &ForeignKeyDef) -> String {
    let columns = foreign_key
        .columns
        .iter()
        .map(|column| quote_identifier(column))
        .collect::<Vec<_>>()
        .join(", ");
    let referenced = foreign_key
        .referenced_columns
        .iter()
        .map(|column| quote_identifier(column))
        .collect::<Vec<_>>()
        .join(", ");
    let referenced_table = if !foreign_key.referenced_schema.trim().is_empty() {
        qualify(
            foreign_key.referenced_schema.trim(),
            &foreign_key.referenced_table,
        )
    } else {
        match foreign_key.referenced_table.split_once('.') {
            Some((schema, name)) => qualify(schema, name),
            None => quote_identifier(&foreign_key.referenced_table),
        }
    };
    let constraint = if foreign_key.name.trim().is_empty() {
        String::new()
    } else {
        format!("CONSTRAINT {} ", quote_identifier(&foreign_key.name))
    };
    let mut sql =
        format!("{constraint}FOREIGN KEY ({columns}) REFERENCES {referenced_table} ({referenced})");
    if !foreign_key.on_delete.trim().is_empty() {
        sql.push_str(" ON DELETE ");
        sql.push_str(foreign_key.on_delete.trim());
    }
    sql
}

fn create_table_statements(schema: &str, table: &str, schema_def: &TableSchema) -> Vec<String> {
    let qualified_table = qualify(schema, table);
    let mut definitions: Vec<String> = schema_def.columns.iter().map(column_sql).collect();
    let primary: Vec<&ColumnDef> = schema_def
        .columns
        .iter()
        .filter(|column| column.primary_key)
        .collect();
    if !primary.is_empty() {
        definitions.push(format!(
            "PRIMARY KEY ({})",
            primary
                .iter()
                .map(|column| quote_identifier(&column.name))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    for key in &schema_def.unique_keys {
        if !key.columns.is_empty() {
            definitions.push(unique_key_clause(key));
        }
    }
    for check in &schema_def.checks {
        if !check.expression.trim().is_empty() {
            definitions.push(check_clause(check));
        }
    }
    for foreign_key in &schema_def.foreign_keys {
        definitions.push(foreign_key_clause(foreign_key));
    }

    let mut statements = vec![format!(
        "CREATE TABLE {qualified_table} (\n    {}\n)",
        definitions.join(",\n    ")
    )];
    for index in schema_def.indexes.iter().filter(|index| !index.primary) {
        statements.push(index_sql(schema, table, index));
    }
    if !schema_def.options.comment.trim().is_empty() {
        statements.push(format!(
            "COMMENT ON TABLE {qualified_table} IS {}",
            quote_literal(schema_def.options.comment.trim())
        ));
    }
    for column in &schema_def.columns {
        if !column.comment.trim().is_empty() {
            statements.push(comment_on_column(
                &qualified_table,
                &column.name,
                &column.comment,
            ));
        }
    }
    statements
}

fn column_shape_changed(previous: &ColumnDef, column: &ColumnDef) -> bool {
    previous.data_type != column.data_type
        || previous.length != column.length
        || previous.decimals != column.decimals
        || previous.nullable != column.nullable
        || previous.generated != column.generated
        || previous.stored != column.stored
        || previous.auto_increment != column.auto_increment
        || (column.auto_increment
            && (previous.identity_start != column.identity_start
                || previous.identity_increment != column.identity_increment))
}

/// The individual statements that turn `original` into `modified` (or create the table when
/// `original` is `None`). Each entry is sent to the server as its own statement: DM's ODBC driver
/// does not execute a semicolon-separated script.
pub(crate) fn table_schema_statements(
    database: &str,
    table: &str,
    original: Option<&TableSchema>,
    modified: &TableSchema,
) -> Vec<String> {
    let (schema, bare) = table_identity(database, table);
    let Some(original) = original else {
        return create_table_statements(&schema, &bare, modified);
    };
    let qualified_table = qualify(&schema, &bare);
    let mut statements: Vec<String> = Vec::new();

    let original_fks: HashMap<&str, &ForeignKeyDef> = original
        .foreign_keys
        .iter()
        .filter(|foreign_key| !foreign_key.name.trim().is_empty())
        .map(|foreign_key| (foreign_key.name.as_str(), foreign_key))
        .collect();
    let modified_fks: HashMap<&str, &ForeignKeyDef> = modified
        .foreign_keys
        .iter()
        .filter(|foreign_key| !foreign_key.name.trim().is_empty())
        .map(|foreign_key| (foreign_key.name.as_str(), foreign_key))
        .collect();
    let original_uniques: HashMap<&str, &UniqueKeyDef> = original
        .unique_keys
        .iter()
        .filter(|key| !key.name.trim().is_empty())
        .map(|key| (key.name.as_str(), key))
        .collect();
    let modified_uniques: HashMap<&str, &UniqueKeyDef> = modified
        .unique_keys
        .iter()
        .filter(|key| !key.name.trim().is_empty())
        .map(|key| (key.name.as_str(), key))
        .collect();
    let original_checks: HashMap<&str, &CheckDef> = original
        .checks
        .iter()
        .filter(|check| !check.name.trim().is_empty())
        .map(|check| (check.name.as_str(), check))
        .collect();
    let modified_checks: HashMap<&str, &CheckDef> = modified
        .checks
        .iter()
        .filter(|check| !check.name.trim().is_empty())
        .map(|check| (check.name.as_str(), check))
        .collect();

    // Foreign keys go first: a unique key they reference cannot be dropped before them. Then
    // unique/check constraints, before any column change, because DM refuses to drop a column a
    // constraint still uses.
    for foreign_key in &original.foreign_keys {
        if foreign_key.name.trim().is_empty() {
            continue;
        }
        let unchanged = modified_fks
            .get(foreign_key.name.as_str())
            .is_some_and(|candidate| *candidate == foreign_key);
        if !unchanged {
            statements.push(format!(
                "ALTER TABLE {qualified_table} DROP CONSTRAINT {}",
                quote_identifier(&foreign_key.name)
            ));
        }
    }
    for key in &original.unique_keys {
        if key.name.trim().is_empty() {
            continue;
        }
        let unchanged = modified_uniques
            .get(key.name.as_str())
            .is_some_and(|candidate| *candidate == key);
        if !unchanged {
            statements.push(format!(
                "ALTER TABLE {qualified_table} DROP CONSTRAINT {}",
                quote_identifier(&key.name)
            ));
        }
    }
    for check in &original.checks {
        if check.name.trim().is_empty() {
            continue;
        }
        let unchanged = modified_checks
            .get(check.name.as_str())
            .is_some_and(|candidate| *candidate == check);
        if !unchanged {
            statements.push(format!(
                "ALTER TABLE {qualified_table} DROP CONSTRAINT {}",
                quote_identifier(&check.name)
            ));
        }
    }

    let original_primary: Vec<&str> = original
        .columns
        .iter()
        .filter(|column| column.primary_key)
        .map(|column| column.name.as_str())
        .collect();
    let modified_primary: Vec<&str> = modified
        .columns
        .iter()
        .filter(|column| column.primary_key)
        .map(|column| column.name.as_str())
        .collect();
    if original_primary != modified_primary && !original_primary.is_empty() {
        statements.push(format!("ALTER TABLE {qualified_table} DROP PRIMARY KEY"));
    }

    let original_indexes: HashMap<&str, &IndexDef> = original
        .indexes
        .iter()
        .map(|index| (index.name.as_str(), index))
        .collect();
    let modified_indexes: HashMap<&str, &IndexDef> = modified
        .indexes
        .iter()
        .map(|index| (index.name.as_str(), index))
        .collect();
    for index in original.indexes.iter().filter(|index| !index.primary) {
        let unchanged = modified_indexes
            .get(index.name.as_str())
            .is_some_and(|candidate| *candidate == index);
        if !unchanged {
            statements.push(format!("DROP INDEX {}", qualify(&schema, &index.name)));
        }
    }

    let original_columns: HashMap<&str, &ColumnDef> = original
        .columns
        .iter()
        .map(|column| (column.name.as_str(), column))
        .collect();
    let modified_columns: HashMap<&str, &ColumnDef> = modified
        .columns
        .iter()
        .map(|column| (column.name.as_str(), column))
        .collect();

    // DM refuses to modify or drop a column that a virtual (generated) column references. When a
    // base column changes while the table has (or gains) virtual columns, drop those virtual
    // columns first and re-add them after the base columns; they store no data.
    let mut base_changes = false;
    for column in &modified.columns {
        if let Some(previous) = original_columns.get(column.name.as_str()) {
            let transition = column_is_generated(previous) != column_is_generated(column);
            let changed_base = !column_is_generated(column)
                && (column_shape_changed(previous, column) || previous.default != column.default);
            if transition || changed_base {
                base_changes = true;
            }
        }
    }
    if original.columns.iter().any(|column| {
        !column_is_generated(column) && !modified_columns.contains_key(column.name.as_str())
    }) {
        base_changes = true;
    }
    let recreate_generated = base_changes
        && (original.columns.iter().any(column_is_generated)
            || modified.columns.iter().any(column_is_generated));

    let mut dropped_columns: HashSet<String> = HashSet::new();
    if recreate_generated {
        for column in &original.columns {
            if column_is_generated(column) {
                statements.push(format!(
                    "ALTER TABLE {qualified_table} DROP COLUMN {}",
                    quote_identifier(&column.name)
                ));
                dropped_columns.insert(column.name.clone());
            }
        }
        // A normal column turning into a generated one has to be dropped before it is re-added.
        for column in &modified.columns {
            if column_is_generated(column)
                && let Some(previous) = original_columns.get(column.name.as_str())
                && !column_is_generated(previous)
            {
                statements.push(format!(
                    "ALTER TABLE {qualified_table} DROP COLUMN {}",
                    quote_identifier(&previous.name)
                ));
                dropped_columns.insert(previous.name.clone());
            }
        }
    }

    // Non-generated columns: add, modify, default changes, comments.
    for column in &modified.columns {
        if column_is_generated(column) {
            continue;
        }
        let previous = if dropped_columns.contains(&column.name) {
            None
        } else {
            original_columns.get(column.name.as_str()).copied()
        };
        match previous {
            None => {
                statements.push(format!(
                    "ALTER TABLE {qualified_table} ADD ({})",
                    column_sql(column)
                ));
                if !column.comment.trim().is_empty() {
                    statements.push(comment_on_column(
                        &qualified_table,
                        &column.name,
                        &column.comment,
                    ));
                }
            }
            Some(previous) => {
                if column_shape_changed(previous, column) {
                    let mut modification = column_sql(column);
                    if column.nullable && !column.auto_increment {
                        // DM, like Oracle, leaves nullability unchanged unless the MODIFY names it.
                        modification.push_str(" NULL");
                    }
                    statements.push(format!(
                        "ALTER TABLE {qualified_table} MODIFY ({modification})"
                    ));
                } else if previous.default != column.default && !column.auto_increment {
                    let default = if column.default.trim().is_empty() {
                        "NULL".to_string()
                    } else {
                        column.default.trim().to_string()
                    };
                    statements.push(format!(
                        "ALTER TABLE {qualified_table} MODIFY ({} DEFAULT {default})",
                        quote_identifier(&column.name)
                    ));
                }
                if previous.comment != column.comment {
                    statements.push(comment_on_column(
                        &qualified_table,
                        &column.name,
                        &column.comment,
                    ));
                }
            }
        }
    }

    // Drop removed columns.
    for column in &original.columns {
        if modified_columns.contains_key(column.name.as_str())
            || dropped_columns.contains(&column.name)
        {
            continue;
        }
        statements.push(format!(
            "ALTER TABLE {qualified_table} DROP COLUMN {}",
            quote_identifier(&column.name)
        ));
    }

    // Generated columns: add (or modify when only they changed) after the base columns exist.
    for column in &modified.columns {
        if !column_is_generated(column) {
            continue;
        }
        if recreate_generated {
            statements.push(format!(
                "ALTER TABLE {qualified_table} ADD ({})",
                column_sql(column)
            ));
            if !column.comment.trim().is_empty() {
                statements.push(comment_on_column(
                    &qualified_table,
                    &column.name,
                    &column.comment,
                ));
            }
            continue;
        }
        match original_columns.get(column.name.as_str()) {
            None => {
                statements.push(format!(
                    "ALTER TABLE {qualified_table} ADD ({})",
                    column_sql(column)
                ));
                if !column.comment.trim().is_empty() {
                    statements.push(comment_on_column(
                        &qualified_table,
                        &column.name,
                        &column.comment,
                    ));
                }
            }
            Some(previous) => {
                if column_shape_changed(previous, column) {
                    statements.push(format!(
                        "ALTER TABLE {qualified_table} MODIFY ({})",
                        column_sql(column)
                    ));
                }
                if previous.comment != column.comment {
                    statements.push(comment_on_column(
                        &qualified_table,
                        &column.name,
                        &column.comment,
                    ));
                }
            }
        }
    }

    if original_primary != modified_primary && !modified_primary.is_empty() {
        statements.push(format!(
            "ALTER TABLE {qualified_table} ADD PRIMARY KEY ({})",
            modified_primary
                .iter()
                .map(|column| quote_identifier(column))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }

    for index in modified.indexes.iter().filter(|index| !index.primary) {
        let unchanged = original_indexes
            .get(index.name.as_str())
            .is_some_and(|candidate| *candidate == index);
        if !unchanged {
            statements.push(index_sql(&schema, &bare, index));
        }
    }

    for key in &modified.unique_keys {
        if key.columns.is_empty() {
            continue;
        }
        let unchanged = !key.name.trim().is_empty()
            && original_uniques
                .get(key.name.as_str())
                .is_some_and(|candidate| *candidate == key);
        if !unchanged {
            statements.push(format!(
                "ALTER TABLE {qualified_table} ADD {}",
                unique_key_clause(key)
            ));
        }
    }
    for check in &modified.checks {
        if check.expression.trim().is_empty() {
            continue;
        }
        let unchanged = !check.name.trim().is_empty()
            && original_checks
                .get(check.name.as_str())
                .is_some_and(|candidate| *candidate == check);
        if !unchanged {
            statements.push(format!(
                "ALTER TABLE {qualified_table} ADD {}",
                check_clause(check)
            ));
        }
    }
    for foreign_key in &modified.foreign_keys {
        if foreign_key.columns.is_empty() {
            continue;
        }
        let unchanged = !foreign_key.name.trim().is_empty()
            && original_fks
                .get(foreign_key.name.as_str())
                .is_some_and(|candidate| *candidate == foreign_key);
        if !unchanged {
            statements.push(format!(
                "ALTER TABLE {qualified_table} ADD {}",
                foreign_key_clause(foreign_key)
            ));
        }
    }

    if original.options.comment != modified.options.comment {
        statements.push(format!(
            "COMMENT ON TABLE {qualified_table} IS {}",
            if modified.options.comment.trim().is_empty() {
                "''".to_string()
            } else {
                quote_literal(modified.options.comment.trim())
            }
        ));
    }

    statements
}

/// Trigger statements that accompany a table change: drop changed/removed triggers first, then
/// replay changed/new complete `CREATE OR REPLACE TRIGGER` definitions. Each trigger definition is
/// sent as one statement because its body contains semicolons.
pub(crate) fn trigger_statements(
    database: &str,
    table: &str,
    original: Option<&TableSchema>,
    modified: &TableSchema,
) -> Vec<String> {
    let (schema, _) = table_identity(database, table);
    let original_triggers = original
        .map(|schema| schema.triggers.as_slice())
        .unwrap_or(&[]);
    let mut statements = Vec::new();
    for trigger in original_triggers {
        if trigger.name.trim().is_empty() {
            continue;
        }
        let unchanged = modified.triggers.iter().any(|candidate| {
            candidate.name == trigger.name && candidate.statement == trigger.statement
        });
        if !unchanged {
            statements.push(format!("DROP TRIGGER {}", qualify(&schema, &trigger.name)));
        }
    }
    for trigger in &modified.triggers {
        let statement = trigger.statement.trim();
        if statement.is_empty() {
            continue;
        }
        let unchanged = original_triggers.iter().any(|candidate| {
            candidate.name == trigger.name && candidate.statement == trigger.statement
        });
        if !unchanged {
            statements.push(statement.to_string());
        }
    }
    statements
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, data_type: &str, length: &str) -> ColumnDef {
        ColumnDef {
            name: name.to_string(),
            data_type: data_type.to_string(),
            length: length.to_string(),
            nullable: true,
            ..Default::default()
        }
    }

    #[test]
    fn creates_a_table_with_identity_generated_columns_and_comments() {
        let schema = TableSchema {
            columns: vec![
                ColumnDef {
                    name: "ID".to_string(),
                    data_type: "INT".to_string(),
                    nullable: false,
                    primary_key: true,
                    auto_increment: true,
                    ..Default::default()
                },
                column("NAME", "VARCHAR", "50"),
                ColumnDef {
                    name: "CALC".to_string(),
                    data_type: "VARCHAR".to_string(),
                    length: "60".to_string(),
                    generated: "(NAME || '!')".to_string(),
                    ..Default::default()
                },
            ],
            indexes: vec![IndexDef {
                name: "IDX_T_NAME".to_string(),
                columns: vec![IndexColumnDef {
                    name: "NAME".to_string(),
                    descending: true,
                    ..Default::default()
                }],
                index_type: "NORMAL".to_string(),
                ..Default::default()
            }],
            unique_keys: vec![UniqueKeyDef {
                name: "UQ_T_NAME".to_string(),
                columns: vec!["NAME".to_string()],
            }],
            options: TableOptions {
                comment: "demo".to_string(),
                ..Default::default()
            },
            ..Default::default()
        };
        let statements = table_schema_statements("SYSDBA", "T", None, &schema);
        let sql = statements.join(";\n");
        assert!(sql.starts_with("CREATE TABLE \"SYSDBA\".\"T\""), "{sql}");
        assert!(sql.contains("\"ID\" INT IDENTITY(1, 1) NOT NULL"), "{sql}");
        assert!(sql.contains("PRIMARY KEY (\"ID\")"), "{sql}");
        assert!(
            sql.contains("\"CALC\" VARCHAR(60) GENERATED ALWAYS AS ((NAME || '!')) VIRTUAL"),
            "{sql}"
        );
        assert!(
            sql.contains(
                "CREATE INDEX \"SYSDBA\".\"IDX_T_NAME\" ON \"SYSDBA\".\"T\" (\"NAME\" DESC)"
            ),
            "{sql}"
        );
        assert!(
            sql.contains("CONSTRAINT \"UQ_T_NAME\" UNIQUE (\"NAME\")"),
            "{sql}"
        );
        assert!(
            sql.contains("COMMENT ON TABLE \"SYSDBA\".\"T\" IS 'demo'"),
            "{sql}"
        );
    }

    #[test]
    fn alters_columns_allows_default_only_and_recreates_virtual_columns() {
        let original = TableSchema {
            columns: vec![
                ColumnDef {
                    name: "ID".to_string(),
                    data_type: "INT".to_string(),
                    nullable: false,
                    primary_key: true,
                    ..Default::default()
                },
                column("NAME", "VARCHAR", "20"),
                ColumnDef {
                    name: "CALC".to_string(),
                    data_type: "VARCHAR".to_string(),
                    length: "30".to_string(),
                    generated: "(NAME || '!')".to_string(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut modified = original.clone();
        modified.columns[1] = column("NAME", "VARCHAR", "80");
        let statements = table_schema_statements("SYSDBA", "SYSDBA.T", Some(&original), &modified);
        let sql = statements.join(";\n");
        assert!(
            sql.contains("DROP COLUMN \"CALC\""),
            "virtual columns block base changes: {sql}"
        );
        assert!(sql.contains("MODIFY (\"NAME\" VARCHAR(80) NULL)"), "{sql}");
        assert!(
            sql.contains("ADD (\"CALC\" VARCHAR(30) GENERATED ALWAYS AS ((NAME || '!')) VIRTUAL)"),
            "{sql}"
        );
        // Drop CALC comes before the base change; the re-add comes after it.
        let drop = sql.find("DROP COLUMN \"CALC\"").unwrap();
        let change = sql.find("MODIFY (\"NAME\"").unwrap();
        let add = sql.find("ADD (\"CALC\"").unwrap();
        assert!(drop < change && change < add, "{sql}");

        // Default-only change emits `MODIFY (col DEFAULT ...)`.
        let mut defaults = original.clone();
        defaults.columns[1].default = "''".to_string();
        let sql = table_schema_statements("SYSDBA", "T", Some(&original), &defaults).join(";\n");
        assert!(sql.contains("MODIFY (\"NAME\" DEFAULT '')"), "{sql}");
        let mut cleared = original.clone();
        cleared.columns[1].default = String::new();
        let sql = table_schema_statements("SYSDBA", "T", Some(&defaults), &cleared).join(";\n");
        assert!(sql.contains("MODIFY (\"NAME\" DEFAULT NULL)"), "{sql}");
    }

    #[test]
    fn drops_and_adds_named_constraints_and_indexes() {
        let original = TableSchema {
            columns: vec![column("ID", "INT", ""), column("CODE", "VARCHAR", "20")],
            indexes: vec![IndexDef {
                name: "IDX_OLD".to_string(),
                columns: vec![IndexColumnDef::new("ID")],
                index_type: "NORMAL".to_string(),
                ..Default::default()
            }],
            unique_keys: vec![UniqueKeyDef {
                name: "UQ_OLD".to_string(),
                columns: vec!["CODE".to_string()],
            }],
            checks: vec![CheckDef {
                name: "CK_OLD".to_string(),
                expression: "ID > 0".to_string(),
            }],
            ..Default::default()
        };
        let modified = TableSchema {
            columns: original.columns.clone(),
            indexes: vec![IndexDef {
                name: "IDX_NEW".to_string(),
                columns: vec![IndexColumnDef::new("CODE")],
                unique: true,
                index_type: "NORMAL".to_string(),
                ..Default::default()
            }],
            unique_keys: vec![UniqueKeyDef {
                name: "UQ_NEW".to_string(),
                columns: vec!["CODE".to_string(), "ID".to_string()],
            }],
            checks: vec![CheckDef {
                name: "CK_NEW".to_string(),
                expression: "ID >= 0".to_string(),
            }],
            ..Default::default()
        };
        let sql = table_schema_statements("SYSDBA", "T", Some(&original), &modified).join(";\n");
        for expected in [
            "DROP CONSTRAINT \"UQ_OLD\"",
            "DROP CONSTRAINT \"CK_OLD\"",
            "DROP INDEX \"SYSDBA\".\"IDX_OLD\"",
            "CREATE UNIQUE INDEX \"SYSDBA\".\"IDX_NEW\"",
            "ADD CONSTRAINT \"UQ_NEW\" UNIQUE (\"CODE\", \"ID\")",
            "ADD CONSTRAINT \"CK_NEW\" CHECK (ID >= 0)",
        ] {
            assert!(sql.contains(expected), "missing {expected}: {sql}");
        }
    }

    #[test]
    fn trigger_diff_drops_and_replays_changed_definitions() {
        let original = TableSchema {
            triggers: vec![TriggerDef {
                name: "TRG".to_string(),
                statement: "CREATE OR REPLACE TRIGGER SYSDBA.TRG BEFORE INSERT ON SYSDBA.T FOR EACH ROW BEGIN NULL; END;".to_string(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut modified = original.clone();
        modified.triggers.push(TriggerDef {
            name: "TRG2".to_string(),
            statement: "CREATE OR REPLACE TRIGGER SYSDBA.TRG2 AFTER INSERT ON SYSDBA.T FOR EACH ROW BEGIN NULL; END;".to_string(),
            ..Default::default()
        });
        let statements = trigger_statements("SYSDBA", "T", Some(&original), &modified);
        assert_eq!(statements.len(), 1, "{statements:?}");
        assert!(statements[0].contains("TRG2"));
        let mut changed = original.clone();
        changed.triggers[0].statement =
            "CREATE OR REPLACE TRIGGER SYSDBA.TRG AFTER INSERT ON SYSDBA.T FOR EACH ROW BEGIN NULL; END;"
                .to_string();
        let statements = trigger_statements("SYSDBA", "T", Some(&original), &changed);
        assert_eq!(statements[0], "DROP TRIGGER \"SYSDBA\".\"TRG\"");
        assert!(statements[1].contains("AFTER INSERT"));
    }
}
