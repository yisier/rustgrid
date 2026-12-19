//! Oracle sequence catalog reading, DDL rendering and updates.

use rustgrid_core::{Error, Result, SequenceInfo, SequenceStartEdit};

use crate::connection::{
    OracleConnection, bind_refs, fetch_ddl, is_maintenance_schema, map_query_error,
};
use crate::helpers::{qualify, split_qualified};

pub(crate) async fn list_sequences(
    connection: &OracleConnection,
    _database: &str,
) -> Result<Vec<SequenceInfo>> {
    connection
        .with_conn(|raw| {
            let cursor = raw
                .query(
                    "SELECT sequence_owner, sequence_name, min_value, max_value, \
                            increment_by, cycle_flag, cache_size, last_number \
                     FROM all_sequences ORDER BY sequence_owner, sequence_name",
                    &[],
                )
                .map_err(map_query_error)?;
            let mut sequences = Vec::new();
            for row in cursor {
                let row = row.map_err(map_query_error)?;
                let owner = string_at(&row, 0).unwrap_or_default();
                let name = string_at(&row, 1).unwrap_or_default();
                if owner.is_empty() || name.is_empty() || is_maintenance_schema(&owner) {
                    continue;
                }
                let qualified = format!("{owner}.{name}");
                let minimum = int_at(&row, 2);
                let maximum = int_at(&row, 3);
                let increment = int_at(&row, 4);
                let cycle = string_at(&row, 5).is_some_and(|value| value.eq_ignore_ascii_case("Y"));
                let cache = int_at(&row, 6);
                let last_value = int_at(&row, 7);
                let start = last_value;
                let ddl = create_ddl(&qualified, start, minimum, maximum, increment, cache, cycle);
                sequences.push(SequenceInfo {
                    name: qualified,
                    data_type: data_type(),
                    start,
                    minimum,
                    maximum,
                    increment,
                    cache,
                    cycle,
                    last_value,
                    is_called: None,
                    start_edit: SequenceStartEdit::Restarts,
                    ddl,
                });
            }
            Ok(sequences)
        })
        .await
}

pub(crate) async fn sequence_details(
    connection: &OracleConnection,
    _database: &str,
    name: &str,
) -> Result<SequenceInfo> {
    let (schema, bare) = connection.resolve(name);
    connection
        .with_conn(move |raw| {
            let binds: Vec<String> = vec![schema.clone(), bare.clone()];
            let refs = bind_refs(&binds);
            let mut cursor = raw
                .query(
                    "SELECT min_value, max_value, increment_by, cycle_flag, cache_size, last_number \
                     FROM all_sequences WHERE sequence_owner = :1 AND sequence_name = :2",
                    &refs,
                )
                .map_err(map_query_error)?;
            let Some(row) = cursor.next() else {
                return Err(Error::Query(format!(
                    "sequence {schema}.{bare} does not exist"
                )));
            };
            let row = row.map_err(map_query_error)?;
            let minimum = int_at(&row, 0);
            let maximum = int_at(&row, 1);
            let increment = int_at(&row, 2);
            let cycle = string_at(&row, 3).is_some_and(|value| value.eq_ignore_ascii_case("Y"));
            let cache = int_at(&row, 4);
            let last_value = int_at(&row, 5);
            let start = last_value;
            drop(cursor);

            let qualified = format!("{schema}.{bare}");
            let ddl = fetch_ddl(raw, "SEQUENCE", &bare, &schema)
                .ok()
                .flatten()
                .filter(|statement| !statement.trim().is_empty())
                .unwrap_or_else(|| {
                    create_ddl(&qualified, start, minimum, maximum, increment, cache, cycle)
                });
            Ok(SequenceInfo {
                name: qualified,
                data_type: data_type(),
                start,
                minimum,
                maximum,
                increment,
                cache,
                cycle,
                last_value,
                is_called: None,
                start_edit: SequenceStartEdit::Restarts,
                ddl,
            })
        })
        .await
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
    match modified.cache {
        Some(cache) if cache > 0 => clauses.push(format!("CACHE {cache}")),
        _ => clauses.push("NOCACHE".to_string()),
    }
    clauses.push(if modified.cycle {
        "CYCLE".to_string()
    } else {
        "NOCYCLE".to_string()
    });
    let mut statements = vec![format!("ALTER SEQUENCE {qualified} {}", clauses.join(" "))];
    let start_changed = modified.start != original.start;
    if reset || start_changed {
        match modified.start {
            Some(start) => statements.push(format!(
                "ALTER SEQUENCE {qualified} RESTART START WITH {start}"
            )),
            None => statements.push(format!("ALTER SEQUENCE {qualified} RESTART")),
        }
    }
    statements
}

fn data_type() -> String {
    "NUMBER".to_string()
}

fn qualified_name(name: &str) -> String {
    match split_qualified(name) {
        Some((schema, bare)) => qualify(schema, bare),
        None => crate::helpers::quote_identifier(name),
    }
}

fn create_ddl(
    qualified: &str,
    start: Option<i128>,
    minimum: Option<i128>,
    maximum: Option<i128>,
    increment: Option<i128>,
    cache: Option<i128>,
    cycle: bool,
) -> String {
    let mut sql = format!("CREATE SEQUENCE {}", qualified_name(qualified));
    if let Some(minimum) = minimum {
        sql.push_str(&format!("\n    MINVALUE {minimum}"));
    }
    if let Some(maximum) = maximum {
        sql.push_str(&format!("\n    MAXVALUE {maximum}"));
    }
    if let Some(increment) = increment {
        sql.push_str(&format!("\n    INCREMENT BY {increment}"));
    }
    if let Some(start) = start {
        sql.push_str(&format!("\n    START WITH {start}"));
    }
    match cache {
        Some(cache) if cache > 0 => sql.push_str(&format!("\n    CACHE {cache}")),
        _ => sql.push_str("\n    NOCACHE"),
    }
    sql.push_str(if cycle {
        "\n    CYCLE;"
    } else {
        "\n    NOCYCLE;"
    });
    sql
}

fn string_at(row: &oracledb::Row, index: usize) -> Option<String> {
    row.get::<Option<String>>(index).ok().flatten()
}

fn int_at(row: &oracledb::Row, index: usize) -> Option<i128> {
    if let Ok(Some(value)) = row.get::<Option<oracledb::OracleNumber>>(index)
        && let Ok(parsed) = value.to_string().trim().parse::<i128>()
    {
        return Some(parsed);
    }
    if let Ok(Some(value)) = row.get::<Option<String>>(index)
        && let Ok(parsed) = value.trim().parse::<i128>()
    {
        return Some(parsed);
    }
    None
}
