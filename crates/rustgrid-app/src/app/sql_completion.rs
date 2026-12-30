//! The SQL completion provider for gpui-kit's `Editor`.
//!
//! The provider is a thin adapter: it snapshots the caret's statement with `sql::completion_context`
//! (the same analysis the hand-rolled popup used) and turns the resulting candidates into LSP
//! `CompletionItem`s. It reads the connection catalog (tables, columns, functions) from a
//! [`CompletionSource`] the app keeps refreshed.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Task, Window};
use gpui_kit::component::input::CompletionProvider;
use gpui_kit::component::input::RopeExt as _;
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit,
    Documentation, Range, TextEdit,
};
use ropey::Rope;
use rustgrid_core::DriverDialect;

use crate::app::sql_diagnostics::first_word;
use crate::app::sql_snippets::{self, SnippetLanguage};
use crate::sql;

/// One column in the catalog: its name, type and comment.
pub(crate) type CatalogColumn = (String, String, String);

/// The catalog completion draws on, keyed by connection index. `AppView` replaces this snapshot
/// whenever the loaded catalogs change.
#[derive(Clone, Default)]
pub(crate) struct CompletionCatalog {
    /// Databases whose schema and table lists both finished loading.
    pub loaded_databases: std::collections::HashSet<(usize, String)>,
    /// `(connection index, database)` → loaded schema names (including empty schemas).
    pub schemas: HashMap<(usize, String), Vec<String>>,
    /// `(connection index, database)` → table names.
    pub tables: HashMap<(usize, String), Vec<String>>,
    /// `(connection index, database, table)` → the table's comment, for the completion detail.
    /// Keys match [`CompletionCatalog::tables`]; a table whose comment is unknown (the overview is
    /// still loading, the engine has none, or it is a view) is absent, so the caller falls back.
    pub table_comments: HashMap<(usize, String, String), String>,
    /// `(connection index, database, table)` keys that are views, so completion can show a view
    /// icon instead of a table icon.
    pub view_tables: std::collections::HashSet<(usize, String, String)>,
    /// `(connection index, database, table)` → columns.
    pub columns: HashMap<(usize, String, String), Vec<CatalogColumn>>,
    /// Connection index → stored function names.
    pub functions: HashMap<usize, Vec<String>>,
}

/// The connection / database / schema the active editor's completion and column lookups target.
#[derive(Clone, Default)]
pub(crate) struct CompletionScope {
    pub connection_index: Option<usize>,
    pub database: Option<String>,
    /// The selected schema (SQL Server); `None` leaves unqualified objects to the engine default.
    pub schema: Option<String>,
    /// Whether the target engine namespaces objects by schema (SQL Server). When true a referenced
    /// table's first qualifier is a schema, not a database.
    pub supports_schemas: bool,
    /// The connection's SQL dialect, used to pick the built-in function list so an engine is not
    /// offered another's functions.
    pub dialect: DriverDialect,
    /// Whether the target is a key-value engine (Redis): completion offers Redis commands and
    /// keys instead of SQL keywords, tables and fields.
    pub key_value: bool,
}

/// A shared catalog and the scope the active editor targets. The scope is behind an `Arc` so a
/// live provider can be re-scoped when the toolbar's connection/database/schema changes.
#[derive(Clone)]
pub(crate) struct CompletionSource {
    catalog: Arc<std::sync::RwLock<CompletionCatalog>>,
    scope: Arc<std::sync::RwLock<CompletionScope>>,
    /// Starts loading a table's columns into the catalog: `(connection, database, table)`.
    load_columns: Option<ColumnLoader>,
    /// The column targets a popup has already waited for, `(connection, database, table)`: a load
    /// that failed or was too slow must not cost every later popup the whole [`COLUMN_WAIT`] again.
    waited: Arc<std::sync::Mutex<std::collections::HashSet<(usize, String, String)>>>,
}

/// Asks the app to load a table's columns into the completion catalog.
pub(crate) type ColumnLoader = Rc<dyn Fn(&mut App, usize, String, String)>;

/// How long the popup waits for the columns of the statement's tables to arrive before it opens
/// without them (they are usually there within one round trip).
const COLUMN_WAIT: Duration = Duration::from_millis(1200);

impl CompletionSource {
    pub(crate) fn new(catalog: Arc<std::sync::RwLock<CompletionCatalog>>) -> Self {
        Self {
            catalog,
            scope: Arc::new(std::sync::RwLock::new(CompletionScope::default())),
            load_columns: None,
            waited: Arc::new(std::sync::Mutex::new(std::collections::HashSet::new())),
        }
    }

    /// Let the provider request the columns it is missing (see [`ColumnLoader`]).
    pub(crate) fn with_column_loader(mut self, loader: ColumnLoader) -> Self {
        self.load_columns = Some(loader);
        self
    }

    /// The `(database, table)` catalog keys of the columns `context` would offer.
    fn column_targets(&self, context: &sql::SqlCompletionContext) -> Vec<(String, String)> {
        let scope = self.scope.read().expect("completion scope lock");
        let catalog = self.catalog.read().expect("completion catalog lock");
        let referenced: Vec<&sql::SqlTableRef> = match context.qualifier.last() {
            Some(qualifier) => resolve_qualified_table(context, qualifier)
                .into_iter()
                .collect(),
            None => context.tables.iter().collect(),
        };
        referenced
            .into_iter()
            .flat_map(|table| table_target_candidates(&scope, table, &catalog))
            .collect()
    }

    /// The column targets whose columns the catalog does not hold yet.
    fn missing_columns(&self, targets: &[(String, String)]) -> Vec<(String, String)> {
        let Some(connection) = self
            .scope
            .read()
            .expect("completion scope lock")
            .connection_index
        else {
            return Vec::new();
        };
        let catalog = self.catalog.read().expect("completion catalog lock");
        targets
            .iter()
            .filter(|(database, table)| {
                !catalog
                    .columns
                    .contains_key(&(connection, database.clone(), table.clone()))
            })
            .cloned()
            .collect()
    }

    /// The targets of `missing` a popup has not waited for yet, recorded as waited for: the wait
    /// is worth it once per table, not on every keystroke.
    fn take_unwaited(
        &self,
        connection: usize,
        missing: &[(String, String)],
    ) -> Vec<(String, String)> {
        let mut waited = self.waited.lock().expect("completion wait lock");
        missing
            .iter()
            .filter(|(database, table)| {
                waited.insert((connection, database.clone(), table.clone()))
            })
            .cloned()
            .collect()
    }

    pub(crate) fn with_scope(
        self,
        connection_index: Option<usize>,
        database: Option<String>,
        schema: Option<String>,
        supports_schemas: bool,
        dialect: DriverDialect,
        key_value: bool,
    ) -> Self {
        *self.scope.write().expect("completion scope lock") = CompletionScope {
            connection_index,
            database,
            schema,
            supports_schemas,
            dialect,
            key_value,
        };
        self
    }

    /// The shared scope, so the editor wrapper can re-scope a live provider.
    pub(crate) fn scope_handle(&self) -> Arc<std::sync::RwLock<CompletionScope>> {
        self.scope.clone()
    }
}

/// Resolve a referenced table to the catalog's `(database, table-key)` coordinates. On schema
/// engines the reference's first qualifier is a schema (not a database), and the catalog keys
/// tables as `schema.table`; elsewhere the qualifier is a database and the key is the bare name.
pub(crate) fn catalog_target(
    scope: &CompletionScope,
    table: &sql::SqlTableRef,
) -> Option<(String, String)> {
    let qualifier = table.database.as_deref().filter(|name| !name.is_empty());
    if scope.supports_schemas {
        let database = scope.database.clone()?;
        let schema = qualifier
            .map(str::to_string)
            .or_else(|| scope.schema.clone());
        let key = match schema {
            Some(schema) => format!("{schema}.{}", table.name),
            None => table.name.clone(),
        };
        Some((database, key))
    } else {
        let database = qualifier
            .map(str::to_string)
            .or_else(|| scope.database.clone())?;
        Some((database, table.name.clone()))
    }
}

/// Candidate `(database, table-key)` catalog coordinates for `table`, best first.
///
/// The primary target is [`catalog_target`]. A qualifier that names something other than the
/// catalog's schema/database (for example a MySQL-style database qualifier on a schema engine, or
/// an attached-database alias) gets fallbacks: the selected schema's table, the bare table name
/// the driver resolves through its default schema, and any catalog table whose bare name matches.
/// The first candidate whose columns are loaded wins in [`build_items`]; the loader fetches every
/// candidate so a miss in the primary key still leaves the popup with the field list.
pub(crate) fn table_target_candidates(
    scope: &CompletionScope,
    table: &sql::SqlTableRef,
    catalog: &CompletionCatalog,
) -> Vec<(String, String)> {
    let mut targets: Vec<(String, String)> = Vec::new();
    let mut push = |target: (String, String)| {
        if !targets.iter().any(|(database, key)| {
            database.eq_ignore_ascii_case(&target.0) && key.eq_ignore_ascii_case(&target.1)
        }) {
            targets.push(target);
        }
    };
    if let Some(primary) = catalog_target(scope, table) {
        push(primary);
    }
    let Some(connection) = scope.connection_index else {
        return targets;
    };
    let qualifier = table.database.as_deref().filter(|name| !name.is_empty());
    let bare = table.name.as_str();
    if scope.supports_schemas {
        let Some(database) = scope.database.as_deref() else {
            return targets;
        };
        if let Some(schema) = scope.schema.as_deref() {
            push((database.to_string(), format!("{schema}.{bare}")));
        }
        if qualifier.is_some() {
            // `Connection::columns` resolves a bare name through the connection's default schema.
            push((database.to_string(), bare.to_string()));
        }
        let mut matches: Vec<String> = Vec::new();
        for ((conn, db), names) in &catalog.tables {
            if *conn != connection || !db.eq_ignore_ascii_case(database) {
                continue;
            }
            for name in names {
                if table_name_matches(name, bare) {
                    matches.push(name.clone());
                }
            }
        }
        for ((conn, db, key), columns) in &catalog.columns {
            if *conn != connection || !db.eq_ignore_ascii_case(database) || columns.is_empty() {
                continue;
            }
            if table_name_matches(key, bare) {
                matches.push(key.clone());
            }
        }
        if let Some(schema) = scope.schema.as_deref() {
            matches.sort_by_key(|key| !name_in_schema(key, schema));
        }
        for key in matches {
            push((database.to_string(), key));
        }
    } else if let (Some(database), Some(own)) = (qualifier, scope.database.as_deref())
        && !database.eq_ignore_ascii_case(own)
    {
        // A database/attached-alias qualifier the catalog does not know about. If the editor's
        // own database holds the same table, use its columns as a fallback.
        let known = catalog
            .tables
            .contains_key(&(connection, database.to_string()))
            || catalog
                .columns
                .keys()
                .any(|(conn, db, _)| *conn == connection && db.eq_ignore_ascii_case(database));
        let own_has = catalog
            .tables
            .get(&(connection, own.to_string()))
            .is_some_and(|names| names.iter().any(|name| table_name_matches(name, bare)))
            || catalog
                .columns
                .contains_key(&(connection, own.to_string(), bare.to_string()));
        if !known && own_has {
            push((own.to_string(), bare.to_string()));
        }
    }
    targets
}

