//! PostgreSQL sequence catalog reading, DDL rendering and updates.

use rustgrid_core::{Error, Result, SequenceInfo, SequenceStartEdit};
use sqlx::{AssertSqlSafe, Row};

use crate::connection::{PostgresConnection, map_query_error};
use crate::helpers::{qualify, quote_identifier, split_qualified};

/// The `SQL` fragment that hides PostgreSQL's own schemas.
const SYSTEM_SCHEMA_FILTER: &str =
    "n.nspname NOT LIKE 'pg\\_%' AND n.nspname <> 'information_schema'";

pub(crate) async fn list_sequences(
    connection: &PostgresConnection,
    database: &str,
) -> Result<Vec<SequenceInfo>> {
    let pool = connection.pool_for(database).await?;
    let mut sequences = Vec::new();
    if connection.catalog_features().sequences {
        let sql = format!(
            "SELECT n.nspname, c.relname, format_type(s.seqtypid, NULL), \
                    s.seqstart::bigint, s.seqmin::bigint, s.seqmax::bigint, \
                    s.seqincrement::bigint, s.seqcache::bigint, s.seqcycle, \
                    p.last_value::bigint \
             FROM pg_class c \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             JOIN pg_sequence s ON s.seqrelid = c.oid \
             LEFT JOIN pg_sequences p \
               ON p.schemaname = n.nspname AND p.sequencename = c.relname \
             WHERE c.relkind = 'S' AND {SYSTEM_SCHEMA_FILTER} \
             ORDER BY n.nspname, c.relname"
        );
        let rows = sqlx::query(AssertSqlSafe(sql))
            .fetch_all(&pool)
            .await
            .map_err(map_query_error)?;
        for row in &rows {
            let schema: String = row.try_get(0).map_err(map_query_error)?;
            let name: String = row.try_get(1).map_err(map_query_error)?;
            let data_type: String = row
                .try_get::<Option<String>, _>(2)
                .ok()
                .flatten()
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "bigint".to_string());
            let start = int_value(row, 3);
            let minimum = int_value(row, 4);
            let maximum = int_value(row, 5);
            let increment = int_value(row, 6);
            let cache = int_value(row, 7);
            let cycle: bool = row.try_get(8).unwrap_or(false);
            let last_value = int_value(row, 9);
            let qualified = format!("{schema}.{name}");
            let ddl = create_ddl(
                &qualified, &data_type, start, minimum, maximum, increment, cache, cycle, true,
            );
            sequences.push(SequenceInfo {
                name: qualified,
                data_type,
                start,
                minimum,
                maximum,
                increment,
                cache,
                cycle,
                last_value,
                is_called: None,
                start_edit: SequenceStartEdit::Independent,
                ddl,
            });
        }
        return Ok(sequences);
    }

    // PostgreSQL 9.x has no `pg_sequence` / `pg_sequences` catalog: each sequence relation holds
    // its parameters and state in one row.
    let sql = format!(
        "SELECT n.nspname, c.relname \
         FROM pg_class c \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE c.relkind = 'S' AND {SYSTEM_SCHEMA_FILTER} \
         ORDER BY n.nspname, c.relname"
    );
    let rows = sqlx::query(AssertSqlSafe(sql))
        .fetch_all(&pool)
        .await
        .map_err(map_query_error)?;
    for row in &rows {
        let schema: String = row.try_get(0).map_err(map_query_error)?;
        let name: String = row.try_get(1).map_err(map_query_error)?;
        let qualified = format!("{schema}.{name}");
        let mut info = legacy_details(&pool, &schema, &qualified).await?;
        info.name = qualified;
        sequences.push(info);
    }
    Ok(sequences)
}

