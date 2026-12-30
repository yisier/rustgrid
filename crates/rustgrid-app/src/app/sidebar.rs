use super::*;
use gpui::HitboxBehavior;
use gpui_kit::component::Sizable;
use gpui_kit::component::spinner::Spinner;

/// The connection status shown by a tree row, reduced to what rendering needs.
enum TreeStatus {
    Connected,
    Connecting,
    Disconnected,
}

/// A lightweight, owned snapshot of one connection for rendering the tree. `AppView` keeps the
/// real `ConnectionNode`; the snapshot only clones names and flags, never passwords.
struct TreeConnection {
    index: usize,
    /// The connection profile's id, used to place the row in the persisted tree layout.
    id: String,
    name: String,
    /// The engine's icon asset path and how it is drawn, from the driver's descriptor.
    icon: &'static str,
    icon_style: DriverIconStyle,
    /// Whether the engine has stored routines; when false the Functions category is hidden.
    supports_routines: bool,
    /// Whether the engine has sequences; when false the Sequences category is hidden.
    supports_sequences: bool,
    /// Whether the engine has schemas; when false the flat category tree is used and the
    /// schema create/drop actions are not offered.
    supports_schemas: bool,
    /// Whether the connection supports `.rgbak` backup/restore; when false the Backups category is
    /// hidden (the MySQL driver's StarRocks compatibility mode turns this off).
    supports_backups: bool,
    /// Whether the engine is a key-value store (Redis): objects are keys with namespaces, so the
    /// tree shows namespace folders instead of table/view/function categories.
    supports_key_value: bool,
    /// Whether the engine is a document store (MongoDB): collections have no SQL views, so the
    /// Views category is hidden even though the driver lists collection views as tables.
    supports_documents: bool,
    status: TreeStatus,
    expanded: bool,
    /// The connection's environment colour, tinting this connection's whole subtree (参考 Navicat).
    color: Option<ConnectionColor>,
    databases: Loadable<Vec<TreeDatabase>>,
    /// Saved queries belonging to this connection, across all its databases.
    saved_queries: Vec<TreeSavedQuery>,
    /// Backup files and saved backup configurations belonging to this connection.
    backups: Vec<TreeBackup>,
}

struct TreeDatabase {
    index: usize,
    name: String,
    remark: Option<String>,
    opened: bool,
    expanded: bool,
    categories: CategoryExpansion,
    /// Per-schema category expansion for schema-qualified engines (keyed by schema name).
    schema_categories: BTreeMap<String, CategoryExpansion>,
    tables: Loadable<Rc<Vec<rustgrid_core::TableInfo>>>,
    routines: Loadable<Rc<Vec<RoutineInfo>>>,
    sequences: Loadable<Rc<Vec<rustgrid_core::SequenceInfo>>>,
    /// Schema names derived from the object names (`dbo`, `sales`, ...). Empty for engines whose
    /// objects are not schema-qualified (MySQL/SQLite), which then render categories directly.
    schemas: Vec<String>,
    expanded_schemas: BTreeSet<String>,
    opened_schemas: BTreeSet<String>,
    /// The key-value namespaces (Redis key prefixes) under this database.
    namespaces: Loadable<Vec<rustgrid_core::ObjectNamespace>>,
    /// Whether this snapshot was filtered by the tree's search box. While it is, only 表/视图
    /// categories are drawn, and only when they hold a matching object.
    searching: bool,
    /// Schema-aware drivers can show all schemas directly under the database.
    flat: bool,
}

impl TreeDatabase {
    /// Whether `category` is expanded in the flat tree or under one schema.
    fn category_expanded(&self, category: Category, schema: Option<&str>) -> bool {
        match schema {
            Some(schema) => self
                .schema_categories
                .get(schema)
                .is_some_and(|expanded| expanded.get(category)),
            None => self.categories.get(category),
        }
    }

    /// Whether `category` has a row to draw in this snapshot. Outside a search every category is
    /// shown; while searching, the tree only carries 表/视图 (the search covers connections,
    /// databases, schemas and tables, not routines/queries/backups) and only when `schema` holds a
    /// matching object of that kind.
    fn shows_category(&self, category: Category, schema: Option<&str>) -> bool {
        if !self.searching {
            return true;
        }
        let want_view = match category {
            Category::Tables => false,
            Category::Views => true,
            _ => return false,
        };
        match &self.tables {
            Loadable::Loaded(tables) => tables.iter().any(|table| {
                table_is_view(table) == want_view
                    && schema.is_none_or(|scope| table_schema(&table.name) == Some(scope))
            }),
            _ => false,
        }
    }
}

/// The schema prefix and bare object name of a schema-qualified object name
/// (`dbo.users` -> `(Some("dbo"), "users")`), borrowed from `name`.
fn tree_table_parts(name: &str) -> (Option<&str>, &str) {
    name.split_once('.')
        .filter(|(schema, object)| !schema.is_empty() && !object.is_empty())
        .map(|(schema, object)| (Some(schema), object))
        .unwrap_or((None, name))
}

/// The schema prefix of a schema-qualified name (`dbo` in `dbo.users`), without allocating.
fn table_schema(name: &str) -> Option<&str> {
    tree_table_parts(name).0
}

/// The bare leaf label of a schema-qualified name, borrowed from `name`.
fn table_display(name: &str) -> &str {
    tree_table_parts(name).1
}

fn table_is_view(table: &rustgrid_core::TableInfo) -> bool {
    matches!(table.kind, rustgrid_core::ObjectKind::View)
}

/// The navigation metadata of one table/view leaf. Its Enter action is derived from `table` in
/// [`TreePane::nav_open`] so skipped rows do not need their own closure.
fn table_nav_row(
    connection_index: usize,
    database_index: usize,
    table: &rustgrid_core::TableInfo,
    flat: bool,
) -> NavRow {
    let mut nav = NavRow::new(
        format!("tbl-{connection_index}-{database_index}-{}", table.name),
        if flat {
            table.name.clone()
        } else {
            table_display(&table.name).to_string()
        },
    );
    nav.table = Some((
        connection_index,
        database_index,
        table.name.clone(),
        table_is_view(table),
    ));
    nav
}

/// Split a schema-qualified object name (`dbo.users`) into `(schema, object)`.
pub(super) fn split_schema(name: &str) -> Option<(String, &str)> {
    name.split_once('.')
        .filter(|(schema, object)| !schema.is_empty() && !object.is_empty())
        .map(|(schema, object)| (schema.to_string(), object))
}

/// The distinct schema prefixes among a database's loaded tables/routines, merged with the schema
/// list loaded when the database was opened (so a freshly created empty schema still appears).
/// Read from the live node, not from a snapshot, so a search can see every object without cloning
/// the ones it will not show. Empty when no object is schema-qualified, which keeps schema-less
/// engines (MySQL/SQLite) on the flat database → category tree.
fn database_schemas(database: &DatabaseNode) -> Vec<String> {
    let mut names: BTreeSet<String> = BTreeSet::new();
    if let Loadable::Loaded(tables) = &database.tables {
        for table in tables.iter() {
            if let Some((schema, _)) = split_schema(&table.name) {
                names.insert(schema);
            }
        }
    }
    if let Loadable::Loaded(routines) = &database.routines {
        for routine in routines.iter() {
            if let Some((schema, _)) = split_schema(&routine.name) {
                names.insert(schema);
            }
        }
    }
    if let Loadable::Loaded(sequences) = &database.sequences {
        for sequence in sequences.iter() {
            if let Some((schema, _)) = split_schema(&sequence.name) {
                names.insert(schema);
            }
        }
    }
    let mut schemas: Vec<String> = names.into_iter().collect();
    if let Some(Loadable::Loaded(loaded)) = &database.schemas {
        for name in loaded {
            if !schemas.contains(name) {
                schemas.push(name.clone());
            }
        }
        schemas.sort();
    }
    schemas
}

/// The tree search box as a filter query: trimmed, lower-cased and with both path separators
/// folded to the `.` qualified object names use, so a pasted `schema/table` finds `schema.table`.
/// `None` while the box is empty (the tree is shown as saved).
pub(super) fn tree_search_query(text: &str) -> Option<String> {
    let query = text.trim().to_lowercase().replace(['/', '\\'], ".");
    (!query.is_empty()).then_some(query)
}

/// Whether a name contains the search query. `query` is already lower-cased by
/// [`tree_search_query`]; the name is folded here.
fn tree_search_matches(query: &str, name: &str) -> bool {
    name.to_lowercase().contains(query)
}

/// Whether a table row matches the search: its bare name, its schema-qualified catalog name
/// (`ORDER.ORDER_INFO`), its fully-qualified `database.schema.table` (`shop.ORDER.ORDER_INFO`), or
/// — for an engine whose tree has no schema level — `database.table`.
fn table_search_matches(query: &str, table: &rustgrid_core::TableInfo, database: &str) -> bool {
    let (schema, display) = tree_table_parts(&table.name);
    if tree_search_matches(query, display) || tree_search_matches(query, &table.name) {
        return true;
    }
    match schema {
        Some(schema) => tree_search_matches(query, &format!("{database}.{schema}.{display}")),
        None => tree_search_matches(query, &format!("{database}.{display}")),
    }
}

/// Whether a schema row matches the search: its own name or `database.schema`. Tables under a
/// matched schema also match through their qualified names, so a schema hit lists its objects.
fn schema_search_matches(query: &str, database: &str, schema: &str) -> bool {
    tree_search_matches(query, schema)
        || tree_search_matches(query, &format!("{database}.{schema}"))
}

/// A group's path inside the tree: its own name at the root, `outer.inner` when nested. The search
/// matches groups by this path, so a nested group is reachable by its qualified name.
fn join_group_path(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}.{name}")
    }
}

/// Record which group path holds each connection (`""` at the root), so a connection can also be
/// searched by its group-qualified name (`group.connection`, nested paths included).
fn collect_connection_group_paths(
    entries: &[GroupEntry],
    prefix: &str,
    out: &mut BTreeMap<String, String>,
) {
    for entry in entries {
        match entry {
            GroupEntry::Connection(id) => {
                out.insert(id.clone(), prefix.to_string());
            }
            GroupEntry::Group(group) => {
                let path = join_group_path(prefix, &group.name);
                collect_connection_group_paths(&group.children, &path, out);
            }
        }
    }
}

/// Whether a connection row matches by its group-qualified name (`group.connection`, with the whole
/// nested group path). A group name alone is handled by the group row, so this only adds the
/// qualified addressing of a connection inside a group.
fn qualified_connection_matches(query: &str, name: &str, group_path: Option<&str>) -> bool {
    group_path.is_some_and(|path| {
        !path.is_empty() && tree_search_matches(query, &format!("{path}.{name}"))
    })
}

/// Record the connections directly inside a group whose path matches the search, so a matched
/// group lists what it holds (like a matched connection lists its databases). A nested group's path
/// extends its ancestors' path, so a matched group surfaces the connections of its whole subtree.
fn collect_matched_group_connections(
    entries: &[GroupEntry],
    query: &str,
    prefix: &str,
    out: &mut BTreeSet<String>,
) {
    for entry in entries {
        if let GroupEntry::Group(group) = entry {
            let path = join_group_path(prefix, &group.name);
            if tree_search_matches(query, &path) {
                for child in &group.children {
                    if let GroupEntry::Connection(id) = child {
                        out.insert(id.clone());
                    }
                }
            }
            collect_matched_group_connections(&group.children, query, &path, out);
        }
    }
}

/// Whether `group` takes part in the filtered tree: its own path matches, a connection below it
/// survived the object filter, or a nested group takes part (the branch on the way to a match).
fn group_in_search(
    group: &ConnectionGroup,
    connection_visible: &dyn Fn(&str) -> bool,
    query: &str,
    parent_path: &str,
) -> bool {
    let path = join_group_path(parent_path, &group.name);
    if tree_search_matches(query, &path) {
        return true;
    }
    group.children.iter().any(|child| match child {
        GroupEntry::Connection(id) => connection_visible(id),
        GroupEntry::Group(nested) => group_in_search(nested, connection_visible, query, &path),
    })
}

/// One saved-query leaf shown under a database's Queries category in the connection tree.
struct TreeSavedQuery {
    /// The database folder the query belongs to, matching a `TreeDatabase`'s name.
    database: String,
    /// The schema folder the query was filed under, when it has one.
    schema: Option<String>,
    /// The query's display name.
    name: String,
    /// The index into `AppView::query_files`, used to open it.
    index: usize,
    /// The query list's selection key (`q:<path>`).
    key: String,
}

/// Which kind of backup entry a tree leaf stands for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TreeBackupKind {
    File,
    Config,
}

/// One backup file or saved configuration leaf under a database's Backups category.
struct TreeBackup {
    /// The database folder the backup belongs to, matching a `TreeDatabase`'s name.
    database: String,
    /// The entry's display name.
    name: String,
    /// Whether it is a `.rgbak` file or a saved configuration.
    kind: TreeBackupKind,
    /// The index into `AppView::backup_files` / `AppView::backup_configs`.
    index: usize,
    /// The backup list's selection key (`file:<name>` / `config:<name>`).
    key: String,
}

/// The tree row id of a backup entry. The kind letter keeps file and configuration indices apart
/// (both start at zero), and the database coordinates scope it like a query leaf.
fn backup_tree_id(connection_index: usize, database_index: usize, backup: &TreeBackup) -> String {
    let kind = match backup.kind {
        TreeBackupKind::File => 'f',
        TreeBackupKind::Config => 'c',
    };
    format!(
        "bak-{connection_index}-{database_index}-{kind}-{}",
        backup.index
    )
}

/// The tree's rendering snapshot. With `search` set, only the groups, connections, databases,
/// schemas and tables that match are kept (a name match on a branch keeps its immediate children
/// too, so the located node is not an empty row); `None` snapshots the tree exactly as it is saved.
fn snapshot_connections(app: &AppView, search: Option<&str>) -> Vec<TreeConnection> {
    let searching = search.is_some();
    let expansions = &app.tree_search_expansion;
    // A matched group lists the connections directly inside it, even when their own names (and
    // databases) do not match; a connection also matches its group-qualified name.
    let (group_paths, matched_group_connections) = match search {
        Some(query) => {
            let mut paths = BTreeMap::new();
            collect_connection_group_paths(&app.tree_layout, "", &mut paths);
            let mut matched = BTreeSet::new();
            collect_matched_group_connections(&app.tree_layout, query, "", &mut matched);
            (paths, matched)
        }
        None => (BTreeMap::new(), BTreeSet::new()),
    };
    app.connections
        .iter()
        .enumerate()
        .filter(|(_, node)| {
            app.active_workspace().is_none_or(|workspace| {
                workspace
                    .connection_ids
                    .iter()
                    .any(|id| id == &node.profile.id)
            })
        })
        .filter_map(|(index, node)| {
            let status = match &node.status {
                ConnectionStatus::Connected(_) => TreeStatus::Connected,
                ConnectionStatus::Connecting => TreeStatus::Connecting,
                ConnectionStatus::Disconnected => TreeStatus::Disconnected,
            };
            let key_value = app.driver_supports(index, DriverCapability::KeyValue);
            let name = node.profile.name.clone();
            let group_path = group_paths.get(&node.profile.id).map(String::as_str);
            // Whether the group holding this connection matched on its own name/path. The group row
            // then lists this connection as a child; it must not also expand into every database.
            let group_matched = search.is_some_and(|query| {
                group_path.is_some_and(|path| !path.is_empty() && tree_search_matches(query, path))
            });
            // The connection's own name (or its `group.connection` form) matched: its databases
            // stay as the match's direct children.
            let connection_matches = search.is_some_and(|query| {
                tree_search_matches(query, &name)
                    || (!group_matched && qualified_connection_matches(query, &name, group_path))
            });
            // The connection is a direct child of a matched group: it stays as the located group's
            // child, without opening to databases that did not match on their own.
            let in_matched_group =
                searching && matched_group_connections.contains(&node.profile.id);
            let databases = match &node.databases {
                Loadable::Idle => Loadable::Idle,
                Loadable::Loading => Loadable::Loading,
                Loadable::Failed(error) => Loadable::Failed(error.clone()),
                Loadable::Loaded(databases) => Loadable::Loaded(
                    databases
                        .iter()
                        .enumerate()
                        .filter_map(|(database_index, database)| {
                            let remark = app.database_remark(&node.profile.id, &database.name);
                            snapshot_database(
                                database,
                                database_index,
                                remark,
                                search,
                                key_value,
                                connection_matches,
                                index,
                                expansions,
                                app.lists_schemas_flat(index),
                            )
                        })
                        .collect::<Vec<TreeDatabase>>(),
                ),
            };
            // A connection with no database left under it is not part of the filtered tree — unless
            // its own name or its group matched, which keeps it as the located node.
            if searching
                && !connection_matches
                && !in_matched_group
                && !matches!(&databases, Loadable::Loaded(databases) if !databases.is_empty())
            {
                return None;
            }
            let default_expanded = connection_matches
                || matches!(&databases, Loadable::Loaded(databases) if !databases.is_empty());
            let expanded = if searching {
                expansions
                    .get(&format!("conn-{index}"))
                    .copied()
                    .unwrap_or(default_expanded)
            } else {
                node.expanded
            };
            let descriptor = app
                .registry
                .get(&node.profile.driver)
                .map(|driver| driver.descriptor());
            Some(TreeConnection {
                index,
                id: node.profile.id.clone(),
                name,
                icon: descriptor
                    .as_ref()
                    .map_or("icons/connection.svg", |descriptor| descriptor.icon),
                icon_style: descriptor
                    .as_ref()
                    .map_or(DriverIconStyle::Plain, |descriptor| descriptor.icon_style),
                supports_routines: app.driver_supports(index, DriverCapability::Routines),
                supports_sequences: app.driver_supports(index, DriverCapability::Sequences),
                supports_schemas: app.driver_supports(index, DriverCapability::Schemas),
                supports_backups: app.driver_supports_backup(index),
                supports_key_value: key_value,
                supports_documents: app.driver_supports(index, DriverCapability::Documents),
                status,
                expanded,
                color: app.connection_color(index),
                databases,
                saved_queries: app
                    .query_files
                    .iter()
                    .enumerate()
                    .filter(|(_, file)| file.connection_id == node.profile.id)
                    .map(|(index, file)| TreeSavedQuery {
                        database: file.database.clone(),
                        schema: file.schema.clone(),
                        name: file.name.clone(),
                        index,
                        key: query::query_file_key(file),
                    })
                    .collect(),
                backups: app
                    .backup_files
                    .iter()
                    .enumerate()
                    .filter(|(_, file)| file.connection_id == node.profile.id)
                    .map(|(index, file)| TreeBackup {
                        database: file.database.clone(),
                        name: file.name.clone(),
                        kind: TreeBackupKind::File,
                        index,
                        key: backup::backup_file_key(&file.name),
                    })
                    .chain(
                        app.backup_configs
                            .iter()
                            .enumerate()
                            .filter(|(_, config)| config.connection_id == node.profile.id)
                            .map(|(index, config)| TreeBackup {
                                database: config.database.clone(),
                                name: config.name.clone(),
                                kind: TreeBackupKind::Config,
                                index,
                                key: backup::backup_config_key(&config.name),
                            }),
                    )
                    .collect(),
            })
        })
        .collect()
}

/// One database of the snapshot. While the tree is filtered this returns `None` when neither the
/// database, one of its schemas/namespaces nor one of its tables matches; a kept node only carries
/// what survived and is expanded down to the match. `parent_matched` is a matching connection,
/// whose immediate children stay visible so the located connection is not an empty row.
/// Whether a schema row is expanded by default while the tree search filters the tree: its own
/// name matches, or it holds a table that survives the filter. The toggle handlers use this to
/// flip a schema's search-local expansion without recomputing the snapshot.
pub(super) fn search_schema_expanded_default(
    database: &DatabaseNode,
    database_name: &str,
    query: &str,
    schema: &str,
) -> bool {
    if schema_search_matches(query, database_name, schema) {
        return true;
    }
    let read_tables = database.expanded || database.opened;
    if !read_tables {
        return false;
    }
    // A bare-name search only reaches opened schemas; a qualified query reaches every loaded one.
    if !(query.contains('.') || database.opened_schemas.contains(schema)) {
        return false;
    }
    matches!(&database.tables, Loadable::Loaded(tables)
    if tables.iter().any(|table| {
        table_schema(&table.name) == Some(schema)
            && table_search_matches(query, table, database_name)
    }))
}

