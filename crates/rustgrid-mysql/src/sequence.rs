//! MariaDB sequence catalog reading and updates (MySQL has no sequences).

use rustgrid_core::{CellValue, Connection, Error, Result, SequenceInfo, SequenceStartEdit};

use crate::connection::{MysqlConnection, quote_identifier};
use crate::engine::Engine;

pub(crate) async fn list_sequences(
    connection: &MysqlConnection,
    database: &str,
) -> Result<Vec<SequenceInfo>> {
    if connection.engine_kind() != Engine::MariaDb {
        return Ok(Vec::new());
    }
    let literal = database.replace('\'', "''");
    let sql = format!(
        "SELECT table_name FROM information_schema.tables \
         WHERE table_schema = '{literal}' AND table_type = 'SEQUENCE' \
         ORDER BY table_name"
    );
    let result = connection.execute_query(Some(database), &sql).await?;
    let mut names = Vec::new();
    for row in &result.rows {
        if let Some(name) = row.first().and_then(cell_string) {
            names.push(name);
        }
    }
    let mut sequences = Vec::with_capacity(names.len());
    for name in names {
        let details = sequence_details(connection, database, &name).await?;
        sequences.push(details);
    }
    Ok(sequences)
}

pub(crate) async fn sequence_details(
    connection: &MysqlConnection,
    database: &str,
    name: &str,
) -> Result<SequenceInfo> {
    if connection.engine_kind() != Engine::MariaDb {
        return Err(Error::Query(
            "MySQL has no sequences; use MariaDB 10.3+ for sequences".to_string(),
        ));
    }
    let qualified = sequence_ref(database, name);
    let sql = format!(
        "SELECT start_value, minimum_value, maximum_value, increment, cache_size, \
                cycle_option, next_not_cached_value \
         FROM {qualified}"
    );
    let result = connection.execute_query(Some(database), &sql).await?;
    let Some(row) = result.rows.first() else {
        return Err(Error::Query(format!("sequence {name} does not exist")));
    };
    let start = row.first().and_then(cell_i128);
    let minimum = row.get(1).and_then(cell_i128);
    let maximum = row.get(2).and_then(cell_i128);
    let increment = row.get(3).and_then(cell_i128);
    let cache = row.get(4).and_then(cell_i128);
    let cycle = row.get(5).is_some_and(cell_flag);
    let next_not_cached = row.get(6).and_then(cell_i128);

    // MariaDB keeps a cached block in memory and reports only where the next (uncached) block
    // starts. Before the first call it equals the start value; afterwards the last reserved value
    // is one increment behind it, the same shape PostgreSQL's `last_value` has with a cache.
    let uncalled = next_not_cached.is_some() && next_not_cached == start;
    let is_called = next_not_cached.map(|_| !uncalled);
    let last_value = if uncalled {
        start
    } else {
        match (next_not_cached, increment) {
            (Some(next), Some(increment)) => next.checked_sub(increment),
            _ => next_not_cached,
        }
    };

    let ddl = show_create_sequence(connection, database, name, &qualified)
        .await
        .unwrap_or_else(|| create_ddl(name, start, minimum, maximum, increment, cache, cycle));
    Ok(SequenceInfo {
        name: name.to_string(),
        data_type: "bigint".to_string(),
        start,
        minimum,
        maximum,
        increment,
        cache,
        cycle,
        last_value,
        is_called,
        start_edit: SequenceStartEdit::Independent,
        ddl,
    })
}

async fn show_create_sequence(
    connection: &MysqlConnection,
    database: &str,
    name: &str,
    qualified: &str,
) -> Option<String> {
    let _ = name;
    let sql = format!("SHOW CREATE SEQUENCE {qualified}");
    let result = connection.execute_query(Some(database), &sql).await.ok()?;
    let row = result.rows.first()?;
    let text = if row.len() > 1 {
        row.get(1).and_then(cell_string)
    } else {
        row.first().and_then(cell_string)
    }?;
    (!text.trim().is_empty()).then(|| text.trim().to_string())
}

pub(crate) fn sequence_update_sql(
    database: &str,
    original: &SequenceInfo,
    modified: &SequenceInfo,
    reset: bool,
) -> Vec<String> {
    let qualified = sequence_ref(database, &original.name);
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
    if let Some(start) = modified.start {
        clauses.push(format!("START WITH {start}"));
    }
    if let Some(cache) = modified.cache {
        clauses.push(format!("CACHE {cache}"));
    }
    clauses.push(if modified.cycle {
        "CYCLE".to_string()
    } else {
        "NOCYCLE".to_string()
    });
    let mut statements = vec![format!("ALTER SEQUENCE {qualified} {}", clauses.join(" "))];
    if reset {
        match modified.start {
            Some(start) => {
                statements.push(format!("ALTER SEQUENCE {qualified} RESTART WITH {start}"))
            }
            None => statements.push(format!("ALTER SEQUENCE {qualified} RESTART")),
        }
    }
    statements
}

fn sequence_ref(database: &str, name: &str) -> String {
    if name.contains('.') {
        name.split('.')
            .map(quote_identifier)
            .collect::<Vec<_>>()
            .join(".")
    } else if database.is_empty() {
        quote_identifier(name)
    } else {
        format!("{}.{}", quote_identifier(database), quote_identifier(name))
    }
}

#[allow(clippy::too_many_arguments)]
fn create_ddl(
    name: &str,
    start: Option<i128>,
    minimum: Option<i128>,
    maximum: Option<i128>,
    increment: Option<i128>,
    cache: Option<i128>,
    cycle: bool,
) -> String {
    let mut sql = format!("CREATE SEQUENCE {}", quote_identifier(name));
    if let Some(minimum) = minimum {
        sql.push_str(&format!(" MINVALUE {minimum}"));
    }
    if let Some(maximum) = maximum {
        sql.push_str(&format!(" MAXVALUE {maximum}"));
    }
    if let Some(increment) = increment {
        sql.push_str(&format!(" INCREMENT BY {increment}"));
    }
    if let Some(start) = start {
        sql.push_str(&format!(" START WITH {start}"));
    }
    if let Some(cache) = cache {
        sql.push_str(&format!(" CACHE {cache}"));
    }
    sql.push_str(if cycle { " CYCLE;" } else { " NOCYCLE;" });
    sql
}

fn cell_string(value: &CellValue) -> Option<String> {
    match value {
        CellValue::Null => None,
        CellValue::Text(text) => Some(text.clone()),
        CellValue::Bytes(bytes) => Some(String::from_utf8_lossy(bytes).to_string()),
        other => Some(other.as_display()),
    }
}

fn cell_i128(value: &CellValue) -> Option<i128> {
    match value {
        CellValue::Int(value) => Some(i128::from(*value)),
        CellValue::Uint(value) => Some(i128::from(*value)),
        CellValue::Float(value) if value.is_finite() => Some(*value as i128),
        CellValue::Text(text) => text.trim().parse::<i128>().ok(),
        _ => None,
    }
}

fn cell_flag(value: &CellValue) -> bool {
    match value {
        CellValue::Bool(value) => *value,
        CellValue::Int(value) => *value != 0,
        CellValue::Uint(value) => *value != 0,
        CellValue::Text(text) => {
            let lower = text.trim().to_ascii_lowercase();
            lower == "1" || lower == "yes" || lower == "true"
        }
        _ => false,
    }
}
