//! Dameng (DM8) sequence catalog reading and updates over ODBC.

use rustgrid_core::{CellValue, Error, Result, SequenceInfo, SequenceStartEdit};

use crate::connection::OdbcConnection;

pub(crate) async fn list_sequences(
    connection: &OdbcConnection,
    database: &str,
) -> Result<Vec<SequenceInfo>> {
    if !connection.is_dameng() {
        return Ok(Vec::new());
    }
    let sql = if database.is_empty() {
        "SELECT sequence_owner, sequence_name FROM all_sequences \
         ORDER BY sequence_owner, sequence_name"
            .to_string()
    } else {
        format!(
            "SELECT sequence_owner, sequence_name FROM all_sequences \
             WHERE sequence_owner = '{}' ORDER BY sequence_name",
            sql_literal(database)
        )
    };
    let (_, rows, _) = connection.run(&sql)?;
    let mut names = Vec::new();
    for row in &rows {
        let owner = row.first().map(cell_text).unwrap_or_default();
        let name = row.get(1).map(cell_text).unwrap_or_default();
        if !owner.is_empty() && !name.is_empty() {
            names.push((owner, name));
        }
    }
    let mut sequences = Vec::with_capacity(names.len());
    for (owner, name) in names {
        sequences.push(sequence_details(connection, &owner, &name).await?);
    }
    Ok(sequences)
}

pub(crate) async fn sequence_details(
    connection: &OdbcConnection,
    database: &str,
    name: &str,
) -> Result<SequenceInfo> {
    if !connection.is_dameng() {
        return Err(Error::Query(
            "only the Dameng ODBC engine supports sequences".to_string(),
        ));
    }
    let (owner, bare) = split_owner(database, name);
    let filter = if owner.is_empty() {
        format!("sequence_name = '{}'", sql_literal(&bare))
    } else {
        format!(
            "sequence_owner = '{}' AND sequence_name = '{}'",
            sql_literal(&owner),
            sql_literal(&bare)
        )
    };
    let sql = format!(
        "SELECT sequence_owner, sequence_name, min_value, max_value, increment_by, \
                cycle_flag, cache_size, last_number \
         FROM all_sequences WHERE {filter}"
    );
    let (_, rows, _) = connection.run(&sql)?;
    let Some(row) = rows.first() else {
        return Err(Error::Query(format!("sequence {name} does not exist")));
    };
    let owner = row.first().map(cell_text).unwrap_or(owner);
    let bare = row.get(1).map(cell_text).unwrap_or(bare);
    let minimum = row.get(2).and_then(cell_i128);
    let maximum = row.get(3).and_then(cell_i128);
    let increment = row.get(4).and_then(cell_i128);
    let cycle = row
        .get(5)
        .map(cell_text)
        .is_some_and(|value| value.eq_ignore_ascii_case("Y"));
    let cache = row.get(6).and_then(cell_i128);
    let last_value = row.get(7).and_then(cell_i128);
    let qualified = format!("{owner}.{bare}");

    let ddl = fetch_ddl(connection, &owner, &bare);
    let start = ddl.as_deref().and_then(parse_start_with).or(last_value);
    let ddl = ddl.unwrap_or_else(|| {
        create_ddl(
            &owner, &bare, start, minimum, maximum, increment, cache, cycle,
        )
    });
    Ok(SequenceInfo {
        name: qualified,
        data_type: "NUMBER".to_string(),
        start,
        minimum,
        maximum,
        increment,
        cache,
        cycle,
        last_value,
        is_called: None,
        start_edit: SequenceStartEdit::Unsupported,
        ddl,
    })
}

pub(crate) fn sequence_update_sql(
    _database: &str,
    original: &SequenceInfo,
    modified: &SequenceInfo,
    reset: bool,
) -> Vec<String> {
    let qualified = qualified_name(&original.name);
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
        "NOCYCLE".to_string()
    });
    match modified.cache {
        Some(cache) if cache > 0 => clauses.push(format!("CACHE {cache}")),
        _ => clauses.push("NOCACHE".to_string()),
    }
    let mut statements = vec![format!("ALTER SEQUENCE {qualified} {}", clauses.join(" "))];
    if reset && let Some(start) = modified.start.or(original.start) {
        statements.push(format!("ALTER SEQUENCE {qualified} CURRENT VALUE {start}"));
    }
    statements
}

fn fetch_ddl(connection: &OdbcConnection, owner: &str, name: &str) -> Option<String> {
    let sql = format!(
        "SELECT DBMS_METADATA.GET_DDL('SEQUENCE', '{}', '{}') FROM DUAL",
        sql_literal(name),
        sql_literal(owner)
    );
    let (_, rows, _) = connection.run(&sql).ok()?;
    let text = rows
        .first()
        .and_then(|row| row.first())
        .map(cell_text)
        .filter(|text| !text.trim().is_empty())?;
    Some(text.trim().to_string())
}

fn parse_start_with(ddl: &str) -> Option<i128> {
    let tokens: Vec<String> = ddl
        .split_whitespace()
        .map(|token| {
            token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '+')
        })
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .collect();
    let mut index = 0;
    while index + 2 < tokens.len() {
        if tokens[index].eq_ignore_ascii_case("START")
            && tokens[index + 1].eq_ignore_ascii_case("WITH")
        {
            return tokens[index + 2].parse::<i128>().ok();
        }
        index += 1;
    }
    None
}

fn split_owner(database: &str, name: &str) -> (String, String) {
    if let Some((owner, bare)) = name.split_once('.')
        && !owner.is_empty()
        && !bare.is_empty()
    {
        return (owner.to_string(), bare.to_string());
    }
    if !database.is_empty() {
        return (database.to_string(), name.to_string());
    }
    (String::new(), name.to_string())
}

fn qualified_name(name: &str) -> String {
    match name.split_once('.') {
        Some((owner, bare)) if !owner.is_empty() && !bare.is_empty() => {
            format!("{}.{}", quote(owner), quote(bare))
        }
        _ => quote(name),
    }
}

fn quote(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

fn sql_literal(value: &str) -> String {
    value.replace('\'', "''")
}

#[allow(clippy::too_many_arguments)]
fn create_ddl(
    owner: &str,
    name: &str,
    start: Option<i128>,
    minimum: Option<i128>,
    maximum: Option<i128>,
    increment: Option<i128>,
    cache: Option<i128>,
    cycle: bool,
) -> String {
    let mut sql = format!("CREATE SEQUENCE {}.{}", quote(owner), quote(name));
    if let Some(increment) = increment {
        sql.push_str(&format!("\n    INCREMENT BY {increment}"));
    }
    if let Some(start) = start {
        sql.push_str(&format!("\n    START WITH {start}"));
    }
    if let Some(minimum) = minimum {
        sql.push_str(&format!("\n    MINVALUE {minimum}"));
    }
    if let Some(maximum) = maximum {
        sql.push_str(&format!("\n    MAXVALUE {maximum}"));
    }
    sql.push_str(if cycle {
        "\n    CYCLE"
    } else {
        "\n    NOCYCLE"
    });
    match cache {
        Some(cache) if cache > 0 => sql.push_str(&format!("\n    CACHE {cache}")),
        _ => sql.push_str("\n    NOCACHE"),
    }
    sql.push(';');
    sql
}

fn cell_text(value: &CellValue) -> String {
    match value {
        CellValue::Null => String::new(),
        CellValue::Text(text) => text.trim().to_string(),
        other => other.as_display(),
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