#[allow(clippy::too_many_arguments)]
fn snapshot_database(
    database: &DatabaseNode,
    index: usize,
    remark: Option<&str>,
    search: Option<&str>,
    key_value: bool,
    parent_matched: bool,
    connection_index: usize,
    expansions: &BTreeMap<String, bool>,
    flat: bool,
) -> Option<TreeDatabase> {
    let searching = search.is_some();
    let query = search.unwrap_or_default();
    let database_matches = searching
        && (tree_search_matches(query, &database.name)
            || remark.is_some_and(|text| tree_search_matches(query, text)));

    // Leaf tables are read when the database is expanded, and while searching for an opened
    // database even if it is collapsed: opening it already loaded the objects, and a hit expands
    // the branch again. A database that was never opened keeps its tables `Idle` — the search
    // never issues a catalog query of its own.
    let read_tables = database.expanded || (searching && !key_value && database.opened);
    // A bare name search only reaches the schemas the user has opened; tables in a schema that
    // was never opened are not search results. Merely expanding a schema (keyboard Right) is not
    // opening it — an expanded-only schema stays out of the search too. A qualified query
    // (`schema.table`) still reaches every loaded schema, and a schema-name match still brings its
    // tables (so typing the schema itself locates it). Schema-less engines (MySQL/SQLite) have no
    // such gate.
    let qualified_search = query.contains('.');
    let schema_is_searchable = |schema: &str| {
        flat || qualified_search
            || database.opened_schemas.contains(schema)
            || schema_search_matches(query, &database.name, schema)
    };
    let tables: Loadable<Rc<Vec<rustgrid_core::TableInfo>>> = if !read_tables {
        Loadable::Idle
    } else {
        match &database.tables {
            Loadable::Idle => Loadable::Idle,
            Loadable::Loading => Loadable::Loading,
            Loadable::Failed(error) => Loadable::Failed(error.clone()),
            Loadable::Loaded(tables) => {
                if !(searching && !key_value) {
                    // Share the loaded list instead of rebuilding it every frame: a database with
                    // thousands of tables must not be copied just to open the tree.
                    Loadable::Loaded(tables.clone())
                } else {
                    Loadable::Loaded(Rc::new(
                        tables
                            .iter()
                            .filter(|table| {
                                let (schema, _) = tree_table_parts(&table.name);
                                let matches = table_search_matches(query, table, &database.name)
                                    || (database_matches && schema.is_none());
                                // A schema-less engine's database is its schema, so a database
                                // match brings that schema's tables into the result.
                                matches && schema.is_none_or(schema_is_searchable)
                            })
                            .cloned()
                            .collect(),
                    ))
                }
            }
        }
    };
    // Routine leaves are only read when the Functions category is expanded (the tree search covers
    // tables, not routines).
    let routines = if database.expanded {
        match &database.routines {
            Loadable::Idle => Loadable::Idle,
            Loadable::Loading => Loadable::Loading,
            Loadable::Failed(error) => Loadable::Failed(error.clone()),
            Loadable::Loaded(routines) => Loadable::Loaded(routines.clone()),
        }
    } else {
        Loadable::Idle
    };
    let sequences = if database.expanded {
        match &database.sequences {
            Loadable::Idle => Loadable::Idle,
            Loadable::Loading => Loadable::Loading,
            Loadable::Failed(error) => Loadable::Failed(error.clone()),
            Loadable::Loaded(sequences) => Loadable::Loaded(sequences.clone()),
        }
    } else {
        Loadable::Idle
    };
    // Schema-less engines keep `schemas: None`; skip the table-name scan for them entirely so a
    // database with thousands of flat tables does not walk every name on each render.
    let mut schemas =
        if !flat && (database.opened || database.expanded) && database.schemas.is_some() {
            database_schemas(database)
        } else {
            Vec::new()
        };
    // A schema with no matching table is only kept while its own name (or `database.schema`)
    // matches, or its database's name did, which keeps the database's direct children.
    if searching && !database_matches {
        schemas.retain(|schema| {
            schema_search_matches(query, &database.name, schema)
                || matches!(&tables, Loadable::Loaded(tables)
                    if tables.iter().any(|table| table_schema(&table.name) == Some(schema.as_str())))
        });
    }
    let namespaces: Loadable<Vec<rustgrid_core::ObjectNamespace>> = match &database.namespaces {
        Loadable::Idle => Loadable::Idle,
        Loadable::Loading => Loadable::Loading,
        Loadable::Failed(error) => Loadable::Failed(error.clone()),
        Loadable::Loaded(namespaces) => Loadable::Loaded(
            namespaces
                .iter()
                .filter(|namespace| !searching || tree_search_matches(query, &namespace.name))
                .cloned()
                .collect(),
        ),
    };

    // A key-value database's tables are its keys; they are not tree rows, so a key match does not
    // keep a database (the key list narrows by namespace instead).
    let tables_match =
        !key_value && matches!(&tables, Loadable::Loaded(tables) if !tables.is_empty());
    let schemas_match = !schemas.is_empty();
    let namespaces_match =
        matches!(&namespaces, Loadable::Loaded(namespaces) if !namespaces.is_empty());
    if searching
        && !parent_matched
        && !database_matches
        && !tables_match
        && !schemas_match
        && !namespaces_match
    {
        return None;
    }

    let expanded = if searching {
        let default_expanded =
            database_matches || tables_match || schemas_match || namespaces_match;
        expansions
            .get(&format!("db-{connection_index}-{index}"))
            .copied()
            .unwrap_or(default_expanded)
    } else {
        database.expanded
    };
    let expanded_schemas = if searching {
        let default_schemas: BTreeSet<String> = schemas
            .iter()
            .filter(|schema| {
                schema_search_matches(query, &database.name, schema)
                    || matches!(&tables, Loadable::Loaded(tables)
                    if tables.iter().any(|table| {
                        table_schema(&table.name) == Some(schema.as_str())
                    }))
            })
            .cloned()
            .collect();
        schemas
            .iter()
            .filter(|schema| {
                expansions
                    .get(&format!("schema-{connection_index}-{index}-{schema}"))
                    .copied()
                    .unwrap_or(default_schemas.contains(*schema))
            })
            .cloned()
            .collect()
    } else {
        database.expanded_schemas.clone()
    };
    // Only 表/视图 are drawn while searching (see `shows_category`), and those open straight onto
    // their matches.
    let categories = if searching {
        CategoryExpansion {
            tables: true,
            views: true,
            ..database.categories
        }
    } else {
        database.categories
    };

    Some(TreeDatabase {
        index,
        name: database.name.clone(),
        remark: remark.map(str::to_string),
        opened: database.opened,
        expanded,
        categories,
        schema_categories: database.schema_categories.clone(),
        tables,
        routines,
        sequences,
        schemas,
        expanded_schemas,
        opened_schemas: database.opened_schemas.clone(),
        namespaces,
        searching,
        flat,
    })
}

/// What a tree row does when the keyboard expands, collapses or opens it.
type NavAction = Rc<dyn Fn(&mut TreePane, &mut Window, &mut Context<'_, TreePane>)>;

/// One drawn tree row, recorded by its renderer in draw order so keyboard navigation walks exactly
/// what is on screen (groups, connections, databases, schemas, categories and their objects).
#[derive(Clone)]
pub(super) struct NavRow {
    id: String,
    /// The visible name, for typing a name to jump to the row.
    label: String,
    /// Nesting level; a row's parent is the nearest row above it with a smaller depth.
    depth: usize,
    /// `Some(expanded)` for a row with children, `None` for a leaf.
    expanded: Option<bool>,
    /// Expand / collapse this row (Right / Left).
    toggle: Option<NavAction>,
    /// Open this row (Enter): its double-click action.
    open: Option<NavAction>,
    /// The table / view a table row stands for, so F2 knows what to rename.
    table: Option<(usize, usize, String, bool)>,
}

impl NavRow {
    fn new(id: String, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            depth: 0,
            expanded: None,
            toggle: None,
            open: None,
            table: None,
        }
    }

    /// A row with children: Right / Left expand and collapse it, and Enter does the same.
    fn branch(mut self, expanded: bool, toggle: NavAction) -> Self {
        self.expanded = Some(expanded);
        self.open = Some(toggle.clone());
        self.toggle = Some(toggle);
        self
    }

    fn opens(mut self, open: NavAction) -> Self {
        self.open = Some(open);
        self
    }
}

/// Every tree row is this tall (`h(px(22.0))` in the row renderers), so the virtual window can
/// convert a scroll offset into a flat row range and represent skipped rows with a spacer.
const TREE_ROW_HEIGHT: f32 = 22.0;
/// The scroll container's `py_1` padding above the first row.
const TREE_LIST_PADDING_Y: f32 = 4.0;
/// Rows rendered beyond each edge of the viewport so fast scrolling never shows a gap.
const TREE_RENDER_OVERSCAN: usize = 10;
/// Viewport height used before the scroll container has been laid out once.
const TREE_FALLBACK_VIEWPORT_HEIGHT: f32 = 800.0;

/// The flat row range to build elements for, from the content scroll offset and viewport height.
/// Every tree row is [`TREE_ROW_HEIGHT`] tall; the range includes [`TREE_RENDER_OVERSCAN`] rows on
/// each side so fast scrolling does not expose a gap before the next frame.
fn tree_visible_row_range(scroll_top: f32, viewport_height: f32) -> (usize, usize) {
    let viewport = if viewport_height > 0.0 {
        viewport_height
    } else {
        TREE_FALLBACK_VIEWPORT_HEIGHT
    };
    let scroll_top = (scroll_top - TREE_LIST_PADDING_Y).max(0.0);
    let first = (scroll_top / TREE_ROW_HEIGHT).floor() as usize;
    let visible = (viewport / TREE_ROW_HEIGHT).ceil() as usize + 2;
    let start = first.saturating_sub(TREE_RENDER_OVERSCAN);
    let end = first
        .saturating_add(visible)
        .saturating_add(TREE_RENDER_OVERSCAN);
    (start, end)
}

/// Whether the database row at `row_index` is built this frame. A database with expanded children
/// is always drawn in full: replacing it with a one-row spacer would drop its descendants from the
/// content height and snap the scroll offset back when the user scrolls past its row. A childless
/// database far outside the render window is skipped and covered by a fixed-height spacer instead.
fn database_row_is_rendered(has_children: bool, row_index: usize, window: (usize, usize)) -> bool {
    has_children || (row_index >= window.0 && row_index < window.1)
}

/// How long a pause ends a typed name: the next key starts a new one (Explorer-like). Shared with
/// the object list.
pub(super) const TYPEAHEAD_RESET: std::time::Duration = std::time::Duration::from_millis(1000);

/// The index of the parent of row `index`: the nearest row above it with a smaller depth.
fn nav_parent(depths: &[usize], index: usize) -> Option<usize> {
    let depth = *depths.get(index)?;
    (0..index)
        .rev()
        .find(|&candidate| depths[candidate] < depth)
}

/// The row a typed `prefix` jumps to: the first row after `current` (wrapping) whose label starts
/// with it, ignoring case. A one-letter prefix starts after the current row, so repeating a letter
/// cycles through the rows that begin with it; a longer prefix may stay on the current row.
pub(super) fn typeahead_target(
    labels: &[&str],
    current: Option<usize>,
    prefix: &str,
) -> Option<usize> {
    if labels.is_empty() || prefix.is_empty() {
        return None;
    }
    let prefix = prefix.to_lowercase();
    let start = match current {
        Some(index) if prefix.chars().count() == 1 => index + 1,
        Some(index) => index,
        None => 0,
    };
    (0..labels.len())
        .map(|offset| (start + offset) % labels.len())
        .find(|&index| labels[index].to_lowercase().starts_with(&prefix))
}

/// The row the tree's search box hands the keyboard to on Down / Up: the first / last table or view
/// result, so a found table is selected in one keystroke. When the filter only matched a branch
/// (no table row is drawn), it falls back to the first / last drawn row. `None` with no rows.
fn search_result_target(rows: &[NavRow], down: bool) -> Option<usize> {
    if rows.is_empty() {
        return None;
    }
    let mut tables = (0..rows.len()).filter(|&index| rows[index].table.is_some());
    let target = if down {
        tables.next()
    } else {
        tables.next_back()
    };
    target.or(Some(if down { 0 } else { rows.len() - 1 }))
}

impl TreePane {
    pub(super) fn new(app: WeakEntity<AppView>, cx: &mut Context<'_, Self>) -> Self {
        Self {
            app,
            scroll: ScrollHandle::new(),
            selected: None,
            selected_table: None,
            pending_reveal: None,
            reveal_epoch: 0,
            rename_row: None,
            group_renaming: false,
            focus: cx.focus_handle(),
            theme: Theme::dark(),
            visible_ids: Vec::new(),
            selection: BTreeSet::new(),
            nav_rows: Vec::new(),
            nav_build: std::cell::RefCell::new(Vec::new()),
            nav_depth: std::cell::Cell::new(0),
            row_bounds: Rc::new(std::cell::RefCell::new(std::collections::HashMap::new())),
            visible_row_range: std::cell::Cell::new((0, usize::MAX)),
            typeahead: String::new(),
            typeahead_at: None,
            searching: false,
            workspace_filtering: false,
            search_query: None,
            search_expansion: BTreeMap::new(),
            nav_generation: 0,
        }
    }

    /// Record `row` (drawn at the current depth) for keyboard navigation and return it wrapped so
    /// its window bounds are captured each frame. Call it before drawing the row's children.
    fn nav_row(&self, row: impl IntoElement, mut nav: NavRow) -> AnyElement {
        nav.depth = self.nav_depth.get();
        let id = nav.id.clone();
        self.nav_build.borrow_mut().push(nav);
        let bounds = self.row_bounds.clone();
        div()
            .w_full()
            .child(row)
            .on_children_prepainted(move |children, _window, _cx| {
                if let Some(row) = children.first() {
                    bounds.borrow_mut().insert(id.clone(), *row);
                }
            })
            .into_any_element()
    }

    /// Record a row's keyboard navigation metadata without building its element: used for rows
    /// outside the render window (their height is preserved by a spacer instead).
    fn record_nav_row(&self, mut nav: NavRow) {
        nav.depth = self.nav_depth.get();
        self.nav_build.borrow_mut().push(nav);
    }

    /// The navigation row a database row contributes, shared by its rendered row and its skipped
    /// placeholder so keyboard navigation walks every database.
    fn database_nav_row(&self, connection_index: usize, database: &TreeDatabase) -> NavRow {
        let nav_id = format!("db-{connection_index}-{}", database.index);
        let toggle_id = nav_id.clone();
        NavRow::new(nav_id, database.name.clone()).branch(
            database.expanded,
            Rc::new(move |this, _window, cx| this.activate_tree_id(&toggle_id, cx)),
        )
    }

    /// The flat row range to build elements for this frame, from the scroll offset and viewport.
    fn visible_row_range(&self) -> (usize, usize) {
        let scroll_top = -f32::from(self.scroll.offset().y);
        let viewport = f32::from(self.scroll.bounds().size.height);
        tree_visible_row_range(scroll_top, viewport)
    }

    /// Draw a row's children one level deeper.
    fn nested<R>(&self, draw: impl FnOnce() -> R) -> R {
        self.nav_depth.set(self.nav_depth.get() + 1);
        let result = draw();
        self.nav_depth.set(self.nav_depth.get() - 1);
        result
    }

    /// The index of the selected row in the last frame's rows.
    fn nav_index(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.nav_rows.iter().position(|row| &row.id == selected)
    }

    /// Drop a queued scroll-into-view and invalidate every delayed reveal correction. Called when
    /// the user scrolls the tree manually or when a new selection supersedes the old reveal.
    pub(super) fn cancel_reveal(&mut self) {
        self.reveal_epoch = self.reveal_epoch.wrapping_add(1);
        self.pending_reveal = None;
    }

    /// Select the nearest ancestor of `id` in the last drawn rows, e.g. after the object that row
    /// stood for was dropped. Returns the selected row's id and whether it is a connection/group
    /// row, which the caller must mirror into `AppView::tree_selection` (this must not update the
    /// app from inside its own update).
    pub(super) fn select_parent_of(
        &mut self,
        id: &str,
        cx: &mut Context<'_, Self>,
    ) -> Option<(String, bool)> {
        let index = self.nav_rows.iter().position(|row| row.id == id)?;
        let depths: Vec<usize> = self.nav_rows.iter().map(|row| row.depth).collect();
        let parent = nav_parent(&depths, index)?;
        let row = self.nav_rows.get(parent)?;
        let parent_id = row.id.clone();
        let selectable = list_ops::is_tree_selectable(&parent_id);
        self.selected = Some(parent_id.clone());
        self.selected_table = row.table.clone();
        self.cancel_reveal();
        self.reveal(&parent_id);
        self.nav_generation += 1;
        cx.notify();
        Some((parent_id, selectable))
    }

