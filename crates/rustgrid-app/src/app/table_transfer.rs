//! The shared table-copy engine behind cross-database paste and the Sync workbench's full-copy
//! path.
//!
//! Both callers create the target table from a source definition (mapping its types when the two
//! engines differ) and stream the source's rows into it page by page. Keeping one implementation
//! means type mapping, generated-column skipping, NULL handling and paging stay identical no
//! matter which surface started the copy.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rustgrid_core::{
    CellValue, ColumnInfo, Connection, DriverDialect, ObjectKind, PageRequest, RowInsert,
    SortColumn, TableSchema, map_schema, map_table_name,
};

use super::Runtime;

/// Rows fetched per page while copying a table's data.
pub(super) const TRANSFER_PAGE_SIZE: u64 = 500;

/// What a table paste copies from the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CopyContent {
    StructureAndData,
    StructureOnly,
}

impl CopyContent {
    pub(super) fn includes_data(self) -> bool {
        matches!(self, CopyContent::StructureAndData)
    }
}

/// How a paste handles a table that already exists in the target scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExistingConflict {
    /// Create the copy under the next free `<name>-copy[N]` name.
    Rename,
    /// Leave the existing target table untouched.
    Skip,
    /// Replace the existing target table (same engine) or clear and refill its rows (cross
    /// engine, whose structure is left unchanged).
    Overwrite,
}

/// Why [`copy_table_rows`] stopped before copying the whole table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RowCopyError {
    Cancelled,
    Failed(String),
}

/// Everything one cross-database paste needs to run to completion.
pub(super) struct PasteJobSpec {
    pub source: Arc<dyn Connection>,
    pub source_database: String,
    pub source_names: Vec<String>,
    pub source_dialect: DriverDialect,
    pub target: Arc<dyn Connection>,
    pub target_database: String,
    /// The selected target schema for schema-aware engines; empty for schema-less engines.
    pub target_schema: String,
    pub target_has_schemas: bool,
    pub target_dialect: DriverDialect,
    pub content: CopyContent,
    pub conflict: ExistingConflict,
    pub cancel: Arc<AtomicBool>,
}

/// A progress snapshot handed to the paste job's callback.
#[derive(Debug, Clone)]
pub(super) struct PasteProgress {
    /// Tables finished (or already failed while loading their definitions).
    pub done: usize,
    pub total: usize,
    /// The source table currently being copied; empty while the job prepares.
    pub table: String,
}

/// What one paste job changed, or why it could not.
#[derive(Debug, Default)]
pub(super) struct PasteReport {
    pub copied: Vec<String>,
    pub rows: usize,
    /// Source tables left untouched because the target already had them and the policy was Skip.
    pub skipped: Vec<String>,
    /// `(source table, error)` pairs; one failure never stops the remaining tables.
    pub failed: Vec<(String, String)>,
    pub cancelled: bool,
    /// A failure that stopped the job before any table could be touched.
    pub fatal: Option<String>,
}

/// The schema part of a possibly qualified `schema.table` name.
pub(super) fn schema_of(name: &str) -> Option<&str> {
    name.rsplit_once('.').map(|(schema, _)| schema)
}

/// The bare table name of a possibly qualified `schema.table` name.
pub(super) fn bare_name(name: &str) -> &str {
    name.rsplit_once('.')
        .map(|(_, table)| table)
        .unwrap_or(name)
}

/// Whether `name` belongs to `schema`. An empty schema (a schema-less engine) matches everything.
pub(super) fn in_schema(name: &str, schema: &str) -> bool {
    schema.is_empty() || schema_of(name).is_some_and(|part| part.eq_ignore_ascii_case(schema))
}

/// The target's name for one source table, plus whether it already exists in the selected target
/// schema. A schema-aware target always receives the selected target schema (so PostgreSQL's
/// `public.users` becomes SQL Server's `dbo.users` rather than a literal `public` schema), while a
/// schema-less target receives the bare name.
pub(super) fn target_table_name(
    source: &str,
    target_names: &[String],
    target_dialect: DriverDialect,
    target_schema: &str,
    target_has_schemas: bool,
) -> (String, bool) {
    let bare = bare_name(source);
    let existing = target_names
        .iter()
        .find(|candidate| candidate.eq_ignore_ascii_case(source))
        .or_else(|| {
            target_names
                .iter()
                .find(|candidate| bare_name(candidate).eq_ignore_ascii_case(bare))
        });
    match existing {
        Some(found) => {
            let name = if target_has_schemas && !target_schema.is_empty() {
                format!("{target_schema}.{}", bare_name(found))
            } else {
                found.clone()
            };
            (name, true)
        }
        None => {
            let name = if target_has_schemas && !target_schema.is_empty() {
                format!("{target_schema}.{bare}")
            } else {
                map_table_name(source, target_dialect)
            };
            (name, false)
        }
    }
}

