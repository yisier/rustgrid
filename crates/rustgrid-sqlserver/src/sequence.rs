//! SQL Server sequence catalog reading, DDL rendering and updates.

use rustgrid_core::{CellValue, Error, Result, SequenceInfo, SequenceStartEdit};

use crate::connection::SqlServerConnection;
use crate::helpers::{quote_identifier, quote_literal};

/// Whether the server has `sys.sequences`. Sequences arrived in SQL Server 2012 (engine major 11);
/// 2008 R2 and older have no sequence catalog at all. An unknown version keeps the query.
fn supports_sequences(server_major: Option<u16>) -> bool {
    !matches!(server_major, Some(major) if major < 11)
}

pub(crate) async fn list_sequences(
    connection: &SqlServerConnection,
    database: &str,
) -> Result<Vec<SequenceInfo>> {
    // SQL Server 2008 R2 has no sequences (introduced in 2012), so listing its sequence category
    // is empty instead of a `sys.sequences` error.
    if !supports_sequences(connection.server_major_version().await) {
        return Ok(Vec::new());
    }
    let has_last_used = has_last_used_value(connection, database).await;
    let last_used = if has_last_used {
        "CAST(s.last_used_value AS nvarchar(100))"
    } else {
        "CAST(NULL AS nvarchar(100))"
    };
    let db = quote_identifier(database);
    let sql = format!(
        "SELECT sc.name, s.name, TYPE_NAME(s.system_type_id), s.precision, s.scale, \
                CAST(s.start_value AS nvarchar(100)), CAST(s.increment AS nvarchar(100)), \
                CAST(s.minimum_value AS nvarchar(100)), CAST(s.maximum_value AS nvarchar(100)), \
                s.is_cached, s.cache_size, s.is_cycling, \
                CAST(s.current_value AS nvarchar(100)), {last_used} \
         FROM {db}.sys.sequences s \
         JOIN {db}.sys.schemas sc ON sc.schema_id = s.schema_id \
         WHERE s.is_ms_shipped = 0 \
         ORDER BY sc.name, s.name"
    );
    let result = connection.run(None, &sql, &[]).await?;
    let mut sequences = Vec::with_capacity(result.rows.len());
    for row in &result.rows {
        sequences.push(decode_row(row, has_last_used, true));
    }
    Ok(sequences)
}

pub(crate) async fn sequence_details(
    connection: &SqlServerConnection,
    database: &str,
    name: &str,
) -> Result<SequenceInfo> {
    if !supports_sequences(connection.server_major_version().await) {
        return Err(Error::Query(format!("sequence {name} does not exist")));
    }
    let (schema, bare) = connection.resolve_object(database, name).await?;
    let has_last_used = has_last_used_value(connection, database).await;
    let last_used = if has_last_used {
        "CAST(s.last_used_value AS nvarchar(100))"
    } else {
        "CAST(NULL AS nvarchar(100))"
    };
    let db = quote_identifier(database);
    let sql = format!(
        "SELECT sc.name, s.name, TYPE_NAME(s.system_type_id), s.precision, s.scale, \
                CAST(s.start_value AS nvarchar(100)), CAST(s.increment AS nvarchar(100)), \
                CAST(s.minimum_value AS nvarchar(100)), CAST(s.maximum_value AS nvarchar(100)), \
                s.is_cached, s.cache_size, s.is_cycling, \
                CAST(s.current_value AS nvarchar(100)), {last_used} \
         FROM {db}.sys.sequences s \
         JOIN {db}.sys.schemas sc ON sc.schema_id = s.schema_id \
         WHERE s.is_ms_shipped = 0 AND sc.name = @P1 AND s.name = @P2"
    );
    let result = connection
        .run(None, &sql, &[Some(schema), Some(bare)])
        .await?;
    let Some(row) = result.rows.first() else {
        return Err(Error::Query(format!("sequence {name} does not exist")));
    };
    Ok(decode_row(row, has_last_used, true))
}

pub(crate) fn sequence_update_sql(
    _database: &str,
    original: &SequenceInfo,
    modified: &SequenceInfo,
    reset: bool,
) -> Vec<String> {
    let qualified = qualified_sequence(&original.name);
    let mut clauses: Vec<String> = Vec::new();
    if let Some(increment) = modified.increment {
        clauses.push(format!("INCREMENT BY {increment}"));
    }
    if let Some(minimum) = modified.minimum {
        clauses.push(format!("MINVALUE {minimum}"));
    }
    if let Some(maximum) = modified.maximum {
        clauses.push(format!("MAXVALUE {maximum}"));
    }
    clauses.push(if modified.cycle {
        "CYCLE".to_string()
    } else {
        "NO CYCLE".to_string()
    });
    match modified.cache {
        Some(cache) if cache > 0 => clauses.push(format!("CACHE {cache}")),
        _ => clauses.push("NO CACHE".to_string()),
    }
    let mut statements = vec![format!("ALTER SEQUENCE {qualified} {}", clauses.join(" "))];
    let start_changed = modified.start != original.start;
    if reset || start_changed {
        match modified.start {
            Some(start) => {
                statements.push(format!("ALTER SEQUENCE {qualified} RESTART WITH {start}"))
            }
            None => statements.push(format!("ALTER SEQUENCE {qualified} RESTART")),
        }
    }
    statements
}