/// Whether a catalog table key names `bare` directly or as `schema.bare`.
fn table_name_matches(catalog_name: &str, bare: &str) -> bool {
    catalog_name.eq_ignore_ascii_case(bare)
        || catalog_name
            .rsplit_once('.')
            .is_some_and(|(_, name)| name.eq_ignore_ascii_case(bare))
}

/// The gpui-kit completion provider over a [`CompletionSource`].
pub(crate) struct SqlCompletionProvider {
    source: CompletionSource,
}

impl SqlCompletionProvider {
    pub(crate) fn new(source: CompletionSource) -> Self {
        Self { source }
    }
}

impl CompletionProvider for SqlCompletionProvider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<anyhow::Result<CompletionResponse>> {
        let key_value = self
            .source
            .scope
            .read()
            .expect("completion scope lock")
            .key_value;
        if key_value {
            return Task::ready(Ok(redis_completion(&self.source, text, offset)));
        }
        let sql_text = text.to_string();
        let dialect = self
            .source
            .scope
            .read()
            .expect("completion scope lock")
            .dialect;
        let context = sql::completion_context(&sql_text, offset, dialect);
        // Whitespace opens the popup only in a field-list position (DBX's positional
        // whitespace completion): the trigger itself cannot see the document, so the
        // provider filters space/tab keystrokes here. Explicit completion (Ctrl+Space)
        // is not filtered.
        let typed_whitespace = trigger.trigger_kind
            == lsp_types::CompletionTriggerKind::TRIGGER_CHARACTER
            && sql_text
                .get(..offset.min(sql_text.len()))
                .and_then(|prefix| prefix.chars().next_back())
                .is_some_and(|character| matches!(character, ' ' | '\t'));
        if typed_whitespace
            && (context.suppress || !sql::whitespace_completion_allowed(&sql_text, offset, dialect))
        {
            return Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        }
        // Anchor the replacement range explicitly. gpui's completion menu derives it from the
        // offset of the *first* keystroke that opened the menu (`trigger_start_offset`), so
        // accepting "SELECT" after typing "sele" inserts at the wrong place ("seSELECT"). An
        // explicit `text_edit` overrides that range with the real identifier fragment
        // (`prefix_start..offset`).
        let range = replacement_range(text, &context, offset);
        let starts_statement = starts_statement(&sql_text, &context, dialect);
        let indent = sql_snippets::indent_at(&sql_text, context.prefix_start).to_string();
        let respond = move |source: &CompletionSource, context: &sql::SqlCompletionContext| {
            let mut items = build_items_at(source, context, starts_statement);
            prepare_items(&mut items, range);
            if starts_statement {
                expand_snippets(&mut items, dialect, &indent);
            }
            CompletionResponse::Array(items)
        };

        // Where columns belong, wait (briefly) for the statement's tables' columns instead of
        // opening on table names: the first popup after naming a table is the one that matters.
        // A clause slot right after a table reference offers keywords, not its columns.
        let missing = if context.suppress
            || context.kind == sql::SqlCompletionKind::Table
            || context.clause_position
        {
            Vec::new()
        } else {
            self.source
                .missing_columns(&self.source.column_targets(&context))
        };
        let connection = self
            .source
            .scope
            .read()
            .expect("completion scope lock")
            .connection_index;
        let (Some(loader), Some(connection)) = (self.source.load_columns.clone(), connection)
        else {
            return Task::ready(Ok(respond(&self.source, &context)));
        };
        if missing.is_empty() {
            return Task::ready(Ok(respond(&self.source, &context)));
        }
        for (database, table) in missing.clone() {
            let loader = loader.clone();
            // Deferred: the app may be mid-update while the editor asks for completions.
            cx.defer(move |cx| loader(cx, connection, database, table));
        }
        // Wait for a target only the first time it is asked for: a load that failed or was too slow
        // then does not delay every later popup by the whole COLUMN_WAIT.
        let waiting = self.source.take_unwaited(connection, &missing);
        if waiting.is_empty() {
            return Task::ready(Ok(respond(&self.source, &context)));
        }
        let source = self.source.clone();
        cx.spawn(async move |cx| {
            let started = std::time::Instant::now();
            while started.elapsed() < COLUMN_WAIT && !source.missing_columns(&waiting).is_empty() {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
            }
            Ok(respond(&source, &context))
        })
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        if new_text.is_empty() {
            return false;
        }
        // Open the menu on an identifier character or a `.` qualifier; the provider then filters by
        // the typed prefix. A Redis key may also contain `:`, `-` and `*` (namespace separators and
        // patterns), so those open it too. In SQL a space/tab asks for the provider's whitespace
        // completion context (fields after `SELECT `, `WHERE `, `ON `, `SET `, ...).
        let key_value = self
            .source
            .scope
            .read()
            .expect("completion scope lock")
            .key_value;
        if !key_value
            && new_text
                .chars()
                .all(|character| matches!(character, ' ' | '\t'))
        {
            return true;
        }
        new_text.chars().all(|character| {
            character.is_alphanumeric()
                || matches!(character, '_' | '.')
                || (key_value && matches!(character, ':' | '-' | '*'))
        })
    }
}

/// The completion groups, in the order the popup lists them: the fields of the statement at hand,
/// then the language's everyday words, then the user's own tables — Navicat's order, where the most
/// used keyword leads the table names — then the rest of the language.
const GROUP_COLUMNS: u8 = 0;
const GROUP_COMMON_KEYWORDS: u8 = 1;
const GROUP_TABLES: u8 = 2;
const GROUP_KEYWORDS: u8 = 3;
const GROUP_FUNCTIONS: u8 = 4;
/// Where a column is expected: the tables and aliases the statement names (to qualify a column).
const GROUP_SCOPE: u8 = 5;
/// Where a column is expected: every other table of the catalog, after everything else.
const GROUP_OTHER_TABLES: u8 = 6;
/// Clause keywords that fit right after a table reference (`FROM t w` -> `WHERE`).
const GROUP_CLAUSE_KEYWORDS: u8 = 7;
/// Where a statement starts: whole statements to fill in, right after the everyday keywords.
const GROUP_SNIPPETS: u8 = 8;

/// What kind of slot the caret is in, which decides how candidate groups are ranked.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CompletionPosition {
    /// An ordinary expression or statement slot.
    General,
    /// A column is expected (`SELECT |`, `WHERE |`, ...): fields of the statement's tables lead.
    Column,
    /// A clause is expected after a table reference (`FROM t |`): clause keywords lead.
    Clause,
}

/// Clause-starting keywords offered first right after a table reference, in the order they are
/// listed (most likely next step first). All entries are also in [`sql::COMMON_KEYWORDS`], so the
/// phrase list stays consistent with the language's ordinary keyword completion.
const CLAUSE_KEYWORDS: &[&str] = &[
    "WHERE",
    "JOIN",
    "LEFT JOIN",
    "LEFT OUTER JOIN",
    "LEFT",
    "RIGHT JOIN",
    "RIGHT OUTER JOIN",
    "RIGHT",
    "INNER JOIN",
    "INNER",
    "FULL OUTER JOIN",
    "FULL JOIN",
    "FULL",
    "CROSS JOIN",
    "CROSS",
    "NATURAL JOIN",
    "NATURAL",
    "OUTER",
    "ON",
    "USING",
    "GROUP BY",
    "GROUP",
    "ORDER BY",
    "ORDER",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "UNION ALL",
    "UNION",
    "FETCH",
    "SET",
    "VALUES",
];

/// The rank of a group in the popup. Where a column is expected (`SELECT |`, `WHERE |`, ...), the
/// statement's columns and its own tables / aliases come first and the rest of the catalog's tables
/// last; where a clause is expected after a table reference, clause keywords lead; where a table
/// is expected (`FROM |`), Navicat's order holds.
fn group_rank(group: u8, position: CompletionPosition) -> u8 {
    match position {
        CompletionPosition::General => match group {
            GROUP_SNIPPETS => 2,
            GROUP_COLUMNS | GROUP_COMMON_KEYWORDS => group,
            _ => group + 1,
        },
        CompletionPosition::Column => match group {
            GROUP_COLUMNS => 0,
            GROUP_SCOPE => 1,
            GROUP_COMMON_KEYWORDS => 2,
            GROUP_FUNCTIONS => 3,
            GROUP_KEYWORDS => 4,
            _ => 5,
        },
        CompletionPosition::Clause => match group {
            GROUP_CLAUSE_KEYWORDS => 0,
            GROUP_COMMON_KEYWORDS => 1,
            GROUP_KEYWORDS => 2,
            GROUP_COLUMNS => 3,
            GROUP_SCOPE => 4,
            GROUP_FUNCTIONS => 5,
            GROUP_TABLES => 6,
            _ => 7,
        },
    }
}

/// Whether a group's candidates keep the order they were built in instead of being re-sorted by
/// length and then alphabetically: the table's own field order for columns, and the curated usage
/// order of [`sql::COMMON_KEYWORDS`] / [`CLAUSE_KEYWORDS`] for the everyday keywords.
fn keeps_build_order(group: u8) -> bool {
    matches!(
        group,
        GROUP_COLUMNS | GROUP_COMMON_KEYWORDS | GROUP_CLAUSE_KEYWORDS | GROUP_SCOPE
    )
}

/// Schema-qualified tables listed for a typed fragment after `FROM`.
const MAX_QUALIFIED_TABLES: usize = 200;