    /// Select row `index` from the keyboard: highlight it, keep the multi-selection in step and
    /// scroll it into view.
    fn nav_select(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(row) = self.nav_rows.get(index) else {
            return;
        };
        let id = row.id.clone();
        self.selected = Some(id.clone());
        self.selected_table = row.table.clone();
        self.cancel_reveal();
        // A selectable row (connection / group) becomes the single selection; any other row clears
        // the multi-selection. Only the tree redraws now; the rest of the app catches up once the
        // keys settle, so holding an arrow key stays smooth.
        if let Some(app) = self.app.upgrade() {
            let selectable = list_ops::is_tree_selectable(&id);
            app.update(cx, |app, _| {
                if selectable {
                    app.tree_selection.select_one(id.clone());
                } else {
                    app.tree_selection.clear();
                }
            });
        }
        // A keyboard move onto a query/backup leaf must also select that row in its list, or the
        // tree paints the cursor's leaf and the list's previous selection. Deferred: this runs
        // inside the tree's own update and the list selection updates the tree back.
        if (id.starts_with("bak-") || id.starts_with("qry-"))
            && let Some(app) = self.app.upgrade()
        {
            let leaf = id.clone();
            cx.defer(move |cx| {
                app.update(cx, |app, cx| {
                    app.sync_list_selection_for_tree_leaf(&leaf, cx);
                });
            });
        }
        self.reveal(&id);
        self.nav_generation += 1;
        let generation = self.nav_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NAV_SETTLE).await;
            let _ = this.update(cx, |tree, cx| {
                if tree.nav_generation == generation
                    && let Some(app) = tree.app.upgrade()
                {
                    app.update(cx, |_, cx| cx.notify());
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Move the selection by `delta` rows (clamped), or to the first row when nothing is selected.
    fn nav_move(&mut self, delta: isize, cx: &mut Context<'_, Self>) {
        if self.nav_rows.is_empty() {
            return;
        }
        let last = self.nav_rows.len() - 1;
        let next = match self.nav_index() {
            Some(index) => index.saturating_add_signed(delta).min(last),
            None => 0,
        };
        self.nav_select(next, cx);
    }

    /// Take the keyboard from the search box into the filtered rows: Down selects the first
    /// table/view result and Up the last, then the tree is focused so its arrows, Page Up/Down and
    /// Enter keep working. Rows come from the last frame, and only a filtered tree is entered.
    pub(super) fn focus_search_result(
        &mut self,
        down: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if !self.searching {
            return;
        }
        let Some(index) = search_result_target(&self.nav_rows, down) else {
            return;
        };
        self.nav_select(index, cx);
        window.focus(&self.focus, cx);
    }

    /// How many rows one Page Up / Page Down moves: a screenful, less one row of context.
    fn nav_page(&self) -> isize {
        let height = f32::from(self.scroll.bounds().size.height);
        ((height / 22.0).floor() as isize - 1).max(1)
    }

    /// Scroll the row `id` into view if the last frame drew it outside the visible area. A row
    /// skipped by the render window has no bounds yet; its position is derived from its flat
    /// navigation index so keyboard moves can bring it into the window.
    fn reveal(&self, id: &str) {
        if let Some(row) = self.row_bounds.borrow().get(id).copied() {
            ui::reveal_vertically(&self.scroll, row);
            return;
        }
        let Some(index) = self.nav_rows.iter().position(|row| row.id == id) else {
            return;
        };
        let viewport = f32::from(self.scroll.bounds().size.height);
        if viewport <= 0.0 {
            return;
        }
        let top = TREE_LIST_PADDING_Y + index as f32 * TREE_ROW_HEIGHT;
        let bottom = top + TREE_ROW_HEIGHT;
        let mut offset = self.scroll.offset();
        let current_top = -f32::from(offset.y);
        let current_bottom = current_top + viewport;
        if top < current_top {
            offset.y = px(-(top - TREE_LIST_PADDING_Y).max(0.0));
        } else if bottom > current_bottom {
            offset.y = px(-(bottom - viewport + TREE_LIST_PADDING_Y).max(0.0));
        } else {
            return;
        }
        let max_offset = self.scroll.max_offset().y;
        if max_offset < px(0.0) {
            offset.y = offset.y.max(max_offset);
        }
        self.scroll.set_offset(offset);
    }

    /// Put the tree's cursor on `id` and scroll it into view. Used by the tree's locate action: the
    /// row's path is expanded by `AppView` first, but the leaf itself may only appear once its
    /// database finishes loading, so the reveal is retried on every render until the row is drawn.
    pub(super) fn locate(
        &mut self,
        id: String,
        table: Option<(usize, usize, String, bool)>,
        cx: &mut Context<'_, Self>,
    ) {
        self.selected = Some(id.clone());
        self.selected_table = table;
        self.cancel_reveal();
        self.pending_reveal = Some(id);
        self.reveal_pending(cx);
        cx.notify();
    }

    /// Scroll a located row into view once it is part of the drawn rows, then reveal it again after
    /// this frame's prepaint publishes its bounds (a newly drawn row has none yet). The delayed
    /// correction only runs while the reveal is still current: a manual scroll or another
    /// selection bumps the epoch and cancels it.
    fn reveal_pending(&mut self, cx: &mut Context<'_, Self>) {
        let Some(id) = self.pending_reveal.clone() else {
            return;
        };
        // Another selection (a click, a keyboard move, a tab switch) cancels the pending reveal.
        if self.selected.as_deref() != Some(id.as_str()) {
            self.cancel_reveal();
            return;
        }
        if !self.nav_rows.iter().any(|row| row.id == id) {
            return;
        }
        self.pending_reveal = None;
        self.reveal(&id);
        let epoch = self.reveal_epoch;
        let reveal_id = id;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NAV_SETTLE).await;
            let _ = this.update(cx, |tree, cx| {
                // Another selection or a manual scroll in the meantime cancels the scroll.
                if tree.reveal_epoch == epoch
                    && tree.selected.as_deref() == Some(reveal_id.as_str())
                {
                    tree.reveal(&reveal_id);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Put the tree's cursor on a database row and scroll it into view. Used when a table/view tab
    /// is brought to the front: the tree must show the database the active tab belongs to, even
    /// when the user opened tables from several databases. Scrolling only happens when the cursor
    /// actually moves to a different row.
    pub(super) fn select_database(
        &mut self,
        connection_index: usize,
        database_index: usize,
        cx: &mut Context<'_, Self>,
    ) {
        let id = format!("db-{connection_index}-{database_index}");
        if self.selected.as_deref() == Some(id.as_str()) {
            return;
        }
        self.selected = Some(id.clone());
        self.selected_table = None;
        // The row may first be drawn (the connection was just expanded) by this frame, so queue
        // the reveal instead of scrolling immediately.
        self.cancel_reveal();
        self.pending_reveal = Some(id);
        self.reveal_pending(cx);
        cx.notify();
    }

    /// Right: expand a collapsed row, or step into an expanded row's first child.
    fn nav_expand(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(index) = self.nav_index() else {
            return self.nav_move(0, cx);
        };
        let row = self.nav_rows[index].clone();
        match row.expanded {
            Some(false) => {
                if let Some(toggle) = row.toggle {
                    toggle(self, window, cx);
                }
            }
            Some(true)
                if self
                    .nav_rows
                    .get(index + 1)
                    .is_some_and(|next| next.depth > row.depth) =>
            {
                self.nav_select(index + 1, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    /// Left: collapse an expanded row, or move to the parent of any other row.
    fn nav_collapse(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(index) = self.nav_index() else {
            return self.nav_move(0, cx);
        };
        let row = self.nav_rows[index].clone();
        if row.expanded == Some(true)
            && let Some(toggle) = row.toggle
        {
            toggle(self, window, cx);
        } else {
            let depths: Vec<usize> = self.nav_rows.iter().map(|row| row.depth).collect();
            if let Some(parent) = nav_parent(&depths, index) {
                self.nav_select(parent, cx);
            }
        }
        cx.notify();
    }

    /// Enter: open the selected row (a table's grid, a routine, a query, or expand a branch).
    fn nav_open(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(index) = self.nav_index() else {
            return;
        };
        let row = self.nav_rows[index].clone();
        if let Some(open) = row.open.clone() {
            open(self, window, cx);
        } else if let Some((connection_index, database_index, name, is_view)) = row.table
            && let Some(app) = self.app.upgrade()
        {
            // Table leaf rows carry their coordinates instead of an owned closure, so skipped
            // virtual rows stay cheap while Enter still opens them.
            let database = app.read(cx).database_name(connection_index, database_index);
            if let Some(database) = database {
                app.update(cx, |app, cx| {
                    app.select_table(connection_index, database, name, is_view, cx);
                });
            }
        }
        cx.notify();
    }

    /// Typing a name jumps to the next row whose label starts with it; a pause starts a new name.
    /// Returns whether the keystroke was used.
    ///
    /// The tree only ever *reads* the keystroke: it must not claim it (`stop_propagation`), because
    /// gpui treats a claimed key-down as handled and the Windows backend then skips
    /// `TranslateMessage`, so the matching character message never reaches an in-place editor
    /// inside the tree. Typing therefore belongs to an open rename editor and does nothing here.
    fn nav_typeahead(&mut self, keystroke: &Keystroke, cx: &mut Context<'_, Self>) -> bool {
        let modifiers = keystroke.modifiers;
        if modifiers.control
            || modifiers.alt
            || modifiers.platform
            || self.rename_row.is_some()
            || self.group_renaming
        {
            return false;
        }
        let Some(character) = keystroke
            .key_char
            .as_ref()
            .and_then(|text| text.chars().next())
            .filter(|character| !character.is_control())
        else {
            return false;
        };
        let now = std::time::Instant::now();
        if self
            .typeahead_at
            .is_none_or(|at| now.duration_since(at) > TYPEAHEAD_RESET)
        {
            self.typeahead.clear();
        }
        self.typeahead_at = Some(now);
        self.typeahead.push(character);
        let labels: Vec<&str> = self.nav_rows.iter().map(|row| row.label.as_str()).collect();
        if let Some(target) = typeahead_target(&labels, self.nav_index(), &self.typeahead) {
            self.nav_select(target, cx);
        }
        true
    }

    pub(super) fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// Keys no command claims: typing a name jumps to the matching row. The navigation keys
    /// (arrows, Page Up/Down, Home/End, Enter, F2, Ctrl+A) are keymap commands handled by the
    /// `tree_*` actions.
    fn tree_key(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<'_, Self>) {
        // Never consume the keystroke: type-ahead only moves the highlight, while claiming the key
        // would suppress the character the platform delivers to the tree's rename editor.
        self.nav_typeahead(&event.keystroke, cx);
    }

    /// Ctrl/Cmd+A selects every visible connection/group row.
    fn tree_select_all(&mut self, cx: &mut Context<'_, Self>) {
        let selectable: Vec<String> = self
            .visible_ids
            .iter()
            .filter(|id| list_ops::is_tree_selectable(id))
            .cloned()
            .collect();
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, cx| app.tree_select_all(&selectable, cx));
        }
        cx.notify();
    }

    /// F2: rename the selected group or table in place.
    fn tree_rename(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if let Some(id) = self.selected.as_deref()
            && let Some(rest) = id.strip_prefix("group-")
            && let Ok(group_id) = rest.parse::<u64>()
        {
            app.update(cx, |app, cx| app.begin_group_rename(group_id, window, cx));
            cx.notify();
            return;
        }
        if let Some(id) = self.selected.clone() {
            if let Some(rest) = id.strip_prefix("qry-") {
                let mut parts = rest.splitn(3, '-');
                let _connection = parts.next();
                let _database = parts.next();
                let index = parts.next().and_then(|value| value.parse::<usize>().ok());
                if let Some(index) = index {
                    app.update(cx, |app, cx| app.begin_rename_query(index, window, cx));
                    cx.notify();
                    return;
                }
            }
            if let Some(rest) = id.strip_prefix("bak-") {
                let mut parts = rest.splitn(4, '-');
                let _connection = parts.next();
                let _database = parts.next();
                let kind = parts.next();
                let index = parts.next().and_then(|value| value.parse::<usize>().ok());
                if let (Some(kind), Some(index)) = (kind, index) {
                    let target = match kind {
                        "f" => Some(BackupSelection::File(index)),
                        "c" => Some(BackupSelection::Config(index)),
                        _ => None,
                    };
                    if let Some(target) = target {
                        app.update(cx, |app, cx| app.begin_backup_rename(target, window, cx));
                        cx.notify();
                        return;
                    }
                }
            }
        }
        let Some((connection_index, database_index, name, is_view)) = self.selected_table.clone()
        else {
            return;
        };
        app.update(cx, |app, cx| {
            app.begin_rename_table(
                RowPane::Tree,
                connection_index,
                database_index,
                name,
                is_view,
                window,
                cx,
            );
            app.notify_rename_pane(RowPane::Tree, cx);
        });
        cx.notify();
    }

    /// Ctrl/Cmd+D designs the selected table or view leaf.
    fn tree_design(&mut self, cx: &mut Context<'_, Self>) {
        if self.rename_row.is_some() || self.group_renaming {
            return;
        }
        let Some((connection_index, database_index, name, is_view)) = self.selected_table.clone()
        else {
            return;
        };
        let Some(app) = self.app.upgrade() else {
            return;
        };
        app.update(cx, |app, cx| {
            app.open_object_design(connection_index, database_index, name, is_view, cx);
        });
    }

    /// Ctrl/Cmd+C copies the selected table/view name to the system clipboard and, for SQL
    /// tables, remembers it for Ctrl/Cmd+V duplication.
    fn tree_copy(&mut self, cx: &mut Context<'_, Self>) {
        let Some((connection_index, database_index, name, is_view)) = self.selected_table.clone()
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(name.clone()));
        if is_view {
            return;
        }
        let Some(app) = self.app.upgrade() else {
            return;
        };
        app.update(cx, |app, cx| {
            app.set_table_clipboard(connection_index, database_index, vec![name], true, cx);
        });
    }

    /// Delete asks for confirmation on the selected tree table or view.
    fn tree_delete(&mut self, cx: &mut Context<'_, Self>) {
        let Some((connection_index, database_index, name, is_view)) = self.selected_table.clone()
        else {
            return;
        };
        let Some(app) = self.app.upgrade() else {
            return;
        };
        app.update(cx, |app, cx| {
            if is_view {
                app.confirm_delete_view(connection_index, database_index, name, cx);
            } else {
                app.delete_confirm = Some(DeleteConfirm::Tables {
                    connection_index,
                    database_index,
                    names: vec![name],
                });
                cx.notify();
            }
        });
        cx.notify();
    }

    /// Enter/click activation for a structural tree row.
    fn activate_tree_id(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        if let Some(rest) = id.strip_prefix("conn-") {
            if let Ok(index) = rest.parse::<usize>() {
                app.update(cx, |app, cx| {
                    let connected = matches!(
                        app.connections.get(index).map(|node| &node.status),
                        Some(ConnectionStatus::Connected(_))
                    );
                    if connected {
                        app.toggle_expand(index, cx);
                    } else {
                        app.connect(index, cx);
                    }
                });
            }
        } else if let Some(rest) = id.strip_prefix("group-") {
            if let Ok(group_id) = rest.parse::<u64>() {
                app.update(cx, |app, cx| app.toggle_group(group_id, cx));
            }
        } else if let Some(rest) = id.strip_prefix("db-") {
            let mut parts = rest.split('-');
            let connection_index = parts.next().and_then(|value| value.parse::<usize>().ok());
            let database_index = parts.next().and_then(|value| value.parse::<usize>().ok());
            if let (Some(connection_index), Some(database_index)) =
                (connection_index, database_index)
            {
                app.update(cx, |app, cx| {
                    app.open_database(connection_index, database_index, cx)
                });
            }
        }
        cx.notify();
    }

    /// Commit an open in-place rename (e.g. before a click moves the selection elsewhere).
    fn commit_pending_rename(&self, cx: &mut Context<'_, Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        app.update(cx, |app, cx| {
            app.submit_rename(cx);
            if app.query_rename.is_some() {
                app.submit_query_rename(cx);
            }
            if app.backup_rename.is_some() {
                app.submit_backup_rename(cx);
            }
        });
    }

    fn render_connection(
        &self,
        connection: &TreeConnection,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let index = connection.index;
        let conn_id = format!("conn-{index}");
        let selected = self.selection.contains(&conn_id);
        let connected = matches!(connection.status, TreeStatus::Connected);

        // A theme-independent badge color so the driver glyph keeps its contrast on both the
        // light and dark backgrounds.
        let badge = match &connection.status {
            TreeStatus::Connected => 0x2e9e5b,
            TreeStatus::Connecting => 0xb58900,
            TreeStatus::Disconnected => 0x6b6b6b,
        };

        let click_app = self.app.clone();
        let menu_app = self.app.clone();
        let drag_app = self.app.clone();
        let drag_id = connection.id.clone();
        // The environment colour is painted on the node itself, so it is visible even while the
        // connection is closed (no children to tint). A selected row uses the tree's strong
        // selection fill so it does not get lost in the tint; the colour stays visible through
        // the accent strip on its left edge.
        let node_tint = connection.color.map(|color| rgba(color.tint(theme, 0x66)));
        let node_hover = connection.color.map(|color| rgba(color.tint(theme, 0x80)));
        let node_accent = connection
            .color
            .filter(|_| selected)
            .map(|color| color.accent(theme));
        let row = div()
            .id(SharedString::from(conn_id.clone()))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .w_full()
            .h(px(22.0))
            .pl_1()
            .pr_2()
            .relative()
            .rounded_sm()
            .cursor_pointer()
            .overflow_hidden()
            .when_some(node_tint, |style, bg| style.bg(bg))
            .when(selected, move |style| {
                style
                    .bg(rgb(theme.tree_active_bg))
                    .text_color(rgb(theme.tree_active_text))
            })
            .when(!selected, move |style| {
                style.hover(move |style| {
                    style.bg(node_hover.unwrap_or(rgba((theme.tree_hover_bg << 8) | 0xff)))
                })
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                // Releasing a drag of the multi-selection must not collapse it to this row.
                if click_was_drag(event) {
                    return;
                }
                this.commit_pending_rename(cx);
                this.selected_table = None;
                window.focus(&this.focus, cx);
                this.selected = Some(format!("conn-{index}"));
                // Extend/replace the tree's multi-selection from the click's modifiers.
                let click_id = format!("conn-{index}");
                let visible: Vec<String> = this
                    .visible_ids
                    .iter()
                    .filter(|id| list_ops::is_tree_selectable(id))
                    .cloned()
                    .collect();
                let mode = selection_mode(event.modifiers());
                let shift = event.modifiers().shift;
                if let Some(app) = this.app.upgrade() {
                    app.update(cx, |app, cx| {
                        app.tree_row_click(&click_id, &visible, mode, shift, cx);
                        app.clear_info_selection();
                        cx.notify();
                    });
                }
                let click_count = event.click_count();
                let _ = click_app.update(cx, |app, cx| {
                    if app.click_opens(click_count, event.modifiers()) {
                        let connected = matches!(
                            app.connections.get(index).map(|node| &node.status),
                            Some(ConnectionStatus::Connected(_))
                        );
                        if connected {
                            app.toggle_expand(index, cx);
                        } else {
                            app.connect(index, cx);
                        }
                    }
                });
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    if let Some(app) = drag_app.upgrade() {
                        app.update(cx, |app, _| {
                            app.tree_press_start(
                                TreeDragPayload::Connection(drag_id.clone()),
                                event.position,
                            );
                        });
                    }
                    let _ = this;
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    let row_id = format!("conn-{index}");
                    // Right-clicking inside a multi-selection keeps it and opens the multi menu;
                    // otherwise the row becomes the single selection with its own menu.
                    let multi = this.app.upgrade().is_some_and(|app| {
                        let app = app.read(cx);
                        app.tree_multi_selected() && app.tree_selection().contains(&row_id)
                    });
                    this.selected = Some(row_id.clone());
                    let _ = menu_app.update(cx, |app, cx| {
                        if multi {
                            app.context_menu = Some(ContextMenu {
                                target: ContextTarget::TreeSelection,
                                position: event.position,
                            });
                        } else {
                            app.tree_selection.select_one(row_id.clone());
                            app.context_menu = Some(ContextMenu {
                                target: ContextTarget::Connection(index),
                                position: event.position,
                            });
                        }
                        cx.notify();
                    });
                }),
            )
            .child(if connected {
                tree_chevron(connection.expanded, theme.chevron)
            } else {
                chevron_spacer()
            })
            .child(tree_driver_icon(
                connection.icon,
                connection.icon_style,
                badge,
                connected,
            ))
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(connection.name.clone()),
            )
            .when(matches!(connection.status, TreeStatus::Connecting), |row| {
                row.child(
                    div()
                        .id(SharedString::from(format!("conn-loading-{index}")))
                        .flex_none()
                        .flex()
                        .items_center()
                        .tooltip(ui::text_tooltip(t!("connection.connecting").to_string()))
                        .child(
                            Spinner::new()
                                .with_size(gpui_kit::component::Size::Small)
                                .color(rgb(theme.warning).into()),
                        ),
                )
            })
            // Loading an expanded connection's databases spins on the connection row itself.
            .when(
                connection.expanded
                    && !matches!(connection.status, TreeStatus::Connecting)
                    && matches!(connection.databases, Loadable::Loading),
                |row| {
                    row.child(tree_loading_spinner(
                        SharedString::from(format!("conn-db-loading-{index}")),
                        theme,
                    ))
                },
            )
            // Keep the environment colour readable on the selected row as a thin left strip.
            .when_some(node_accent, |row, color| {
                row.child(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(0.0))
                        .bottom(px(0.0))
                        .w(px(3.0))
                        .bg(rgb(color)),
                )
            });

        // A connection's environment colour paints a tint behind the connection and every row
        // under it, so the environment is visible at a glance (参考 Navicat). Rows keep their own
        // hover/selection background, which paints over this tint.
        let mut body = div().flex().flex_col().w_full();
        if let Some(color) = connection.color {
            body = body.bg(rgba(color.tint(theme, 0x33)));
        }
        let nav_id = format!("conn-{index}");
        let toggle_id = nav_id.clone();
        let body = body.child(self.nav_row(
            tree_row_with_rect(self.app.clone(), row, nav_id.clone()),
            NavRow::new(nav_id, connection.name.clone()).branch(
                connection.expanded,
                // Expanding a closed connection connects it; see `activate_tree_id`.
                Rc::new(move |this, _window, cx| this.activate_tree_id(&toggle_id, cx)),
            ),
        ));

        let mut sub = div().flex().flex_col().w_full();

        if connection.expanded {
            match &connection.databases {
                Loadable::Idle | Loadable::Loading => {}
                Loadable::Failed(error) => {
                    sub = sub.child(tree_message(error.clone(), 26.0, theme.danger));
                }
                Loadable::Loaded(databases) => {
                    let (window_start, window_end) = self.visible_row_range.get();
                    sub = self.nested(|| {
                        let mut sub = sub;
                        let mut skipped = 0usize;
                        for database in databases {
                            let row_index = self.nav_build.borrow().len();
                            // A database with expanded children is always rendered in full so
                            // its descendants keep their height while scrolling; only a
                            // childless row far outside the viewport is replaced by a spacer
                            // and just records its navigation row. While searching, a database
                            // whose tables were not loaded has no child rows even when the
                            // search snapshot marked it expanded.
                            let has_children = database.expanded
                                && (!database.searching
                                    || if connection.supports_key_value {
                                        matches!(
                                            &database.namespaces,
                                            Loadable::Loaded(namespaces) if !namespaces.is_empty()
                                        )
                                    } else {
                                        matches!(
                                            &database.tables,
                                            Loadable::Loaded(tables)
                                                if !tables.is_empty()
                                                    || (connection.supports_schemas
                                                        && !database.schemas.is_empty())
                                        )
                                    });
                            if !database_row_is_rendered(
                                has_children,
                                row_index,
                                (window_start, window_end),
                            ) {
                                let id = format!("db-{index}-{}", database.index);
                                self.row_bounds.borrow_mut().remove(&id);
                                let nav = self.database_nav_row(index, database);
                                self.record_nav_row(nav);
                                skipped += 1;
                                continue;
                            }
                            if skipped > 0 {
                                sub = sub.child(
                                    div()
                                        .flex_none()
                                        .w_full()
                                        .h(px(skipped as f32 * TREE_ROW_HEIGHT)),
                                );
                                skipped = 0;
                            }
                            sub = sub.child(self.render_database(
                                index,
                                database,
                                &connection.saved_queries,
                                &connection.backups,
                                connection.supports_routines,
                                connection.supports_sequences,
                                connection.supports_schemas,
                                connection.supports_backups,
                                connection.supports_key_value,
                                connection.supports_documents,
                                cx,
                            ));
                        }
                        if skipped > 0 {
                            sub = sub.child(
                                div()
                                    .flex_none()
                                    .w_full()
                                    .h(px(skipped as f32 * TREE_ROW_HEIGHT)),
                            );
                        }
                        sub
                    });
                }
            }
        }

        body.child(sub)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_database(
        &self,
        connection_index: usize,
        database: &TreeDatabase,
        saved_queries: &[TreeSavedQuery],
        backups: &[TreeBackup],
        supports_routines: bool,
        supports_sequences: bool,
        supports_schemas: bool,
        supports_backups: bool,
        supports_key_value: bool,
        supports_documents: bool,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let database_index = database.index;
        let db_id = format!("db-{connection_index}-{database_index}");
        let selected = self.selected.as_deref() == Some(db_id.as_str());
        // The prototype puts the database's key count on its row. The namespace list covers every
        // scanned key (including the prefix-less ones under the empty name), so its counts are the
        // best available total; fall back to the loaded key table.
        let key_count = if supports_key_value {
            match &database.namespaces {
                Loadable::Loaded(namespaces) => Some(
                    namespaces
                        .iter()
                        .map(|namespace| namespace.objects)
                        .sum::<u64>(),
                ),
                _ => match &database.tables {
                    Loadable::Loaded(tables) => Some(tables.len() as u64),
                    _ => None,
                },
            }
        } else {
            None
        };

        let open_app = self.app.clone();
        let chevron_app = self.app.clone();
        let menu_app = self.app.clone();
        let row = div()
            .id(SharedString::from(db_id.clone()))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .w_full()
            .h(px(22.0))
            .pl(px(18.0))
            .pr_2()
            .rounded_sm()
            .cursor_pointer()
            .when(selected, move |style| {
                style
                    .bg(rgb(theme.tree_active_bg))
                    .text_color(rgb(theme.tree_active_text))
            })
            .when(!selected, move |style| {
                style.hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.commit_pending_rename(cx);
                this.selected_table = None;
                window.focus(&this.focus, cx);
                this.selected = Some(format!("db-{connection_index}-{database_index}"));
                if let Some(app) = this.app.upgrade() {
                    app.update(cx, |app, cx| {
                        app.clear_info_selection();
                        cx.notify();
                    });
                }
                // A plain click shows an already-open database's objects for the active main tab; a
                // closed database is only highlighted (unless 单击模式 is on).
                let click_count = event.click_count();
                let _ = open_app.update(cx, |app, cx| {
                    if app.click_opens(click_count, event.modifiers()) {
                        app.open_database(connection_index, database_index, cx);
                    } else if app.click_is_plain(click_count) {
                        if app.driver_supports(connection_index, DriverCapability::KeyValue) {
                            app.set_object_namespace(connection_index, database_index, None, cx);
                        }
                        app.show_database_objects(connection_index, database_index, cx);
                    }
                });
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    this.selected = Some(format!("db-{connection_index}-{database_index}"));
                    let _ = menu_app.update(cx, |app, cx| {
                        app.context_menu = Some(ContextMenu {
                            target: ContextTarget::Database {
                                connection_index,
                                database_index,
                            },
                            position: event.position,
                        });
                        cx.notify();
                    });
                }),
            )
            .child(if database.opened {
                div()
                    .id(SharedString::from(format!(
                        "db-toggle-{connection_index}-{database_index}"
                    )))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .cursor_pointer()
                    .on_click(cx.listener(move |_this, _event, _window, cx| {
                        let _ = chevron_app.update(cx, |app, cx| {
                            app.open_database(connection_index, database_index, cx);
                        });
                    }))
                    .child(tree_chevron(database.expanded, theme.chevron))
                    .into_any_element()
            } else {
                chevron_spacer()
            })
            .child(tree_icon(
                "icons/database.svg",
                if database.opened {
                    theme.icon_database_active
                } else {
                    theme.icon_database
                },
            ))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .child(database.name.clone()),
                    )
                    .when_some(database.remark.as_ref(), |label, remark| {
                        label.child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_color(rgb(if selected {
                                    theme.tree_active_text
                                } else {
                                    theme.text_muted
                                }))
                                .when(selected, |el| el.opacity(0.8))
                                .child(format!("({remark})")),
                        )
                    }),
            )
            .when_some(key_count, |row, count| {
                row.child(
                    div()
                        .flex_none()
                        .text_size(px(10.5))
                        .text_color(rgb(theme.text_muted))
                        .child(format!("({count})")),
                )
            })
            // The database row carries the spinner (right end) while it loads its objects, so no
            // "加载中..." row is inserted below it.
            .when(
                database.expanded
                    && (matches!(database.tables, Loadable::Loading)
                        || matches!(database.namespaces, Loadable::Loading)),
                |row| {
                    row.child(tree_loading_spinner(
                        SharedString::from(format!(
                            "db-loading-{connection_index}-{database_index}"
                        )),
                        theme,
                    ))
                },
            )
            .when_some(database.remark.clone(), |row, remark| {
                row.tooltip(ui::text_tooltip(format!("{} ({remark})", database.name)))
            });
        let row = self.nav_row(row, self.database_nav_row(connection_index, database));