async fn has_last_used_value(connection: &SqlServerConnection, database: &str) -> bool {
    let db = quote_identifier(database);
    let object = quote_literal(&format!("{database}.sys.sequences"));
    let sql = format!(
        "SELECT COUNT(*) FROM {db}.sys.all_columns \
         WHERE object_id = OBJECT_ID({object}) AND name = 'last_used_value'"
    );
    connection
        .run(None, &sql, &[])
        .await
        .ok()
        .and_then(|result| result.rows.first().cloned())
        .and_then(|row| row.first().map(cell_text))
        .and_then(|value| value.parse::<i64>().ok())
        .is_some_and(|count| count > 0)
}

fn decode_row(row: &[CellValue], has_last_used: bool, _with_ddl: bool) -> SequenceInfo {
    let schema = cell_text(row.first().unwrap_or(&CellValue::Null));
    let name = cell_text(row.get(1).unwrap_or(&CellValue::Null));
    let base_type = cell_text(row.get(2).unwrap_or(&CellValue::Null));
    let precision = text_or(row.get(3), "0");
    let scale = text_or(row.get(4), "0");
    let data_type = if matches!(
        base_type.to_ascii_lowercase().as_str(),
        "decimal" | "numeric"
    ) {
        format!("{base_type}({precision},{scale})")
    } else {
        base_type
    };
    let start = parse_i128(&cell_text(row.get(5).unwrap_or(&CellValue::Null)));
    let increment = parse_i128(&cell_text(row.get(6).unwrap_or(&CellValue::Null)));
    let minimum = parse_i128(&cell_text(row.get(7).unwrap_or(&CellValue::Null)));
    let maximum = parse_i128(&cell_text(row.get(8).unwrap_or(&CellValue::Null)));
    let is_cached = truthy(&cell_text(row.get(9).unwrap_or(&CellValue::Null)));
    let cache_size = parse_i128(&cell_text(row.get(10).unwrap_or(&CellValue::Null))).unwrap_or(0);
    let cache = Some(if is_cached { cache_size } else { 0 });
    let cycle = truthy(&cell_text(row.get(11).unwrap_or(&CellValue::Null)));
    let current = parse_i128(&cell_text(row.get(12).unwrap_or(&CellValue::Null)));
    let last_used = cell_text(row.get(13).unwrap_or(&CellValue::Null));
    let is_called = if has_last_used {
        Some(!last_used.trim().is_empty())
    } else {
        None
    };
    let qualified = if schema.is_empty() {
        name
    } else {
        format!("{schema}.{name}")
    };
    let ddl = create_ddl(
        &qualified, &data_type, start, minimum, maximum, increment, cache, cycle,
    );
    SequenceInfo {
        name: qualified,
        data_type,
        start,
        minimum,
        maximum,
        increment,
        cache,
        cycle,
        last_value: current,
        is_called,
        start_edit: SequenceStartEdit::Restarts,
        ddl,
    }
}

fn qualified_sequence(name: &str) -> String {
    match name.split_once('.') {
        Some((schema, bare)) if !schema.is_empty() && !bare.is_empty() => {
            format!("{}.{}", quote_identifier(schema), quote_identifier(bare))
        }
        _ => quote_identifier(name),
    }
}

#[allow(clippy::too_many_arguments)]
fn create_ddl(
    qualified: &str,
    data_type: &str,
    start: Option<i128>,
    minimum: Option<i128>,
    maximum: Option<i128>,
    increment: Option<i128>,
    cache: Option<i128>,
    cycle: bool,
) -> String {
    let mut sql = format!("CREATE SEQUENCE {}", qualified_sequence(qualified));
    if !data_type.trim().is_empty() {
        sql.push_str(" AS ");
        sql.push_str(data_type.trim());
    }
    if let Some(start) = start {
        sql.push_str(&format!("\n    START WITH {start}"));
    }
    if let Some(increment) = increment {
        sql.push_str(&format!("\n    INCREMENT BY {increment}"));
    }
    if let Some(minimum) = minimum {
        sql.push_str(&format!("\n    MINVALUE {minimum}"));
    }
    if let Some(maximum) = maximum {
        sql.push_str(&format!("\n    MAXVALUE {maximum}"));
    }
    match cache {
        Some(cache) if cache > 0 => sql.push_str(&format!("\n    CACHE {cache}")),
        _ => sql.push_str("\n    NO CACHE"),
    }
    sql.push_str(if cycle {
        "\n    CYCLE;"
    } else {
        "\n    NO CYCLE;"
    });
    sql
}

fn cell_text(value: &CellValue) -> String {
    match value {
        CellValue::Null => String::new(),
        CellValue::Text(text) => text.trim().to_string(),
        other => other.as_display(),
    }
}

fn text_or(value: Option<&CellValue>, fallback: &str) -> String {
    let text = value.map(cell_text).unwrap_or_default();
    if text.is_empty() {
        fallback.to_string()
    } else {
        text
    }
}

fn parse_i128(text: &str) -> Option<i128> {
    text.trim().parse::<i128>().ok()
}

fn truthy(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    lower == "1" || lower == "true" || lower == "yes"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequences_require_sql_server_2012() {
        assert!(!supports_sequences(Some(10)));
        assert!(!supports_sequences(Some(9)));
        assert!(supports_sequences(Some(11)));
        assert!(supports_sequences(Some(12)));
        // Unknown version keeps the historical behavior (query the catalog).
        assert!(supports_sequences(None));
    }
}