/// Build the completion items for a caret context, ordering columns → everyday keywords → tables →
/// other keywords → functions and de-duplicating by `(label, detail)`.
///
/// A candidate matches by what the user typed anywhere in its name — exactly, as a prefix, inside
/// it or as a loose subsequence ([`match_quality`]) — so `as` finds the table `wms_asn` and `wsn`
/// still does. The closest matches lead; at equal quality the order above holds, which is Navicat's:
/// the everyday keyword the caret is most likely asking for (`SELECT` for `se`) leads the user's
/// table names. Where a column is expected, every matching field of the statement leads the
/// keywords even when the fragment appears inside the field name (`WHERE tab` lists
/// `sub_table_name` above `TABLE`).
///
/// Under a selected schema a table/function is offered by its bare name, so the typed fragment
/// matches and accepting it does not append the schema.
///
/// `starts_statement` adds the snippets: they are whole statements.
fn build_items_at(
    source: &CompletionSource,
    context: &sql::SqlCompletionContext,
    starts_statement: bool,
) -> Vec<CompletionItem> {
    if context.suppress {
        return Vec::new();
    }
    let catalog = source.catalog.read().expect("completion catalog lock");
    let scope = source.scope.read().expect("completion scope lock");
    let connection = scope.connection_index;
    let qualifier = context.qualifier.last().map(String::as_str);
    let table_position = context.kind == sql::SqlCompletionKind::Table;
    let clause_position = context.clause_position;
    // After `FROM ` (and the other table-name keywords) the popup lists only the current
    // database's tables and views, as Navicat does; once the user starts typing a fragment the
    // normal mixed table/keyword ranking applies.
    let bare_table_list = table_position && context.prefix.is_empty() && qualifier.is_none();

    let column_kind = CompletionItemKind::FIELD;

    let mut items: Vec<(u8, CompletionItem)> = Vec::new();

    // Schema-aware engines start a fresh object position with schemas. Accepting one naturally
    // leaves the trailing dot in the editor and the next request is scoped to that schema.
    if scope.supports_schemas
        && table_position
        && qualifier.is_none()
        && let (Some(connection), Some(database)) = (connection, scope.database.as_deref())
        && let Some(schemas) = catalog.schemas.get(&(connection, database.to_string()))
    {
        let mut schemas = schemas.clone();
        schemas.sort_by_key(|schema| {
            !scope
                .schema
                .as_deref()
                .is_some_and(|selected| selected.eq_ignore_ascii_case(schema))
        });
        for schema in schemas {
            if match_quality(&schema, &context.prefix).is_none() {
                continue;
            }
            let label = quote_identifier_if_needed(&schema, scope.dialect);
            items.push((
                GROUP_TABLES,
                completion_item(&format!("{label}."), "schema", CompletionItemKind::MODULE),
            ));
        }
        // A fragment of a table's own name finds it too, always written with its schema.
        if !context.prefix.is_empty()
            && let Some(names) = catalog.tables.get(&(connection, database.to_string()))
        {
            let mut tables: Vec<_> = names
                .iter()
                .filter_map(|name| {
                    let object = name
                        .split_once('.')
                        .map_or(name.as_str(), |(_, object)| object);
                    let quality = match_quality(object, &context.prefix)?;
                    let selected = scope
                        .schema
                        .as_deref()
                        .is_some_and(|schema| name_in_schema(name, schema));
                    Some((quality, !selected, name))
                })
                .collect();
            tables.sort();
            tables.truncate(MAX_QUALIFIED_TABLES);
            for (_, _, name) in tables {
                let key = (connection, database.to_string(), name.clone());
                let comment = catalog.table_comments.get(&key).map(String::as_str);
                let (detail, tooltip) = table_detail(comment, database, false);
                let kind = if catalog.view_tables.contains(&key) {
                    CompletionItemKind::INTERFACE
                } else {
                    CompletionItemKind::CLASS
                };
                let label = quote_table_completion(name, scope.dialect);
                let mut item = completion_item(&label, &detail, kind);
                item.documentation = tooltip.map(Documentation::String);
                items.push((GROUP_TABLES, item));
            }
        }
        return items.into_iter().map(|(_, item)| item).collect();
    }

    // 1. Columns: from the statement's referenced tables, or the qualifier's table. A table-name
    // position (the statement's own `FROM` is about to be completed) never offers columns.
    let referenced: Vec<&sql::SqlTableRef> = if let Some(qualifier) = qualifier {
        resolve_qualified_table(context, qualifier)
            .into_iter()
            .collect()
    } else {
        context.tables.iter().collect()
    };
    if !table_position
        && !clause_position
        && let Some(connection) = connection
    {
        let mut emitted: std::collections::HashSet<String> = std::collections::HashSet::new();
        for table in referenced {
            let candidates = table_target_candidates(&scope, table, &catalog);
            let Some((database, key)) = candidates.into_iter().find(|(database, key)| {
                catalog
                    .columns
                    .get(&(connection, database.clone(), key.clone()))
                    .is_some_and(|columns| !columns.is_empty())
            }) else {
                continue;
            };
            if !emitted.insert(key.to_lowercase()) {
                continue;
            }
            if let Some(columns) = catalog
                .columns
                .get(&(connection, database.clone(), key.clone()))
            {
                for (name, data_type, comment) in columns {
                    let (detail, tooltip) = column_detail(&key, data_type, comment);
                    let mut item = completion_item(name, &detail, column_kind);
                    if let Some(tooltip) = tooltip {
                        item.documentation = Some(Documentation::String(tooltip));
                    }
                    items.push((GROUP_COLUMNS, item));
                }
            }
        }
    }

    // Where a column is expected and the statement names tables: offer those tables' aliases
    // and names (to qualify a column) right after the columns.
    let column_position = qualifier.is_none()
        && context.kind == sql::SqlCompletionKind::Column
        && !context.tables.is_empty()
        && !clause_position;
    if column_position {
        for table in &context.tables {
            if let Some(alias) = &table.alias {
                items.push((
                    GROUP_SCOPE,
                    completion_item(alias, &table.name, CompletionItemKind::VARIABLE),
                ));
            }
            items.push((
                GROUP_SCOPE,
                completion_item(&table.name, "table", CompletionItemKind::CLASS),
            ));
        }
    }

    // 2. Tables: all loaded tables, or the qualifier database's tables. With a schema selected,
    // only that schema's tables are offered (the schema selector's filtering). In a table-name
    // position, the editor's own database comes first and other loaded databases are left out
    // when the list is shown straight after `FROM `.
    let tables_group = if column_position {
        GROUP_OTHER_TABLES
    } else {
        GROUP_TABLES
    };
    if let Some(connection) = connection {
        let mut tables: Vec<(String, String)> = Vec::new();
        for ((conn, database), names) in &catalog.tables {
            if *conn != connection {
                continue;
            }
            if scope.supports_schemas {
                let expected_database = if context.qualifier.len() > 1 {
                    context.qualifier.first().map(String::as_str)
                } else {
                    scope.database.as_deref()
                };
                if expected_database
                    .is_some_and(|expected| !database.eq_ignore_ascii_case(expected))
                {
                    continue;
                }
            } else if let Some(qualifier) = qualifier
                && !database.eq_ignore_ascii_case(qualifier)
            {
                continue;
            }
            if bare_table_list
                && let Some(own) = scope.database.as_deref()
                && !database.eq_ignore_ascii_case(own)
            {
                continue;
            }
            for name in names {
                if scope.supports_schemas
                    && let Some(qualifier) = qualifier
                    && !name_in_schema(name, qualifier)
                {
                    continue;
                }
                if qualifier.is_none()
                    && !scope.supports_schemas
                    && let Some(schema) = &scope.schema
                    && !name_in_schema(name, schema)
                {
                    continue;
                }
                tables.push((name.clone(), database.clone()));
            }
        }
        if scope.supports_schemas {
            tables.sort_by_key(|(name, _)| {
                !scope
                    .schema
                    .as_deref()
                    .is_some_and(|schema| name_in_schema(name, schema))
            });
        } else {
            tables.sort();
        }
        tables.dedup();
        for (name, database) in tables {
            let label = if scope.supports_schemas && qualifier.is_none() {
                quote_table_completion(&name, scope.dialect)
            } else if scope.supports_schemas {
                // The schema is already typed, whichever one the toolbar has selected.
                let object = name
                    .split_once('.')
                    .map_or(name.as_str(), |(_, object)| object);
                quote_identifier_if_needed(object, scope.dialect)
            } else {
                display_name(&name, scope.schema.as_deref())
            };
            // Inside the editor's own database every table carries the same database name, so the
            // comment is what helps pick one; a table from another loaded database keeps that name
            // (unless the caret already typed it as the qualifier).
            let show_database = qualifier.is_none()
                && scope
                    .database
                    .as_deref()
                    .is_some_and(|own| !own.eq_ignore_ascii_case(&database));
            let comment = catalog
                .table_comments
                .get(&(connection, database.clone(), name.clone()))
                .map(String::as_str);
            let (detail, tooltip) = table_detail(comment, &database, show_database);
            let is_view =
                catalog
                    .view_tables
                    .contains(&(connection, database.clone(), name.clone()));
            let table_kind = if is_view {
                CompletionItemKind::INTERFACE
            } else {
                CompletionItemKind::CLASS
            };
            let mut item = completion_item(&label, &detail, table_kind);
            if let Some(tooltip) = tooltip {
                item.documentation = Some(Documentation::String(tooltip));
            }
            items.push((tables_group, item));
        }
    }

    // 3. Keywords and 4. functions: built-ins plus the connection's stored functions. The everyday
    // keywords (including dialect keywords and multi-word clauses such as `ORDER BY` / `LEFT JOIN`)
    // are offered first, in their curated (most-typed first) order, so a shared prefix leads with
    // the word in every statement; the rest of the language's keywords follow, and functions last.
    // The bare table list after `FROM ` stays objects-only.
    if qualifier.is_none() && !bare_table_list {
        let following = context.following_word.as_deref();
        let builtin_functions = sql::functions_for(scope.dialect);
        if clause_position {
            for keyword in CLAUSE_KEYWORDS {
                if phrase_fits_following(keyword, following) {
                    items.push((
                        GROUP_CLAUSE_KEYWORDS,
                        completion_item(keyword, "keyword", CompletionItemKind::KEYWORD),
                    ));
                }
            }
        }
        for keyword in sql::COMMON_KEYWORDS {
            if !phrase_fits_following(keyword, following) {
                continue;
            }
            items.push((
                GROUP_COMMON_KEYWORDS,
                completion_item(keyword, "keyword", CompletionItemKind::KEYWORD),
            ));
        }
        for keyword in sql::dialect_keywords(scope.dialect) {
            if sql::is_common_keyword(keyword)
                || builtin_functions
                    .iter()
                    .any(|function| function.eq_ignore_ascii_case(keyword))
                || !phrase_fits_following(keyword, following)
            {
                continue;
            }
            items.push((
                GROUP_COMMON_KEYWORDS,
                completion_item(keyword, "keyword", CompletionItemKind::KEYWORD),
            ));
        }
        for keyword in sql::keywords() {
            if sql::is_common_keyword(keyword) || !phrase_fits_following(keyword, following) {
                continue;
            }
            items.push((
                GROUP_KEYWORDS,
                completion_item(keyword, "keyword", CompletionItemKind::KEYWORD),
            ));
        }
        for function in builtin_functions {
            items.push((
                GROUP_FUNCTIONS,
                completion_item(function, "function", CompletionItemKind::FUNCTION),
            ));
        }
        if let Some(connection) = connection
            && let Some(functions) = catalog.functions.get(&connection)
        {
            for function in functions {
                if let Some(schema) = &scope.schema
                    && !name_in_schema(function, schema)
                {
                    continue;
                }
                let label = display_name(function, scope.schema.as_deref());
                items.push((
                    GROUP_FUNCTIONS,
                    completion_item(&label, "function", CompletionItemKind::FUNCTION),
                ));
            }
        }
    }

    if starts_statement && !context.prefix.is_empty() {
        let language = SnippetLanguage::Sql(scope.dialect);
        for snippet in sql_snippets::snippets(language) {
            if snippet.is_statement() {
                let mut item = completion_item(
                    snippet.trigger,
                    &snippet.label(language),
                    CompletionItemKind::SNIPPET,
                );
                item.data = Some(snippet.trigger.into());
                items.push((GROUP_SNIPPETS, item));
            }
        }
    }

    let position = if clause_position {
        CompletionPosition::Clause
    } else if column_position {
        CompletionPosition::Column
    } else {
        CompletionPosition::General
    };
    rank_items(items, &context.prefix, position)
}

/// Whether a keyword candidate still applies when `following` is the word after the caret:
/// completing a multi-word command in front of its last word would duplicate that word, so
/// `ORD| BY id` offers `ORDER`, not `ORDER BY`.
fn phrase_fits_following(label: &str, following: Option<&str>) -> bool {
    let Some(following) = following else {
        return true;
    };
    match label.rsplit_once(' ') {
        Some((_, last)) => !last.eq_ignore_ascii_case(following),
        None => true,
    }
}