        let mut sub = div().flex().flex_col().w_full();

        if database.expanded {
            self.nav_depth.set(self.nav_depth.get() + 1);
            if supports_key_value {
                // Redis: the database node expands to its key prefixes (the prototype's
                // namespace folders), not to SQL categories. The database row itself is the
                // "all keys" view, so there is no separate 全部 row and no 查询 category here
                // (saved queries live on the 查询 main tab).
                sub = sub.child(self.render_namespaces(
                    connection_index,
                    database_index,
                    database,
                    cx,
                ));
            } else {
                match &database.tables {
                    Loadable::Idle | Loadable::Loading => {}
                    Loadable::Failed(error) => {
                        sub = sub.child(tree_message(error.clone(), 36.0, theme.danger));
                    }
                    Loadable::Loaded(_) => {
                        if !supports_schemas || database.flat || database.schemas.is_empty() {
                            // Schema-less engines (MySQL/SQLite), or a schema engine whose database
                            // has no user schemas yet, keep the flat category list.
                            for category in Category::ALL {
                                if !database.shows_category(category, None) {
                                    continue;
                                }
                                if category == Category::Functions && !supports_routines {
                                    continue;
                                }
                                if category == Category::Sequences && !supports_sequences {
                                    continue;
                                }
                                if category == Category::Views && supports_documents {
                                    continue;
                                }
                                if category == Category::Backups && !supports_backups {
                                    continue;
                                }
                                sub = sub.child(self.render_category(
                                    connection_index,
                                    database_index,
                                    None,
                                    category,
                                    database,
                                    saved_queries,
                                    backups,
                                    supports_documents,
                                    cx,
                                ));
                            }
                        } else {
                            for schema in &database.schemas {
                                sub = sub.child(self.render_schema(
                                    connection_index,
                                    database_index,
                                    database,
                                    schema,
                                    saved_queries,
                                    backups,
                                    supports_routines,
                                    supports_sequences,
                                    supports_backups,
                                    cx,
                                ));
                            }
                        }
                    }
                }
            }
            self.nav_depth.set(self.nav_depth.get() - 1);
        }