pub(crate) async fn sequence_details(
    connection: &PostgresConnection,
    database: &str,
    name: &str,
) -> Result<SequenceInfo> {
    let (schema, bare) = connection.resolve_object(database, name).await?;
    let pool = connection.pool_for(database).await?;
    let qualified = format!("{schema}.{bare}");
    if !connection.catalog_features().sequences {
        return legacy_details(&pool, &schema, &qualified).await;
    }

    let row = sqlx::query(
        "SELECT format_type(s.seqtypid, NULL), \
                s.seqstart::bigint, s.seqmin::bigint, s.seqmax::bigint, \
                s.seqincrement::bigint, s.seqcache::bigint, s.seqcycle, \
                p.last_value::bigint \
         FROM pg_class c \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         JOIN pg_sequence s ON s.seqrelid = c.oid \
         LEFT JOIN pg_sequences p \
           ON p.schemaname = n.nspname AND p.sequencename = c.relname \
         WHERE c.relkind = 'S' AND n.nspname = $1 AND c.relname = $2",
    )
    .bind(&schema)
    .bind(&bare)
    .fetch_optional(&pool)
    .await
    .map_err(map_query_error)?
    .ok_or_else(|| Error::Query(format!("sequence {qualified} does not exist")))?;

    let data_type: String = row
        .try_get::<Option<String>, _>(0)
        .ok()
        .flatten()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "bigint".to_string());
    let start = int_value(&row, 1);
    let minimum = int_value(&row, 2);
    let maximum = int_value(&row, 3);
    let increment = int_value(&row, 4);
    let cache = int_value(&row, 5);
    let cycle: bool = row.try_get(6).unwrap_or(false);
    let catalog_last = int_value(&row, 7);

    // Reading the sequence relation itself gives the exact `last_value` / `is_called` state
    // without advancing the sequence. A role without SELECT on the sequence still sees its
    // parameters; the stored state then falls back to `pg_sequences.last_value`.
    let state_sql = format!(
        "SELECT last_value::bigint, is_called FROM {}",
        qualify(&schema, &bare)
    );
    let state = sqlx::query(AssertSqlSafe(state_sql))
        .fetch_optional(&pool)
        .await
        .ok()
        .flatten();
    let (last_value, is_called) = match state {
        Some(row) => (
            int_value(&row, 0).or(catalog_last),
            row.try_get::<bool, _>(1).ok(),
        ),
        None => (catalog_last, None),
    };

    let ddl = create_ddl(
        &qualified, &data_type, start, minimum, maximum, increment, cache, cycle, true,
    );
    Ok(SequenceInfo {
        name: qualified,
        data_type,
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

/// Read one sequence from its own relation row on PostgreSQL before 10.
async fn legacy_details(
    pool: &sqlx::PgPool,
    schema: &str,
    qualified: &str,
) -> Result<SequenceInfo> {
    let bare = qualified
        .split_once('.')
        .map(|(_, bare)| bare)
        .unwrap_or(qualified);
    let sql = format!(
        "SELECT start_value::bigint, increment_by::bigint, max_value::bigint, \
                min_value::bigint, cache_value::bigint, is_cycled, last_value::bigint, is_called \
         FROM {}",
        qualify(schema, bare)
    );
    let row = sqlx::query(AssertSqlSafe(sql))
        .fetch_one(pool)
        .await
        .map_err(map_query_error)?;
    let start = int_value(&row, 0);
    let increment = int_value(&row, 1);
    let maximum = int_value(&row, 2);
    let minimum = int_value(&row, 3);
    let cache = int_value(&row, 4);
    let cycle: bool = row.try_get(5).unwrap_or(false);
    let last_value = int_value(&row, 6);
    let is_called: Option<bool> = row.try_get(7).ok();
    let data_type = "bigint".to_string();
    let ddl = create_ddl(
        qualified, &data_type, start, minimum, maximum, increment, cache, cycle, false,
    );
    Ok(SequenceInfo {
        name: qualified.to_string(),
        data_type,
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

/// The quoted qualified name of a sequence, taking a schema from the stored name when present.
fn split_name(name: &str) -> (Option<&str>, &str) {
    match split_qualified(name) {
        Some((schema, bare)) => (Some(schema), bare),
        None => (None, name),
    }
}

fn qualified_sequence(name: &str) -> String {
    match split_name(name) {
        (Some(schema), bare) => qualify(schema, bare),
        (None, bare) => quote_identifier(bare),
    }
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
    if let Some(start) = modified.start {
        clauses.push(format!("START WITH {start}"));
    }
    if let Some(cache) = modified.cache {
        clauses.push(format!("CACHE {cache}"));
    }
    clauses.push(if modified.cycle {
        "CYCLE".to_string()
    } else {
        "NO CYCLE".to_string()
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
    include_type: bool,
) -> String {
    let mut sql = format!("CREATE SEQUENCE {}", qualified_sequence(qualified));
    if include_type && !data_type.trim().is_empty() {
        sql.push_str(" AS ");
        sql.push_str(data_type.trim());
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
    if let Some(start) = start {
        sql.push_str(&format!("\n    START WITH {start}"));
    }
    if let Some(cache) = cache {
        sql.push_str(&format!("\n    CACHE {cache}"));
    }
    sql.push_str(if cycle {
        "\n    CYCLE;"
    } else {
        "\n    NO CYCLE;"
    });
    sql
}

fn int_value(row: &sqlx::postgres::PgRow, index: usize) -> Option<i128> {
    row.try_get::<Option<i64>, _>(index)
        .ok()
        .flatten()
        .map(i128::from)
}