/// Filter `items` by the typed `prefix`, de-duplicate, rank them and keep the popup's 64 closest
/// candidates. Shared by the SQL and Redis completion paths.
fn rank_items(
    items: Vec<(u8, CompletionItem)>,
    prefix: &str,
    position: CompletionPosition,
) -> Vec<CompletionItem> {
    let mut seen = std::collections::HashSet::new();
    let mut filtered: Vec<(Match, u8, CompletionItem)> = items
        .into_iter()
        .filter_map(|(group, item)| Some((match_quality(&item.label, prefix)?, group, item)))
        .filter(|(_, _, item)| {
            seen.insert((
                item.label.to_lowercase(),
                item.detail.clone().unwrap_or_default(),
            ))
        })
        .collect();
    filtered.sort_by(|a, b| {
        // Where a column is expected, every matching field of the statement comes first (its own
        // columns, then the statement's tables/aliases), even when the typed fragment is inside
        // the field name rather than its prefix: `WHERE tab` lists `sub_table_name` before the
        // `TABLE` keyword. Within the fields the closest match still leads; elsewhere the group
        // decides at equal closeness — the everyday keyword before the table names (Navicat's
        // order). In a clause slot after a table reference the closeness still decides first, then
        // the clause keyword group leads the rest so `FROM t w` offers `WHERE` above the fields.
        let section = |group: u8| {
            if position == CompletionPosition::Column {
                match group_rank(group, position) {
                    0 | 1 => group_rank(group, position),
                    _ => 2,
                }
            } else {
                0
            }
        };
        section(a.1)
            .cmp(&section(b.1))
            .then_with(|| a.0.tier().cmp(&b.0.tier()))
            .then_with(|| group_rank(a.1, position).cmp(&group_rank(b.1, position)))
            .then_with(|| a.0.cmp(&b.0))
            // Within a group the candidate closest to what was typed leads: `fr` offers `FREE`
            // before `FREEZE` before `FRAME_ROW`. Columns keep the table's own field order and the
            // everyday keywords their curated usage order, so those two groups are left as built.
            .then_with(|| {
                if keeps_build_order(a.1) {
                    std::cmp::Ordering::Equal
                } else {
                    a.2.label.chars().count().cmp(&b.2.label.chars().count())
                }
            })
            .then_with(|| {
                if keeps_build_order(a.1) {
                    std::cmp::Ordering::Equal
                } else {
                    a.2.label.to_lowercase().cmp(&b.2.label.to_lowercase())
                }
            })
    });
    filtered.truncate(64);
    filtered.into_iter().map(|(_, _, item)| item).collect()
}

/// Build the response for a key-value (Redis) editor: commands plus the current database's keys.
fn redis_completion(source: &CompletionSource, text: &Rope, offset: usize) -> CompletionResponse {
    let Some((prefix, prefix_start)) = redis_prefix(&text.to_string(), offset) else {
        return CompletionResponse::Array(Vec::new());
    };
    let range = Range::new(
        text.offset_to_position(prefix_start),
        text.offset_to_position(offset),
    );
    let mut items = redis_items(source, &prefix);
    prepare_items(&mut items, range);
    CompletionResponse::Array(items)
}

/// The identifier fragment just before `caret` in a Redis command line, or `None` inside a
/// quoted argument / on a `#` comment line (where a command popup would be noise). Redis keys
/// commonly contain `:`, `-` and `*`, so those stay part of the fragment.
fn redis_prefix(text: &str, caret: usize) -> Option<(String, usize)> {
    let caret = caret.min(text.len());
    let line_start = text[..caret]
        .rfind('\n')
        .map(|offset| offset + 1)
        .unwrap_or(0);
    let line = &text[line_start..caret];
    if line.trim_start().starts_with('#') {
        return None;
    }
    let mut quote = None;
    let mut escaped = false;
    for character in line.chars() {
        match quote {
            Some(active) => {
                if escaped {
                    escaped = false;
                } else if character == '\\' {
                    escaped = true;
                } else if character == active {
                    quote = None;
                }
            }
            None => {
                if matches!(character, '"' | '\'') {
                    quote = Some(character);
                }
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    let mut start = caret;
    for (index, character) in text[..caret].char_indices().rev() {
        if character.is_alphanumeric() || matches!(character, '_' | '.' | ':' | '-' | '*') {
            start = index;
        } else {
            break;
        }
    }
    Some((text[start..caret].to_lowercase(), start))
}

/// SQL keywords and tables are replaced by Redis commands and keys when the connection is a
/// key-value engine.
fn redis_items(source: &CompletionSource, prefix: &str) -> Vec<CompletionItem> {
    let catalog = source.catalog.read().expect("completion catalog lock");
    let scope = source.scope.read().expect("completion scope lock");
    let mut items: Vec<(u8, CompletionItem)> = Vec::new();
    for command in crate::app::redis_lex::COMMANDS {
        items.push((
            GROUP_COMMON_KEYWORDS,
            completion_item(command, "command", CompletionItemKind::KEYWORD),
        ));
    }
    if let Some(connection) = scope.connection_index {
        let mut keys = std::collections::BTreeSet::new();
        match &scope.database {
            Some(database) => {
                if let Some(names) = catalog.tables.get(&(connection, database.clone())) {
                    keys.extend(names.iter().cloned());
                }
            }
            None => {
                for ((candidate, _), names) in &catalog.tables {
                    if *candidate == connection {
                        keys.extend(names.iter().cloned());
                    }
                }
            }
        }
        for key in keys {
            items.push((
                GROUP_TABLES,
                completion_item(&key, "key", CompletionItemKind::CLASS),
            ));
        }
    }
    rank_items(items, prefix, CompletionPosition::General)
}

/// How a candidate's label matched the typed fragment, best first: the popup lists the closest
/// matches above the loosest ones.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Match {
    /// The label is exactly what was typed.
    Exact,
    /// The label starts with what was typed (`users` for `use`).
    Prefix,
    /// The typed fragment appears inside the label (`wms_asn` for `as`).
    Substring,
    /// The typed characters appear in order but apart (`wms_asn` for `wsn`).
    Subsequence,
}

impl Match {
    /// Exact and prefix matches rank together (the group then decides), above a match inside the
    /// name, above a loose subsequence.
    fn tier(self) -> u8 {
        match self {
            Match::Exact | Match::Prefix => 0,
            Match::Substring => 1,
            Match::Subsequence => 2,
        }
    }
}

/// How `label` matches the already-lowercased `fragment`, or `None` when it does not match at all.
/// Table and column names rarely start with what the user remembers about them (`wms_asn` for
/// `asn`), so anything but the first fragment character may also appear inside the name.
fn match_quality(label: &str, fragment: &str) -> Option<Match> {
    let label = label.to_lowercase();
    if fragment.is_empty() {
        return Some(Match::Prefix);
    }
    if label == fragment {
        return Some(Match::Exact);
    }
    if label.starts_with(fragment) {
        return Some(Match::Prefix);
    }
    if label.contains(fragment) {
        return Some(Match::Substring);
    }
    let mut label = label.chars();
    fragment
        .chars()
        .all(|wanted| label.by_ref().any(|found| found == wanted))
        .then_some(Match::Subsequence)
}

/// The completion menu's label highlighter: paint the characters that actually matched what the
/// user typed, like DBX's fuzzy completion, instead of the menu's default fixed prefix of
/// `query.len()` characters (`tunnel_qty` with `qty` typed highlights `qty`, not `tun`).
///
/// Mirrors [`match_quality`]: a contiguous occurrence wins (exact/prefix/substring), otherwise the
/// loose subsequence's characters are painted one by one, merging adjacent hits into one range.
pub(crate) fn highlight_completion_label(query: &str, label: &str) -> Vec<std::ops::Range<usize>> {
    let query_chars: Vec<char> = query.chars().collect();
    if query_chars.is_empty() {
        return Vec::new();
    }
    let label_chars: Vec<(usize, char)> = label.char_indices().collect();
    if query_chars.len() <= label_chars.len() {
        for start in 0..=label_chars.len() - query_chars.len() {
            let matched = query_chars.iter().zip(&label_chars[start..]).all(
                |(query_char, (_, label_char))| chars_match_ignore_case(*query_char, *label_char),
            );
            if matched {
                let byte_start = label_chars[start].0;
                let (last_index, last_char) = label_chars[start + query_chars.len() - 1];
                return std::iter::once(byte_start..last_index + last_char.len_utf8()).collect();
            }
        }
    }
    // Loose subsequence: every query character must appear in order, greedy from the start.
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
    let mut next_label = 0usize;
    for query_char in query_chars {
        let Some(offset) = label_chars[next_label..]
            .iter()
            .position(|(_, label_char)| chars_match_ignore_case(query_char, *label_char))
        else {
            return Vec::new();
        };
        let (byte_start, label_char) = label_chars[next_label + offset];
        let byte_end = byte_start + label_char.len_utf8();
        next_label += offset + 1;
        if let Some(last) = ranges.last_mut()
            && last.end == byte_start
        {
            last.end = byte_end;
        } else {
            ranges.push(byte_start..byte_end);
        }
    }
    ranges
}

/// Adapter for the editor's LSP `CompletionHighlighter`: highlights [`CompletionItem::label`].
pub(crate) fn highlight_completion(
    query: &str,
    item: &CompletionItem,
) -> Vec<std::ops::Range<usize>> {
    highlight_completion_label(query, &item.label)
}

fn chars_match_ignore_case(left: char, right: char) -> bool {
    left == right
        || left.eq_ignore_ascii_case(&right)
        || left.to_lowercase().eq(right.to_lowercase())
}

/// Give each item an explicit `text_edit` anchored at the identifier fragment, so accepting a
/// candidate replaces exactly what was typed regardless of when the menu opened.
fn prepare_items(items: &mut [CompletionItem], range: Range) {
    for item in items.iter_mut() {
        let name = item.label.clone();
        item.text_edit = Some(CompletionTextEdit::Edit(TextEdit {
            range,
            new_text: name,
        }));
    }
}

/// Whether the fragment being typed is the first word of its statement.
fn starts_statement(
    text: &str,
    context: &sql::SqlCompletionContext,
    dialect: DriverDialect,
) -> bool {
    let mysql = dialect == DriverDialect::Mysql;
    !context.suppress
        && context.qualifier.is_empty()
        && sql::run_statement_ranges(text, mysql, dialect)
            .into_iter()
            .any(|range| {
                let word = first_word(&text[range.clone()], mysql);
                range.start + word.start == context.prefix_start
            })
}

/// Make the snippet items insert their statement instead of their label.
fn expand_snippets(items: &mut [CompletionItem], dialect: DriverDialect, indent: &str) {
    let language = SnippetLanguage::Sql(dialect);
    let snippets = sql_snippets::snippets(language);
    for item in items {
        let trigger = item.data.take();
        let Some(trigger) = trigger.as_ref().and_then(|data| data.as_str()) else {
            continue;
        };
        if let Some(snippet) = snippets.iter().find(|snippet| snippet.trigger == trigger)
            && let Some(CompletionTextEdit::Edit(edit)) = &mut item.text_edit
        {
            edit.new_text = snippet.expand(language, indent).text;
        }
    }
}

/// The muted detail after a column's completion label, matching the compact editor style:
/// `[type] table  #comment` (for example `[varchar] public.gen_table  #表名称`). The type is
/// reduced to its base name (`character varying(200)` -> `varchar`, `bigint(20)` -> `bigint`,
/// `timestamp(6) without time zone` -> `timestamp`). The full comment stays in the detail so the
/// popup can fit or ellipsize it to its current width; the same comment is carried for hover help
/// whenever the row cannot show it in full.
fn column_detail(table: &str, data_type: &str, comment: &str) -> (String, Option<String>) {
    let data_type = short_type(data_type);
    let full_comment = collapse_whitespace(comment);
    let mut parts: Vec<String> = Vec::new();
    if !data_type.is_empty() {
        parts.push(format!("[{data_type}]"));
    }
    if !table.is_empty() {
        parts.push(table.to_string());
    }
    if !full_comment.is_empty() {
        parts.push(format!("#{full_comment}"));
    }
    let detail = parts.join(" ");
    let tooltip = (!full_comment.is_empty()).then_some(full_comment);
    (detail, tooltip)
}

/// Reduce a catalog type string to the short lower-case base type shown in completion. Wrapper
/// types (`Nullable(...)`, `LowCardinality(...)`) are unwrapped, argument lists are dropped, and
/// SQL's multi-word aliases map to their everyday names.
fn short_type(data_type: &str) -> String {
    let mut current = data_type.trim();
    loop {
        let lower = current.to_ascii_lowercase();
        let inner = ["nullable(", "lowcardinality("]
            .into_iter()
            .find_map(|wrapper| {
                (lower.starts_with(wrapper) && lower.ends_with(')'))
                    .then(|| current.get(wrapper.len()..current.len() - 1).map(str::trim))
                    .flatten()
            });
        match inner {
            Some(inner) if !inner.is_empty() => current = inner,
            _ => break,
        }
    }
    let mut stripped = String::with_capacity(current.len());
    let mut depth = 0usize;
    for character in current.chars() {
        match character {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if depth == 0 => stripped.push(character),
            _ => {}
        }
    }
    let normalized = stripped
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    let base = match normalized.as_str() {
        "character varying" => "varchar",
        "national character varying" | "nchar varying" => "nvarchar",
        "national character" => "nchar",
        "character" => "char",
        "bit varying" => "varbit",
        "double precision" => "double",
        "timestamp without time zone" => "timestamp",
        "timestamp with time zone" => "timestamptz",
        "time without time zone" => "time",
        "time with time zone" => "timetz",
        other => other.split_whitespace().next().unwrap_or(""),
    };
    if base.ends_with("[]") {
        "array".to_string()
    } else {
        base.to_string()
    }
}

/// The muted detail after a table's completion label: the table's comment, or the database name
/// when the table comes from another loaded database the caret did not qualify (the name is what
/// tells those tables apart), when the comment is empty, or when the engine reports none. The full
/// comment stays in the detail (the popup ellipsizes it to fit) and is carried for hover help.
fn table_detail(
    comment: Option<&str>,
    database: &str,
    show_database: bool,
) -> (String, Option<String>) {
    if !show_database && let Some(comment) = comment {
        let full = collapse_whitespace(comment);
        if !full.is_empty() {
            return (full.clone(), Some(full));
        }
    }
    (database.to_string(), None)
}

/// `text` collapsed onto one line (a comment may hold newlines or tabs).
fn collapse_whitespace(text: &str) -> String {
    let mut collapsed = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !collapsed.is_empty() {
            collapsed.push(' ');
        }
        collapsed.push_str(word);
    }
    collapsed
}

/// The completion label for a possibly schema-qualified object name. Under a selected schema the
/// bare name is shown (and inserted), so accepting a suggestion does not append the schema.
fn display_name(name: &str, schema: Option<&str>) -> String {
    if let Some(schema) = schema
        && let Some((prefix, object)) = name.split_once('.')
        && !prefix.is_empty()
        && !object.is_empty()
        && prefix.eq_ignore_ascii_case(schema)
    {
        return object.to_string();
    }
    name.to_string()
}

fn quote_table_completion(name: &str, dialect: DriverDialect) -> String {
    match name.split_once('.') {
        Some((schema, object)) => format!(
            "{}.{}",
            quote_identifier_if_needed(schema, dialect),
            quote_identifier_if_needed(object, dialect)
        ),
        None => quote_identifier_if_needed(name, dialect),
    }
}

fn quote_identifier_if_needed(name: &str, dialect: DriverDialect) -> String {
    let mut chars = name.chars();
    let simple = chars
        .next()
        .is_some_and(|ch| ch == '_' || ch.is_alphabetic())
        && chars.all(|ch| ch == '_' || ch == '$' || ch.is_alphanumeric());
    let folds_when_unquoted = match dialect {
        DriverDialect::Postgres => name.chars().any(char::is_uppercase),
        DriverDialect::Oracle => name.chars().any(char::is_lowercase),
        _ => false,
    };
    if simple
        && !folds_when_unquoted
        && !sql::keywords()
            .iter()
            .any(|keyword| keyword.eq_ignore_ascii_case(name))
    {
        name.to_string()
    } else {
        dialect.quote_identifier(name)
    }
}

/// Resolve a single-part qualifier (`alias` or `table` or `database`) to its referenced table.
fn resolve_qualified_table<'a>(
    context: &'a sql::SqlCompletionContext,
    qualifier: &str,
) -> Option<&'a sql::SqlTableRef> {
    context.tables.iter().find(|table| {
        table
            .alias
            .as_deref()
            .is_some_and(|alias| alias.eq_ignore_ascii_case(qualifier))
            || table.name.eq_ignore_ascii_case(qualifier)
    })
}