        div().flex().flex_col().w_full().child(row).child(sub)
    }

    /// The key-value namespaces (Redis key prefixes) under a database. Clicking one filters the
    /// key list to that prefix; clicking the database row clears the filter. This is the tree
    /// equivalent of Navicat's 命名空间选择 and of the HTML prototype's namespace folders.
    fn render_namespaces(
        &self,
        connection_index: usize,
        database_index: usize,
        database: &TreeDatabase,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let app = self.app.clone();
        let mut sub = div().flex().flex_col().w_full();

        match &database.namespaces {
            Loadable::Idle | Loadable::Loading => {}
            Loadable::Failed(error) => {
                sub = sub.child(tree_message(error.clone(), 36.0, theme.danger));
            }
            Loadable::Loaded(namespaces) => {
                for namespace in namespaces {
                    if namespace.name.is_empty() {
                        continue;
                    }
                    let id = format!(
                        "keys-{connection_index}-{database_index}-{}",
                        namespace.name
                    );
                    let selected = self.selected.as_deref() == Some(id.as_str());
                    let name = namespace.name.clone();
                    let label = format!("{name}*");
                    let clicked = namespace.name.clone();
                    let row_app = app.clone();
                    let menu_app = app.clone();
                    let menu_id = id.clone();
                    let menu_namespace = namespace.name.clone();
                    let nav_app = app.clone();
                    let nav_id = id.clone();
                    let nav_name = label.clone();
                    let nav_pick = name.clone();
                    let row = div()
                        .id(SharedString::from(id.clone()))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .w_full()
                        .h(px(22.0))
                        .pl(px(36.0))
                        .pr_2()
                        .rounded_sm()
                        .cursor_pointer()
                        .when(selected, move |style| {
                            style
                                .bg(rgb(theme.tree_active_bg))
                                .text_color(rgb(theme.tree_active_text))
                        })
                        .when(!selected, move |style| {
                            style.hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
                        })
                        .on_click(cx.listener(move |this, _event, window, cx| {
                            this.commit_pending_rename(cx);
                            this.selected_table = None;
                            window.focus(&this.focus, cx);
                            this.selected = Some(id.clone());
                            let name = clicked.clone();
                            let app = row_app.clone();
                            // `select_key_namespace` updates the tree pane (to keep the selected
                            // row in step), so running it from inside this row's listener would
                            // borrow the tree a second time and abort the app. Defer one cycle,
                            // exactly like the saved-query and backup leaves do.
                            cx.defer(move |cx| {
                                let _ = app.update(cx, |app, cx| {
                                    app.select_key_namespace(
                                        connection_index,
                                        database_index,
                                        Some(name),
                                        cx,
                                    );
                                });
                            });
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                                cx.stop_propagation();
                                this.selected_table = None;
                                this.selected = Some(menu_id.clone());
                                let _ = menu_app.update(cx, |app, cx| {
                                    app.context_menu = Some(ContextMenu {
                                        target: ContextTarget::KeyNamespace {
                                            connection_index,
                                            database_index,
                                            namespace: menu_namespace.clone(),
                                        },
                                        position: event.position,
                                    });
                                    cx.notify();
                                });
                                cx.notify();
                            }),
                        )
                        .child(tree_icon("icons/folder.svg", theme.warning))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(label),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(rgb(theme.text_muted))
                                .child(namespace.objects.to_string()),
                        );
                    let nav_row =
                        NavRow::new(nav_id, nav_name).opens(Rc::new(move |_this, _window, cx| {
                            let app = nav_app.clone();
                            let pick = nav_pick.clone();
                            // Enter on a namespace row goes through the same app path as a
                            // click; defer it out of the tree's own listener (see above).
                            cx.defer(move |cx| {
                                let _ = app.update(cx, |app, cx| {
                                    app.select_key_namespace(
                                        connection_index,
                                        database_index,
                                        Some(pick.clone()),
                                        cx,
                                    );
                                });
                            });
                        }));
                    sub = sub.child(self.nav_row(row, nav_row));
                }
            }
        }
        sub
    }

    /// One schema node under a database (SQL Server), holding all of the database's categories
    /// for that schema.
    #[allow(clippy::too_many_arguments)]
    fn render_schema(
        &self,
        connection_index: usize,
        database_index: usize,
        database: &TreeDatabase,
        schema: &str,
        saved_queries: &[TreeSavedQuery],
        backups: &[TreeBackup],
        supports_routines: bool,
        supports_sequences: bool,
        supports_backups: bool,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let expanded = database.expanded_schemas.contains(schema);
        let schema_id = format!("schema-{connection_index}-{database_index}-{schema}");
        let selected = self.selected.as_deref() == Some(schema_id.as_str());
        let click_id = schema_id.clone();
        let click_name = schema.to_string();
        let app = self.app.clone();
        let menu_app = self.app.clone();
        let menu_schema = schema.to_string();
        let chevron_app = self.app.clone();
        let chevron_name = schema.to_string();

        let row = div()
            .id(SharedString::from(schema_id))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .w_full()
            .h(px(22.0))
            .pl(px(36.0))
            .pr_2()
            .rounded_sm()
            .cursor_pointer()
            .when(selected, move |style| {
                style
                    .bg(rgb(theme.tree_active_bg))
                    .text_color(rgb(theme.tree_active_text))
            })
            .when(!selected, move |style| {
                style.hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.commit_pending_rename(cx);
                this.selected_table = None;
                window.focus(&this.focus, cx);
                this.selected = Some(click_id.clone());
                // A plain click shows an already-open schema's objects for the active main tab; a
                // closed schema is only highlighted (unless 单击模式 is on).
                let click_count = event.click_count();
                let name = click_name.clone();
                let _ = app.update(cx, |app, cx| {
                    if app.click_opens(click_count, event.modifiers()) {
                        app.select_schema(connection_index, database_index, name, cx);
                    } else if app.click_is_plain(click_count) {
                        app.show_schema_objects(connection_index, database_index, name, cx);
                    }
                });
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    this.selected = Some(format!(
                        "schema-{connection_index}-{database_index}-{menu_schema}"
                    ));
                    let schema = menu_schema.clone();
                    let _ = menu_app.update(cx, |app, cx| {
                        app.context_menu = Some(ContextMenu {
                            target: ContextTarget::Schema {
                                connection_index,
                                database_index,
                                schema,
                            },
                            position: event.position,
                        });
                        cx.notify();
                    });
                }),
            )
            .child(
                // The chevron opens a closed schema and expands/collapses an open one, exactly
                // like the Right arrow — a schema is never expanded without being opened.
                div()
                    .id(SharedString::from(format!(
                        "schema-toggle-{connection_index}-{database_index}-{schema}"
                    )))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .cursor_pointer()
                    .on_click(cx.listener(move |_this, _event, _window, cx| {
                        cx.stop_propagation();
                        let _ = chevron_app.update(cx, |app, cx| {
                            app.expand_schema(
                                connection_index,
                                database_index,
                                chevron_name.clone(),
                                cx,
                            );
                        });
                    }))
                    .child(tree_chevron(expanded, theme.chevron)),
            )
            .child(tree_icon(
                "icons/database.svg",
                if database.opened_schemas.contains(schema) {
                    theme.icon_database_active
                } else {
                    theme.icon_database
                },
            ))
            .child(div().child(schema.to_string()));
        let toggle_name = schema.to_string();
        let open_name = schema.to_string();
        let toggle_app = self.app.clone();
        let open_app = self.app.clone();
        let row = self.nav_row(
            row,
            NavRow::new(
                format!("schema-{connection_index}-{database_index}-{schema}"),
                schema,
            )
            .branch(
                expanded,
                Rc::new(move |_this, _window, cx| {
                    let name = toggle_name.clone();
                    let _ = toggle_app.update(cx, |app, cx| {
                        app.expand_schema(connection_index, database_index, name, cx)
                    });
                }),
            )
            // Enter does what a double-click does: open the schema.
            .opens(Rc::new(move |_this, _window, cx| {
                let name = open_name.clone();
                let _ = open_app.update(cx, |app, cx| {
                    app.select_schema(connection_index, database_index, name, cx)
                });
            })),
        );

        let mut sub = div().flex().flex_col().w_full();
        if expanded {
            // Every category lives under the schema, so the whole tree reads as
            // database → schema → 表/视图/函数/查询/备份.
            sub = self.nested(|| {
                let mut sub = sub;
                for category in Category::ALL {
                    if !database.shows_category(category, Some(schema)) {
                        continue;
                    }
                    if category == Category::Functions && !supports_routines {
                        continue;
                    }
                    if category == Category::Sequences && !supports_sequences {
                        continue;
                    }
                    if category == Category::Backups && !supports_backups {
                        continue;
                    }
                    sub = sub.child(self.render_category(
                        connection_index,
                        database_index,
                        Some(schema),
                        category,
                        database,
                        saved_queries,
                        backups,
                        false,
                        cx,
                    ));
                }
                sub
            });
        }

        div().flex().flex_col().w_full().child(row).child(sub)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_category(
        &self,
        connection_index: usize,
        database_index: usize,
        schema: Option<&str>,
        category: Category,
        database: &TreeDatabase,
        saved_queries: &[TreeSavedQuery],
        backups: &[TreeBackup],
        documents: bool,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let scope = schema.unwrap_or("");
        let cat_id = format!(
            "cat-{connection_index}-{database_index}-{scope}-{}",
            category.id()
        );
        let expanded = if self.searching {
            self.search_expansion.get(&cat_id).copied().unwrap_or(true)
        } else {
            database.category_expanded(category, schema)
        };
        let selected = self.selected.as_deref() == Some(cat_id.as_str());
        // Under a schema the category sits one level deeper.
        let indent = if schema.is_some() { 54.0 } else { 36.0 };
        let label = if documents && category == Category::Tables {
            t!("common.collections").to_string()
        } else {
            t!(category.label()).to_string()
        };
        let icon_color = match category {
            Category::Tables => theme.icon_tables,
            Category::Views => theme.icon_views,
            Category::Functions => theme.icon_functions,
            Category::Sequences => theme.icon_sequences,
            Category::Queries => theme.icon_queries,
            Category::Backups => theme.icon_backups,
        };
        let click_id = cat_id.clone();
        let click_schema = schema.map(str::to_string);
        let app = self.app.clone();
        let chevron_app = self.app.clone();
        let chevron_schema = schema.map(str::to_string);
        let menu_app = self.app.clone();
        let menu_schema = schema.map(str::to_string);
        // 函数 loads its routines when the category expands; its own row spins while they arrive.
        let routines_busy = category == Category::Functions
            && expanded
            && matches!(database.routines, Loadable::Idle | Loadable::Loading);
        let sequences_busy = category == Category::Sequences
            && expanded
            && matches!(database.sequences, Loadable::Idle | Loadable::Loading);

        let row = div()
            .id(SharedString::from(cat_id))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .w_full()
            .h(px(22.0))
            .pl(px(indent))
            .pr_2()
            .rounded_sm()
            .cursor_pointer()
            .when(selected, move |style| {
                style
                    .bg(rgb(theme.tree_active_bg))
                    .text_color(rgb(theme.tree_active_text))
            })
            .when(!selected, move |style| {
                style.hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.commit_pending_rename(cx);
                this.selected_table = None;
                window.focus(&this.focus, cx);
                this.selected = Some(click_id.clone());
                let schema = click_schema.clone();
                let click_count = event.click_count();
                let modifiers = event.modifiers();
                let _ = app.update(cx, |app, cx| {
                    // Double-click expands/collapses the category unless 单击模式 is on; a plain
                    // click still switches the ribbon and content pane to the category. The
                    // chevron toggles expansion on one click.
                    if app.click_opens(click_count, modifiers) {
                        app.toggle_category(connection_index, database_index, schema, category, cx);
                    } else if app.click_is_plain(click_count) {
                        app.show_tree_category(
                            connection_index,
                            database_index,
                            schema,
                            category,
                            cx,
                        );
                    }
                });
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    // Tables offer New Table / Import / Export / Refresh; the other categories
                    // offer Refresh.
                    window.focus(&this.focus, cx);
                    this.selected_table = None;
                    this.selected = Some(format!(
                        "cat-{connection_index}-{database_index}-{}-{}",
                        menu_schema.clone().unwrap_or_default(),
                        category.id()
                    ));
                    let target = if category == Category::Tables {
                        ContextTarget::TableCategory {
                            connection_index,
                            database_index,
                            schema: menu_schema.clone(),
                        }
                    } else {
                        ContextTarget::ObjectCategory {
                            connection_index,
                            database_index,
                            category,
                        }
                    };
                    let _ = menu_app.update(cx, |app, cx| {
                        app.context_menu = Some(ContextMenu {
                            target,
                            position: event.position,
                        });
                        cx.notify();
                    });
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id(SharedString::from(format!(
                        "cat-toggle-{connection_index}-{database_index}-{scope}-{}",
                        category.id()
                    )))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .cursor_pointer()
                    .on_click(cx.listener(move |_this, _event, _window, cx| {
                        cx.stop_propagation();
                        let schema = chevron_schema.clone();
                        let _ = chevron_app.update(cx, |app, cx| {
                            app.toggle_category(
                                connection_index,
                                database_index,
                                schema,
                                category,
                                cx,
                            );
                        });
                    }))
                    .child(tree_chevron(expanded, theme.chevron)),
            )
            .child(tree_icon(category.icon_path(), icon_color))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(label.clone()),
            )
            .when(routines_busy || sequences_busy, |row| {
                row.child(tree_loading_spinner(
                    SharedString::from(format!(
                        "cat-loading-{connection_index}-{database_index}-{scope}-{}",
                        category.id()
                    )),
                    theme,
                ))
            });
        let toggle_app = self.app.clone();
        let toggle_schema = schema.map(str::to_string);
        let row = self.nav_row(
            row,
            NavRow::new(
                format!(
                    "cat-{connection_index}-{database_index}-{scope}-{}",
                    category.id()
                ),
                label.clone(),
            )
            .branch(
                expanded,
                Rc::new(move |_this, _window, cx| {
                    let schema = toggle_schema.clone();
                    let _ = toggle_app.update(cx, |app, cx| {
                        app.toggle_category(connection_index, database_index, schema, category, cx)
                    });
                }),
            ),
        );

        let mut sub = div().flex().flex_col().w_full();
        let depth = self.nav_depth.get();
        self.nav_depth.set(depth + 1);
        if expanded {
            match category {
                Category::Tables | Category::Views => {
                    if let Loadable::Loaded(tables) = &database.tables {
                        let want_view = category == Category::Views;
                        let (window_start, window_end) = self.visible_row_range.get();
                        let mut skipped = 0usize;
                        let mut leaf_index = 0usize;
                        for table in tables.iter() {
                            let is_view = table_is_view(table);
                            if is_view != want_view {
                                continue;
                            }
                            if let Some(schema) = schema
                                && table_schema(&table.name) != Some(schema)
                            {
                                continue;
                            }
                            let nav = table_nav_row(
                                connection_index,
                                database_index,
                                table,
                                database.flat,
                            );
                            let row_index = self.nav_build.borrow().len();
                            if !(row_index >= window_start && row_index < window_end) {
                                // Outside the viewport: keep its keyboard metadata and collapse
                                // the row into a spacer so thousands of tables stay cheap. Drop
                                // its stale bounds so a later reveal derives the live position
                                // from the navigation index instead of scrolling to an old one.
                                self.row_bounds.borrow_mut().remove(&nav.id);
                                self.record_nav_row(nav);
                                skipped += 1;
                                leaf_index += 1;
                                continue;
                            }
                            if skipped > 0 {
                                sub = sub.child(
                                    div()
                                        .flex_none()
                                        .w_full()
                                        .h(px(skipped as f32 * TREE_ROW_HEIGHT)),
                                );
                                skipped = 0;
                            }
                            let element = self.render_table(
                                connection_index,
                                database_index,
                                leaf_index,
                                &database.name,
                                indent + 18.0,
                                table,
                                database.flat,
                                cx,
                            );
                            sub = sub.child(self.nav_row(element, nav));
                            leaf_index += 1;
                        }
                        if skipped > 0 {
                            sub = sub.child(
                                div()
                                    .flex_none()
                                    .w_full()
                                    .h(px(skipped as f32 * TREE_ROW_HEIGHT)),
                            );
                        }
                    }
                }
                Category::Functions => match &database.routines {
                    Loadable::Idle | Loadable::Loading => {}
                    Loadable::Failed(error) => {
                        sub = sub.child(tree_message(error.clone(), 52.0, theme.danger));
                    }
                    Loadable::Loaded(routines) => {
                        for (index, routine) in routines.iter().enumerate() {
                            if let Some(schema) = schema
                                && !split_schema(&routine.name)
                                    .is_some_and(|(candidate, _)| candidate == schema)
                            {
                                continue;
                            }
                            let element = self.render_routine(
                                connection_index,
                                database_index,
                                index,
                                &database.name,
                                indent + 18.0,
                                routine,
                                database.flat,
                                cx,
                            );
                            // Enter opens the routine's editor, like a double-click.
                            let open_app = self.app.clone();
                            let open_database = database.name.clone();
                            let open_name = routine.name.clone();
                            let kind = routine.kind;
                            let nav = NavRow::new(
                                format!("rtn-{connection_index}-{database_index}-{}", routine.name),
                                if database.flat {
                                    routine.name.as_str()
                                } else {
                                    split_schema(&routine.name)
                                        .map_or(routine.name.as_str(), |(_, name)| name)
                                },
                            )
                            .opens(Rc::new(
                                move |_this, _window, cx| {
                                    let (database, name) =
                                        (open_database.clone(), open_name.clone());
                                    let _ = open_app.update(cx, |app, cx| {
                                        app.open_routine_by_name(
                                            connection_index,
                                            database,
                                            name,
                                            kind,
                                            cx,
                                        )
                                    });
                                },
                            ));
                            sub = sub.child(self.nav_row(element, nav));
                        }
                    }
                },
                Category::Sequences => match &database.sequences {
                    Loadable::Idle | Loadable::Loading => {}
                    Loadable::Failed(error) => {
                        sub = sub.child(tree_message(error.clone(), 52.0, theme.danger));
                    }
                    Loadable::Loaded(sequences) => {
                        for (index, sequence) in sequences.iter().enumerate() {
                            if let Some(schema) = schema
                                && !split_schema(&sequence.name)
                                    .is_some_and(|(candidate, _)| candidate == schema)
                            {
                                continue;
                            }
                            let element = self.render_sequence_leaf(
                                connection_index,
                                database_index,
                                index,
                                &database.name,
                                indent + 18.0,
                                sequence,
                                database.flat,
                                cx,
                            );
                            let open_app = self.app.clone();
                            let open_database = database.name.clone();
                            let open_name = sequence.name.clone();
                            let display = if database.flat {
                                sequence.name.clone()
                            } else {
                                table_display(&sequence.name).to_string()
                            };
                            let nav = NavRow::new(
                                format!(
                                    "seq-{connection_index}-{database_index}-{}",
                                    sequence.name
                                ),
                                display,
                            )
                            .opens(Rc::new(
                                move |_this, _window, cx| {
                                    let (database, name) =
                                        (open_database.clone(), open_name.clone());
                                    let _ = open_app.update(cx, |app, cx| {
                                        app.open_sequence_by_name(
                                            connection_index,
                                            database,
                                            name,
                                            cx,
                                        );
                                    });
                                },
                            ));
                            sub = sub.child(self.nav_row(element, nav));
                        }
                    }
                },
                Category::Queries => {
                    for query in saved_queries.iter().filter(|query| {
                        query.database == database.name
                            && (database.flat
                                || match schema {
                                    // A schema shows its own queries plus the database-level ones.
                                    Some(scope) => {
                                        query.schema.is_none()
                                            || query.schema.as_deref() == Some(scope)
                                    }
                                    None => query.schema.is_none(),
                                })
                    }) {
                        let element = self.render_saved_query(
                            connection_index,
                            database_index,
                            schema,
                            query,
                            indent + 18.0,
                            cx,
                        );
                        // Enter opens the saved query, like a double-click.
                        let open_app = self.app.clone();
                        let file_index = query.index;
                        let nav = NavRow::new(
                            format!("qry-{connection_index}-{database_index}-{}", query.index),
                            query.name.clone(),
                        )
                        .opens(Rc::new(move |_this, _window, cx| {
                            let _ =
                                open_app.update(cx, |app, cx| app.open_saved_query(file_index, cx));
                        }));
                        sub = sub.child(self.nav_row(element, nav));
                    }
                }
                Category::Backups => {
                    for backup in backups
                        .iter()
                        .filter(|backup| backup.database == database.name)
                    {
                        let element = self.render_tree_backup(
                            connection_index,
                            database_index,
                            backup,
                            indent + 18.0,
                            cx,
                        );
                        // Enter opens it exactly as a double-click in the Backup list does: a
                        // `.rgbak` file opens Restore, a saved configuration opens its dialog.
                        let open_app = self.app.clone();
                        let index = backup.index;
                        let kind = backup.kind;
                        let nav = NavRow::new(
                            backup_tree_id(connection_index, database_index, backup),
                            backup.name.clone(),
                        )
                        .opens(Rc::new(move |_this, _window, cx| {
                            let _ = open_app.update(cx, |app, cx| match kind {
                                TreeBackupKind::File => app.open_restore_backup(index, cx),
                                TreeBackupKind::Config => app.open_backup_config(index, cx),
                            });
                        }));
                        sub = sub.child(self.nav_row(element, nav));
                    }
                }
            }
        }
        self.nav_depth.set(depth);

        div().flex().flex_col().w_full().child(row).child(sub)
    }

    /// One stored routine leaf under the connection tree's Functions category.
    #[allow(clippy::too_many_arguments)]
    fn render_routine(
        &self,
        connection_index: usize,
        database_index: usize,
        routine_index: usize,
        database_name: &str,
        indent: f32,
        routine: &RoutineInfo,
        flat: bool,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        // The routine's schema-qualified name keeps the id unique across schema nodes.
        let _ = routine_index;
        let routine_id = format!("rtn-{connection_index}-{database_index}-{}", routine.name);
        let selected = self.selected.as_deref() == Some(routine_id.as_str());
        let name = routine.name.clone();
        let display = if flat {
            routine.name.clone()
        } else {
            split_schema(&routine.name)
                .map(|(_, object)| object.to_string())
                .unwrap_or_else(|| routine.name.clone())
        };
        let click_name = name.clone();
        let click_schema = split_schema(&routine.name).map(|(schema, _)| schema);
        let kind = routine.kind;
        let click_id = routine_id.clone();
        let database_name = database_name.to_string();
        let app = self.app.clone();
        let menu_app = self.app.clone();
        let menu_name = routine.name.clone();

        div()
            .id(SharedString::from(routine_id))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .w_full()
            .h(px(22.0))
            .pl(px(indent))
            .pr_2()
            .rounded_sm()
            .cursor_pointer()
            .when(selected, move |style| {
                style
                    .bg(rgb(theme.tree_active_bg))
                    .text_color(rgb(theme.tree_active_text))
            })
            .when(!selected, move |style| {
                style.hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.selected = Some(click_id.clone());
                this.selected_table = None;
                let click_count = event.click_count();
                let modifiers = event.modifiers();
                let _ = app.update(cx, |app, cx| {
                    if app.click_is_plain(click_count)
                        && app.effective_main_tab(cx) != MainTab::Functions
                    {
                        app.show_tree_category(
                            connection_index,
                            database_index,
                            click_schema.clone(),
                            Category::Functions,
                            cx,
                        );
                    }
                    app.select_object_from_tree(
                        connection_index,
                        database_index,
                        &click_name,
                        None,
                        cx,
                    );
                    if app.click_is_plain(click_count) {
                        app.set_info_routine(
                            connection_index,
                            database_index,
                            click_name.clone(),
                            kind,
                        );
                    }
                    if app.click_opens(click_count, modifiers) {
                        app.open_routine_by_name(
                            connection_index,
                            database_name.clone(),
                            click_name.clone(),
                            kind,
                            cx,
                        );
                    }
                    cx.notify();
                });
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.focus, cx);
                    this.selected = Some(format!(
                        "rtn-{connection_index}-{database_index}-{menu_name}"
                    ));
                    this.selected_table = None;
                    let _ = menu_app.update(cx, |app, cx| {
                        app.context_menu = Some(ContextMenu {
                            target: ContextTarget::Routine {
                                connection_index,
                                database_index,
                                name: menu_name.clone(),
                                kind,
                            },
                            position: event.position,
                        });
                        cx.notify();
                    });
                    cx.notify();
                }),
            )
            .child(chevron_spacer())
            .child(tree_icon(
                routine_icon(kind),
                routine_icon_color(kind, theme),
            ))
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(display),
            )
    }

    /// One sequence leaf under the connection tree's Sequences category.
    #[allow(clippy::too_many_arguments)]
    fn render_sequence_leaf(
        &self,
        connection_index: usize,
        database_index: usize,
        sequence_index: usize,
        database_name: &str,
        indent: f32,
        sequence: &SequenceInfo,
        flat: bool,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let _ = sequence_index;
        let sequence_id = format!("seq-{connection_index}-{database_index}-{}", sequence.name);
        let selected = self.selected.as_deref() == Some(sequence_id.as_str());
        let name = sequence.name.clone();
        let display = if flat {
            sequence.name.clone()
        } else {
            split_schema(&sequence.name)
                .map(|(_, object)| object.to_string())
                .unwrap_or_else(|| sequence.name.clone())
        };
        let click_name = name.clone();
        let click_schema = split_schema(&sequence.name).map(|(schema, _)| schema);
        let click_id = sequence_id.clone();
        let database_name = database_name.to_string();
        let app = self.app.clone();
        let menu_app = self.app.clone();
        let menu_name = sequence.name.clone();

        div()
            .id(SharedString::from(sequence_id.clone()))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .w_full()
            .h(px(22.0))
            .pl(px(indent))
            .pr_2()
            .rounded_sm()
            .cursor_pointer()
            .when(selected, move |style| {
                style
                    .bg(rgb(theme.tree_active_bg))
                    .text_color(rgb(theme.tree_active_text))
            })
            .when(!selected, move |style| {
                style.hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.selected = Some(click_id.clone());
                this.selected_table = None;
                let click_count = event.click_count();
                let modifiers = event.modifiers();
                let _ = app.update(cx, |app, cx| {
                    if app.click_is_plain(click_count)
                        && app.effective_main_tab(cx) != MainTab::Sequences
                    {
                        app.show_tree_category(
                            connection_index,
                            database_index,
                            click_schema.clone(),
                            Category::Sequences,
                            cx,
                        );
                    }
                    app.select_sequence_from_tree(
                        connection_index,
                        database_index,
                        &click_name,
                        cx,
                    );
                    if app.click_opens(click_count, modifiers) {
                        app.open_sequence_by_name(
                            connection_index,
                            database_name.clone(),
                            click_name.clone(),
                            cx,
                        );
                    }
                });
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.focus, cx);
                    this.selected = Some(format!(
                        "seq-{connection_index}-{database_index}-{menu_name}"
                    ));
                    this.selected_table = None;
                    let _ = menu_app.update(cx, |app, cx| {
                        app.context_menu = Some(ContextMenu {
                            target: ContextTarget::Sequence {
                                connection_index,
                                database_index,
                                name: menu_name.clone(),
                            },
                            position: event.position,
                        });
                        cx.notify();
                    });
                    cx.notify();
                }),
            )
            .child(chevron_spacer())
            .child(tree_icon("icons/sequences.svg", theme.icon_sequences))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(display),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_table(
        &self,
        connection_index: usize,
        database_index: usize,
        table_index: usize,
        database_name: &str,
        indent: f32,
        table: &rustgrid_core::TableInfo,
        flat: bool,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let is_view = table_is_view(table);
        // The table's schema-qualified name keeps the id unique across schema nodes.
        let _ = table_index;
        let table_id = format!("tbl-{connection_index}-{database_index}-{}", table.name);
        let selected = self.selected.as_deref() == Some(table_id.as_str());
        let table_name = table.name.clone();
        let click_schema = table_schema(&table.name).map(str::to_string);
        let display = if flat {
            table.name.clone()
        } else {
            table_display(&table.name).to_string()
        };
        let database_name = database_name.to_string();
        let click_id = table_id.clone();
        let menu_id = table_id.clone();
        let app = self.app.clone();
        let menu_app = self.app.clone();
        let menu_name = table.name.clone();
        // The row being renamed draws the in-place editor instead of its label, so a bare
        // (transparent) editor never ghosts the old name behind the caret.
        let rename = self.rename_row.as_ref().filter(|row| {
            row.connection_index == connection_index
                && row.database_index == database_index
                && row.old_name == table.name
        });
        let editing_here = rename.is_some();
        let label: AnyElement = match rename {
            Some(row) => div()
                .flex_1()
                .min_w(px(0.0))
                .h(px(20.0))
                .child(ui::rename_field(theme, row.input.clone()))
                .into_any_element(),
            None => div()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(display)
                .into_any_element(),
        };

        div()
            .id(SharedString::from(table_id))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .w_full()
            .h(px(22.0))
            .pl(px(indent))
            .pr_2()
            .rounded_sm()
            .cursor_pointer()
            .when(selected, move |style| {
                style
                    .bg(rgb(theme.tree_active_bg))
                    .text_color(rgb(theme.tree_active_text))
            })
            .when(!selected, move |style| {
                style.hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if editing_here {
                    return;
                }
                this.commit_pending_rename(cx);
                this.selected_table = Some((
                    connection_index,
                    database_index,
                    table_name.clone(),
                    is_view,
                ));
                window.focus(&this.focus, cx);
                this.selected = Some(click_id.clone());
                let click_count = event.click_count();
                let modifiers = event.modifiers();
                let _ = app.update(cx, |app, cx| {
                    if app.click_opens(click_count, modifiers) {
                        app.select_object_from_tree(
                            connection_index,
                            database_index,
                            &table_name,
                            Some(is_view),
                            cx,
                        );
                        app.select_table(
                            connection_index,
                            database_name.clone(),
                            table_name.clone(),
                            is_view,
                            cx,
                        );
                    } else if app.click_is_plain(click_count) {
                        // A plain click only selects the table (and updates the info pane);
                        // opening its data grid takes a double-click unless 单击模式 is on. It also
                        // brings the ribbon to the leaf's function when another main tab is shown.
                        let target = if is_view {
                            MainTab::Views
                        } else {
                            MainTab::Tables
                        };
                        if app.effective_main_tab(cx) != target {
                            let category = if is_view {
                                Category::Views
                            } else {
                                Category::Tables
                            };
                            app.show_tree_category(
                                connection_index,
                                database_index,
                                click_schema.clone(),
                                category,
                                cx,
                            );
                        }
                        app.select_object_from_tree(
                            connection_index,
                            database_index,
                            &table_name,
                            Some(is_view),
                            cx,
                        );
                        app.set_info_table(connection_index, database_index, table_name.clone());
                    }
                });
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if editing_here {
                        return;
                    }
                    this.commit_pending_rename(cx);
                    window.focus(&this.focus, cx);
                    this.selected = Some(menu_id.clone());
                    this.selected_table =
                        Some((connection_index, database_index, menu_name.clone(), is_view));
                    let _ = menu_app.update(cx, |app, cx| {
                        app.context_menu = Some(ContextMenu {
                            target: ContextTarget::Table {
                                connection_index,
                                database_index,
                                name: menu_name.clone(),
                                is_view,
                                pane: RowPane::Tree,
                            },
                            position: event.position,
                        });
                        cx.notify();
                    });
                    cx.notify();
                }),
            )
            .child(chevron_spacer())
            .child(tree_icon(
                if is_view {
                    "icons/views.svg"
                } else {
                    "icons/tables.svg"
                },
                if is_view {
                    theme.icon_views
                } else {
                    theme.icon_tables
                },
            ))
            .child(label)
    }

    /// One saved-query leaf under the connection tree's Queries category. A single click selects
    /// it (and scopes the Queries main tab to its database); a double-click opens it. Ctrl/Shift
    /// clicks extend the same selection the Queries list uses, and the row's context menu is the
    /// list's.
    fn render_saved_query(
        &self,
        connection_index: usize,
        database_index: usize,
        schema: Option<&str>,
        query: &TreeSavedQuery,
        indent: f32,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let query_id = format!("qry-{connection_index}-{database_index}-{}", query.index);
        let selected = self.selected.as_deref() == Some(query_id.as_str())
            || self
                .app
                .upgrade()
                .is_some_and(|app| app.read(cx).query_selection.contains(&query.key));
        let rename = self.app.upgrade().and_then(|app| {
            let app = app.read(cx);
            (app.effective_main_tab(cx) != MainTab::Queries)
                .then(|| {
                    app.query_rename
                        .as_ref()
                        .filter(|edit| edit.index == query.index)
                        .map(|edit| edit.input.clone())
                })
                .flatten()
        });
        let name: AnyElement = match rename {
            Some(input) => div()
                .flex_1()
                .min_w(px(0.0))
                .h(px(20.0))
                .child(ui::rename_field(theme, input))
                .into_any_element(),
            None => div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .child(query.name.clone())
                .into_any_element(),
        };
        let click_id = query_id.clone();
        let click_key = query.key.clone();
        let click_schema = schema.map(str::to_string);
        let app = self.app.clone();
        let menu_app = self.app.clone();
        let menu_id = query_id.clone();
        let menu_key = query.key.clone();
        let file_index = query.index;

        div()
            .id(SharedString::from(query_id))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .w_full()
            .h(px(22.0))
            .pl(px(indent))
            .pr_2()
            .rounded_sm()
            .cursor_pointer()
            .when(selected, move |style| {
                style
                    .bg(rgb(theme.tree_active_bg))
                    .text_color(rgb(theme.tree_active_text))
            })
            .when(!selected, move |style| {
                style.hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.commit_pending_rename(cx);
                this.selected_table = None;
                window.focus(&this.focus, cx);
                this.selected = Some(click_id.clone());
                let click_count = event.click_count();
                let modifiers = event.modifiers();
                let key = click_key.clone();
                let scope_schema = click_schema.clone();
                let app = app.clone();
                // `hit_query` reads the tree's selected row to scope its list. Running it from
                // inside this row's listener would borrow the tree pane twice (the listener
                // already holds it), which aborts the app; defer one cycle so the event handler
                // has returned.
                cx.defer(move |cx| {
                    let _ = app.update(cx, |app, cx| {
                        if app.effective_main_tab(cx) != MainTab::Queries {
                            app.show_tree_category(
                                connection_index,
                                database_index,
                                scope_schema,
                                Category::Queries,
                                cx,
                            );
                        }
                        app.hit_query(&key, click_count, modifiers, cx);
                        if app.click_opens(click_count, modifiers) {
                            app.open_saved_query(file_index, cx);
                        }
                        cx.notify();
                    });
                });
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.commit_pending_rename(cx);
                    window.focus(&this.focus, cx);
                    this.selected_table = None;
                    this.selected = Some(menu_id.clone());
                    let key = menu_key.clone();
                    let already = menu_app
                        .upgrade()
                        .is_some_and(|app| app.read(cx).query_selection.contains(&key));
                    let position = event.position;
                    let app = menu_app.clone();
                    // Same deferred scope as the click: `hit_query` must not re-enter the tree
                    // entity that is dispatching this mouse-down.
                    cx.defer(move |cx| {
                        let _ = app.update(cx, |app, cx| {
                            if !already {
                                app.hit_query(&key, 1, Modifiers::default(), cx);
                            }
                            app.context_menu = Some(ContextMenu {
                                target: ContextTarget::QueryFile { index: file_index },
                                position,
                            });
                            cx.notify();
                        });
                    });
                    cx.notify();
                }),
            )
            .child(chevron_spacer())
            .child(tree_icon("icons/queries.svg", theme.icon_queries))
            .child(name)
    }

    fn render_workspace_script(
        &self,
        index: usize,
        name: &str,
        key: &str,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let row_id = format!("workspace-query-{index}");
        let selected = self.selected.as_deref() == Some(row_id.as_str())
            || self
                .app
                .upgrade()
                .is_some_and(|app| app.read(cx).query_selection.contains(key));
        let click_row_id = row_id.clone();
        let click_key = key.to_string();
        let app = self.app.clone();
        let click_app = self.app.clone();
        let index_for_open = index;
        let menu_app = self.app.clone();
        let key_for_menu = key.to_string();
        let menu_row_id = row_id.clone();
        self.nav_row(
            div()
                .id(SharedString::from(row_id))
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .w_full()
                .h(px(22.0))
                .pl(px(18.0))
                .pr_2()
                .rounded_sm()
                .cursor_pointer()
                .when(selected, |style| {
                    style
                        .bg(rgb(theme.tree_active_bg))
                        .text_color(rgb(theme.tree_active_text))
                })
                .when(!selected, |style| {
                    style.hover(|style| style.bg(rgb(theme.tree_hover_bg)))
                })
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    this.commit_pending_rename(cx);
                    this.selected_table = None;
                    this.selected = Some(click_row_id.clone());
                    window.focus(&this.focus, cx);
                    let click_count = event.click_count();
                    let modifiers = event.modifiers();
                    let key = click_key.clone();
                    let app = click_app.clone();
                    cx.defer(move |cx| {
                        let _ = app.update(cx, |app, cx| {
                            app.main_tab = MainTab::Queries;
                            app.hit_query(&key, click_count, modifiers, cx);
                            if app.click_opens(click_count, modifiers) {
                                app.open_saved_query(index_for_open, cx);
                            }
                            cx.notify();
                        });
                    });
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.selected_table = None;
                        this.selected = Some(menu_row_id.clone());
                        window.focus(&this.focus, cx);
                        let key = key_for_menu.clone();
                        let position = event.position;
                        let app = menu_app.clone();
                        cx.defer(move |cx| {
                            let _ = app.update(cx, |app, cx| {
                                app.main_tab = MainTab::Queries;
                                app.hit_query(&key, 1, Modifiers::default(), cx);
                                app.context_menu = Some(ContextMenu {
                                    target: ContextTarget::QueryFile { index },
                                    position,
                                });
                                cx.notify();
                            });
                        });
                    }),
                )
                .child(chevron_spacer())
                .child(tree_icon("icons/queries.svg", theme.icon_queries))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(name.to_string()),
                ),
            NavRow::new(format!("workspace-query-{index}"), name).opens(Rc::new(
                move |_, _, cx| {
                    if let Some(app) = app.upgrade() {
                        app.update(cx, |app, cx| app.open_saved_query(index, cx));
                    }
                },
            )),
        )
    }

    /// One backup file or saved configuration leaf under the connection tree's Backups category.
    /// It shares its selection and context menu with the Backup main tab's list, so Ctrl/Shift
    /// clicks and the right-click actions operate on the same rows.
    fn render_tree_backup(
        &self,
        connection_index: usize,
        database_index: usize,
        backup: &TreeBackup,
        indent: f32,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let id = backup_tree_id(connection_index, database_index, backup);
        let selected = self.selected.as_deref() == Some(id.as_str())
            || self
                .app
                .upgrade()
                .is_some_and(|app| app.read(cx).backups_selection.contains(&backup.key));
        let rename = self.app.upgrade().and_then(|app| {
            let app = app.read(cx);
            (app.effective_main_tab(cx) != MainTab::Backups)
                .then(|| {
                    app.backup_rename
                        .as_ref()
                        .filter(|edit| match (edit.target, backup.kind) {
                            (BackupSelection::File(index), TreeBackupKind::File)
                            | (BackupSelection::Config(index), TreeBackupKind::Config) => {
                                index == backup.index
                            }
                            _ => false,
                        })
                        .map(|edit| edit.input.clone())
                })
                .flatten()
        });
        let name: AnyElement = match rename {
            Some(input) => div()
                .flex_1()
                .min_w(px(0.0))
                .h(px(20.0))
                .child(ui::rename_field(theme, input))
                .into_any_element(),
            None => div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .child(backup.name.clone())
                .into_any_element(),
        };
        let click_id = id.clone();
        let click_key = backup.key.clone();
        let menu_id = id.clone();
        let menu_key = backup.key.clone();
        let index = backup.index;
        let kind = backup.kind;
        let app = self.app.clone();
        let menu_app = self.app.clone();

        div()
            .id(SharedString::from(id))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .w_full()
            .h(px(22.0))
            .pl(px(indent))
            .pr_2()
            .rounded_sm()
            .cursor_pointer()
            .when(selected, move |style| {
                style
                    .bg(rgb(theme.tree_active_bg))
                    .text_color(rgb(theme.tree_active_text))
            })
            .when(!selected, move |style| {
                style.hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.commit_pending_rename(cx);
                this.selected_table = None;
                window.focus(&this.focus, cx);
                this.selected = Some(click_id.clone());
                let click_count = event.click_count();
                let modifiers = event.modifiers();
                let key = click_key.clone();
                let app = app.clone();
                // See `render_saved_query`: the hit needs the tree's selected row, so it must run
                // after this row's listener releases the tree pane.
                cx.defer(move |cx| {
                    let _ = app.update(cx, |app, cx| {
                        if app.effective_main_tab(cx) != MainTab::Backups {
                            app.show_tree_category(
                                connection_index,
                                database_index,
                                None,
                                Category::Backups,
                                cx,
                            );
                        }
                        app.hit_backup(&key, click_count, modifiers, cx);
                        if app.click_opens(click_count, modifiers) {
                            match kind {
                                TreeBackupKind::File => app.open_restore_backup(index, cx),
                                TreeBackupKind::Config => app.open_backup_config(index, cx),
                            }
                        }
                        cx.notify();
                    });
                });
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.commit_pending_rename(cx);
                    window.focus(&this.focus, cx);
                    this.selected_table = None;
                    this.selected = Some(menu_id.clone());
                    let key = menu_key.clone();
                    let already = menu_app
                        .upgrade()
                        .is_some_and(|app| app.read(cx).backups_selection.contains(&key));
                    let position = event.position;
                    let app = menu_app.clone();
                    cx.defer(move |cx| {
                        let _ = app.update(cx, |app, cx| {
                            if !already {
                                app.hit_backup(&key, 1, Modifiers::default(), cx);
                            }
                            app.context_menu = Some(ContextMenu {
                                target: match kind {
                                    TreeBackupKind::File => ContextTarget::BackupFile { index },
                                    TreeBackupKind::Config => ContextTarget::BackupConfig { index },
                                },
                                position,
                            });
                            cx.notify();
                        });
                    });
                    cx.notify();
                }),
            )
            .child(chevron_spacer())
            .child(tree_icon(
                match kind {
                    TreeBackupKind::File => "icons/backups.svg",
                    TreeBackupKind::Config => "icons/save.svg",
                },
                theme.icon_backups,
            ))
            .child(name)
    }

    /// Render one top-level or nested layout entry (a group or a connection).
    fn render_tree_entry(
        &self,
        entry: &GroupEntry,
        connections: &[TreeConnection],
        group_rename: Option<&(u64, Entity<TextInput>)>,
        parent_path: &str,
        parent_matched: bool,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        match entry {
            GroupEntry::Group(group) => self.render_group(
                group,
                connections,
                group_rename,
                parent_path,
                parent_matched,
                cx,
            ),
            GroupEntry::Connection(id) => match connections.iter().find(|conn| &conn.id == id) {
                Some(conn) => self.render_connection(conn, cx).into_any_element(),
                None => div().into_any_element(),
            },
        }
    }

    /// One group row of the connection tree, plus its (nested) children when expanded.
    fn render_group(
        &self,
        group: &ConnectionGroup,
        connections: &[TreeConnection],
        group_rename: Option<&(u64, Entity<TextInput>)>,
        parent_path: &str,
        parent_matched: bool,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let group_path = join_group_path(parent_path, &group.name);
        let query = self.search_query.as_deref();
        let matched = query.is_some_and(|query| tree_search_matches(query, &group_path));
        // A group takes part in the filtered tree when its own name/path matches, when its parent
        // group matched (immediate children of a match stay visible), or when a connection/nested
        // group below it survived — the branch on the way to a match.
        if (self.searching || self.workspace_filtering)
            && !parent_matched
            && !matched
            && !group_has_visible_connection(group, connections)
            && !(self.searching
                && group_in_search(
                    group,
                    &|id| connections.iter().any(|conn| conn.id == id),
                    query.unwrap_or_default(),
                    parent_path,
                ))
        {
            return div().into_any_element();
        }
        let id = group.id;
        let row_id = format!("group-{id}");
        let expanded = if self.searching {
            self.search_expansion.get(&row_id).copied().unwrap_or(true)
        } else {
            group.expanded
        };
        let click_id = row_id.clone();
        let selected = self.selection.contains(&row_id);
        let renaming = group_rename.filter(|(rid, _)| *rid == id);
        let editing_here = renaming.is_some();

        let label: AnyElement = match renaming {
            Some((_, input)) => div()
                .flex_1()
                .min_w(px(0.0))
                .h(px(20.0))
                // Keep clicks on the editor from reaching the row/background, so editing does not
                // immediately steal focus away (and the caret can be placed).
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_this, _event, _window, cx| cx.stop_propagation()),
                )
                .child(ui::rename_field(theme, input.clone()))
                .into_any_element(),
            None => div()
                .flex_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(group.name.clone())
                .into_any_element(),
        };

        let select_app = self.app.clone();
        let toggle_app = self.app.clone();
        let drag_app = self.app.clone();
        let menu_app = self.app.clone();

        let row = div()
            .id(SharedString::from(row_id.clone()))
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .w_full()
            .h(px(22.0))
            .pl_1()
            .pr_2()
            .rounded_sm()
            .cursor_pointer()
            .overflow_hidden()
            .when(selected, move |style| {
                style
                    .bg(rgb(theme.tree_active_bg))
                    .text_color(rgb(theme.tree_active_text))
            })
            .when(!selected, move |style| {
                style.hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if editing_here {
                    return;
                }
                // Releasing a drag of the multi-selection must not collapse it to this row.
                if click_was_drag(event) {
                    return;
                }
                this.commit_pending_rename(cx);
                this.selected_table = None;
                window.focus(&this.focus, cx);
                this.selected = Some(click_id.clone());
                // Extend/replace the tree's multi-selection from the click's modifiers.
                let visible: Vec<String> = this
                    .visible_ids
                    .iter()
                    .filter(|id| list_ops::is_tree_selectable(id))
                    .cloned()
                    .collect();
                let mode = selection_mode(event.modifiers());
                let shift = event.modifiers().shift;
                let click_count = event.click_count();
                if let Some(app) = select_app.upgrade() {
                    app.update(cx, |app, cx| {
                        app.tree_row_click(&click_id, &visible, mode, shift, cx);
                        if app.click_opens(click_count, event.modifiers()) {
                            app.toggle_group(id, cx);
                        }
                        cx.notify();
                    });
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    if editing_here {
                        return;
                    }
                    if let Some(app) = drag_app.upgrade() {
                        app.update(cx, |app, _| {
                            app.tree_press_start(TreeDragPayload::Group(id), event.position);
                        });
                    }
                    let _ = this;
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    let row_id = format!("group-{id}");
                    let multi = this.app.upgrade().is_some_and(|app| {
                        let app = app.read(cx);
                        app.tree_multi_selected() && app.tree_selection().contains(&row_id)
                    });
                    this.selected = Some(row_id.clone());
                    this.selected_table = None;
                    if let Some(app) = menu_app.upgrade() {
                        app.update(cx, |app, cx| {
                            if multi {
                                app.context_menu = Some(ContextMenu {
                                    target: ContextTarget::TreeSelection,
                                    position: event.position,
                                });
                            } else {
                                app.tree_selection.select_one(row_id.clone());
                                app.context_menu = Some(ContextMenu {
                                    target: ContextTarget::Group { id },
                                    position: event.position,
                                });
                            }
                            cx.notify();
                        });
                    }
                }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("group-toggle-{id}")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_none()
                    .cursor_pointer()
                    .on_click(cx.listener(move |_this, _event, _window, cx| {
                        let _ = toggle_app.update(cx, |app, cx| app.toggle_group(id, cx));
                    }))
                    .child(tree_chevron(expanded, theme.chevron)),
            )
            .child(tree_icon("icons/folder.svg", theme.icon_group))
            .child(label);
        let row = tree_row_with_rect(self.app.clone(), row, format!("group-{id}"));
        let toggle_id = row_id.clone();
        let row = self.nav_row(
            row,
            NavRow::new(row_id, group.name.clone()).branch(
                expanded,
                Rc::new(move |this, _window, cx| this.activate_tree_id(&toggle_id, cx)),
            ),
        );

        let mut body = div().flex().flex_col().w_full().child(row);
        if expanded {
            let children = self.nested(|| {
                let mut children = div().flex().flex_col().w_full().pl(px(12.0));
                for child in &group.children {
                    children = children.child(self.render_tree_entry(
                        child,
                        connections,
                        group_rename,
                        &group_path,
                        matched,
                        cx,
                    ));
                }
                children
            });
            body = body.child(children);
        }
        body.into_any_element()
    }
}