/// The target name for a schema-less copy or a schema-aware one without a chosen schema.
fn new_target_name(source: &str, target_has_schemas: bool, target_schema: &str) -> String {
    if target_has_schemas {
        if target_schema.is_empty() {
            source.to_string()
        } else {
            format!("{target_schema}.{}", bare_name(source))
        }
    } else {
        bare_name(source).to_string()
    }
}

/// The next free target name for a copied table: `<name>-copy`, then `<name>-copy1`, ... skipping
/// every bare name in `taken` (compared case-insensitively) and keeping the target schema prefix
/// for schema-aware targets.
pub(super) fn next_copy_name(
    source: &str,
    target_has_schemas: bool,
    target_schema: &str,
    taken: &HashSet<String>,
) -> String {
    let bare = bare_name(source);
    let qualify = |candidate: &str| {
        if target_has_schemas && !target_schema.is_empty() {
            format!("{target_schema}.{candidate}")
        } else {
            candidate.to_string()
        }
    };
    let first = format!("{bare}-copy");
    if !taken.contains(&first.to_lowercase()) {
        return qualify(&first);
    }
    let mut number = 1u64;
    loop {
        let candidate = format!("{bare}-copy{number}");
        if !taken.contains(&candidate.to_lowercase()) {
            return qualify(&candidate);
        }
        number += 1;
    }
}

/// Order table indices so a foreign key's referenced table comes before the table that references
/// it. Cycles and tables left behind keep their original relative order.
pub(super) fn order_by_foreign_keys(
    names: &[String],
    schemas: &[Option<TableSchema>],
) -> Vec<usize> {
    let count = names.len();
    if count < 2 {
        return (0..count).collect();
    }
    let mut by_name: HashMap<String, usize> = HashMap::new();
    for (index, name) in names.iter().enumerate() {
        by_name.entry(name.to_lowercase()).or_insert(index);
        if let Some((_, bare)) = name.rsplit_once('.') {
            by_name.entry(bare.to_lowercase()).or_insert(index);
        }
    }
    let mut dependencies: Vec<HashSet<usize>> = vec![HashSet::new(); count];
    for (index, schema) in schemas.iter().enumerate() {
        let Some(schema) = schema.as_ref() else {
            continue;
        };
        for foreign_key in &schema.foreign_keys {
            let referenced = foreign_key.referenced_table.to_lowercase();
            if let Some(&parent) = by_name.get(&referenced)
                && parent != index
            {
                dependencies[index].insert(parent);
            }
        }
    }
    let mut placed = vec![false; count];
    let mut ordered = Vec::with_capacity(count);
    loop {
        let mut progressed = false;
        for index in 0..count {
            if placed[index] || !dependencies[index].iter().all(|parent| placed[*parent]) {
                continue;
            }
            placed[index] = true;
            ordered.push(index);
            progressed = true;
        }
        if !progressed {
            break;
        }
    }
    for (index, placed) in placed.iter().enumerate() {
        if !placed {
            ordered.push(index);
        }
    }
    ordered
}

/// Whether an Oracle source column type is a LOB that sync/transfer must not write.
pub(super) fn is_oracle_lob(data_type: &str) -> bool {
    let base = data_type
        .split('(')
        .next()
        .unwrap_or(data_type)
        .trim()
        .to_ascii_uppercase();
    matches!(
        base.as_str(),
        "BLOB" | "CLOB" | "NCLOB" | "LONG" | "LONG RAW"
    )
}

/// The source columns a row copy must leave out: generated columns, Oracle `ALWAYS` identity
/// columns and Oracle LOBs.
pub(super) fn skip_write_columns(
    schema: &TableSchema,
    source_dialect: DriverDialect,
) -> Vec<String> {
    let oracle = matches!(source_dialect, DriverDialect::Oracle);
    schema
        .columns
        .iter()
        .filter(|column| {
            !column.generated.trim().is_empty()
                || (oracle && column.identity.eq_ignore_ascii_case("ALWAYS"))
                || (oracle && is_oracle_lob(&column.data_type))
        })
        .map(|column| column.name.clone())
        .collect()
}