/// Whether a (possibly schema-qualified) catalog object name belongs to `schema`.
fn name_in_schema(name: &str, schema: &str) -> bool {
    name.split_once('.').is_some_and(|(prefix, object)| {
        !prefix.is_empty() && !object.is_empty() && prefix.eq_ignore_ascii_case(schema)
    })
}

fn completion_item(label: &str, detail: &str, kind: CompletionItemKind) -> CompletionItem {
    CompletionItem {
        label: label.to_string(),
        label_details: None,
        kind: Some(kind),
        detail: Some(detail.to_string()),
        ..Default::default()
    }
}

/// The range (in gpui's char-column positions) that accepting a completion must replace: the
/// identifier fragment from `context.prefix_start` up to the caret offset.
fn replacement_range(text: &Rope, context: &sql::SqlCompletionContext, offset: usize) -> Range {
    Range::new(
        text.offset_to_position(context.prefix_start),
        text.offset_to_position(offset),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_items(
        source: &CompletionSource,
        context: &sql::SqlCompletionContext,
    ) -> Vec<CompletionItem> {
        build_items_at(source, context, false)
    }

    #[test]
    fn snippets_are_offered_only_where_a_statement_starts() {
        let source = empty_catalog_source();
        let offered = |text: &str| {
            let dialect = DriverDialect::Mysql;
            let context = sql::completion_context(text, text.len(), dialect);
            let start = starts_statement(text, &context, dialect);
            let items = build_items_at(&source, &context, start);
            items
                .iter()
                .position(|item| item.kind == Some(CompletionItemKind::SNIPPET))
                .map(|snippet| {
                    items
                        .iter()
                        .position(|item| item.label == "SELECT")
                        .unwrap()
                        < snippet
                })
        };
        for text in ["sel", "SELECT 1;\n  sel", "-- nota\nsel"] {
            assert_eq!(offered(text), Some(true), "{text}");
        }
        for text in [
            "SELECT * FROM sel",
            "SELECT sel",
            "SELECT 1 FROM t WHERE sel",
            "-- sel",
            "'sel",
        ] {
            assert_eq!(offered(text), None, "{text}");
        }
    }

    #[test]
    fn replacement_range_covers_the_typed_identifier() {
        let sql = "SELECT * FROM ams";
        let context = crate::sql::completion_context(sql, sql.len(), DriverDialect::Mysql);
        let range = replacement_range(&Rope::from(sql), &context, sql.len());
        assert_eq!(range.start.line, 0);
        assert_eq!(range.start.character, "SELECT * FROM ".len() as u32);
        assert_eq!(range.end.character, sql.len() as u32);
    }

    #[test]
    fn replacement_range_is_empty_at_a_fresh_dot() {
        let sql = "SELECT t.";
        let context = crate::sql::completion_context(sql, sql.len(), DriverDialect::Mysql);
        let range = replacement_range(&Rope::from(sql), &context, sql.len());
        assert_eq!(range.start, range.end);
        assert_eq!(range.end.character, sql.len() as u32);
    }

    #[test]
    fn replacement_range_is_empty_after_a_clause_space() {
        let sql = "SELECT * FROM orders WHERE ";
        let context = crate::sql::completion_context(sql, sql.len(), DriverDialect::Mysql);
        assert_eq!(context.prefix, "");
        assert_eq!(context.prefix_start, sql.len());
        let range = replacement_range(&Rope::from(sql), &context, sql.len());
        assert_eq!(range.start, range.end);
        assert_eq!(range.end.character, sql.len() as u32);
    }

    #[test]
    fn redis_prefix_keeps_namespace_colons_and_skips_strings_and_comments() {
        let sql = "GET sys_dict:us";
        assert_eq!(
            redis_prefix(sql, sql.len()),
            Some(("sys_dict:us".to_string(), 4))
        );
        assert_eq!(redis_prefix("GET \"sys_dict:us\"", 16), None);
        assert_eq!(redis_prefix("# GET us", 8), None);
        assert_eq!(
            redis_prefix("JSON.GET", 8),
            Some(("json.get".to_string(), 0))
        );
    }

    fn redis_source(keys: &[&str]) -> CompletionSource {
        let mut catalog = CompletionCatalog::default();
        catalog.tables.insert(
            (0, "db0".to_string()),
            keys.iter().map(|key| key.to_string()).collect(),
        );
        CompletionSource::new(Arc::new(std::sync::RwLock::new(catalog))).with_scope(
            Some(0),
            Some("db0".into()),
            None,
            false,
            DriverDialect::Generic,
            true,
        )
    }

    #[test]
    fn redis_completion_offers_commands_and_keys() {
        let source = redis_source(&["user:1", "user:2"]);
        let response = redis_completion(&source, &Rope::from("GE"), 2);
        let CompletionResponse::Array(items) = response else {
            panic!("expected an array response");
        };
        assert_eq!(items.first().map(|item| item.label.as_str()), Some("GET"));
        let edit = match items
            .iter()
            .find(|item| item.label == "GET")
            .and_then(|item| item.text_edit.as_ref())
        {
            Some(CompletionTextEdit::Edit(edit)) => edit,
            other => panic!("expected an explicit text edit, got {other:?}"),
        };
        assert_eq!(edit.new_text, "GET");
        assert_eq!(edit.range.start.line, 0);
        assert_eq!(edit.range.start.character, 0);
        assert_eq!(edit.range.end.character, 2);

        let response = redis_completion(&source, &Rope::from("GET us"), 6);
        let CompletionResponse::Array(items) = response else {
            panic!("expected an array response");
        };
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert!(labels.contains(&"user:1"));
        assert!(labels.contains(&"user:2"));
    }

    fn schema_scope(schema: Option<&str>) -> CompletionScope {
        CompletionScope {
            connection_index: Some(0),
            database: Some("appdb".into()),
            schema: schema.map(str::to_string),
            supports_schemas: true,
            dialect: DriverDialect::Generic,
            key_value: false,
        }
    }

    #[test]
    fn fresh_schema_table_position_offers_loaded_schemas_selected_first() {
        let mut catalog = CompletionCatalog::default();
        catalog.schemas.insert(
            (0, "appdb".into()),
            vec!["dbo".into(), "CyD".into(), "empty".into()],
        );
        let source = CompletionSource::new(Arc::new(std::sync::RwLock::new(catalog))).with_scope(
            Some(0),
            Some("appdb".into()),
            Some("CyD".into()),
            true,
            DriverDialect::SqlServer,
            false,
        );
        let labels =
            labels_for_dialect_text(&source, "SELECT * FROM ", 14, DriverDialect::SqlServer);
        assert_eq!(labels, vec!["CyD.", "dbo.", "[empty]."]);
    }

    #[test]
    fn schema_qualified_completion_keeps_schema_tables_bare_after_the_dot() {
        let mut catalog = CompletionCatalog::default();
        catalog.tables.insert(
            (0, "appdb".into()),
            vec!["CyD.Matriz".into(), "dbo.Users".into()],
        );
        let source = CompletionSource::new(Arc::new(std::sync::RwLock::new(catalog))).with_scope(
            Some(0),
            Some("appdb".into()),
            Some("CyD".into()),
            true,
            DriverDialect::SqlServer,
            false,
        );
        let labels =
            labels_for_dialect_text(&source, "SELECT * FROM CyD.", 19, DriverDialect::SqlServer);
        assert_eq!(labels, vec!["Matriz"]);
    }

    #[test]
    fn a_table_fragment_offers_the_table_with_its_schema() {
        let mut catalog = CompletionCatalog::default();
        catalog
            .schemas
            .insert((0, "appdb".into()), vec!["dbo".into(), "CyD".into()]);
        catalog.tables.insert(
            (0, "appdb".into()),
            vec!["dbo.Matriz".into(), "CyD.Matriz".into(), "dbo.Users".into()],
        );
        let source = CompletionSource::new(Arc::new(std::sync::RwLock::new(catalog))).with_scope(
            Some(0),
            Some("appdb".into()),
            Some("CyD".into()),
            true,
            DriverDialect::SqlServer,
            false,
        );
        let labels =
            |sql: &str| labels_for_dialect_text(&source, sql, sql.len(), DriverDialect::SqlServer);
        assert_eq!(
            labels("SELECT * FROM Mat"),
            vec!["CyD.Matriz", "dbo.Matriz"]
        );
        // The schema typed is not the selected one: it must not be repeated.
        assert_eq!(labels("SELECT * FROM dbo."), vec!["Users", "Matriz"]);
    }

    #[test]
    fn typed_schema_prefixes_are_offered_before_table_names_in_table_positions() {
        let mut catalog = CompletionCatalog::default();
        catalog.schemas.insert(
            (0, "appdb".into()),
            vec!["CyD".into(), "sales".into(), "empty".into()],
        );
        let source = CompletionSource::new(Arc::new(std::sync::RwLock::new(catalog))).with_scope(
            Some(0),
            Some("appdb".into()),
            Some("sales".into()),
            true,
            DriverDialect::SqlServer,
            false,
        );
        for sql in [
            "SELECT * FROM C",
            "SELECT * FROM users JOIN C",
            "UPDATE C",
            "INSERT INTO C",
            "DELETE FROM C",
        ] {
            let labels = labels_for_dialect_text(&source, sql, sql.len(), DriverDialect::SqlServer);
            assert_eq!(labels, vec!["CyD."], "{sql}");
        }
    }

    #[test]
    fn qualified_table_completion_preserves_dots_inside_object_names() {
        assert_eq!(
            quote_table_completion("CyD.Name.With.Dots", DriverDialect::SqlServer),
            "CyD.[Name.With.Dots]"
        );
    }

    #[test]
    fn identifier_quoting_preserves_names_that_engine_folding_would_change() {
        assert_eq!(
            quote_identifier_if_needed("CyD", DriverDialect::Postgres),
            "\"CyD\""
        );
        assert_eq!(
            quote_identifier_if_needed("sales", DriverDialect::Oracle),
            "\"sales\""
        );
        assert_eq!(
            quote_identifier_if_needed("Sales", DriverDialect::Oracle),
            "\"Sales\""
        );
        assert_eq!(
            quote_identifier_if_needed("SALES", DriverDialect::Oracle),
            "SALES"
        );
        assert_eq!(
            quote_identifier_if_needed("cyd", DriverDialect::Postgres),
            "cyd"
        );
    }

    fn table(database: Option<&str>, name: &str) -> sql::SqlTableRef {
        sql::SqlTableRef {
            database: database.map(str::to_string),
            name: name.to_string(),
            alias: None,
        }
    }

    #[test]
    fn catalog_target_qualifies_unqualified_tables_on_schema_engines() {
        let scope = schema_scope(Some("sales"));
        assert_eq!(
            catalog_target(&scope, &table(None, "orders")),
            Some(("appdb".into(), "sales.orders".into()))
        );
    }

    #[test]
    fn catalog_target_prefers_the_reference_schema_over_the_selected_one() {
        let scope = schema_scope(Some("sales"));
        assert_eq!(
            catalog_target(&scope, &table(Some("dbo"), "users")),
            Some(("appdb".into(), "dbo.users".into()))
        );
    }

    #[test]
    fn catalog_target_leaves_unqualified_tables_bare_without_a_schema() {
        let scope = schema_scope(None);
        assert_eq!(
            catalog_target(&scope, &table(None, "orders")),
            Some(("appdb".into(), "orders".into()))
        );
    }

    #[test]
    fn catalog_target_keeps_database_qualifiers_on_schema_less_engines() {
        let scope = CompletionScope {
            connection_index: Some(0),
            database: Some("default".into()),
            schema: None,
            supports_schemas: false,
            dialect: DriverDialect::Generic,
            key_value: false,
        };
        assert_eq!(
            catalog_target(&scope, &table(None, "orders")),
            Some(("default".into(), "orders".into()))
        );
        assert_eq!(
            catalog_target(&scope, &table(Some("other"), "orders")),
            Some(("other".into(), "orders".into()))
        );
    }

    #[test]
    fn name_in_schema_matches_the_prefix() {
        assert!(name_in_schema("dbo.users", "DBO"));
        assert!(!name_in_schema("sales.users", "dbo"));
        assert!(!name_in_schema("users", "dbo"));
    }

    #[test]
    fn display_name_strips_the_selected_schema_prefix() {
        assert_eq!(display_name("dbo.users", Some("DBO")), "users");
        // A name outside the selected schema keeps its qualified label.
        assert_eq!(display_name("sales.users", Some("dbo")), "sales.users");
        // Without a selected schema (or for an unqualified name) the name is unchanged.
        assert_eq!(display_name("dbo.users", None), "dbo.users");
        assert_eq!(display_name("users", Some("dbo")), "users");
    }

    /// A source with an empty catalog: only the built-in keywords and functions are offered, which
    /// is all the ordering test needs.
    fn empty_catalog_source_for(dialect: DriverDialect) -> CompletionSource {
        CompletionSource::new(Arc::new(std::sync::RwLock::new(
            CompletionCatalog::default(),
        )))
        .with_scope(Some(0), Some("appdb".into()), None, false, dialect, false)
    }

    fn empty_catalog_source() -> CompletionSource {
        empty_catalog_source_for(DriverDialect::Mysql)
    }

    /// A source whose catalog holds `tables`, and `columns` of `table`, in `appdb`.
    fn catalog_source(tables: &[&str], columns: &[(&str, &[&str])]) -> CompletionSource {
        let mut catalog = CompletionCatalog::default();
        catalog.tables.insert(
            (0, "appdb".to_string()),
            tables.iter().map(|table| table.to_string()).collect(),
        );
        for (table, names) in columns {
            catalog.columns.insert(
                (0, "appdb".to_string(), table.to_string()),
                names
                    .iter()
                    .map(|name| (name.to_string(), "int".to_string(), String::new()))
                    .collect(),
            );
        }
        CompletionSource::new(Arc::new(std::sync::RwLock::new(catalog))).with_scope(
            Some(0),
            Some("appdb".into()),
            None,
            false,
            DriverDialect::Mysql,
            false,
        )
    }

    /// [`catalog_source`] with the catalog's table comments filled in.
    fn catalog_source_with_comments(
        tables: &[&str],
        comments: &[(&str, &str)],
    ) -> CompletionSource {
        let source = catalog_source(tables, &[]);
        {
            let mut catalog = source.catalog.write().expect("completion catalog lock");
            for (table, comment) in comments {
                catalog.table_comments.insert(
                    (0, "appdb".to_string(), table.to_string()),
                    comment.to_string(),
                );
            }
        }
        source
    }

    fn labels_for(source: &CompletionSource, sql: &str) -> Vec<String> {
        labels_for_at(source, sql, sql.len())
    }

    fn labels_for_at(source: &CompletionSource, sql: &str, caret: usize) -> Vec<String> {
        let context = crate::sql::completion_context(sql, caret, DriverDialect::Mysql);
        build_items(source, &context)
            .into_iter()
            .map(|item| item.label)
            .collect()
    }

    /// The detail `source` offers for the item labelled `label`.
    fn detail_for(source: &CompletionSource, sql: &str, label: &str) -> Option<String> {
        let context = crate::sql::completion_context(sql, sql.len(), DriverDialect::Mysql);
        build_items(source, &context)
            .into_iter()
            .find(|item| item.label == label)
            .and_then(|item| item.detail)
    }

    /// The labels offered for `sql` at `caret` against `source` using `dialect`.
    fn labels_for_dialect_text(
        source: &CompletionSource,
        sql: &str,
        caret: usize,
        dialect: DriverDialect,
    ) -> Vec<String> {
        let context = crate::sql::completion_context(sql, caret, dialect);
        build_items(source, &context)
            .into_iter()
            .map(|item| item.label)
            .collect()
    }

    /// The labels offered for `sql` against an empty catalog of `dialect`: only the built-in
    /// keywords and functions.
    fn labels_for_dialect(dialect: DriverDialect, sql: &str) -> Vec<String> {
        labels_for_dialect_text(&empty_catalog_source_for(dialect), sql, sql.len(), dialect)
    }

    #[test]
    fn a_clause_keyword_leads_after_a_table_reference() {
        // Typing `w` after `FROM nps_node` listed the table's fields above WHERE; in that slot a
        // clause keyword comes next, so WHERE must lead.
        let source = catalog_source(
            &["nps_node"],
            &[(
                "nps_node",
                &["web_port", "password", "be_auto_white", "ssh_password"],
            )],
        );
        for sql in [
            "select * from nps_node w",
            "select * from nps_node n w",
            "select * from nps_node as n w",
        ] {
            let labels = labels_for(&source, sql);
            assert_eq!(
                labels.first().map(String::as_str),
                Some("WHERE"),
                "{sql}: {labels:?}"
            );
            assert!(
                !labels.iter().any(|label| label == "web_port"),
                "{sql}: fields of the table are not valid in a clause slot: {labels:?}"
            );
        }
        // After WHERE the table's fields still lead the keywords.
        let labels = labels_for(&source, "select * from nps_node where w");
        assert_eq!(
            labels.first().map(String::as_str),
            Some("web_port"),
            "{labels:?}"
        );
    }

    #[test]
    fn highlights_the_matched_characters_not_a_fixed_prefix() {
        // Typing `qty` in `tunnel_qty` highlighted `tun` because the menu defaulted to a fixed
        // prefix of the query's length; paint the characters that matched instead.
        assert_eq!(highlight_completion_label("qty", "tunnel_qty"), vec![7..10]);
        assert_eq!(
            highlight_completion_label("qty", "tunnel_online_qty"),
            vec![14..17]
        );
        // Loose subsequence matches highlight each matched character, merging adjacent hits.
        assert_eq!(
            highlight_completion_label("wsn", "wms_asn"),
            vec![0..1, 2..3, 6..7]
        );
        assert_eq!(highlight_completion_label("ord", "ORDER BY"), vec![0..3]);
        assert!(highlight_completion_label("", "ORDER BY").is_empty());
        assert!(highlight_completion_label("zzz", "ORDER BY").is_empty());
    }

    #[test]
    fn a_fresh_statement_leads_with_select() {
        // The issue #58 report: typing `se` in an empty editor must lead with SELECT, not the
        // functions and keywords that merely share the prefix.
        let source = empty_catalog_source();
        let labels = labels_for(&source, "se");
        assert_eq!(
            labels.first().map(String::as_str),
            Some("SELECT"),
            "{labels:?}"
        );
    }

    #[test]
    fn a_table_is_found_by_any_part_of_its_name() {
        let source = catalog_source(&["wms_asn", "users"], &[]);
        // `as` is inside `wms_asn`, so the table is offered rather than filtered away...
        let labels = labels_for(&source, "SELECT * FROM as");
        assert!(labels.iter().any(|label| label == "wms_asn"), "{labels:?}");

        // ...and a loose subsequence still finds it (w…s…n).
        let labels = labels_for(&source, "SELECT * FROM wsn");
        assert_eq!(
            labels.first().map(String::as_str),
            Some("wms_asn"),
            "{labels:?}"
        );

        // An identifier that shares nothing with the name is not offered.
        let labels = labels_for(&source, "SELECT * FROM zzz");
        assert!(!labels.iter().any(|label| label == "wms_asn"), "{labels:?}");
    }

    #[test]
    fn a_tables_comment_takes_the_place_of_the_database_name() {
        // Issue #95: every table of the editor's own database showed the same database name after
        // it, which said nothing about the table. The comment does.
        let source = catalog_source_with_comments(
            &["work_order", "work_order_bom"],
            &[("work_order", "工单主表")],
        );
        assert_eq!(
            detail_for(&source, "SELECT * FROM work_", "work_order").as_deref(),
            Some("工单主表")
        );
        // A table without a comment keeps the database name as its detail.
        assert_eq!(
            detail_for(&source, "SELECT * FROM work_", "work_order_bom").as_deref(),
            Some("appdb")
        );
        // A blank comment is no comment at all.
        assert_eq!(table_detail(Some("  "), "appdb", false).0, "appdb");
    }

    #[test]
    fn a_table_of_another_database_keeps_the_database_name() {
        let mut catalog = CompletionCatalog::default();
        catalog
            .tables
            .insert((0, "appdb".to_string()), vec!["orders".to_string()]);
        catalog
            .tables
            .insert((0, "archive".to_string()), vec!["orders_2020".to_string()]);
        catalog.table_comments.insert(
            (0, "archive".to_string(), "orders_2020".to_string()),
            "旧订单".to_string(),
        );
        let source = CompletionSource::new(Arc::new(std::sync::RwLock::new(catalog))).with_scope(
            Some(0),
            Some("appdb".into()),
            None,
            false,
            DriverDialect::Mysql,
            false,
        );
        // Another database's table is told apart by its database name...
        assert_eq!(
            detail_for(&source, "SELECT * FROM orders_", "orders_2020").as_deref(),
            Some("archive")
        );
        // ...unless the caret names that database, where the comment says more.
        assert_eq!(
            detail_for(&source, "SELECT * FROM archive.orders_", "orders_2020").as_deref(),
            Some("旧订单")
        );
    }

    #[test]
    fn a_long_column_comment_is_truncated_with_a_full_tooltip() {
        let mut catalog = CompletionCatalog::default();
        catalog
            .tables
            .insert((0, "appdb".to_string()), vec!["orders".to_string()]);
        catalog.columns.insert(
            (0, "appdb".to_string(), "orders".to_string()),
            vec![(
                "data_scope".to_string(),
                "character varying(200)".to_string(),
                "数据范围 (1: 全部数据权限 2: 自定义数据权限)".to_string(),
            )],
        );
        let source = CompletionSource::new(Arc::new(std::sync::RwLock::new(catalog))).with_scope(
            Some(0),
            Some("appdb".into()),
            None,
            false,
            DriverDialect::Mysql,
            false,
        );
        let sql = "SELECT * FROM orders WHERE ";
        let context = crate::sql::completion_context(sql, sql.len(), DriverDialect::Mysql);
        let item = build_items(&source, &context)
            .into_iter()
            .find(|item| item.label == "data_scope")
            .expect("the field is offered");
        let detail = item.detail.expect("field detail");
        assert_eq!(
            detail,
            "[varchar] orders #数据范围 (1: 全部数据权限 2: 自定义数据权限)"
        );
        let Some(Documentation::String(tooltip)) = item.documentation else {
            panic!("a comment must be carried for its hover tooltip");
        };
        assert_eq!(tooltip, "数据范围 (1: 全部数据权限 2: 自定义数据权限)");
    }

    #[test]
    fn a_long_or_multiline_comment_is_collapsed() {
        assert_eq!(collapse_whitespace("  工单\n主表   20 "), "工单 主表 20");
    }

    #[test]
    fn after_from_lists_only_the_current_databases_tables_and_views() {
        let mut catalog = CompletionCatalog::default();
        catalog.tables.insert(
            (0, "appdb".to_string()),
            vec!["orders".to_string(), "v_orders".to_string()],
        );
        catalog
            .tables
            .insert((0, "archive".to_string()), vec!["orders_2020".to_string()]);
        catalog
            .view_tables
            .insert((0, "appdb".to_string(), "v_orders".to_string()));
        let source = CompletionSource::new(Arc::new(std::sync::RwLock::new(catalog))).with_scope(
            Some(0),
            Some("appdb".into()),
            None,
            false,
            DriverDialect::Mysql,
            false,
        );
        let sql = "SELECT * FROM ";
        let context = crate::sql::completion_context(sql, sql.len(), DriverDialect::Mysql);
        assert_eq!(context.kind, crate::sql::SqlCompletionKind::Table);
        let items = build_items(&source, &context);
        let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
        assert_eq!(labels, vec!["orders", "v_orders"], "{labels:?}");
        let kind_of = |label: &str| {
            items
                .iter()
                .find(|item| item.label == label)
                .and_then(|item| item.kind)
        };
        assert_eq!(kind_of("orders"), Some(CompletionItemKind::CLASS));
        assert_eq!(kind_of("v_orders"), Some(CompletionItemKind::INTERFACE));
    }

    #[test]
    fn a_field_detail_shows_the_short_type_table_and_comment() {
        let (detail, tooltip) =
            column_detail("public.gen_table", "character varying(200)", "表名称");
        assert_eq!(detail, "[varchar] public.gen_table #表名称");
        assert_eq!(tooltip.as_deref(), Some("表名称"));
        let (detail, tooltip) = column_detail("orders", "bigint(20)", "");
        assert_eq!(detail, "[bigint] orders");
        assert_eq!(tooltip, None);

        let long = format!("{}\n{}", "字".repeat(40), "tail");
        let (detail, tooltip) = column_detail("orders", "varchar(10)", &long);
        let comment = collapse_whitespace(&long);
        assert_eq!(detail, format!("[varchar] orders #{comment}"));
        assert!(!detail.contains('\n'), "{detail}");
        assert_eq!(tooltip.as_deref(), Some(comment.as_str()));
    }

    #[test]
    fn short_types_keep_only_the_base_name() {
        assert_eq!(short_type("character varying(200)"), "varchar");
        assert_eq!(short_type("CHARACTER VARYING"), "varchar");
        assert_eq!(short_type("varchar(255)"), "varchar");
        assert_eq!(short_type("bigint(20)"), "bigint");
        assert_eq!(short_type("double(10,2)"), "double");
        assert_eq!(short_type("timestamp(6) without time zone"), "timestamp");
        assert_eq!(short_type("timestamp(6) with time zone"), "timestamptz");
        assert_eq!(short_type("timestamp without time zone"), "timestamp");
        assert_eq!(short_type("Nullable(Decimal(18, 2))"), "decimal");
        assert_eq!(short_type("INT UNSIGNED"), "int");
        assert_eq!(short_type(""), "");
    }

    #[test]
    fn prepare_items_keeps_labels_plain_and_anchors_the_edit() {
        let field = completion_item("order_no", "[int] orders", CompletionItemKind::FIELD);
        let keyword = completion_item("ORDER", "keyword", CompletionItemKind::KEYWORD);
        let mut items = vec![field, keyword];
        let range = lsp_types::Range::new(
            lsp_types::Position::new(0, 0),
            lsp_types::Position::new(0, 2),
        );
        prepare_items(&mut items, range);
        assert_eq!(items[0].label, "order_no");
        assert_eq!(items[1].label, "ORDER");
        for (item, plain) in items.iter().zip(["order_no", "ORDER"]) {
            match item.text_edit.as_ref() {
                Some(CompletionTextEdit::Edit(edit)) => assert_eq!(edit.new_text, plain),
                other => panic!("expected explicit edit, got {other:?}"),
            }
        }
    }

    #[test]
    fn the_everyday_keyword_leads_the_table_names() {
        // Navicat's order: what the user is writing leads the objects.
        let source = catalog_source(&["sequence", "user_search"], &[]);
        let labels = labels_for(&source, "SELECT * FROM se");
        assert_eq!(
            labels.first().map(String::as_str),
            Some("SELECT"),
            "`se` must lead with SELECT, not the `sequence` table: {labels:?}"
        );
        let table = labels.iter().position(|label| label == "sequence");
        let keyword = labels.iter().position(|label| label == "SEED");
        assert!(
            matches!((table, keyword), (Some(table), Some(keyword)) if table < keyword),
            "the table names follow the everyday keywords: {labels:?}"
        );
    }

    #[test]
    fn a_field_of_the_statements_own_table_leads_the_keywords() {
        // `WHERE orde` on an `orders` table: the column is what the caret is asking for, so the
        // `ORDER` keyword must not take its place.
        let source = catalog_source(&["orders"], &[("orders", &["order_no", "status"])]);
        let labels = labels_for(&source, "SELECT * FROM orders WHERE orde");
        assert_eq!(
            labels.first().map(String::as_str),
            Some("order_no"),
            "{labels:?}"
        );
        let column = labels.iter().position(|label| label == "order_no");
        let keyword = labels.iter().position(|label| label == "ORDER");
        assert!(
            matches!((column, keyword), (Some(column), Some(keyword)) if column < keyword),
            "the statement's own fields lead the keywords: {labels:?}"
        );
    }

    #[test]
    fn every_matching_field_leads_keywords_even_when_the_fragment_is_inside_the_name() {
        let source = catalog_source(
            &["gen_table"],
            &[(
                "gen_table",
                &[
                    "table_id",
                    "table_name",
                    "table_comment",
                    "sub_table_name",
                    "sub_table_fk_name",
                    "class_name",
                ],
            )],
        );
        let labels = labels_for(&source, "SELECT * FROM gen_table WHERE tab");
        for field in [
            "table_id",
            "table_name",
            "table_comment",
            "sub_table_name",
            "sub_table_fk_name",
        ] {
            assert!(labels.iter().any(|label| label == field), "{labels:?}");
        }
        let keyword = labels
            .iter()
            .position(|label| label == "TABLE")
            .expect("TABLE keyword");
        for field in [
            "table_id",
            "table_name",
            "table_comment",
            "sub_table_name",
            "sub_table_fk_name",
        ] {
            let field = labels
                .iter()
                .position(|label| label == field)
                .expect("field offered");
            assert!(field < keyword, "{field} < {keyword}: {labels:?}");
        }
    }

    #[test]
    fn multi_word_common_commands_are_offered() {
        let source = empty_catalog_source();
        let labels = labels_for(&source, "SELECT * FROM users ORD");
        assert!(labels.contains(&"ORDER".to_string()), "{labels:?}");
        assert!(labels.contains(&"ORDER BY".to_string()), "{labels:?}");

        let labels = labels_for(&source, "SELECT * FROM users GRO");
        assert!(labels.contains(&"GROUP".to_string()), "{labels:?}");
        assert!(labels.contains(&"GROUP BY".to_string()), "{labels:?}");

        let labels = labels_for(&source, "SELECT * FROM users LEF");
        assert!(labels.contains(&"LEFT JOIN".to_string()), "{labels:?}");
        assert!(
            labels.contains(&"LEFT OUTER JOIN".to_string()),
            "{labels:?}"
        );

        let labels = labels_for(&source, "SELECT * FROM users UNIO");
        assert!(labels.contains(&"UNION ALL".to_string()), "{labels:?}");
    }

    #[test]
    fn a_multi_word_command_does_not_duplicate_a_word_already_after_the_caret() {
        let source = empty_catalog_source();
        let sql = "SELECT * FROM users u ORD BY id";
        let labels = labels_for_at(&source, sql, "SELECT * FROM users u ORD".len());
        assert_eq!(labels.first().map(String::as_str), Some("ORDER"));
        assert!(!labels.contains(&"ORDER BY".to_string()), "{labels:?}");

        let sql = "SELECT * FROM users u LEF JOIN orders o";
        let labels = labels_for_at(&source, sql, "SELECT * FROM users u LEF".len());
        assert_eq!(labels.first().map(String::as_str), Some("LEFT"));
        assert!(!labels.contains(&"LEFT JOIN".to_string()), "{labels:?}");

        let sql = "CREATE TABLE t (id INT PRIM KEY)";
        let labels = labels_for_at(&source, sql, "CREATE TABLE t (id INT PRIM".len());
        assert_eq!(labels.first().map(String::as_str), Some("PRIMARY"));
        assert!(!labels.contains(&"PRIMARY KEY".to_string()), "{labels:?}");
    }

    #[test]
    fn dialect_keywords_are_offered_for_their_engine() {
        let labels = labels_for_dialect(DriverDialect::SqlServer, "SELECT * FROM users BEG");
        assert!(labels.contains(&"BEGIN TRY".to_string()), "{labels:?}");
        let labels = labels_for_dialect(DriverDialect::SqlServer, "SELECT * FROM users STA");
        assert!(labels.contains(&"STATISTICS IO".to_string()), "{labels:?}");

        let labels = labels_for_dialect(DriverDialect::Postgres, "SELECT * FROM users ON");
        assert!(labels.contains(&"ON CONFLICT".to_string()), "{labels:?}");

        let labels = labels_for_dialect(DriverDialect::Mysql, "SELECT * FROM users DUPLI");
        assert!(labels.contains(&"DUPLICATE KEY".to_string()), "{labels:?}");

        let labels = labels_for_dialect(DriverDialect::Oracle, "SELECT * FROM users ORD");
        assert!(
            labels.contains(&"ORDER SIBLINGS BY".to_string()),
            "{labels:?}"
        );
    }

    #[test]
    fn a_backtick_qualified_table_offers_its_fields() {
        let mut catalog = CompletionCatalog::default();
        catalog
            .tables
            .insert((0, "appdb".to_string()), vec!["orders".to_string()]);
        catalog
            .tables
            .insert((0, "test2".to_string()), vec!["sys_role".to_string()]);
        catalog.columns.insert(
            (0, "test2".to_string(), "sys_role".to_string()),
            vec![(
                "role_id".to_string(),
                "bigint(20)".to_string(),
                String::new(),
            )],
        );
        let source = CompletionSource::new(Arc::new(std::sync::RwLock::new(catalog))).with_scope(
            Some(0),
            Some("appdb".into()),
            None,
            false,
            DriverDialect::Mysql,
            false,
        );
        let labels = labels_for(&source, "SELECT * FROM `test2`.`sys_role` WHERE ");
        assert_eq!(
            labels.first().map(String::as_str),
            Some("role_id"),
            "{labels:?}"
        );
    }

    #[test]
    fn a_qualified_table_falls_back_to_the_selected_schema() {
        // A database/schema qualifier that does not exist (or a MySQL-style backtick qualifier on
        // a PostgreSQL connection) should still find the table in the selected schema instead of
        // leaving the popup without fields.
        let source = schema_source_with_columns("public.sys_role", "role_id");
        for sql in [
            "SELECT * FROM \"test2\".\"sys_role\" WHERE ",
            "SELECT * FROM `test2`.`sys_role` WHERE ",
        ] {
            let labels = labels_for_dialect_text(&source, sql, sql.len(), DriverDialect::Postgres);
            assert_eq!(
                labels.first().map(String::as_str),
                Some("role_id"),
                "{sql}: {labels:?}"
            );
        }
    }

    #[test]
    fn an_unknown_database_qualifier_falls_back_to_the_editors_database() {
        let source = catalog_source(&["sys_role"], &[("sys_role", &["role_id"])]);
        let labels = labels_for(&source, "SELECT * FROM `other`.`sys_role` WHERE ");
        assert_eq!(
            labels.first().map(String::as_str),
            Some("role_id"),
            "{labels:?}"
        );
    }

    fn schema_source_with_columns(table_key: &str, column: &str) -> CompletionSource {
        let mut catalog = CompletionCatalog::default();
        catalog
            .tables
            .insert((0, "appdb".to_string()), vec![table_key.to_string()]);
        catalog.columns.insert(
            (0, "appdb".to_string(), table_key.to_string()),
            vec![(column.to_string(), "bigint".to_string(), String::new())],
        );
        CompletionSource::new(Arc::new(std::sync::RwLock::new(catalog))).with_scope(
            Some(0),
            Some("appdb".into()),
            Some("public".into()),
            true,
            DriverDialect::Postgres,
            false,
        )
    }

    #[test]
    fn whitespace_after_a_clause_keyword_offers_fields_before_keywords() {
        let source = catalog_source(&["orders"], &[("orders", &["order_no", "status"])]);
        let labels = labels_for(&source, "SELECT * FROM orders WHERE ");
        assert_eq!(
            labels.first().map(String::as_str),
            Some("order_no"),
            "{labels:?}"
        );
        assert_eq!(
            labels.get(1).map(String::as_str),
            Some("status"),
            "{labels:?}"
        );
        let column = labels.iter().position(|label| label == "order_no");
        let keyword = labels.iter().position(|label| label == "SELECT");
        assert!(
            matches!((column, keyword), (Some(column), Some(keyword)) if column < keyword),
            "fields must lead system keywords after a clause space: {labels:?}"
        );
    }

    #[test]
    fn a_keyword_outranks_a_function_family_sharing_its_prefix() {
        let source = empty_catalog_source();
        let sql = "SELECT * FROM fro";
        let context = crate::sql::completion_context(sql, sql.len(), DriverDialect::Mysql);
        let labels: Vec<String> = build_items(&source, &context)
            .into_iter()
            .map(|item| item.label)
            .collect();
        let from = labels.iter().position(|label| label == "FROM");
        let base64 = labels.iter().position(|label| label == "FROM_BASE64");
        assert!(
            matches!(from, Some(from) if matches!(base64, Some(base64) if from < base64)),
            "the FROM keyword must sort before FROM_BASE64: {labels:?}"
        );
    }

    #[test]
    fn sqlserver_builtin_functions_are_offered() {
        // Typing a T-SQL function's prefix must offer it, exactly like a MySQL function.
        let labels = labels_for_dialect(DriverDialect::SqlServer, "SELECT getdat");
        assert_eq!(
            labels.first().map(String::as_str),
            Some("GETDATE"),
            "{labels:?}"
        );
    }

    #[test]
    fn sqlite_builtin_functions_are_offered() {
        let labels = labels_for_dialect(DriverDialect::Sqlite, "SELECT strft");
        assert_eq!(
            labels.first().map(String::as_str),
            Some("STRFTIME"),
            "{labels:?}"
        );
    }

    #[test]
    fn a_common_keyword_leads_the_words_that_share_its_prefix() {
        let source = empty_catalog_source();
        // The curated list's order decides between two everyday keywords...
        let sql = "SELECT * se";
        let context = crate::sql::completion_context(sql, sql.len(), DriverDialect::Mysql);
        let labels: Vec<String> = build_items(&source, &context)
            .into_iter()
            .map(|item| item.label)
            .collect();
        assert_eq!(
            labels.first().map(String::as_str),
            Some("SELECT"),
            "`se` must lead with SELECT, not SET: {labels:?}"
        );

        // ...and between an everyday keyword and the rest of the language.
        let sql = "SELECT * fr";
        let context = crate::sql::completion_context(sql, sql.len(), DriverDialect::Mysql);
        let labels: Vec<String> = build_items(&source, &context)
            .into_iter()
            .map(|item| item.label)
            .collect();
        assert_eq!(
            labels.first().map(String::as_str),
            Some("FROM"),
            "`fr` must lead with FROM, not FRAME_ROW/FREE/FREEZE: {labels:?}"
        );
        // The rest of the family follows, closest first: the fewest extra characters to type.
        let position = |label: &str| {
            labels
                .iter()
                .position(|candidate| candidate == label)
                .unwrap_or_else(|| panic!("{label} is offered for `fr`: {labels:?}"))
        };
        assert!(
            position("FREE") < position("FREEZE") && position("FREEZE") < position("FRAME_ROW"),
            "the closer match leads within the group: {labels:?}"
        );
    }
}