/// The connections the tree draws, for tests of what filters them.
#[cfg(test)]
pub(super) fn visible_connection_ids(app: &AppView) -> Vec<String> {
    snapshot_connections(app, None)
        .into_iter()
        .map(|connection| connection.id)
        .collect()
}

fn group_has_visible_connection(group: &ConnectionGroup, connections: &[TreeConnection]) -> bool {
    group.children.iter().any(|entry| match entry {
        GroupEntry::Connection(id) => connections.iter().any(|connection| &connection.id == id),
        GroupEntry::Group(child) => group_has_visible_connection(child, connections),
    })
}

impl Render for TreePane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let (
            theme,
            nav_font,
            nav_font_size,
            ui_zoom,
            connections,
            layout,
            rename,
            group_rename,
            group_renaming,
            tree_selection,
            search_query,
            search_expansion,
            workspace_filtering,
            workspace_scripts,
            workspace_name,
        ) = {
            let Some(app) = self.app.upgrade() else {
                return div().into_any_element();
            };
            let app = app.read(cx);
            let search_query = tree_search_query(&app.tree_search);
            (
                app.theme,
                app.nav_font(),
                app.nav_font_size(),
                app.ui_ctrl_wheel_zoom,
                snapshot_connections(app, search_query.as_deref()),
                app.tree_layout.clone(),
                app.rename_row(RowPane::Tree),
                app.group_rename
                    .as_ref()
                    .map(|edit| (edit.id, edit.input.clone())),
                app.group_rename.is_some(),
                app.tree_selection.items(),
                search_query,
                app.tree_search_expansion.clone(),
                app.active_workspace().is_some(),
                app.active_workspace()
                    .map(|workspace| {
                        app.query_files
                            .iter()
                            .enumerate()
                            .filter(|(_, file)| {
                                file.workspace_id.as_deref() == Some(workspace.id.as_str())
                            })
                            .map(|(index, file)| {
                                (index, file.name.clone(), query::query_file_key(file))
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default(),
                app.active_workspace()
                    .map(|workspace| workspace.name.clone()),
            )
        };
        self.theme = theme;
        self.searching = search_query.is_some();
        self.workspace_filtering = workspace_filtering;
        self.search_query = search_query;
        self.search_expansion = search_expansion;
        self.rename_row = rename;
        self.group_renaming = group_renaming;
        // A database/schema/object click moves the single selection off the connections: the
        // connection/group multi-selection must not stay painted behind it and make two rows look
        // selected. (Keyboard navigation already clears the multi-selection the same way.)
        let moved_off_connections = self
            .selected
            .as_deref()
            .is_some_and(|id| !list_ops::is_tree_selectable(id));
        self.selection = if moved_off_connections {
            BTreeSet::new()
        } else {
            tree_selection.into_iter().collect()
        };

        let range = self.visible_row_range();
        self.visible_row_range.set(range);

        // The row renderers record every drawn row here, in draw order (see `nav_row`).
        self.nav_build.borrow_mut().clear();
        self.nav_depth.set(0);

        let mut list = div().flex().flex_col().w_full();
        if let Some(name) = workspace_name {
            list = list.child(
                div()
                    .w_full()
                    .px_2()
                    .pt_2()
                    .pb_1()
                    .text_size(px(11.0))
                    .text_color(rgb(theme.text_muted))
                    .child(t!("workspace.scripts_section", name = name).to_string()),
            );
            for (index, name, key) in workspace_scripts {
                if self
                    .search_query
                    .as_deref()
                    .is_some_and(|query| !tree_search_matches(query, &name))
                {
                    continue;
                }
                list = list.child(self.render_workspace_script(index, &name, &key, cx));
            }
        }
        if layout.is_empty() && !self.searching {
            list = list.child(
                div()
                    .w_full()
                    .p_2()
                    .text_color(rgb(theme.text_muted))
                    .child(t!("sidebar.no_connections").to_string()),
            );
        }
        if self.workspace_filtering && connections.is_empty() {
            list = list.child(
                div()
                    .w_full()
                    .p_2()
                    .text_color(rgb(theme.text_muted))
                    .child(t!("workspace.no_connections").to_string()),
            );
        }
        for entry in &layout {
            list = list.child(self.render_tree_entry(
                entry,
                &connections,
                group_rename.as_ref(),
                "",
                false,
                cx,
            ));
        }
        self.nav_rows = std::mem::take(&mut *self.nav_build.borrow_mut());
        // A filtered tree with no rows says so instead of looking like an empty connection.
        if self.searching && self.nav_rows.is_empty() {
            list = div().flex().flex_col().w_full().child(
                div()
                    .w_full()
                    .p_2()
                    .text_color(rgb(theme.text_muted))
                    .child(t!("sidebar.no_match").to_string()),
            );
        }
        // Only connection/group rows take part in tree multi-selection; keeping just those avoids
        // cloning thousands of table leaf ids every frame.
        self.visible_ids = self
            .nav_rows
            .iter()
            .map(|row| row.id.as_str())
            .filter(|id| list_ops::is_tree_selectable(id))
            .map(str::to_string)
            .collect();
        // A locate action retries here until its row is drawn (an object leaf appears only after
        // its database's tables load), then scrolls it into view.
        self.reveal_pending(cx);
        // Rows that are no longer drawn must not keep stale bounds.
        let drawn: std::collections::HashSet<&str> =
            self.nav_rows.iter().map(|row| row.id.as_str()).collect();
        self.row_bounds
            .borrow_mut()
            .retain(|id, _| drawn.contains(id.as_str()));

        // The drag hit-test reads last frame's rectangles; drop them now so the rows can republish
        // them during this frame's paint. The drop indicator itself is drawn by `AppView` (which
        // re-renders on every drag move), not here.
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, _| app.clear_tree_row_rects());
        }

        let zoom_overlay = ui_zoom.then(|| {
            let app = self.app.clone();
            canvas(
                |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |_bounds, hitbox, window, _cx| {
                    let app = app.clone();
                    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture || !hitbox.should_handle_scroll(window) {
                            return;
                        }
                        if !(event.modifiers.control || event.modifiers.platform) {
                            return;
                        }
                        let dy = match event.delta {
                            ScrollDelta::Lines(delta) => delta.y,
                            ScrollDelta::Pixels(delta) => f32::from(delta.y),
                        };
                        if dy == 0.0 {
                            return;
                        }
                        let app = app.clone();
                        let consumed = app
                            .update(cx, |app, cx| {
                                app.zoom_nav_font(if dy > 0.0 { 1.0 } else { -1.0 }, cx)
                            })
                            .unwrap_or(false);
                        if consumed {
                            cx.stop_propagation();
                        }
                    });
                },
            )
            .absolute()
            .inset_0()
            .into_any_element()
        });

        let container = div()
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .h_full()
            .min_h(px(0.0))
            .when_some(zoom_overlay, |container, overlay| container.child(overlay))
            .child(
                div()
                    .id("sidebar-scroll")
                    .key_context(TREE_CONTEXT)
                    .flex()
                    .flex_col()
                    .w_full()
                    .flex_1()
                    .min_h(px(0.0))
                    .py_1()
                    .when_some(nav_font, |el, font| el.font_family(font))
                    .text_size(px(nav_font_size))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .track_focus(&self.focus)
                    // The render window follows the scroll offset; a wheel scroll changes the
                    // offset inside the scroll container without re-rendering this entity, so
                    // notify it to rebuild the rows around the new viewport. A manual scroll
                    // also supersedes any queued/delayed reveal so the view is not pulled back
                    // to the selected row.
                    .on_scroll(cx.listener(|this, _event: &ScrollEvent, _window, cx| {
                        this.cancel_reveal();
                        cx.notify();
                    }))
                    // Keyboard navigation: keymap commands, rebindable from Options → Shortcuts.
                    .on_action(cx.listener(|this, _: &TreeUp, _window, cx| this.nav_move(-1, cx)))
                    .on_action(cx.listener(|this, _: &TreeDown, _window, cx| this.nav_move(1, cx)))
                    .on_action(cx.listener(|this, _: &TreePageUp, _window, cx| {
                        let page = this.nav_page();
                        this.nav_move(-page, cx);
                    }))
                    .on_action(cx.listener(|this, _: &TreePageDown, _window, cx| {
                        let page = this.nav_page();
                        this.nav_move(page, cx);
                    }))
                    .on_action(cx.listener(|this, _: &TreeHome, _window, cx| {
                        if !this.nav_rows.is_empty() {
                            this.nav_select(0, cx);
                        }
                    }))
                    .on_action(cx.listener(|this, _: &TreeEnd, _window, cx| {
                        if let Some(last) = this.nav_rows.len().checked_sub(1) {
                            this.nav_select(last, cx);
                        }
                    }))
                    .on_action(
                        cx.listener(|this, _: &TreeExpand, window, cx| this.nav_expand(window, cx)),
                    )
                    .on_action(cx.listener(|this, _: &TreeCollapse, window, cx| {
                        this.nav_collapse(window, cx)
                    }))
                    .on_action(
                        cx.listener(|this, _: &TreeOpen, window, cx| this.nav_open(window, cx)),
                    )
                    .on_action(
                        cx.listener(|this, _: &TreeDesign, _window, cx| this.tree_design(cx)),
                    )
                    .on_action(
                        cx.listener(|this, _: &TreeRename, window, cx| {
                            this.tree_rename(window, cx)
                        }),
                    )
                    .on_action(cx.listener(|this, _: &TreeCopy, _window, cx| this.tree_copy(cx)))
                    // `secondary-v` also reaches an open in-place rename editor (a `ui::TextInput`
                    // nested inside this div): gpui-kit's own `"Input"` context binds `cmd-v`/
                    // `ctrl-v` to its `Paste` action, and gpui resolves a keystroke from the
                    // focused element's context chain innermost-first, so the editor's own paste
                    // wins while it is focused and `TreePaste` only fires when the tree pane itself
                    // has focus — never both for the same keystroke.
                    //
                    // One handler covers both paste targets: a DataGrip "Copy DataSource" payload
                    // imports connections; otherwise the remembered table (structure + data) is
                    // duplicated. Prefer DataGrip when both could apply so an OS clipboard paste
                    // is never swallowed by an in-app table clipboard.
                    .on_action(cx.listener(|this, _: &TreePaste, _window, cx| {
                        // Resolving the DataGrip paste destination may read the tree's selection.
                        let app = this.app.clone();
                        cx.defer(move |cx| {
                            let _ = app.update(cx, |app, cx| {
                                if app.clipboard_has_datagrip(cx) {
                                    app.paste_datagrip_connections(cx);
                                } else {
                                    app.paste_table_clipboard_from_tree(cx);
                                }
                            });
                        });
                    }))
                    .on_action(
                        cx.listener(|this, _: &TreeDelete, _window, cx| this.tree_delete(cx)),
                    )
                    .on_action(
                        cx.listener(|this, _: &TreeSelectAll, _window, cx| {
                            this.tree_select_all(cx)
                        }),
                    )
                    .on_action(cx.listener(|this, _: &TreeFocusSearch, window, cx| {
                        if let Some(app) = this.app.upgrade() {
                            app.update(cx, |app, cx| app.focus_tree_search(window, cx));
                        }
                    }))
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        this.tree_key(event, window, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            // Clicking outside the in-place rename commits it (the editor swallows
                            // clicks on itself), then the tree takes focus so F2 works.
                            this.commit_pending_rename(cx);
                            window.focus(&this.focus, cx);
                            // Start a rubber band unless the press lands on a connection/group row,
                            // which starts a drag-reorder instead.
                            if let Some(app) = this.app.upgrade() {
                                let on_row = app.read(cx).tree_press_on_reorder_row(event.position);
                                if !on_row {
                                    app.update(cx, |app, cx| {
                                        app.begin_tree_marquee(event.position, event.modifiers, cx);
                                    });
                                }
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            // Only the blank area reaches here: every row's right-click handler
                            // stops propagation.
                            window.focus(&this.focus, cx);
                            this.selected = None;
                            this.selected_table = None;
                            if let Some(app) = this.app.upgrade() {
                                app.update(cx, |app, cx| {
                                    app.tree_selection.clear();
                                    app.context_menu = Some(ContextMenu {
                                        target: ContextTarget::TreeBlank,
                                        position: event.position,
                                    });
                                    cx.notify();
                                });
                            }
                        }),
                    )
                    .child(list),
            )
            // gpui does not paint a scrollbar for an overflow container; this one can be
            // dragged, and clicking its track jumps there.
            .child(
                Scrollbar::vertical(&self.scroll)
                    .mode(ScrollbarMode::Scrolling)
                    .id("sidebar-scrollbar"),
            );
        let app = self.app.clone();
        div()
            .w_full()
            .h_full()
            .on_children_prepainted(move |bounds, _window, cx| {
                let Some(rect) = bounds.first().copied() else {
                    return;
                };
                let _ = app.update(cx, |app, _| app.note_tree_bounds(rect));
            })
            .child(container)
            .into_any_element()
    }
}