/// Read one table's definition through the Tokio runtime.
async fn load_table_schema(
    runtime: &Arc<Runtime>,
    connection: Arc<dyn Connection>,
    database: String,
    table: String,
) -> Result<TableSchema, String> {
    match runtime
        .spawn(async move { connection.table_schema(&database, &table).await })
        .await
    {
        Ok(Ok(schema)) => Ok(schema),
        Ok(Err(error)) => Err(error.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

/// List a database's tables through the Tokio runtime.
async fn list_tables(
    runtime: &Arc<Runtime>,
    connection: Arc<dyn Connection>,
    database: String,
) -> Result<Vec<rustgrid_core::TableInfo>, String> {
    match runtime
        .spawn(async move { connection.list_tables(&database).await })
        .await
    {
        Ok(Ok(tables)) => Ok(tables),
        Ok(Err(error)) => Err(error.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

/// Read a table's columns through the Tokio runtime.
async fn load_columns(
    runtime: &Arc<Runtime>,
    connection: Arc<dyn Connection>,
    database: String,
    table: String,
) -> Result<Vec<ColumnInfo>, String> {
    match runtime
        .spawn(async move { connection.columns(&database, &table).await })
        .await
    {
        Ok(Ok(columns)) => Ok(columns),
        Ok(Err(error)) => Err(error.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

/// A constraint/index name scoped to its target table, so a copied table cannot collide with the
/// source's (or another copied table's) index/constraint/trigger names in a schema where those
/// names are shared (PostgreSQL, SQL Server, Oracle, SQLite and MySQL foreign keys/triggers).
fn scoped_object_name(target_table: &str, original: &str) -> String {
    let candidate = format!("{}_{}", bare_name(target_table), original);
    // PostgreSQL identifiers are limited to 63 bytes; keep the scoped name comfortably below it.
    if candidate.len() <= 60 {
        return candidate;
    }
    let mut hash = 2166136261u32;
    for byte in candidate.as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(16_777_619);
    }
    let mut shortened = String::new();
    for ch in candidate.chars() {
        if shortened.len() + ch.len_utf8() > 51 {
            break;
        }
        shortened.push(ch);
    }
    format!("{shortened}_{hash:08x}")
}

/// Prefix every named index, constraint and trigger of `schema` with the target table's bare name.
fn scope_object_names(schema: &mut TableSchema, target_table: &str) {
    for index in &mut schema.indexes {
        if !index.name.trim().is_empty() {
            index.name = scoped_object_name(target_table, &index.name);
        }
    }
    for key in &mut schema.unique_keys {
        if !key.name.trim().is_empty() {
            key.name = scoped_object_name(target_table, &key.name);
        }
    }
    for check in &mut schema.checks {
        if !check.name.trim().is_empty() {
            check.name = scoped_object_name(target_table, &check.name);
        }
    }
    for key in &mut schema.foreign_keys {
        if !key.name.trim().is_empty() {
            key.name = scoped_object_name(target_table, &key.name);
        }
    }
    for trigger in &mut schema.triggers {
        if !trigger.name.trim().is_empty() {
            trigger.name = scoped_object_name(target_table, &trigger.name);
        }
    }
}

/// Create `target_table` from `source_schema`, translating the definition into the target dialect
/// when the two engines differ. With `drop_existing` the existing target table is dropped first
/// (same-engine overwrite). With `scope_names` the copied indexes/constraints/triggers get names
/// prefixed with the target table, so a rename or cross-engine copy cannot collide with names
/// already used in the target schema. Runs on the Tokio runtime.
#[allow(clippy::too_many_arguments)]
pub(super) async fn create_table_from_source(
    runtime: &Arc<Runtime>,
    source_schema: &TableSchema,
    target: &Arc<dyn Connection>,
    target_database: &str,
    target_table: &str,
    source_dialect: DriverDialect,
    target_dialect: DriverDialect,
    same_engine: bool,
    drop_existing: bool,
    scope_names: bool,
) -> Result<(), String> {
    let mut mapped_schema = if same_engine {
        source_schema.clone()
    } else {
        map_schema(source_schema, source_dialect, target_dialect)
    };
    if scope_names {
        scope_object_names(&mut mapped_schema, target_table);
    }
    if drop_existing {
        let target_connection = target.clone();
        let database = target_database.to_string();
        let table = target_table.to_string();
        match runtime
            .spawn(async move { target_connection.drop_table(&database, &table).await })
            .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return Err(error.to_string()),
            Err(error) => return Err(error.to_string()),
        }
    }
    let target_connection = target.clone();
    let database = target_database.to_string();
    let table = target_table.to_string();
    match runtime
        .spawn(async move {
            target_connection
                .save_table_schema(&database, &table, None, &mapped_schema)
                .await
        })
        .await
    {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(error.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

/// Strip a trailing timezone offset (`+00`, `+05:30`, `Z`, or a space-separated `+00:00`) from a
/// timestamp or time text, returning `None` when the text has no such suffix. PostgreSQL prints
/// `timestamptz` values this way (`2024-05-06 07:08:09+00`), which MySQL and SQL Server reject in
/// temporal columns.
fn strip_timezone_offset(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if let Some(rest) = trimmed
        .strip_suffix('Z')
        .or_else(|| trimmed.strip_suffix('z'))
    {
        return rest
            .ends_with(|ch: char| ch.is_ascii_digit())
            .then(|| rest.trim_end().to_string());
    }
    let bytes = trimmed.as_bytes();
    let mut index = bytes.len();
    // Walk back over the offset's digits and optional colon (`+00`, `+00:00`).
    while index > 0 {
        let byte = bytes[index - 1];
        if byte.is_ascii_digit() || byte == b':' {
            index -= 1;
        } else {
            break;
        }
    }
    if index == bytes.len() || index == 0 {
        return None;
    }
    let sign = bytes[index - 1];
    if sign != b'+' && sign != b'-' {
        return None;
    }
    // The sign must follow a digit (the seconds/fraction of the time part), not the date's dashes,
    // and the text before it must contain a time part — otherwise `2024-05-06` would read `-06`
    // as a timezone offset.
    let before_sign = index - 1;
    if before_sign == 0 || !bytes[before_sign - 1].is_ascii_digit() {
        return None;
    }
    if !trimmed[..before_sign].contains(':') {
        return None;
    }
    Some(trimmed[..before_sign].trim_end().to_string())
}

/// Whether a target column type is a temporal type that rejects a timezone suffix on some engines.
fn is_temporal_type(data_type: &str) -> bool {
    let lower = data_type.to_ascii_lowercase();
    if lower.contains("interval") {
        return false;
    }
    lower.contains("date") || lower.contains("time")
}

/// Copy every row of `source_table` into `target_table`, page by page.
///
/// With `empty_existing` the target table is emptied first (a table that was not just created is
/// overwritten). Columns missing from the target, generated target columns and the source's
/// `skip_write` columns are left out; NULLs are written as NULL rather than omitted. Booleans and
/// timestamps are converted into the target engine's accepted text form. Runs on the Tokio runtime.
#[allow(clippy::too_many_arguments)]
pub(super) async fn copy_table_rows(
    runtime: &Arc<Runtime>,
    source: Arc<dyn Connection>,
    source_database: String,
    source_table: String,
    target: Arc<dyn Connection>,
    target_database: String,
    target_table: String,
    target_dialect: DriverDialect,
    empty_existing: bool,
    skip_write: Vec<String>,
    cancel: Arc<AtomicBool>,
) -> Result<usize, RowCopyError> {
    if empty_existing {
        let target_connection = target.clone();
        let database = target_database.clone();
        let table = target_table.clone();
        match runtime
            .spawn(async move { target_connection.empty_table(&database, &table).await })
            .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return Err(RowCopyError::Failed(error.to_string())),
            Err(error) => return Err(RowCopyError::Failed(error.to_string())),
        }
    }
    let target_columns = load_columns(
        runtime,
        target.clone(),
        target_database.clone(),
        target_table.clone(),
    )
    .await
    .unwrap_or_default();
    let source_columns = load_columns(
        runtime,
        source.clone(),
        source_database.clone(),
        source_table.clone(),
    )
    .await
    .unwrap_or_default();
    let keys: Vec<String> = source_columns
        .iter()
        .filter(|column| column.primary_key)
        .map(|column| column.name.clone())
        .collect();
    let order_by: Vec<SortColumn> = keys
        .iter()
        .map(|column| SortColumn {
            column: column.clone(),
            descending: false,
        })
        .collect();
    // Writable target columns by lower-cased name, keeping the target's own spelling so quoted
    // identifiers match exactly, plus whether the column has a boolean type that takes the words
    // true/false (PostgreSQL `boolean`, ClickHouse `Bool`) and whether it is temporal. Generated
    // columns can never be written.
    let writable: HashMap<String, (String, bool, bool)> = target_columns
        .iter()
        .filter(|column| !column.generated)
        .map(|column| {
            let type_name = column
                .data_type
                .split('(')
                .next()
                .unwrap_or(&column.data_type)
                .trim()
                .to_ascii_lowercase();
            let boolean_words = matches!(type_name.as_str(), "boolean" | "bool");
            let temporal = is_temporal_type(&column.data_type);
            (
                column.name.to_lowercase(),
                (column.name.clone(), boolean_words, temporal),
            )
        })
        .collect();
    // PostgreSQL accepts offset-bearing timestamps; the other engines' temporal columns need the
    // offset stripped, while SQLite stores the declared value as text and keeps it unchanged.
    let strip_offsets = !matches!(
        target_dialect,
        DriverDialect::Postgres | DriverDialect::Sqlite
    );
    let skipped: HashSet<String> = skip_write
        .iter()
        .map(|column| column.to_lowercase())
        .collect();
    let mut page = 0u64;
    let mut copied = 0usize;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(RowCopyError::Cancelled);
        }
        let request = PageRequest::new(page, TRANSFER_PAGE_SIZE).with_order_by(order_by.clone());
        let source_connection = source.clone();
        let database = source_database.clone();
        let table = source_table.clone();
        let fetched = match runtime
            .spawn(async move {
                source_connection
                    .fetch_page(&database, &table, request)
                    .await
            })
            .await
        {
            Ok(Ok(page)) => page,
            Ok(Err(error)) => return Err(RowCopyError::Failed(error.to_string())),
            Err(error) => return Err(RowCopyError::Failed(error.to_string())),
        };
        let count = fetched.rows.len();
        if count == 0 {
            break;
        }
        let rows: Vec<RowInsert> = fetched
            .rows
            .iter()
            .map(|row| RowInsert {
                values: fetched
                    .columns
                    .iter()
                    .enumerate()
                    .filter_map(|(index, column)| {
                        let key = column.name.to_lowercase();
                        if skipped.contains(&key) {
                            return None;
                        }
                        let (target_name, boolean_words, temporal) = writable.get(&key)?;
                        let value = row.get(index)?;
                        let mut edit_value = match value {
                            CellValue::Bool(flag) if !*boolean_words => {
                                Some(if *flag { "1" } else { "0" }.to_string())
                            }
                            other => other.as_edit_value(),
                        };
                        if strip_offsets
                            && *temporal
                            && let Some(text) = edit_value.as_deref()
                            && let Some(stripped) = strip_timezone_offset(text)
                        {
                            edit_value = Some(stripped);
                        }
                        Some((target_name.clone(), edit_value))
                    })
                    .collect(),
            })
            .collect();
        // A table whose columns share no name with the target cannot be written row by row;
        // report that instead of sending an empty `VALUES ()`.
        if rows.iter().all(|row| row.values.is_empty()) {
            return Err(RowCopyError::Failed(
                t!("sync.error.no_shared_columns").to_string(),
            ));
        }
        copied += rows.len();
        let target_connection = target.clone();
        let database = target_database.clone();
        let table = target_table.clone();
        match runtime
            .spawn(async move {
                target_connection
                    .insert_rows(&database, &table, &rows)
                    .await
            })
            .await
        {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return Err(RowCopyError::Failed(error.to_string())),
            Err(error) => return Err(RowCopyError::Failed(error.to_string())),
        }
        if count < TRANSFER_PAGE_SIZE as usize {
            break;
        }
        page += 1;
    }
    Ok(copied)
}

/// Drop an existing target table through the Tokio runtime.
async fn drop_target_table(
    runtime: &Arc<Runtime>,
    target: &Arc<dyn Connection>,
    database: &str,
    table: &str,
) -> Result<(), String> {
    let connection = target.clone();
    let database = database.to_string();
    let table = table.to_string();
    match runtime
        .spawn(async move { connection.drop_table(&database, &table).await })
        .await
    {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(error.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

/// Empty an existing target table through the Tokio runtime.
async fn empty_target_table(
    runtime: &Arc<Runtime>,
    target: &Arc<dyn Connection>,
    database: &str,
    table: &str,
) -> Result<(), String> {
    let connection = target.clone();
    let database = database.to_string();
    let table = table.to_string();
    match runtime
        .spawn(async move { connection.empty_table(&database, &table).await })
        .await
    {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(error.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

/// One source table of a paste, with its loaded definition.
struct SourceTable {
    name: String,
    schema: TableSchema,
}

/// One planned table copy: what to create and whether the existing target table must be dropped
/// (same engine) or emptied (cross engine) in the preparation pass.
struct PlannedTable {
    name: String,
    schema: TableSchema,
    target_name: String,
    create: bool,
    replace: bool,
    empty_first: bool,
    aborted: bool,
}

/// Run a cross-database paste: create or overwrite the target tables and copy their rows.
///
/// The job runs on the caller's executor and spawns every database call on `runtime`, which is
/// how the app satisfies gpui's executor; progress is reported through `on_progress`.
pub(super) async fn run_paste_tables(
    runtime: &Arc<Runtime>,
    spec: PasteJobSpec,
    on_progress: &mut impl FnMut(PasteProgress),
) -> PasteReport {
    let mut report = PasteReport::default();
    let total = spec.source_names.len();
    on_progress(PasteProgress {
        done: 0,
        total,
        table: String::new(),
    });
    let target_tables =
        match list_tables(runtime, spec.target.clone(), spec.target_database.clone()).await {
            Ok(tables) => tables,
            Err(error) => {
                report.fatal = Some(error);
                return report;
            }
        };
    let target_names: Vec<String> = target_tables
        .into_iter()
        .filter(|table| matches!(table.kind, ObjectKind::Table))
        .map(|table| table.name)
        .filter(|name| {
            !spec.target_has_schemas
                || spec.target_schema.is_empty()
                || in_schema(name, &spec.target_schema)
        })
        .collect();
    // Lower-cased bare names drive existence checks and the next free `-copy[N]` name.
    let mut taken: HashSet<String> = target_names
        .iter()
        .map(|name| bare_name(name).to_lowercase())
        .collect();
    let mut existing: HashMap<String, String> = HashMap::new();
    for name in &target_names {
        existing
            .entry(bare_name(name).to_lowercase())
            .or_insert_with(|| name.clone());
    }

    let mut done = 0usize;
    let mut loaded: Vec<SourceTable> = Vec::new();
    for name in &spec.source_names {
        match load_table_schema(
            runtime,
            spec.source.clone(),
            spec.source_database.clone(),
            name.clone(),
        )
        .await
        {
            Ok(schema) => loaded.push(SourceTable {
                name: name.clone(),
                schema,
            }),
            Err(error) => {
                report.failed.push((name.clone(), error));
                done += 1;
            }
        }
    }
    let names: Vec<String> = loaded.iter().map(|table| table.name.clone()).collect();
    let schemas: Vec<Option<TableSchema>> = loaded
        .iter()
        .map(|table| Some(table.schema.clone()))
        .collect();
    let order = order_by_foreign_keys(&names, &schemas);
    let same_engine = spec.source_dialect == spec.target_dialect;
    let mut slots: Vec<Option<SourceTable>> = loaded.into_iter().map(Some).collect();
    let mut plans: Vec<PlannedTable> = Vec::new();

    // Plan every table before touching the target: the preparation pass below must drop or empty
    // referenced tables only after their children, which needs the whole FK order up front.
    for index in order {
        let Some(table) = slots.get_mut(index).and_then(Option::take) else {
            continue;
        };
        let source = table.name.clone();
        let key = bare_name(&source).to_lowercase();
        let existing_name = existing.get(&key).cloned();
        let mut create = false;
        let mut replace = false;
        let mut empty_first = false;
        let target_name;
        match existing_name {
            None => {
                target_name =
                    new_target_name(&source, spec.target_has_schemas, &spec.target_schema);
                create = true;
                taken.insert(key.clone());
                existing.insert(key, target_name.clone());
            }
            Some(found) => match spec.conflict {
                ExistingConflict::Skip => {
                    report.skipped.push(source);
                    done += 1;
                    continue;
                }
                ExistingConflict::Rename => {
                    target_name = next_copy_name(
                        &source,
                        spec.target_has_schemas,
                        &spec.target_schema,
                        &taken,
                    );
                    let new_key = bare_name(&target_name).to_lowercase();
                    taken.insert(new_key.clone());
                    existing.insert(new_key, target_name.clone());
                    create = true;
                }
                ExistingConflict::Overwrite => {
                    target_name = if spec.target_has_schemas && !spec.target_schema.is_empty() {
                        format!("{}.{}", spec.target_schema, bare_name(&found))
                    } else {
                        found.clone()
                    };
                    if same_engine {
                        replace = true;
                        create = true;
                    } else if !spec.content.includes_data() {
                        report
                            .failed
                            .push((source, t!("object.paste_error_cross_structure").to_string()));
                        done += 1;
                        continue;
                    } else {
                        empty_first = true;
                    }
                }
            },
        }
        plans.push(PlannedTable {
            name: source,
            schema: table.schema,
            target_name,
            create,
            replace,
            empty_first,
            aborted: false,
        });
    }

    if spec.cancel.load(Ordering::Relaxed) {
        report.cancelled = true;
        return report;
    }

    // Preparation pass, children first: drop (same engine) or empty (cross engine) every existing
    // table that is overwritten, so a foreign key from a table still holding rows never blocks
    // its parent's drop or clear. A failure here removes only that table from the copy pass.
    for plan in plans.iter_mut().rev() {
        if spec.cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        let prepared = if plan.replace {
            drop_target_table(
                runtime,
                &spec.target,
                &spec.target_database,
                &plan.target_name,
            )
            .await
        } else if plan.empty_first {
            empty_target_table(
                runtime,
                &spec.target,
                &spec.target_database,
                &plan.target_name,
            )
            .await
        } else {
            continue;
        };
        match prepared {
            Ok(()) => {
                plan.replace = false;
                plan.empty_first = false;
            }
            Err(error) => {
                report.failed.push((plan.name.clone(), error));
                plan.aborted = true;
                done += 1;
            }
        }
    }

    // Copy pass, parents first: create each missing/recreated table and stream its rows. Pre-created
    // tables are already empty, so no second clear is needed here.
    for plan in plans {
        if plan.aborted {
            continue;
        }
        if spec.cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        on_progress(PasteProgress {
            done,
            total,
            table: plan.name.clone(),
        });
        if plan.create {
            let created = create_table_from_source(
                runtime,
                &plan.schema,
                &spec.target,
                &spec.target_database,
                &plan.target_name,
                spec.source_dialect,
                spec.target_dialect,
                same_engine,
                false,
                true,
            )
            .await;
            if let Err(error) = created {
                report.failed.push((plan.name.clone(), error));
                done += 1;
                continue;
            }
        }
        let mut rows = 0usize;
        if spec.content.includes_data() {
            let skip_write = skip_write_columns(&plan.schema, spec.source_dialect);
            match copy_table_rows(
                runtime,
                spec.source.clone(),
                spec.source_database.clone(),
                plan.name.clone(),
                spec.target.clone(),
                spec.target_database.clone(),
                plan.target_name.clone(),
                spec.target_dialect,
                false,
                skip_write,
                spec.cancel.clone(),
            )
            .await
            {
                Ok(count) => rows = count,
                Err(RowCopyError::Cancelled) => {
                    report.cancelled = true;
                    break;
                }
                Err(RowCopyError::Failed(error)) => {
                    report.failed.push((plan.name.clone(), error));
                    done += 1;
                    continue;
                }
            }
        }
        report.rows += rows;
        report.copied.push(plan.name);
        done += 1;
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fk_schema(referenced: Option<&str>) -> Option<TableSchema> {
        let mut schema = TableSchema::default();
        if let Some(referenced) = referenced {
            schema.foreign_keys.push(rustgrid_core::ForeignKeyDef {
                name: format!("fk_{referenced}"),
                columns: vec!["parent_id".to_string()],
                referenced_table: referenced.to_string(),
                referenced_columns: vec!["id".to_string()],
                ..Default::default()
            });
        }
        Some(schema)
    }

    #[test]
    fn target_copy_names_skip_taken_names_and_keep_the_target_schema() {
        let taken: HashSet<String> = ["users", "users-copy"]
            .into_iter()
            .map(str::to_string)
            .collect();
        assert_eq!(
            next_copy_name("public.users", true, "dbo", &taken),
            "dbo.users-copy1"
        );
        let empty = HashSet::new();
        assert_eq!(
            next_copy_name("public.users", false, "", &empty),
            "users-copy"
        );
        assert_eq!(
            next_copy_name("public.users", true, "dbo", &empty),
            "dbo.users-copy"
        );
    }

    #[test]
    fn new_target_names_follow_the_target_engine() {
        assert_eq!(new_target_name("public.users", true, "dbo"), "dbo.users");
        assert_eq!(new_target_name("public.users", false, ""), "users");
        assert_eq!(new_target_name("public.users", true, ""), "public.users");
    }

    #[test]
    fn foreign_key_order_puts_referenced_tables_first() {
        let names = vec![
            "dbo.order_items".to_string(),
            "dbo.orders".to_string(),
            "dbo.customers".to_string(),
        ];
        let schemas = vec![
            fk_schema(Some("orders")),
            fk_schema(Some("dbo.customers")),
            fk_schema(None),
        ];
        let order = order_by_foreign_keys(&names, &schemas);
        let ordered: Vec<&str> = order.iter().map(|index| names[*index].as_str()).collect();
        assert_eq!(
            ordered,
            vec!["dbo.customers", "dbo.orders", "dbo.order_items"]
        );

        // A cycle keeps every table in its original relative order.
        let cyclic_names = vec!["a".to_string(), "b".to_string()];
        let cyclic_schemas = vec![fk_schema(Some("b")), fk_schema(Some("a"))];
        assert_eq!(
            order_by_foreign_keys(&cyclic_names, &cyclic_schemas),
            vec![0, 1]
        );
    }

    #[test]
    fn skip_write_columns_drop_generated_and_oracle_special_columns() {
        let mut schema = TableSchema::default();
        let mut generated = rustgrid_core::ColumnDef {
            name: "total".to_string(),
            data_type: "int".to_string(),
            ..Default::default()
        };
        generated.generated = "price * qty".to_string();
        let mut always = rustgrid_core::ColumnDef {
            name: "id".to_string(),
            data_type: "number".to_string(),
            ..Default::default()
        };
        always.identity = "ALWAYS".to_string();
        schema.columns = vec![
            rustgrid_core::ColumnDef {
                name: "name".to_string(),
                data_type: "varchar".to_string(),
                ..Default::default()
            },
            generated,
            always,
            rustgrid_core::ColumnDef {
                name: "body".to_string(),
                data_type: "CLOB".to_string(),
                ..Default::default()
            },
        ];
        assert_eq!(
            skip_write_columns(&schema, DriverDialect::Oracle),
            vec!["total", "id", "body"]
        );
        // The Oracle-only rules do not fire for other source engines.
        assert_eq!(
            skip_write_columns(&schema, DriverDialect::Mysql),
            vec!["total"]
        );
    }

    #[test]
    fn postgres_timezone_suffixes_are_stripped_from_timestamps() {
        assert_eq!(
            strip_timezone_offset("2024-05-06 07:08:09+00"),
            Some("2024-05-06 07:08:09".to_string())
        );
        assert_eq!(
            strip_timezone_offset("2024-05-06 07:08:09.123456+05:30"),
            Some("2024-05-06 07:08:09.123456".to_string())
        );
        assert_eq!(
            strip_timezone_offset("2024-05-06 07:08:09+00:00"),
            Some("2024-05-06 07:08:09".to_string())
        );
        assert_eq!(
            strip_timezone_offset("07:08:09-04"),
            Some("07:08:09".to_string())
        );
        assert_eq!(
            strip_timezone_offset("2024-05-06 07:08:09Z"),
            Some("2024-05-06 07:08:09".to_string())
        );
        // A plain date's `-06` is not a timezone offset, and plain timestamps stay unchanged.
        assert_eq!(strip_timezone_offset("2024-05-06"), None);
        assert_eq!(strip_timezone_offset("2024-05-06 07:08:09"), None);
        assert_eq!(strip_timezone_offset("not a timestamp+00"), None);
    }

    #[test]
    fn copied_object_names_are_scoped_to_the_target_table() {
        assert_eq!(
            scoped_object_name("dbo.orders-copy", "fk_orders_customers"),
            "orders-copy_fk_orders_customers"
        );
        let long = format!("orders_{}", "x".repeat(80));
        let scoped = scoped_object_name("customers", &long);
        assert!(scoped.len() <= 60, "{scoped}");
        assert!(scoped.starts_with("customers_orders_"), "{scoped}");
        // The same input maps to the same bounded name (no random suffix).
        assert_eq!(scoped, scoped_object_name("customers", &long));

        let mut schema = TableSchema::default();
        schema.indexes.push(rustgrid_core::IndexDef {
            name: "ix_name".to_string(),
            ..Default::default()
        });
        schema.unique_keys.push(rustgrid_core::UniqueKeyDef {
            name: "uq_name".to_string(),
            ..Default::default()
        });
        schema.foreign_keys.push(rustgrid_core::ForeignKeyDef {
            name: "fk_orders".to_string(),
            ..Default::default()
        });
        schema.checks.push(rustgrid_core::CheckDef {
            name: "ck_total".to_string(),
            ..Default::default()
        });
        schema.triggers.push(rustgrid_core::TriggerDef {
            name: "trg_audit".to_string(),
            ..Default::default()
        });
        scope_object_names(&mut schema, "public.users-copy");
        assert_eq!(schema.indexes[0].name, "users-copy_ix_name");
        assert_eq!(schema.unique_keys[0].name, "users-copy_uq_name");
        assert_eq!(schema.foreign_keys[0].name, "users-copy_fk_orders");
        assert_eq!(schema.checks[0].name, "users-copy_ck_total");
        assert_eq!(schema.triggers[0].name, "users-copy_trg_audit");
    }
}