/// The connection tree's busy indicator: the same spinner a connecting connection row draws, placed
/// at the right end of whichever row is loading (a tree never gets a "加载中..." placeholder row).
fn tree_loading_spinner(id: SharedString, theme: Theme) -> impl IntoElement {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .tooltip(ui::text_tooltip(t!("common.loading").to_string()))
        .child(
            Spinner::new()
                .with_size(gpui_kit::component::Size::Small)
                .color(rgb(theme.warning).into()),
        )
}

/// Whether a click event was actually a drag (press and release far apart), so a row drag of the
/// multi-selection does not collapse the selection on release.
fn click_was_drag(event: &ClickEvent) -> bool {
    let ClickEvent::Mouse(mouse) = event else {
        return false;
    };
    let dx = f32::from(mouse.up.position.x) - f32::from(mouse.down.position.x);
    let dy = f32::from(mouse.up.position.y) - f32::from(mouse.down.position.y);
    dx.hypot(dy) > 4.0
}

/// Wrap a connection-tree row so it publishes its window-space rectangle for the drag hit test.
fn tree_row_with_rect(
    app: WeakEntity<AppView>,
    row: impl IntoElement + 'static,
    key: String,
) -> AnyElement {
    div()
        .on_children_prepainted(move |bounds, _window, cx| {
            let Some(rect) = bounds.first().copied() else {
                return;
            };
            let _ = app.update(cx, |app, _| app.note_tree_row_rect(key.clone(), rect));
        })
        .child(row)
        .into_any_element()
}

/// Draw the drag-and-drop indicator (a 2px line or a group highlight) in window coordinates.
pub(super) fn tree_drop_indicator_element(hint: groups::TreeDropHint, theme: Theme) -> AnyElement {
    let element = match hint {
        groups::TreeDropHint::Line(bounds) => div()
            .absolute()
            .left(bounds.left())
            .top(bounds.top())
            .w(bounds.size.width)
            .h(px(2.0))
            .bg(rgb(theme.brand))
            .into_any_element(),
        groups::TreeDropHint::Highlight(bounds) => div()
            .absolute()
            .left(bounds.left())
            .top(bounds.top())
            .w(bounds.size.width)
            .h(bounds.size.height)
            .rounded_sm()
            .border_1()
            .border_color(rgb(theme.brand))
            .bg(rgba(0x3b82f622))
            .into_any_element(),
    };
    deferred(element).with_priority(60).into_any_element()
}

/// Draw the connection tree's rubber-band selection rectangle in window coordinates (like the
/// drop indicator, which `AppView` renders above the panes so it can track the pointer).
pub(super) fn tree_marquee_element(
    origin: Point<Pixels>,
    current: Point<Pixels>,
    bounds: Bounds<Pixels>,
    theme: Theme,
) -> AnyElement {
    let left = origin.x.min(current.x).max(bounds.left());
    let top = origin.y.min(current.y).max(bounds.top());
    let right = origin.x.max(current.x).min(bounds.right());
    let bottom = origin.y.max(current.y).min(bounds.bottom());
    let width = (right - left).max(px(0.0));
    let height = (bottom - top).max(px(0.0));
    if width <= px(0.0) || height <= px(0.0) {
        return div().into_any_element();
    }
    deferred(
        div()
            .absolute()
            .left(left)
            .top(top)
            .w(width)
            .h(height)
            .rounded(px(2.0))
            .bg(rgba((theme.brand << 8) | 0x22))
            .border_1()
            .border_color(rgb(theme.brand)),
    )
    .with_priority(61)
    .into_any_element()
}

#[cfg(test)]
mod nav_tests {
    use super::{
        BTreeMap, BTreeSet, Category, CategoryExpansion, ConnectionGroup, DatabaseNode, GroupEntry,
        Loadable, NavRow, Rc, collect_connection_group_paths, collect_matched_group_connections,
        database_row_is_rendered, group_in_search, nav_parent, qualified_connection_matches,
        search_result_target, snapshot_database, table_nav_row, table_search_matches,
        tree_search_query, tree_visible_row_range, typeahead_target,
    };

    #[gpui_kit::test]
    fn datagrip_paste_into_empty_tree_imports_at_root(cx: &mut gpui::TestAppContext) {
        use super::{AppView, ConfigStore, Runtime, TreePaste, px};
        use gpui::{AppContext, ClipboardItem, VisualTestContext, size};
        use rustgrid_core::DriverRegistry;
        use std::sync::Arc;

        let path = std::env::temp_dir().join(format!(
            "rustgrid-tree-paste-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = Arc::new(ConfigStore::with_root(&path));
        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(rustgrid_sqlite::SqliteDriver::new()));
        let (app, tree) = cx.update(|cx| {
            gpui_kit::init(cx);
            let app = cx.new(|cx| {
                AppView::new(
                    Arc::new(registry),
                    config.clone(),
                    Arc::new(Runtime::new()),
                    cx,
                )
            });
            let tree = app.read(cx).tree_pane.clone();
            (app, tree)
        });
        let (window, tree) = crate::app::open_test_window(cx, size(px(400.), px(300.)), tree);
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.update(|window, cx| {
            let focus = tree.read(cx).focus_handle();
            window.focus(&focus, cx);
            let _ = window.draw(cx);
            cx.write_to_clipboard(ClipboardItem::new_string(
                "#DataSourceSettings#\n#BEGIN#\n<data-source name=\"local\"><jdbc-url>jdbc:sqlite:/tmp/local.db</jdbc-url></data-source>\n<data-source name=\"strict\"><jdbc-url>jdbc:sqlserver://db;encrypt=strict</jdbc-url></data-source>\n#END#".into(),
            ));
            window.dispatch_action(Box::new(TreePaste), cx);
        });
        cx.update(|_, cx| {
            let app = app.read(cx);
            let [node] = app.connections.as_slice() else {
                panic!("expected one imported connection");
            };
            assert_eq!(node.profile.name, "local");
            assert!(
                app.error_dialog
                    .as_deref()
                    .unwrap()
                    .contains("encrypt=strict")
            );
            assert!(matches!(
                app.tree_layout.as_slice(),
                [GroupEntry::Connection(id)] if id == &node.profile.id
            ));
        });
        std::fs::remove_dir_all(path).unwrap();
    }

    /// `secondary-v` on the tree pane is bound to `TreePaste`, but an open in-place rename
    /// editor is a `ui::TextInput` nested inside that same pane, and gpui-kit's own `"Input"`
    /// context binds `cmd-v`/`ctrl-v` to its own `Paste` action. gpui resolves a keystroke from
    /// the focused element's context chain innermost-first, so the editor's own paste must win
    /// while it is focused: pasting a DataGrip clipboard payload there must not import it as a
    /// connection.
    #[gpui_kit::test]
    fn datagrip_paste_does_not_hijack_an_open_rename_editor(cx: &mut gpui::TestAppContext) {
        use super::{AppView, ConfigStore, Runtime, px};
        use gpui::{AppContext, ClipboardItem, Keystroke, VisualTestContext, size};
        use rustgrid_core::DriverRegistry;
        use std::sync::Arc;

        let path = std::env::temp_dir().join(format!(
            "rustgrid-tree-rename-paste-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = Arc::new(ConfigStore::with_root(&path));
        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(rustgrid_sqlite::SqliteDriver::new()));
        let (app, tree) = cx.update(|cx| {
            gpui_kit::init(cx);
            let app = cx.new(|cx| {
                AppView::new(
                    Arc::new(registry),
                    config.clone(),
                    Arc::new(Runtime::new()),
                    cx,
                )
            });
            let tree = app.read(cx).tree_pane.clone();
            (app, tree)
        });
        let (window, tree) = crate::app::open_test_window(cx, size(px(400.), px(300.)), tree);
        let mut cx = VisualTestContext::from_window(window, cx);

        // Opening a new group starts an in-place rename editor; drawing once lets the editor's
        // lazily created inner kit state come into existence and take the focus
        // `begin_group_rename` already requested for it.
        let initial_name = cx.update(|window, cx| {
            let focus = tree.read(cx).focus_handle();
            window.focus(&focus, cx);
            app.update(cx, |app, cx| app.add_group(window, cx));
            let _ = window.draw(cx);
            app.read(cx)
                .group_rename
                .as_ref()
                .expect("add_group opens an in-place rename editor")
                .name
                .clone()
        });

        cx.update(|window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(
                "#DataSourceSettings#\n#BEGIN#\n<data-source name=\"hijacked\"><jdbc-url>jdbc:sqlite:/tmp/hijacked.db</jdbc-url></data-source>\n#END#".into(),
            ));
            let os = cx.platform_info().os;
            let keystroke = Keystroke::parse_with_os("secondary-v", os).unwrap();
            window.dispatch_keystroke(keystroke, cx);
        });

        cx.update(|_, cx| {
            let app = app.read(cx);
            assert!(
                app.connections.is_empty(),
                "pasting into the rename editor must not import a DataGrip connection"
            );
            assert!(app.error_dialog.is_none());
            let edit = app
                .group_rename
                .as_ref()
                .expect("the rename editor is still open");
            // The editor's own paste must have actually run (proving the keystroke reached it,
            // not just that nothing happened at all): its text changed and now contains the
            // clipboard's own marker text, regardless of how it treats the payload's newlines.
            assert_ne!(edit.name, initial_name);
            assert!(edit.name.contains("hijacked"));
        });
        std::fs::remove_dir_all(path).unwrap();
    }

    fn table(name: &str, kind: rustgrid_core::ObjectKind) -> rustgrid_core::TableInfo {
        rustgrid_core::TableInfo {
            name: name.into(),
            kind,
            updatable: false,
        }
    }

    fn search_group(name: &str, children: Vec<GroupEntry>) -> ConnectionGroup {
        ConnectionGroup {
            id: 1,
            name: name.into(),
            expanded: false,
            children,
        }
    }

    fn database(
        name: &str,
        tables: Vec<rustgrid_core::TableInfo>,
        schemas: &[&str],
    ) -> DatabaseNode {
        DatabaseNode {
            name: name.into(),
            tables: Loadable::Loaded(Rc::new(tables)),
            table_statuses: Loadable::Idle,
            routines: Loadable::Idle,
            sequences: Loadable::Idle,
            opened: true,
            expanded: false,
            categories: CategoryExpansion::default(),
            schema_categories: BTreeMap::new(),
            expanded_schemas: BTreeSet::new(),
            opened_schemas: BTreeSet::new(),
            schemas: Some(Loadable::Loaded(
                schemas.iter().map(|schema| schema.to_string()).collect(),
            )),
            object_cursor: None,
            object_pattern: None,
            namespaces: Loadable::Idle,
        }
    }

    #[test]
    fn schema_categories_expand_independently() {
        let mut database = database(
            "shop",
            vec![
                table("public.users", rustgrid_core::ObjectKind::Table),
                table("test2.orders", rustgrid_core::ObjectKind::Table),
            ],
            &["public", "test2"],
        );
        database
            .categories_in_mut(Some("public"))
            .toggle(Category::Tables);
        let public = database
            .schema_categories
            .get("public")
            .copied()
            .expect("public expansion");
        assert!(public.get(Category::Tables));
        assert!(
            !database
                .schema_categories
                .get("test2")
                .is_some_and(|expansion| expansion.get(Category::Tables))
        );
        assert!(!database.categories.get(Category::Tables));

        let snapshot = snapshot_database(
            &database,
            0,
            None,
            None,
            false,
            false,
            0,
            &BTreeMap::new(),
            false,
        )
        .expect("database snapshot");
        assert!(snapshot.category_expanded(Category::Tables, Some("public")));
        assert!(!snapshot.category_expanded(Category::Tables, Some("test2")));
        assert!(!snapshot.category_expanded(Category::Tables, None));
    }

    #[test]
    fn the_search_box_enters_the_first_or_last_table_result() {
        fn row(id: &str, table: Option<&str>) -> NavRow {
            let mut row = NavRow::new(id.to_string(), id);
            row.table = table.map(|name| (0, 0, name.to_string(), false));
            row
        }
        let rows = vec![
            row("group-1", None),
            row("conn-0", None),
            row("db-0-0", None),
            row("cat-0-0-tables", None),
            row("tbl-0-0-a", Some("a")),
            row("tbl-0-0-b", Some("b")),
        ];
        // Down enters at the first table, Up at the last: one keystroke selects a result.
        assert_eq!(search_result_target(&rows, true), Some(4));
        assert_eq!(search_result_target(&rows, false), Some(5));

        // A filter that only matched branches falls back to the first / last drawn row.
        assert_eq!(search_result_target(&rows[..4], true), Some(0));
        assert_eq!(search_result_target(&rows[..4], false), Some(3));
        assert_eq!(search_result_target(&[], true), None);
        assert_eq!(search_result_target(&[], false), None);
    }

    #[test]
    fn the_tree_render_window_covers_the_viewport_and_skips_far_rows() {
        // Top of the list: the first screenful plus overscan is rendered, not thousands of rows.
        let (start, end) = tree_visible_row_range(0.0, 600.0);
        assert_eq!(start, 0);
        assert!((30..100).contains(&end), "rendered rows: {start}..{end}");
        // A deep scroll moves the window with the offset instead of growing it.
        let (start, end) = tree_visible_row_range(2000.0, 600.0);
        assert!(start > 60, "first rendered row: {start}");
        assert!(start < 100, "first rendered row: {start}");
        assert!(end - start < 100, "rendered rows: {start}..{end}");
        // Before the first layout the fallback viewport still renders a screenful.
        let (_, end) = tree_visible_row_range(0.0, 0.0);
        assert!(end >= 40);
    }

    #[test]
    fn an_expanded_database_renders_outside_the_render_window() {
        let window = (20, 50);
        // A collapsed database far outside the viewport is replaced by a spacer.
        assert!(!database_row_is_rendered(false, 2, window));
        assert!(!database_row_is_rendered(false, 80, window));
        assert!(database_row_is_rendered(false, 25, window));
        // A database with expanded children must still be rendered when its own row scrolls
        // out of the window: skipping it would drop its descendants and collapse the list height,
        // snapping the scroll back to the top while browsing a long table list.
        assert!(database_row_is_rendered(true, 2, window));
        assert!(database_row_is_rendered(true, 80, window));
    }

    #[gpui_kit::test]
    fn scrolling_a_long_table_list_keeps_the_database_subtree(cx: &mut gpui::TestAppContext) {
        use super::{AppView, ConfigStore, Runtime, px};
        use crate::session::{ConnectionNode, ConnectionStatus};
        use gpui::{AppContext, Render as _, VisualTestContext, point, size};
        use rustgrid_core::{ConnectionProfile, DriverId, DriverRegistry, ObjectKind, TableInfo};
        use std::sync::Arc;

        let path = std::env::temp_dir().join(format!(
            "rustgrid-tree-scroll-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = Arc::new(ConfigStore::with_root(&path));
        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(rustgrid_sqlite::SqliteDriver::new()));
        let (app, tree) = cx.update(|cx| {
            gpui_kit::init(cx);
            let app = cx.new(|cx| {
                AppView::new(
                    Arc::new(registry),
                    config.clone(),
                    Arc::new(Runtime::new()),
                    cx,
                )
            });
            app.update(cx, |app, _| {
                let tables = (0..80)
                    .map(|index| TableInfo {
                        name: format!("t{index:02}"),
                        kind: ObjectKind::Table,
                        updatable: false,
                    })
                    .collect();
                app.connections.push(ConnectionNode {
                    profile: ConnectionProfile {
                        id: "scroll-test".into(),
                        name: "scroll-test".into(),
                        driver: DriverId::new("sqlite"),
                        host: String::new(),
                        port: 0,
                        username: String::new(),
                        database: None,
                        options: Default::default(),
                        settings: Default::default(),
                    },
                    password: None,
                    password_saved: false,
                    status: ConnectionStatus::Disconnected,
                    databases: Loadable::Loaded(vec![DatabaseNode {
                        name: "main".into(),
                        tables: Loadable::Loaded(Rc::new(tables)),
                        table_statuses: Loadable::Idle,
                        routines: Loadable::Idle,
                        sequences: Loadable::Idle,
                        opened: true,
                        expanded: true,
                        categories: CategoryExpansion {
                            tables: true,
                            ..Default::default()
                        },
                        schema_categories: BTreeMap::new(),
                        expanded_schemas: BTreeSet::new(),
                        opened_schemas: BTreeSet::new(),
                        schemas: None,
                        object_cursor: None,
                        object_pattern: None,
                        namespaces: Loadable::Idle,
                    }]),
                    expanded: true,
                });
                app.tree_layout
                    .push(GroupEntry::Connection("scroll-test".into()));
            });
            let tree = app.read(cx).tree_pane.clone();
            tree.update(cx, |_, cx| cx.notify());
            (app, tree)
        });
        let (window, tree) = crate::app::open_test_window(cx, size(px(400.), px(240.)), tree);
        let mut cx = VisualTestContext::from_window(window, cx);
        let initial_rows = cx.update(|window, cx| {
            tree.update(cx, |tree, cx| {
                let _ = tree.render(window, cx);
                tree.nav_rows.len()
            })
        });
        assert!(
            initial_rows > 80,
            "expected the table rows to be built, got {initial_rows}"
        );

        // Scroll far past the database row (row 1) so the render window no longer includes it.
        let offset = point(px(0.), px(-600.));
        cx.update(|window, cx| {
            tree.update(cx, |tree, cx| {
                tree.scroll.set_offset(offset);
                let _ = tree.render(window, cx);
                assert_eq!(tree.nav_rows.len(), initial_rows);
                assert!(
                    tree.nav_rows.iter().any(|row| row.id == "tbl-0-0-t79"),
                    "expanded table rows must stay while scrolling past the database row"
                );
                assert_eq!(tree.scroll.offset().y, px(-600.));
            });
        });
        drop(app);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn a_rows_parent_is_the_nearest_shallower_row_above_it() {
        // conn, db, Tables, t1, t2, Views, db2
        let depths = [0, 1, 2, 3, 3, 2, 1];
        assert_eq!(nav_parent(&depths, 0), None);
        assert_eq!(nav_parent(&depths, 3), Some(2));
        assert_eq!(nav_parent(&depths, 4), Some(2));
        assert_eq!(nav_parent(&depths, 5), Some(1));
        assert_eq!(nav_parent(&depths, 6), Some(0));
    }

    #[test]
    fn typing_jumps_to_the_next_matching_row_and_repeating_a_letter_cycles() {
        let labels = ["Tables", "customers", "orders", "Customer_notes", "users"];
        assert_eq!(typeahead_target(&labels, None, "c"), Some(1));
        assert_eq!(typeahead_target(&labels, Some(1), "c"), Some(3));
        assert_eq!(typeahead_target(&labels, Some(3), "c"), Some(1));
        // A longer name may stay on the current row.
        assert_eq!(typeahead_target(&labels, Some(1), "cust"), Some(1));
        assert_eq!(typeahead_target(&labels, Some(1), "customer_"), Some(3));
        assert_eq!(typeahead_target(&labels, Some(0), "zz"), None);
        assert_eq!(typeahead_target(&[], None, "a"), None);
    }

    #[test]
    fn the_search_query_is_trimmed_lower_cased_and_path_separator_aware() {
        assert_eq!(
            tree_search_query("  ORDER.ORDER_INFO ").as_deref(),
            Some("order.order_info")
        );
        assert_eq!(
            tree_search_query("ORDER/ORDER_INFO").as_deref(),
            Some("order.order_info")
        );
        assert_eq!(tree_search_query("   "), None);
        assert_eq!(tree_search_query(""), None);
    }

    #[test]
    fn a_group_path_addresses_nested_groups_and_their_connections() {
        let layout = vec![
            GroupEntry::Connection("root".into()),
            GroupEntry::Group(search_group(
                "dev",
                vec![
                    GroupEntry::Connection("mysql_loc".into()),
                    GroupEntry::Group(search_group(
                        "inner",
                        vec![GroupEntry::Connection("deep".into())],
                    )),
                ],
            )),
            GroupEntry::Group(search_group(
                "prod",
                vec![GroupEntry::Connection("live".into())],
            )),
        ];
        let mut paths = BTreeMap::new();
        collect_connection_group_paths(&layout, "", &mut paths);
        assert_eq!(paths["root"], "");
        assert_eq!(paths["mysql_loc"], "dev");
        assert_eq!(paths["deep"], "dev.inner");
        assert_eq!(paths["live"], "prod");

        let query = tree_search_query("dev.inner.deep").unwrap();
        assert!(qualified_connection_matches(
            &query,
            "deep",
            Some("dev.inner")
        ));
        let query = tree_search_query("inner.deep").unwrap();
        assert!(qualified_connection_matches(
            &query,
            "deep",
            Some("dev.inner")
        ));
        let query = tree_search_query("prod.deep").unwrap();
        assert!(!qualified_connection_matches(
            &query,
            "deep",
            Some("dev.inner")
        ));
        // A root-level connection has no group prefix.
        let query = tree_search_query("dev.root").unwrap();
        assert!(!qualified_connection_matches(&query, "root", Some("")));
        assert!(!qualified_connection_matches(&query, "root", None));
    }

    #[test]
    fn searching_a_group_keeps_the_connections_inside_it() {
        let layout = vec![
            GroupEntry::Group(search_group(
                "dev",
                vec![
                    GroupEntry::Connection("mysql_loc".into()),
                    GroupEntry::Group(search_group(
                        "inner",
                        vec![GroupEntry::Connection("deep".into())],
                    )),
                ],
            )),
            GroupEntry::Group(search_group(
                "prod",
                vec![GroupEntry::Connection("live".into())],
            )),
        ];
        let matched = |text: &str| {
            let query = tree_search_query(text).unwrap();
            let mut matched = BTreeSet::new();
            collect_matched_group_connections(&layout, &query, "", &mut matched);
            matched
        };
        // A matched group surfaces the connections of its whole subtree.
        assert_eq!(
            matched("dev"),
            ["deep", "mysql_loc"]
                .into_iter()
                .map(String::from)
                .collect::<BTreeSet<_>>()
        );
        // A nested group is reachable by its own name and lists its own connections.
        assert_eq!(
            matched("inner"),
            ["deep"]
                .into_iter()
                .map(String::from)
                .collect::<BTreeSet<_>>()
        );
        // A group name that matches nothing surfaces no connection.
        assert!(matched("nothing").is_empty());
    }

    #[test]
    fn a_group_branch_is_kept_only_for_a_match_on_it_or_below_it() {
        let outer = search_group(
            "dev",
            vec![
                GroupEntry::Connection("deep".into()),
                GroupEntry::Group(search_group("inner", vec![])),
            ],
        );

        // A surviving connection below it keeps the branch.
        assert!(group_in_search(&outer, &|id| id == "deep", "nomatch", ""));
        // A matched nested group keeps the branch even with no connections of its own.
        assert!(group_in_search(&outer, &|_| false, "inner", ""));
        // Its own name/path match keeps it, with or without children.
        assert!(group_in_search(&outer, &|_| false, "dev", ""));
        // Nothing matches: the group is skipped.
        assert!(!group_in_search(&outer, &|_| false, "nothing", ""));
    }

    #[test]
    fn a_table_matches_its_bare_schema_or_fully_qualified_name() {
        let qualified = table("ORDER.ORDER_INFO", rustgrid_core::ObjectKind::Table);
        let query = tree_search_query("ORDER.ORDER_INFO").unwrap();
        assert!(table_search_matches(&query, &qualified, "shop"));
        // `database.schema.table` reaches the same table.
        let query = tree_search_query("shop.ORDER.ORDER_INFO").unwrap();
        assert!(table_search_matches(&query, &qualified, "shop"));
        let query = tree_search_query("order_info").unwrap();
        assert!(table_search_matches(&query, &qualified, "shop"));
        let query = tree_search_query("sales").unwrap();
        assert!(!table_search_matches(&query, &qualified, "shop"));
        // The schema alone qualifies (`schema.table` and `database.schema.table` both contain it).
        let query = tree_search_query("shop.ORDER").unwrap();
        assert!(table_search_matches(&query, &qualified, "shop"));
        let query = tree_search_query("archive.ORDER.ORDER_INFO").unwrap();
        assert!(!table_search_matches(&query, &qualified, "shop"));

        // A schema-less engine's database is the qualifier the tree does not show.
        let plain = table("users", rustgrid_core::ObjectKind::Table);
        let query = tree_search_query("shop.users").unwrap();
        assert!(table_search_matches(&query, &plain, "shop"));
        let query = tree_search_query("archive.users").unwrap();
        assert!(!table_search_matches(&query, &plain, "shop"));
    }

    #[test]
    fn a_schema_qualified_search_keeps_the_table_and_its_branch() {
        let database = database(
            "shop",
            vec![
                table("public.users", rustgrid_core::ObjectKind::Table),
                table("sales.orders", rustgrid_core::ObjectKind::Table),
                table("ORDER.ORDER_INFO", rustgrid_core::ObjectKind::Table),
                table("ORDER.v_order", rustgrid_core::ObjectKind::View),
            ],
            &["public", "sales", "ORDER", "empty"],
        );
        let query = tree_search_query("shop.ORDER.ORDER_INFO").unwrap();
        let snapshot = snapshot_database(
            &database,
            2,
            None,
            Some(&query),
            false,
            false,
            0,
            &BTreeMap::new(),
            false,
        )
        .expect("a match");
        assert!(snapshot.searching);
        assert!(snapshot.expanded);
        assert_eq!(snapshot.index, 2);
        assert_eq!(snapshot.schemas, vec!["ORDER".to_string()]);
        let Loadable::Loaded(tables) = &snapshot.tables else {
            panic!("tables should be loaded");
        };
        assert_eq!(
            tables
                .iter()
                .map(|table| table.name.as_str())
                .collect::<Vec<_>>(),
            vec!["ORDER.ORDER_INFO"]
        );
        assert!(snapshot.expanded_schemas.contains("ORDER"));
        // 表 opens straight onto its match; 视图 has none and is not drawn at all.
        assert!(snapshot.shows_category(Category::Tables, Some("ORDER")));
        assert!(!snapshot.shows_category(Category::Views, Some("ORDER")));
        assert!(!snapshot.shows_category(Category::Functions, Some("ORDER")));
    }

    #[test]
    fn a_bare_search_skips_tables_in_unopened_schemas() {
        let mut database = database(
            "shop",
            vec![
                table("public.users", rustgrid_core::ObjectKind::Table),
                table("sales.orders", rustgrid_core::ObjectKind::Table),
            ],
            &["public", "sales"],
        );
        // Neither opened nor expanded: no table of that schema is a search result.
        let query = tree_search_query("users").unwrap();
        assert!(
            snapshot_database(
                &database,
                0,
                None,
                Some(&query),
                false,
                false,
                0,
                &BTreeMap::new(),
                false,
            )
            .is_none()
        );

        // Merely expanding a schema (keyboard Right) is not opening it: its tables are not
        // search results either.
        database.expanded_schemas.insert("public".to_string());
        let query = tree_search_query("users").unwrap();
        assert!(
            snapshot_database(
                &database,
                0,
                None,
                Some(&query),
                false,
                false,
                0,
                &BTreeMap::new(),
                false,
            )
            .is_none()
        );

        // An opened schema's table is found by its bare name.
        database.opened_schemas.insert("public".to_string());
        let query = tree_search_query("users").unwrap();
        let snapshot = snapshot_database(
            &database,
            0,
            None,
            Some(&query),
            false,
            false,
            0,
            &BTreeMap::new(),
            false,
        )
        .expect("a match");
        let Loadable::Loaded(tables) = &snapshot.tables else {
            panic!("tables should be loaded");
        };
        assert_eq!(
            tables
                .iter()
                .map(|table| table.name.as_str())
                .collect::<Vec<_>>(),
            vec!["public.users"]
        );
        assert_eq!(snapshot.schemas, vec!["public".to_string()]);

        // A table in a schema that was never opened is not pulled in by its bare name.
        let query = tree_search_query("orders").unwrap();
        assert!(
            snapshot_database(
                &database,
                0,
                None,
                Some(&query),
                false,
                false,
                0,
                &BTreeMap::new(),
                false,
            )
            .is_none()
        );

        // The schema name itself still locates it...
        let query = tree_search_query("sales").unwrap();
        let snapshot = snapshot_database(
            &database,
            0,
            None,
            Some(&query),
            false,
            false,
            0,
            &BTreeMap::new(),
            false,
        )
        .expect("a match");
        let Loadable::Loaded(tables) = &snapshot.tables else {
            panic!("tables should be loaded");
        };
        assert_eq!(
            tables
                .iter()
                .map(|table| table.name.as_str())
                .collect::<Vec<_>>(),
            vec!["sales.orders"]
        );

        // ...and so does a qualified `schema.table` query.
        let query = tree_search_query("sales.orders").unwrap();
        let snapshot = snapshot_database(
            &database,
            0,
            None,
            Some(&query),
            false,
            false,
            0,
            &BTreeMap::new(),
            false,
        )
        .expect("a match");
        assert_eq!(snapshot.schemas, vec!["sales".to_string()]);
        let Loadable::Loaded(tables) = &snapshot.tables else {
            panic!("tables should be loaded");
        };
        assert_eq!(
            tables
                .iter()
                .map(|table| table.name.as_str())
                .collect::<Vec<_>>(),
            vec!["sales.orders"]
        );
    }

    #[test]
    fn searching_a_schema_name_lists_its_tables_and_keeps_an_empty_schema() {
        let database = database(
            "shop",
            vec![
                table("public.users", rustgrid_core::ObjectKind::Table),
                table("sales.orders", rustgrid_core::ObjectKind::Table),
            ],
            &["public", "sales", "empty"],
        );
        let query = tree_search_query("sales").unwrap();
        let snapshot = snapshot_database(
            &database,
            0,
            None,
            Some(&query),
            false,
            false,
            0,
            &BTreeMap::new(),
            false,
        )
        .expect("a match");
        let Loadable::Loaded(tables) = &snapshot.tables else {
            panic!("tables should be loaded");
        };
        assert_eq!(
            tables
                .iter()
                .map(|table| table.name.as_str())
                .collect::<Vec<_>>(),
            vec!["sales.orders"]
        );
        assert_eq!(snapshot.schemas, vec!["sales".to_string()]);
        assert!(snapshot.expanded_schemas.contains("sales"));

        // A schema with no objects still matches by its own name.
        let query = tree_search_query("empty").unwrap();
        let snapshot = snapshot_database(
            &database,
            0,
            None,
            Some(&query),
            false,
            false,
            0,
            &BTreeMap::new(),
            false,
        )
        .expect("a match");
        assert_eq!(snapshot.schemas, vec!["empty".to_string()]);
        assert!(snapshot.expanded);
    }

    #[test]
    fn a_schema_less_database_match_lists_its_tables() {
        let database = database(
            "shop",
            vec![
                table("users", rustgrid_core::ObjectKind::Table),
                table("orders", rustgrid_core::ObjectKind::Table),
            ],
            &[],
        );
        let query = tree_search_query("shop").unwrap();
        let snapshot = snapshot_database(
            &database,
            0,
            None,
            Some(&query),
            false,
            false,
            0,
            &BTreeMap::new(),
            false,
        )
        .expect("a match");
        let Loadable::Loaded(tables) = &snapshot.tables else {
            panic!("tables should be loaded");
        };
        assert_eq!(tables.len(), 2);
        assert!(snapshot.expanded);
    }

    #[test]
    fn a_database_that_was_never_opened_is_not_searched_for_tables() {
        let mut database = database(
            "shop",
            vec![table("users", rustgrid_core::ObjectKind::Table)],
            &[],
        );
        database.opened = false;
        database.expanded = false;
        // The objects are not read (the search issues no catalog query of its own), so the table
        // does not match even if a stale cache were present.
        let query = tree_search_query("users").unwrap();
        assert!(
            snapshot_database(
                &database,
                0,
                None,
                Some(&query),
                false,
                false,
                0,
                &BTreeMap::new(),
                false,
            )
            .is_none()
        );

        // The database name is known from the database list, so it still locates its row.
        let query = tree_search_query("shop").unwrap();
        let snapshot = snapshot_database(
            &database,
            0,
            None,
            Some(&query),
            false,
            false,
            0,
            &BTreeMap::new(),
            false,
        )
        .expect("a match");
        assert!(matches!(snapshot.tables, Loadable::Idle));
        assert!(snapshot.schemas.is_empty());
    }

    #[test]
    fn a_matched_connection_keeps_its_databases_but_does_not_expand_them() {
        let database = database(
            "shop",
            vec![table("public.users", rustgrid_core::ObjectKind::Table)],
            &["public"],
        );
        let query = tree_search_query("nothing").unwrap();
        assert!(
            snapshot_database(
                &database,
                0,
                None,
                Some(&query),
                false,
                false,
                0,
                &BTreeMap::new(),
                false,
            )
            .is_none()
        );
        let snapshot = snapshot_database(
            &database,
            0,
            None,
            Some(&query),
            false,
            true,
            0,
            &BTreeMap::new(),
            false,
        )
        .expect("a child of a matched connection");
        assert!(!snapshot.expanded);
        let Loadable::Loaded(tables) = &snapshot.tables else {
            panic!("tables should be filtered, not idle");
        };
        assert!(tables.is_empty());
        assert!(snapshot.schemas.is_empty());
    }

    #[test]
    fn tree_search_matches_database_remark_and_keeps_remark_on_snapshot() {
        let database = database(
            "fusion_gold",
            vec![table("users", rustgrid_core::ObjectKind::Table)],
            &[],
        );
        let query = tree_search_query("国际版").unwrap();
        let snapshot = snapshot_database(
            &database,
            0,
            Some("国际版主库"),
            Some(&query),
            false,
            false,
            0,
            &BTreeMap::new(),
            false,
        )
        .expect("remark should match");
        assert_eq!(snapshot.remark.as_deref(), Some("国际版主库"));
        assert!(snapshot.expanded);
        let Loadable::Loaded(tables) = &snapshot.tables else {
            panic!("tables should be loaded");
        };
        assert_eq!(tables.len(), 1);

        let unrelated = tree_search_query("测试").unwrap();
        assert!(
            snapshot_database(
                &database,
                0,
                Some("国际版主库"),
                Some(&unrelated),
                false,
                false,
                0,
                &BTreeMap::new(),
                false,
            )
            .is_none()
        );
    }

    #[test]
    fn search_expansion_overrides_collapse_and_expand_matched_branches() {
        let mut opened_database = database(
            "shop",
            vec![table("public.users", rustgrid_core::ObjectKind::Table)],
            &["public"],
        );
        opened_database.opened_schemas.insert("public".to_string());
        let query = tree_search_query("users").unwrap();

        // Collapsing the database while searching hides its branch without touching the node.
        let mut expansions = BTreeMap::new();
        expansions.insert("db-0-0".to_string(), false);
        let snapshot = snapshot_database(
            &opened_database,
            0,
            None,
            Some(&query),
            false,
            false,
            0,
            &expansions,
            false,
        )
        .expect("a match");
        assert!(!snapshot.expanded);
        assert!(snapshot.expanded_schemas.contains("public"));

        // A schema can be collapsed independently, and the override is scoped to its row.
        expansions.clear();
        expansions.insert("schema-0-0-public".to_string(), false);
        let snapshot = snapshot_database(
            &opened_database,
            0,
            None,
            Some(&query),
            false,
            false,
            0,
            &expansions,
            false,
        )
        .expect("a match");
        assert!(snapshot.expanded);
        assert!(!snapshot.expanded_schemas.contains("public"));

        // A matched database keeps its schemas visible but collapsed by default; an override
        // expands one again.
        let matched_database = database(
            "shop",
            vec![table("sales.orders", rustgrid_core::ObjectKind::Table)],
            &["public", "sales"],
        );
        let query = tree_search_query("国际版").unwrap();
        let snapshot = snapshot_database(
            &matched_database,
            0,
            Some("国际版主库"),
            Some(&query),
            false,
            false,
            0,
            &BTreeMap::new(),
            false,
        )
        .expect("a match");
        assert!(snapshot.expanded);
        assert_eq!(
            snapshot.schemas,
            vec!["public".to_string(), "sales".to_string()]
        );
        assert!(snapshot.expanded_schemas.is_empty());
        let mut expansions = BTreeMap::new();
        expansions.insert("schema-0-0-public".to_string(), true);
        let snapshot = snapshot_database(
            &matched_database,
            0,
            Some("国际版主库"),
            Some(&query),
            false,
            false,
            0,
            &expansions,
            false,
        )
        .expect("a match");
        assert_eq!(
            snapshot.expanded_schemas.into_iter().collect::<Vec<_>>(),
            vec!["public".to_string()]
        );
    }

    #[test]
    fn schema_grouping_snapshot_switches_between_schema_nodes_and_flat_categories() {
        let mut database = database(
            "shop",
            vec![
                table("public.users", rustgrid_core::ObjectKind::Table),
                table("sales.orders", rustgrid_core::ObjectKind::Table),
            ],
            &["public", "sales"],
        );
        database.expanded = true;
        let grouped = snapshot_database(
            &database,
            0,
            None,
            None,
            false,
            false,
            0,
            &BTreeMap::new(),
            false,
        )
        .unwrap();
        assert_eq!(grouped.schemas, ["public", "sales"]);
        assert!(!grouped.flat);

        let flat = snapshot_database(
            &database,
            0,
            None,
            None,
            false,
            false,
            0,
            &BTreeMap::new(),
            true,
        )
        .unwrap();
        assert!(flat.schemas.is_empty());
        assert!(flat.flat);
        let Loadable::Loaded(tables) = flat.tables else {
            panic!("flat snapshot should retain all loaded tables");
        };
        assert_eq!(tables.len(), 2);
    }

    #[test]
    fn flat_schema_search_reaches_tables_in_unopened_schemas_and_keeps_qualified_labels() {
        let mut database = database(
            "shop",
            vec![
                table("public.users", rustgrid_core::ObjectKind::Table),
                table("sales.orders", rustgrid_core::ObjectKind::Table),
            ],
            &["public", "sales"],
        );
        database.opened_schemas.clear();
        let query = tree_search_query("orders").unwrap();
        let flat = snapshot_database(
            &database,
            0,
            None,
            Some(&query),
            false,
            false,
            0,
            &BTreeMap::new(),
            true,
        )
        .expect("an unopened schema's table should match in flat mode");
        let Loadable::Loaded(tables) = flat.tables else {
            panic!("search results should be loaded");
        };
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].name, "sales.orders");
        assert_eq!(table_nav_row(0, 0, &tables[0], true).label, "sales.orders");
        assert_eq!(table_nav_row(0, 0, &tables[0], false).label, "orders");
    }

    /// Turning the schema grouping off widens a schema-scoped object list to the whole database,
    /// and turning it back on never leaves a list without a schema.
    #[gpui_kit::test]
    fn toggling_schema_grouping_rescopes_the_object_list(cx: &mut gpui::TestAppContext) {
        use crate::app::*;
        use rustgrid_core::{ConnectionProfile, DriverId, DriverRegistry};
        use std::sync::Arc;

        let path = std::env::temp_dir().join(format!(
            "rustgrid-schema-grouping-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = Arc::new(ConfigStore::with_root(&path));
        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(rustgrid_postgresql::PostgresDriver::new()));
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| {
                AppView::new(
                    Arc::new(registry),
                    config.clone(),
                    Arc::new(Runtime::new()),
                    cx,
                )
            })
        });
        app.update(cx, |app, cx| {
            app.connections.push(ConnectionNode {
                profile: ConnectionProfile {
                    id: "grouping".into(),
                    name: "grouping".into(),
                    driver: DriverId::new("postgresql"),
                    host: String::new(),
                    port: 0,
                    username: String::new(),
                    database: None,
                    options: Default::default(),
                    settings: Default::default(),
                },
                password: None,
                password_saved: false,
                status: ConnectionStatus::Disconnected,
                databases: Loadable::Loaded(vec![database(
                    "shop",
                    vec![table("sales.orders", rustgrid_core::ObjectKind::Table)],
                    &["sales"],
                )]),
                expanded: true,
            });
            let scope = |app: &AppView, cx: &gpui::App| {
                app.object_pane
                    .as_ref()
                    .map(|pane| pane.read(cx).schema.clone())
            };
            let sales = Some("sales".to_string());
            app.show_object_category(0, 0, sales.clone(), Category::Tables, cx);
            assert_eq!(scope(app, cx), Some(sales.clone()));

            app.set_tree_group_schemas(false, cx);
            assert_eq!(scope(app, cx), Some(None));
            // A leaf still names its schema; the flat list keeps covering the database.
            app.show_object_category(0, 0, sales.clone(), Category::Views, cx);
            assert_eq!(scope(app, cx), Some(None));
            assert!(!config.load_settings().unwrap().tree_group_schemas);

            app.set_tree_group_schemas(true, cx);
            assert_eq!(scope(app, cx), None);
        });
        let _ = std::fs::remove_dir_all(&path);
    }
}
