use super::backup::reveal_in_file_manager;
use super::*;

/// The connection material a group run needs, snapshotted when Run is pressed (the group's live
/// membership is resolved then, so later changes wait for the next run).
struct GroupQueryJob {
    target_index: usize,
    /// The profile id, so a successful connect updates the right node even if profiles were
    /// reordered while the run was in flight.
    connection_id: String,
    /// An already-open connection; otherwise the job connects with the saved password.
    existing: Option<Arc<dyn Connection>>,
    profile: Option<rustgrid_core::ConnectionProfile>,
    /// Why there is no profile to connect with.
    profile_error: Option<String>,
    password: Option<String>,
    driver: Option<Arc<dyn rustgrid_core::Driver>>,
    dialect: rustgrid_core::DriverDialect,
}

/// One statement's outcome on one target, before it is installed into the UI.
struct GroupQueryOutcome {
    statement: String,
    elapsed: std::time::Duration,
    result: Result<Vec<rustgrid_core::QueryResult>, String>,
}

impl AppView {
    pub(super) fn default_query_connection(&self, cx: &Context<'_, Self>) -> Option<usize> {
        if let Some(workspace) = self.active_workspace() {
            return workspace.connection_ids.iter().find_map(|id| {
                self.connections
                    .iter()
                    .position(|node| &node.profile.id == id)
            });
        }
        // A database picked in the connection tree wins, even before its connection is connected.
        if let Some((connection_index, _)) = self.tree_selected_database(cx) {
            return Some(connection_index);
        }
        if let Some(pane) = self.object_pane.as_ref() {
            let pane = pane.read(cx);
            if matches!(
                self.connections
                    .get(pane.connection_index)
                    .map(|node| &node.status),
                Some(ConnectionStatus::Connected(_))
            ) {
                return Some(pane.connection_index);
            }
        }
        self.connections
            .iter()
            .position(|node| matches!(node.status, ConnectionStatus::Connected(_)))
    }

    pub(super) fn default_query_database(
        &self,
        connection_index: usize,
        cx: &Context<'_, Self>,
    ) -> Option<String> {
        // A database picked in the connection tree is the current database, so a new query defaults
        // to it rather than to whatever the object pane last opened.
        if let Some((selected_connection, database_index)) = self.tree_selected_database(cx)
            && selected_connection == connection_index
            && let Some(name) = self.database_name(connection_index, database_index)
        {
            return Some(name);
        }
        if let Some(pane) = self.object_pane.as_ref() {
            let pane = pane.read(cx);
            if pane.connection_index == connection_index
                && let Some(name) = self.database_name(pane.connection_index, pane.database_index)
            {
                return Some(name);
            }
        }
        self.connections
            .get(connection_index)
            .and_then(|node| node.profile.database.clone())
            .filter(|name| !name.is_empty())
    }

    /// The database selected in the connection tree (`db-…` or a `cat-…` category), as
    /// `(connection_index, database_index)`. `None` when any other row is selected.
    fn tree_selected_database(&self, cx: &App) -> Option<(usize, usize)> {
        let selected = self.tree_pane.read(cx).selected.clone()?;
        parse_tree_scope(&selected).map(|(connection, database, _)| (connection, database))
    }

    /// The schema selected in the connection tree (`schema-…`), as
    /// `(connection_index, database_index, schema)`. `None` when any other row is selected.
    fn tree_selected_schema(&self, cx: &App) -> Option<(usize, usize, String)> {
        let selected = self.tree_pane.read(cx).selected.clone()?;
        let rest = selected.strip_prefix("schema-")?;
        let mut parts = rest.splitn(3, '-');
        let connection_index = parts.next()?.parse().ok()?;
        let database_index = parts.next()?.parse().ok()?;
        let schema = parts.next()?;
        (!schema.is_empty()).then(|| (connection_index, database_index, schema.to_string()))
    }

    /// The schema a new query should start scoped to: the tree's selected schema node, else the
    /// object pane's schema, when both match the query's connection and database.
    pub(super) fn default_query_schema(
        &self,
        cx: &Context<'_, Self>,
        connection_index: usize,
        database: Option<&str>,
    ) -> Option<String> {
        if !self.driver_supports(connection_index, DriverCapability::Schemas) {
            return None;
        }
        if let Some((selected_connection, database_index, schema)) = self.tree_selected_schema(cx)
            && selected_connection == connection_index
            && self
                .database_name(connection_index, database_index)
                .as_deref()
                == database
        {
            return Some(schema);
        }
        if let Some(pane) = self.object_pane.as_ref() {
            let pane = pane.read(cx);
            if pane.connection_index == connection_index
                && pane.schema.is_some()
                && self
                    .database_name(pane.connection_index, pane.database_index)
                    .as_deref()
                    == database
            {
                return pane.schema.clone();
            }
        }
        None
    }

    /// The target of the query page currently shown, when it is a single-connection tab whose
    /// connection still exists. Group queries have no single target and return `None`.
    fn active_query_target(&self) -> Option<(usize, Option<String>, Option<String>)> {
        let tab = self.queries.get(self.active_query?)?;
        if tab.batch.is_some() {
            return None;
        }
        let connection_index = tab.connection_index?;
        if connection_index >= self.connections.len() {
            return None;
        }
        Some((connection_index, tab.database.clone(), tab.schema.clone()))
    }

    pub(super) fn open_new_query(&mut self, cx: &mut Context<'_, Self>) {
        // A group selected on its own creates a group query: the same SQL against every
        // connection inside it, each with its own result page.
        if let Some(group_id) = self.single_selected_group(cx) {
            self.open_new_query_for_group(group_id, cx);
            return;
        }
        // A new query inherits the active query page's target, so it opens on the connection,
        // database and schema the page is currently using rather than on whatever the tree or
        // object pane last opened.
        if let Some((connection_index, database, schema)) = self.active_query_target() {
            self.open_query_with(Some(connection_index), database, schema, cx);
            return;
        }
        let connection_index = self.default_query_connection(cx);
        let database = connection_index.and_then(|index| self.default_query_database(index, cx));
        let schema = connection_index
            .and_then(|index| self.default_query_schema(cx, index, database.as_deref()));
        self.open_query_with(connection_index, database, schema, cx);
    }

    /// The group selected in the connection tree, when the selection is exactly that group row
    /// (a plain click replaces the selection, so no connection row is included).
    pub(super) fn single_selected_group(&self, cx: &App) -> Option<u64> {
        let items = self.tree_selection.items();
        if items.len() == 1 {
            return items[0].strip_prefix("group-")?.parse().ok();
        }
        if !items.is_empty() {
            return None;
        }
        // Keyboard navigation updates the tree pane's row selection without touching the
        // multi-selection, so fall back to it when no row is multi-selected.
        let selected = self.tree_pane.read(cx).selected.clone()?;
        selected.strip_prefix("group-")?.parse().ok()
    }

    /// Open a query tab that targets every connection of the group `group_id`. No database is
    /// selected: each connection runs in its own default context, so database-independent
    /// statements work and a `USE`/fully-qualified SQL can address a database per server.
    pub(super) fn open_new_query_for_group(&mut self, group_id: u64, cx: &mut Context<'_, Self>) {
        let group_name = groups::find_group(&self.tree_layout, group_id)
            .map(|group| group.name.clone())
            .unwrap_or_default();
        let targets = self.resolve_group_targets(group_id);
        let id = self.next_query_id;
        self.next_query_id += 1;
        let mut tab = QueryTab::new(id);
        tab.batch = Some(BatchQuery {
            group_id,
            group_name,
            targets,
        });
        self.queries.push(tab);
        self.active_query = Some(self.queries.len() - 1);
        self.active_grid = None;
        self.active_design = None;
        self.clear_object_search_unless_kept(cx);
        self.query_focus_pending = true;
        cx.notify();
    }

    /// The group's connections in display order, as pending targets for a fresh run. The group is
    /// re-resolved on every run, so a member added/removed after the tab opened is picked up.
    pub(super) fn resolve_group_targets(&self, group_id: u64) -> Vec<BatchTarget> {
        let mut ids = Vec::new();
        groups::collect_subtree_connection_ids_ordered(&self.tree_layout, group_id, &mut ids);
        let mut seen = std::collections::BTreeSet::new();
        let mut targets = Vec::new();
        for connection_id in ids {
            if !seen.insert(connection_id.clone()) {
                continue;
            }
            let Some(index) = self
                .connections
                .iter()
                .position(|node| node.profile.id == connection_id)
            else {
                continue;
            };
            targets.push(BatchTarget::pending(
                Some(index),
                self.connections[index].profile.name.clone(),
            ));
        }
        targets
    }

    /// Open a query tab bound to a specific connection, defaulting to its current database.
    /// When the active query page already targets this connection, its database and schema are
    /// inherited instead of falling back to the tree's last selected database.
    pub(super) fn open_new_query_for_connection(
        &mut self,
        connection_index: usize,
        cx: &mut Context<'_, Self>,
    ) {
        let inherited = self
            .active_query_target()
            .filter(|target| target.0 == connection_index);
        let (database, schema) = match inherited {
            Some((_, database, schema)) => (database, schema),
            None => {
                let database = self.default_query_database(connection_index, cx);
                let schema = self.default_query_schema(cx, connection_index, database.as_deref());
                (database, schema)
            }
        };
        self.open_query_with(Some(connection_index), database, schema, cx);
    }

    /// Open a query tab for a specific database in the tree, selecting it up front. The query is
    /// filed at the database level (no schema), matching "New Query" on the database row.
    pub(super) fn open_new_query_for_database(
        &mut self,
        connection_index: usize,
        database_index: usize,
        cx: &mut Context<'_, Self>,
    ) {
        let database = self.database_name(connection_index, database_index);
        self.open_query_with(Some(connection_index), database, None, cx);
    }

    /// Open a query tab scoped to a specific schema (the connection tree's schema context menu).
    pub(super) fn open_new_query_for_schema(
        &mut self,
        connection_index: usize,
        database_index: usize,
        schema: String,
        cx: &mut Context<'_, Self>,
    ) {
        let database = self.database_name(connection_index, database_index);
        self.open_query_with(Some(connection_index), database, Some(schema), cx);
    }

    pub(super) fn open_query_with(
        &mut self,
        connection_index: Option<usize>,
        database: Option<String>,
        schema: Option<String>,
        cx: &mut Context<'_, Self>,
    ) {
        let id = self.next_query_id;
        self.next_query_id += 1;
        let mut tab = QueryTab::new(id);
        tab.connection_index = connection_index;
        tab.database = database;
        tab.schema = schema;
        self.queries.push(tab);
        self.active_query = Some(self.queries.len() - 1);
        self.active_grid = None;
        self.active_design = None;
        // Switching to a query tab clears every list's search unless 保留对象搜索 keeps them.
        self.clear_object_search_unless_kept(cx);
        self.query_focus_pending = true;
        cx.notify();
    }

    pub(super) fn activate_query(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        self.active_query = Some(index);
        self.active_design = None;
        self.active_grid = self
            .queries
            .get(index)
            .and_then(|tab| tab.grid_id)
            .and_then(|id| {
                self.grids
                    .iter()
                    .position(|grid| grid.read(cx).state.id == id)
            });
        self.query_focus_pending = true;
        cx.notify();
    }

    /// Close a query tab, asking first when it has unsaved edits.
    pub(super) fn close_query(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if index >= self.queries.len() {
            return;
        }
        if self.queries[index].is_dirty() {
            self.unsaved_confirm = Some(PendingAction::CloseQuery { index });
            cx.notify();
            return;
        }
        self.close_query_now(index, cx);
    }

    /// Close a query tab unconditionally (guard already passed).
    pub(super) fn close_query_now(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if index >= self.queries.len() {
            return;
        }
        self.mcp.tab_closed(self.queries[index].id);
        let closing_active = self.active_query == Some(index);
        let active_id = self.active_grid_id(cx);
        let removed = self.queries.remove(index);
        self.remove_query_editor(index);
        self.query_info_editors.remove(&removed.id);
        self.batch_error_editors.remove(&removed.id);
        self.sequence_inputs.remove(&removed.id);
        let ddl_key = format!("sequence-ddl-{}", removed.id);
        self.preview_editors.remove(&ddl_key);
        self.preview_decorations.remove(&ddl_key);
        let mut grid_ids: Vec<u64> = removed.all_grid_ids();
        if let Some(id) = removed.grid_id
            && !grid_ids.contains(&id)
        {
            grid_ids.push(id);
        }
        if let Some(id) = removed.view.as_ref().and_then(|view| view.explain_grid_id) {
            grid_ids.push(id);
        }
        for id in grid_ids {
            if let Some(position) = self
                .grids
                .iter()
                .position(|grid| grid.read(cx).state.id == id)
            {
                self.grids.remove(position);
            }
        }
        if closing_active {
            // Closing the front tab returns to the Objects page instead of activating another tab.
            self.active_query = None;
            self.active_design = None;
            self.active_grid = None;
        } else {
            if let Some(active) = self.active_query
                && active > index
            {
                self.active_query = Some(active - 1);
            }
            // Keep the grid shown with the surviving active tab (or the standalone grid page) in
            // place as the array shifts.
            self.active_grid = self
                .active_query
                .and_then(|active| self.queries.get(active))
                .and_then(|tab| tab.grid_id)
                .and_then(|id| {
                    self.grids
                        .iter()
                        .position(|grid| grid.read(cx).state.id == id)
                })
                .or_else(|| {
                    active_id.and_then(|id| {
                        self.grids
                            .iter()
                            .position(|grid| grid.read(cx).state.id == id)
                    })
                });
        }
        cx.notify();
    }

    pub(super) fn close_tab(&mut self, target: TabTarget, cx: &mut Context<'_, Self>) {
        self.tab_menu = None;
        match target {
            TabTarget::Grid(index) => self.close_grid(index, cx),
            TabTarget::Query(index) => self.close_query(index, cx),
            TabTarget::Design(index) => self.close_design(index, cx),
        }
    }

    pub(super) fn close_other_tabs(&mut self, target: TabTarget, cx: &mut Context<'_, Self>) {
        self.tab_menu = None;
        if self.has_unsaved_changes(cx) {
            self.unsaved_confirm = Some(PendingAction::CloseOtherTabs { keep: target });
            cx.notify();
            return;
        }
        self.close_other_tabs_now(target, cx);
    }

    pub(super) fn close_other_tabs_now(&mut self, target: TabTarget, cx: &mut Context<'_, Self>) {
        match target {
            TabTarget::Grid(keep) => {
                let keep_id = self.grids.get(keep).map(|grid| grid.read(cx).state.id);
                while !self.queries.is_empty() {
                    self.close_query_now(self.queries.len() - 1, cx);
                }
                while !self.designs.is_empty() {
                    self.close_design_now(self.designs.len() - 1, cx);
                }
                let mut index = self.grids.len();
                while index > 0 {
                    index -= 1;
                    if Some(self.grids[index].read(cx).state.id) != keep_id {
                        self.close_grid(index, cx);
                    }
                }
                if let Some(id) = keep_id
                    && let Some(position) = self
                        .grids
                        .iter()
                        .position(|grid| grid.read(cx).state.id == id)
                {
                    self.activate_grid(Some(position), cx);
                }
            }
            TabTarget::Query(keep) => {
                let keep_id = self.queries.get(keep).map(|query| query.id);
                while !self.grids.is_empty() {
                    self.close_grid(self.grids.len() - 1, cx);
                }
                while !self.designs.is_empty() {
                    self.close_design_now(self.designs.len() - 1, cx);
                }
                let mut index = self.queries.len();
                while index > 0 {
                    index -= 1;
                    if Some(self.queries[index].id) != keep_id {
                        self.close_query_now(index, cx);
                    }
                }
                if let Some(id) = keep_id
                    && let Some(position) = self.queries.iter().position(|query| query.id == id)
                {
                    self.activate_query(position, cx);
                }
            }
            TabTarget::Design(keep) => {
                let keep_id = self.designs.get(keep).map(|design| design.read(cx).id);
                while !self.queries.is_empty() {
                    self.close_query_now(self.queries.len() - 1, cx);
                }
                while !self.grids.is_empty() {
                    self.close_grid(self.grids.len() - 1, cx);
                }
                let mut index = self.designs.len();
                while index > 0 {
                    index -= 1;
                    if Some(self.designs[index].read(cx).id) != keep_id {
                        self.close_design_now(index, cx);
                    }
                }
                if let Some(id) = keep_id
                    && let Some(position) = self
                        .designs
                        .iter()
                        .position(|design| design.read(cx).id == id)
                {
                    self.activate_design(Some(position), cx);
                }
            }
        }
    }

    pub(super) fn close_all_tabs(&mut self, cx: &mut Context<'_, Self>) {
        self.tab_menu = None;
        if self.has_unsaved_changes(cx) {
            self.unsaved_confirm = Some(PendingAction::CloseAllTabs);
            cx.notify();
            return;
        }
        self.close_all_tabs_now(cx);
    }

    pub(super) fn close_all_tabs_now(&mut self, cx: &mut Context<'_, Self>) {
        while !self.queries.is_empty() {
            self.close_query_now(self.queries.len() - 1, cx);
        }
        while !self.grids.is_empty() {
            self.close_grid(self.grids.len() - 1, cx);
        }
        while !self.designs.is_empty() {
            self.close_design_now(self.designs.len() - 1, cx);
        }
    }

    pub(super) fn query_connection_options(&self) -> Vec<(String, String)> {
        self.connections
            .iter()
            .enumerate()
            .map(|(index, node)| (index.to_string(), node.profile.name.clone()))
            .collect()
    }

    pub(super) fn query_database_options(&self, connection_index: usize) -> Vec<(String, String)> {
        match self
            .connections
            .get(connection_index)
            .map(|node| &node.databases)
        {
            Some(Loadable::Loaded(databases)) => databases
                .iter()
                .map(|database| (database.name.clone(), database.name.clone()))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The schemas offered by the query toolbar for `database`: the database's loaded schema list
    /// plus any schema prefixes among its loaded tables/routines. Empty for schema-less engines.
    pub(super) fn query_schema_options(
        &self,
        connection_index: usize,
        database: &str,
    ) -> Vec<String> {
        let Some(database) = self.database_node(connection_index, database) else {
            return Vec::new();
        };
        let mut names: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        if let Some(Loadable::Loaded(schemas)) = &database.schemas {
            names.extend(schemas.iter().cloned());
        }
        if let Loadable::Loaded(tables) = &database.tables {
            for table in tables.iter() {
                if let Some((schema, _)) = table.name.split_once('.')
                    && !schema.is_empty()
                {
                    names.insert(schema.to_string());
                }
            }
        }
        if let Loadable::Loaded(routines) = &database.routines {
            for routine in routines.iter() {
                if let Some((schema, _)) = routine.name.split_once('.')
                    && !schema.is_empty()
                {
                    names.insert(schema.to_string());
                }
            }
        }
        names.into_iter().collect()
    }

    /// The loaded [`DatabaseNode`] named `database`, if any.
    fn database_node(&self, connection_index: usize, database: &str) -> Option<&DatabaseNode> {
        let Loadable::Loaded(databases) = &self.connections.get(connection_index)?.databases else {
            return None;
        };
        databases.iter().find(|node| node.name == database)
    }

    /// Kick off the database's schema load (once) so the query toolbar's schema combo has options
    /// even when the database was never expanded in the connection tree.
    fn ensure_query_schemas(
        &mut self,
        connection_index: usize,
        database: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(database_index) = self.database_index_by_name(connection_index, database) else {
            return;
        };
        let needs_load = self
            .connections
            .get(connection_index)
            .and_then(|node| match &node.databases {
                Loadable::Loaded(databases) => databases.get(database_index),
                _ => None,
            })
            .is_some_and(|node| matches!(&node.schemas, None | Some(Loadable::Idle)));
        if !needs_load {
            return;
        }
        let Some(connection) = self.connection_arc(connection_index) else {
            return;
        };
        self.load_schemas(
            connection_index,
            database_index,
            connection,
            database.to_string(),
            cx,
        );
    }

    /// Kick off the database's table load (once) so the editor's completion has tables even when
    /// the database was never expanded in the connection tree.
    fn ensure_query_tables(
        &mut self,
        connection_index: usize,
        database: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(database_index) = self.database_index_by_name(connection_index, database) else {
            return;
        };
        let needs_load = self
            .connections
            .get(connection_index)
            .and_then(|node| match &node.databases {
                Loadable::Loaded(databases) => databases.get(database_index),
                _ => None,
            })
            .is_some_and(|node| matches!(&node.tables, Loadable::Idle));
        if !needs_load {
            return;
        }
        let Some(connection) = self.connection_arc(connection_index) else {
            return;
        };
        self.load_tables(
            connection_index,
            database_index,
            connection,
            database.to_string(),
            cx,
        );
    }

    pub(super) fn ensure_query_combos(&mut self, cx: &mut Context<'_, Self>) {
        let theme = self.theme;
        if self.query_connection_combo.is_none() {
            let weak = cx.weak_entity();
            let combo = cx.new(|cx| {
                ComboBox::new(theme, Vec::new(), String::new(), 240.0, cx).on_select(Rc::new(
                    move |value, _window, cx| {
                        let _ = weak.update(cx, |app, cx| app.query_connection_selected(value, cx));
                    },
                ))
            });
            combo.update(cx, |combo, cx| {
                combo.set_icon("icons/connection.svg", theme.icon_connection, cx);
            });
            self.query_connection_combo = Some(combo);
        }
        if self.query_database_combo.is_none() {
            let weak = cx.weak_entity();
            let combo = cx.new(|cx| {
                ComboBox::new(theme, Vec::new(), String::new(), 240.0, cx).on_select(Rc::new(
                    move |value, _window, cx| {
                        let _ = weak.update(cx, |app, cx| app.query_database_selected(value, cx));
                    },
                ))
            });
            combo.update(cx, |combo, cx| {
                combo.set_icon("icons/database.svg", theme.icon_database, cx);
            });
            self.query_database_combo = Some(combo);
        }
        if self.query_schema_combo.is_none() {
            let weak = cx.weak_entity();
            let combo = cx.new(|cx| {
                ComboBox::new(theme, Vec::new(), String::new(), 240.0, cx).on_select(Rc::new(
                    move |value, _window, cx| {
                        let _ = weak.update(cx, |app, cx| app.query_schema_selected(value, cx));
                    },
                ))
            });
            combo.update(cx, |combo, cx| {
                combo.set_icon("icons/database.svg", theme.icon_database, cx);
            });
            self.query_schema_combo = Some(combo);
        }
    }

    pub(super) fn sync_query_combos(&mut self, cx: &mut Context<'_, Self>) {
        let Some(active) = self.active_query else {
            return;
        };
        let Some(tab) = self.queries.get(active) else {
            return;
        };
        // A group query has no single connection/database/schema picker; its target chip is drawn
        // by `render_query_view` instead.
        if tab.batch.is_some() {
            return;
        }
        let connection_index = tab.connection_index;
        let database = tab.database.clone();
        let schema = tab.schema.clone();
        let has_connection = connection_index.is_some();
        let connection_selected = connection_index
            .map(|index| index.to_string())
            .unwrap_or_default();
        let database_selected = database.clone().unwrap_or_default();
        let supports_schemas = connection_index
            .is_some_and(|index| self.driver_supports(index, DriverCapability::Schemas));
        let connection_options: Vec<ComboOption> = self
            .query_connection_options()
            .into_iter()
            .map(|(value, label)| ComboOption::new(value, label))
            .collect();
        let database_options: Vec<ComboOption> = connection_index
            .map(|index| self.query_database_options(index))
            .unwrap_or_default()
            .into_iter()
            .map(|(value, label)| ComboOption::new(value, label))
            .collect();
        let mut schema_options: Vec<ComboOption> = Vec::new();
        if supports_schemas
            && let (Some(connection_index), Some(database)) =
                (connection_index, database.as_deref())
        {
            for name in self.query_schema_options(connection_index, database) {
                schema_options.push(ComboOption::plain(name));
            }
        }
        // Warm the database's catalog if it was never expanded in the tree, so both the schema
        // combo and the editor's completion have something to draw on.
        if let (Some(connection_index), Some(database)) = (connection_index, database.as_deref()) {
            self.ensure_query_tables(connection_index, database, cx);
            if supports_schemas {
                self.ensure_query_schemas(connection_index, database, cx);
            }
        }
        let not_connected = t!("query.not_connected").to_string();
        let database_placeholder = t!("database.name").to_string();
        let schema_placeholder = t!("query.schema_name").to_string();
        // Leave an unset schema empty so the combo shows its placeholder and running/completion
        // use the engine's default schema (PostgreSQL's `search_path`, e.g. `public`) instead of
        // whichever schema happens to sort first — Navicat's behaviour.
        let schema_selected = schema.unwrap_or_default();
        if let Some(combo) = self.query_connection_combo.clone() {
            combo.update(cx, |combo, cx| {
                combo.set_options(connection_options, cx);
                combo.set_placeholder(not_connected, cx);
                combo.set_selected(connection_selected, cx);
            });
        }
        if let Some(combo) = self.query_database_combo.clone() {
            combo.update(cx, |combo, cx| {
                combo.set_options(database_options, cx);
                combo.set_placeholder(database_placeholder, cx);
                combo.set_enabled(has_connection, cx);
                combo.set_selected(database_selected, cx);
            });
        }
        if let Some(combo) = self.query_schema_combo.clone() {
            combo.update(cx, |combo, cx| {
                combo.set_options(schema_options, cx);
                combo.set_placeholder(schema_placeholder, cx);
                combo.set_enabled(has_connection, cx);
                combo.set_selected(schema_selected, cx);
            });
        }
    }

    pub(super) fn query_connection_selected(&mut self, value: &str, cx: &mut Context<'_, Self>) {
        let Some(index) = self.active_query else {
            return;
        };
        let connection_index = value.parse::<usize>().ok();
        let database = connection_index.and_then(|index| self.default_query_database(index, cx));
        let schema = connection_index
            .and_then(|index| self.default_query_schema(cx, index, database.as_deref()));
        if let Some(tab) = self.queries.get_mut(index) {
            tab.connection_index = connection_index;
            tab.database = database;
            tab.schema = schema;
        }
        if let Some(connection_index) = connection_index
            && !matches!(
                self.connections
                    .get(connection_index)
                    .map(|node| &node.status),
                Some(ConnectionStatus::Connected(_))
            )
        {
            self.connect(connection_index, cx);
        }
        if let Some(sql) = self.queries.get(index).map(|tab| tab.sql.clone()) {
            self.on_query_editor_changed(index, &sql, cx);
        }
        cx.notify();
    }

    pub(super) fn query_database_selected(&mut self, value: &str, cx: &mut Context<'_, Self>) {
        if let Some(index) = self.active_query
            && let Some(tab) = self.queries.get_mut(index)
        {
            tab.database = Some(value.to_string());
            // The old schema may not exist in the new database.
            tab.schema = None;
        }
        if let Some(index) = self.active_query
            && let Some(sql) = self.queries.get(index).map(|tab| tab.sql.clone())
        {
            self.on_query_editor_changed(index, &sql, cx);
        }
        cx.notify();
    }

    pub(super) fn query_schema_selected(&mut self, value: &str, cx: &mut Context<'_, Self>) {
        if let Some(index) = self.active_query
            && let Some(tab) = self.queries.get_mut(index)
        {
            tab.schema = Some(value.to_string());
        }
        if let Some(index) = self.active_query
            && let Some(sql) = self.queries.get(index).map(|tab| tab.sql.clone())
        {
            self.on_query_editor_changed(index, &sql, cx);
        }
        cx.notify();
    }

    /// Mirror the live editor selection into the tab, so the run button's label and selection
    /// range agree with what the editor shows (gpui does not notify the app of selection changes,
    /// so this runs on each app render and `run_query` also re-reads the editor directly).
    pub(super) fn sync_query_selection(&mut self, index: usize, cx: &App) {
        let Some(editor) = self
            .query_editors
            .get(index)
            .and_then(|editor| editor.clone())
        else {
            return;
        };
        let (start, end) = editor.read(cx).selected_range(cx);
        if let Some(tab) = self.queries.get_mut(index) {
            tab.anchor = start;
            tab.caret = end;
        }
    }

    /// Run the query tab's SQL (see [`RunScope`] for what): one statement at a time on one pinned
    /// connection, so each statement reports its own result set, error and time, and session state
    /// (`USE`, `SET`, a transaction) carries from one to the next.
    pub(super) fn run_query(&mut self, scope: RunScope, cx: &mut Context<'_, Self>) {
        let Some(index) = self.active_query else {
            return;
        };
        if self
            .queries
            .get(index)
            .is_some_and(|tab| tab.batch.is_some())
        {
            self.run_group_query(index, scope, cx);
            return;
        }
        let Some(tab) = self.queries.get(index) else {
            return;
        };
        // A run in progress cannot be started again; the Stop button cancels it.
        if tab.running {
            return;
        }

        // The wrapped editor owns the real selection; `QueryTab::caret/anchor` is only a mirror
        // that may lag behind (gpui does not notify the app of selection changes).
        let live = self
            .query_editors
            .get(index)
            .and_then(|editor| editor.as_ref())
            .map(|editor| {
                let editor = editor.read(cx);
                (editor.selected_range(cx), editor.cursor(cx))
            });
        let (selection, cursor) = live.unwrap_or_else(|| (tab.selection(), tab.caret));
        // Slice the editor's own text: the selection offsets index into it, and `tab.sql` (a
        // mirror) can differ from it, e.g. in line endings of text loaded from a file.
        let text = self
            .query_editors
            .get(index)
            .and_then(|editor| editor.as_ref())
            .map(|editor| editor.read(cx).live_text(cx))
            .unwrap_or_else(|| tab.sql.clone());
        let dialect = tab
            .connection_index
            .map(|index| self.driver_dialect(index))
            .unwrap_or_default();
        let mysql = self.query_uses_hash_comments(index);
        // The live connection also knows how this engine splits statements (SQL Server `GO`
        // batches, Oracle PL/SQL blocks, ...), so the caret's statement matches what Run sends.
        let connection = tab.connection_index.and_then(|i| self.connection_arc(i));
        let source = run_source(
            &text,
            selection,
            cursor,
            scope,
            mysql,
            connection.as_ref(),
            dialect,
        );
        let original = source.trim().to_string();
        if original.is_empty() {
            return;
        }
        let database = tab.database.clone();
        let tab_schema = tab.schema.clone();
        let supports_schemas = tab
            .connection_index
            .is_some_and(|index| self.driver_supports(index, DriverCapability::Schemas));
        // A read-only-grid engine's query results keep their grid read-only even when a single
        // table can be inferred from the statement.
        let read_only_grid = tab
            .connection_index
            .is_some_and(|index| self.driver_supports(index, DriverCapability::ReadOnlyGrid));
        let connection_name = tab
            .connection_index
            .and_then(|connection_index| self.connections.get(connection_index))
            .map(|node| node.profile.name.clone())
            .unwrap_or_default();
        let Some(connection) = connection else {
            self.clear_query_results(index, Some(t!("query.not_connected").to_string()), cx);
            cx.notify();
            return;
        };

        // The statements as sent: only comments the engine accepts (`//`, `--x` on MySQL and an
        // unclosed `/*` are not), so what the editor shows commented out never runs. MySQL is cut
        // by RustGrid's own scanner (it knows `DELIMITER` and routine bodies); other engines by
        // their driver's.
        let statements: Vec<String> = if mysql {
            sql_lex::split_script(&original, true)
                .into_iter()
                .map(|range| {
                    sql_lex::prepare_for_server(&original[range], true)
                        .trim()
                        .to_string()
                })
                .filter(|statement| sql_lex::has_code(statement, true))
                .collect()
        } else {
            connection.split_statements(&sql_lex::prepare_for_server(&original, false))
        };
        if statements.is_empty() {
            return;
        }
        // The statement limit runs the first statements and skips the rest, with a notice on the
        // 信息 tab that links to the setting.
        let mut statements = statements;
        let limit = self.max_statements_per_run as usize;
        let skipped = if limit > 0 && statements.len() > limit {
            let skipped = statements.len() - limit;
            statements.truncate(limit);
            skipped
        } else {
            0
        };
        let executable = statements.join(";\n");
        let stop_on_error = self.stop_on_error;
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));

        if let Some(tab) = self.queries.get_mut(index) {
            tab.running = true;
            tab.run_generation = tab.run_generation.wrapping_add(1);
            tab.result_error = None;
            tab.last_sql = executable.clone();
            tab.last_elapsed = None;
            tab.run_started = Some(std::time::Instant::now());
            tab.run_cancel = Some(cancel.clone());
            tab.skipped_statements = skipped;
        }
        let (tab_id, generation) = self
            .queries
            .get(index)
            .map(|tab| (tab.id, tab.run_generation))
            .unwrap_or_default();
        cx.notify();

        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            // Pin one connection for the run (see `ScriptSessionGuard` for why it is released on
            // the runtime). A driver that cannot pin one runs each statement on the pool.
            let session_schema = tab_schema.clone();
            let opened = {
                let connection = connection.clone();
                let database = database.clone();
                runtime
                    .spawn(async move {
                        connection
                            .script_session_for(database.as_deref(), session_schema.as_deref())
                            .await
                    })
                    .await
            };
            let mut outcomes: Vec<(String, std::time::Duration, Result<Vec<QueryResult>, Error>)> =
                Vec::with_capacity(statements.len());
            let mut session = super::runsql::ScriptSessionGuard {
                runtime: runtime.clone(),
                session: None,
            };
            let mut statements = statements.into_iter();
            match opened {
                Ok(Ok(opened)) => session.session = opened,
                // The connection itself failed (e.g. the pool timed out): report it once, on
                // the first statement, instead of waiting it out for every one.
                Ok(Err(error)) => {
                    if let Some(first) = statements.next() {
                        outcomes.push((first, started.elapsed(), Err(error)));
                    }
                    statements = Vec::new().into_iter();
                }
                Err(error) => {
                    if let Some(first) = statements.next() {
                        outcomes.push((first, started.elapsed(), Err(Error::other(error))));
                    }
                    statements = Vec::new().into_iter();
                }
            }
            for statement in statements {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let begun = std::time::Instant::now();
                let result = if let Some(active) = session.take() {
                    let sql = statement.clone();
                    match runtime
                        .spawn(async move {
                            let mut active = active;
                            let result = active.execute_many(&sql).await;
                            (result, active)
                        })
                        .await
                    {
                        Ok((result, returned)) => {
                            session.restore(returned);
                            result
                        }
                        Err(error) => Err(Error::other(error)),
                    }
                } else {
                    let connection = connection.clone();
                    let database = database.clone();
                    let sql = statement.clone();
                    match runtime
                        .spawn(async move {
                            connection
                                .execute_query_many(database.as_deref(), &sql)
                                .await
                        })
                        .await
                    {
                        Ok(result) => result,
                        Err(error) => Err(Error::other(error)),
                    }
                };
                let failed = result.is_err();
                outcomes.push((statement, begun.elapsed(), result));
                if failed && stop_on_error {
                    break;
                }
            }
            drop(session);
            let elapsed = started.elapsed();

            let mut entries: Vec<RunEntry> = Vec::with_capacity(outcomes.len());
            for (statement, statement_elapsed, result) in outcomes {
                let results = match result {
                    Ok(results) => results,
                    Err(error) => {
                        entries.push(RunEntry {
                            statement,
                            elapsed: statement_elapsed,
                            outcome: Err(error.to_string()),
                        });
                        continue;
                    }
                };
                // Resolve each result set's editability from its own statement, so a multi-statement
                // script still gets an editable grid per single-table `SELECT`.
                {
                    for mut result in results {
                        let mut editable = false;
                        let mut grid_database = database.clone().unwrap_or_default();
                        let mut grid_table = String::new();
                        if result.has_result_set
                            && let Some((reference_schema, table)) =
                                sql::infer_single_table_for(&result.statement, dialect)
                        {
                            // On schema engines the statement's first qualifier is a schema, so
                            // the grid's object is `schema.table` inside the query's database;
                            // elsewhere the qualifier is a database and the name stays bare.
                            let (target_database, target_table) = if supports_schemas {
                                let schema =
                                    reference_schema.clone().or_else(|| tab_schema.clone());
                                let table = match schema {
                                    Some(schema) => format!("{schema}.{table}"),
                                    None => table.clone(),
                                };
                                (database.clone().unwrap_or_default(), table)
                            } else {
                                (
                                    reference_schema
                                        .clone()
                                        .or_else(|| database.clone())
                                        .unwrap_or_default(),
                                    table.clone(),
                                )
                            };
                            let column_connection = connection.clone();
                            let column_database = target_database.clone();
                            let column_table = target_table.clone();
                            let columns = match runtime
                                .spawn(async move {
                                    column_connection
                                        .columns(&column_database, &column_table)
                                        .await
                                })
                                .await
                            {
                                Ok(inner) => inner.ok(),
                                Err(_) => None,
                            };
                            if let Some(columns) = columns {
                                for column in result.columns.iter_mut() {
                                    if let Some(found) = columns
                                        .iter()
                                        .find(|candidate| candidate.name == column.name)
                                    {
                                        column.primary_key = found.primary_key;
                                        column.auto_increment = found.auto_increment;
                                        column.generated = found.generated;
                                        column.data_type = found.data_type.clone();
                                    }
                                }
                            }
                            editable = !read_only_grid;
                            grid_database = target_database;
                            grid_table = target_table;
                        }
                        entries.push(RunEntry {
                            statement: statement.clone(),
                            elapsed: statement_elapsed,
                            outcome: Ok(QueryResultPlan {
                                result,
                                editable,
                                database: grid_database,
                                schema: supports_schemas.then(|| tab_schema.clone()).flatten(),
                                table: grid_table,
                            }),
                        });
                    }
                }
            }

            let _ = this.update(cx, |view, cx| {
                // Tabs may have closed or opened since: the run belongs to its tab, not to an index.
                let Some(index) = view.queries.iter().position(|tab| tab.id == tab_id) else {
                    return;
                };
                view.mcp.run_finished(tab_id, generation, &entries, skipped);
                view.apply_query_results(
                    index,
                    generation,
                    connection_name,
                    executable,
                    elapsed,
                    Ok(entries),
                    cx,
                );
            });
        })
        .detach();
    }

    /// Run a group query: the same SQL on each connection of the tab's group, one result page per
    /// connection. The group is resolved here (not when the tab was created), connections that are
    /// not open are connected with their stored password, and every connection's failure stays in
    /// its own page.
    fn run_group_query(&mut self, index: usize, scope: RunScope, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.queries.get(index) else {
            return;
        };
        if tab.running {
            return;
        }
        let Some(batch) = tab.batch.as_ref() else {
            return;
        };
        let group_id = batch.group_id;

        // The wrapped editor owns the real selection; `QueryTab::caret/anchor` is only a mirror
        // that may lag behind (the same contract as `run_query`).
        let live = self
            .query_editors
            .get(index)
            .and_then(|editor| editor.as_ref())
            .map(|editor| {
                let editor = editor.read(cx);
                (editor.selected_range(cx), editor.cursor(cx))
            });
        let (selection, cursor) = live.unwrap_or_else(|| (tab.selection(), tab.caret));
        let text = self
            .query_editors
            .get(index)
            .and_then(|editor| editor.as_ref())
            .map(|editor| editor.read(cx).live_text(cx))
            .unwrap_or_else(|| tab.sql.clone());
        // A group tab has no single connection; use its first target's dialect and open connection
        // for the editor-level statement lookup, consistent with the editor's own SQL highlighting.
        let group_connection_index = tab.connection_index.or_else(|| {
            tab.batch
                .as_ref()
                .and_then(|batch| batch.targets.first())
                .and_then(|target| target.connection_index)
        });
        let dialect = group_connection_index
            .map(|connection| self.driver_dialect(connection))
            .unwrap_or_default();
        let mysql = dialect == rustgrid_core::DriverDialect::Mysql;
        let group_connection = group_connection_index.and_then(|index| self.connection_arc(index));
        let source = run_source(
            &text,
            selection,
            cursor,
            scope,
            mysql,
            group_connection.as_ref(),
            dialect,
        );
        let original = source.trim().to_string();
        if original.is_empty() {
            return;
        }

        // Live group resolution: members added or removed since the tab opened take effect now.
        let Some(group) = groups::find_group(&self.tree_layout, group_id) else {
            self.clear_batch_results(index, cx);
            if let Some(tab) = self.queries.get_mut(index) {
                tab.running = false;
                tab.result_error = Some(t!("query.batch.group_missing").to_string());
                tab.last_sql = original;
                tab.last_elapsed = Some(std::time::Duration::ZERO);
                tab.active_result = 0;
                if let Some(batch) = &mut tab.batch {
                    batch.targets.clear();
                }
            }
            cx.notify();
            return;
        };
        let group_name = group.name.clone();
        let targets = self.resolve_group_targets(group_id);
        if targets.is_empty() {
            self.clear_batch_results(index, cx);
            if let Some(tab) = self.queries.get_mut(index) {
                tab.running = false;
                tab.result_error = Some(t!("query.batch.no_targets").to_string());
                tab.last_sql = original;
                tab.last_elapsed = Some(std::time::Duration::ZERO);
                tab.active_result = 0;
                if let Some(batch) = &mut tab.batch {
                    batch.group_name = group_name;
                    batch.targets.clear();
                }
            }
            cx.notify();
            return;
        }

        // Drop the previous run's grids before installing the new target set.
        self.clear_batch_results(index, cx);
        let jobs = self.group_query_jobs(&targets);
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let max_statements = self.max_statements_per_run as usize;
        let stop_on_error = self.stop_on_error;
        let runtime = self.runtime.clone();

        if let Some(tab) = self.queries.get_mut(index) {
            tab.running = true;
            tab.run_generation = tab.run_generation.wrapping_add(1);
            tab.result_error = None;
            tab.last_sql = original.clone();
            tab.last_elapsed = None;
            tab.run_started = Some(std::time::Instant::now());
            tab.run_cancel = Some(cancel.clone());
            tab.skipped_statements = 0;
            tab.grid_id = None;
            tab.active_result = 1;
            tab.result_tabs.scroll.set_offset(Point::default());
            if let Some(batch) = &mut tab.batch {
                batch.group_name = group_name;
                batch.targets = targets;
            }
        }
        let generation = self
            .queries
            .get(index)
            .map(|tab| tab.run_generation)
            .unwrap_or(0);
        if self.active_query == Some(index) {
            self.active_grid = None;
        }
        cx.notify();

        cx.spawn(async move |this, cx| {
            let started = std::time::Instant::now();
            for job in jobs {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let GroupQueryJob {
                    target_index,
                    connection_id,
                    existing,
                    profile,
                    profile_error,
                    password,
                    driver,
                    dialect,
                } = job;

                let current = this
                    .update(cx, |view, _| {
                        view.queries.get(index).map(|tab| tab.run_generation) == Some(generation)
                    })
                    .unwrap_or(false);
                if !current {
                    break;
                }

                // Already-open connections go straight to Running; closed ones first connect.
                let connection = if let Some(connection) = existing {
                    let _ = this.update(cx, |view, cx| {
                        view.batch_set_target_state(
                            index,
                            generation,
                            target_index,
                            BatchTargetState::Running,
                            None,
                            cx,
                        );
                    });
                    connection
                } else {
                    let _ = this.update(cx, |view, cx| {
                        view.batch_set_target_state(
                            index,
                            generation,
                            target_index,
                            BatchTargetState::Connecting,
                            None,
                            cx,
                        );
                    });
                    let Some(profile) = profile else {
                        let message = profile_error
                            .unwrap_or_else(|| t!("query.batch.connection_missing").to_string());
                        let _ = this.update(cx, |view, cx| {
                            view.batch_set_target_state(
                                index,
                                generation,
                                target_index,
                                BatchTargetState::Failed,
                                Some(message),
                                cx,
                            );
                        });
                        continue;
                    };
                    let Some(driver) = driver else {
                        let _ = this.update(cx, |view, cx| {
                            view.batch_set_target_state(
                                index,
                                generation,
                                target_index,
                                BatchTargetState::Failed,
                                Some(t!("error.driver_missing").to_string()),
                                cx,
                            );
                        });
                        continue;
                    };
                    let config = rustgrid_core::ConnectionConfig {
                        driver: profile.driver.clone(),
                        host: profile.host.clone(),
                        port: profile.port,
                        username: profile.username.clone(),
                        password,
                        database: profile.database.clone(),
                        options: profile.options.clone(),
                        settings: profile.settings.clone(),
                    };
                    let connected = runtime
                        .spawn(
                            async move { rustgrid_remote::connect(driver.as_ref(), &config).await },
                        )
                        .await;
                    match connected {
                        Ok(Ok(connection)) => {
                            let connection: Arc<dyn Connection> = Arc::from(connection);
                            let _ = this.update(cx, |view, cx| {
                                if view.queries.get(index).map(|tab| tab.run_generation)
                                    != Some(generation)
                                {
                                    return;
                                }
                                if let Some(connection_index) = view
                                    .connections
                                    .iter()
                                    .position(|node| node.profile.id == connection_id)
                                {
                                    if let Some(node) = view.connections.get_mut(connection_index) {
                                        node.status =
                                            ConnectionStatus::Connected(connection.clone());
                                    }
                                    view.load_databases(connection_index, cx);
                                    view.invalidate_info(cx);
                                }
                                view.batch_set_target_state(
                                    index,
                                    generation,
                                    target_index,
                                    BatchTargetState::Running,
                                    None,
                                    cx,
                                );
                            });
                            connection
                        }
                        Ok(Err(Error::Authentication(error))) => {
                            let message = error.to_string();
                            let _ = this.update(cx, |view, cx| {
                                view.batch_set_target_state(
                                    index,
                                    generation,
                                    target_index,
                                    BatchTargetState::NeedsPassword,
                                    Some(message),
                                    cx,
                                );
                            });
                            continue;
                        }
                        Ok(Err(error)) => {
                            let message = super::widgets::error_text(&error);
                            let _ = this.update(cx, |view, cx| {
                                view.batch_set_target_state(
                                    index,
                                    generation,
                                    target_index,
                                    BatchTargetState::Failed,
                                    Some(message),
                                    cx,
                                );
                            });
                            continue;
                        }
                        Err(error) => {
                            let message = super::widgets::error_text(&Error::other(error));
                            let _ = this.update(cx, |view, cx| {
                                view.batch_set_target_state(
                                    index,
                                    generation,
                                    target_index,
                                    BatchTargetState::Failed,
                                    Some(message),
                                    cx,
                                );
                            });
                            continue;
                        }
                    }
                };

                // Each target has its own dialect, so the script is split with that engine's
                // scanner, never the first connection's.
                let mut statements = group_query_statements(&original, &connection, dialect);
                let skipped = if max_statements > 0 && statements.len() > max_statements {
                    let skipped = statements.len() - max_statements;
                    statements.truncate(max_statements);
                    skipped
                } else {
                    0
                };

                let target_started = std::time::Instant::now();
                let opened = {
                    let connection = connection.clone();
                    runtime
                        .spawn(async move { connection.script_session(None).await })
                        .await
                };
                let mut session = super::runsql::ScriptSessionGuard {
                    runtime: runtime.clone(),
                    session: None,
                };
                let mut open_error: Option<String> = None;
                match opened {
                    Ok(Ok(opened)) => session.session = opened,
                    Ok(Err(error)) => open_error = Some(error.to_string()),
                    Err(error) => open_error = Some(Error::other(error).to_string()),
                }

                let mut outcomes: Vec<GroupQueryOutcome> = Vec::new();
                if let Some(error) = open_error {
                    // Report a failed session once, on the first statement, as the single-query
                    // path does, instead of repeating it for every statement.
                    if let Some(statement) = statements.first().cloned() {
                        outcomes.push(GroupQueryOutcome {
                            statement,
                            elapsed: target_started.elapsed(),
                            result: Err(error),
                        });
                    }
                } else {
                    for statement in statements {
                        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                            break;
                        }
                        let begun = std::time::Instant::now();
                        let result = if let Some(active) = session.take() {
                            let sql = statement.clone();
                            match runtime
                                .spawn(async move {
                                    let mut active = active;
                                    let result = active.execute_many(&sql).await;
                                    (result, active)
                                })
                                .await
                            {
                                Ok((result, returned)) => {
                                    session.restore(returned);
                                    result
                                }
                                Err(error) => Err(Error::other(error)),
                            }
                        } else {
                            let connection = connection.clone();
                            let sql = statement.clone();
                            match runtime
                                .spawn(
                                    async move { connection.execute_query_many(None, &sql).await },
                                )
                                .await
                            {
                                Ok(result) => result,
                                Err(error) => Err(Error::other(error)),
                            }
                        };
                        let failed = result.is_err();
                        outcomes.push(GroupQueryOutcome {
                            statement,
                            elapsed: begun.elapsed(),
                            result: result.map_err(|error| error.to_string()),
                        });
                        if failed && stop_on_error {
                            break;
                        }
                    }
                }
                // Release the pinned connection on the Tokio runtime, not gpui's executor.
                drop(session);

                let target_elapsed = target_started.elapsed();
                let _ = this.update(cx, |view, cx| {
                    view.install_group_query_results(
                        index,
                        generation,
                        target_index,
                        connection.clone(),
                        dialect,
                        target_elapsed,
                        outcomes,
                        skipped,
                        cx,
                    );
                });
            }

            let _ = this.update(cx, |view, cx| {
                if view.queries.get(index).map(|tab| tab.run_generation) != Some(generation) {
                    return;
                }
                if let Some(tab) = view.queries.get_mut(index) {
                    tab.running = false;
                    tab.run_started = None;
                    tab.run_cancel = None;
                    tab.last_elapsed = Some(started.elapsed());
                }
                view.invalidate_info(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Snapshot the material each target's connection needs. Done on the UI thread so the async
    /// run never touches `AppView::connections`.
    fn group_query_jobs(&self, targets: &[BatchTarget]) -> Vec<GroupQueryJob> {
        targets
            .iter()
            .enumerate()
            .map(|(target_index, target)| {
                let mut job = GroupQueryJob {
                    target_index,
                    connection_id: String::new(),
                    existing: None,
                    profile: None,
                    profile_error: None,
                    password: None,
                    driver: None,
                    dialect: rustgrid_core::DriverDialect::default(),
                };
                let Some(connection_index) = target.connection_index else {
                    return job;
                };
                let Some(node) = self.connections.get(connection_index) else {
                    return job;
                };
                job.connection_id = node.profile.id.clone();
                job.existing = match &node.status {
                    ConnectionStatus::Connected(connection) => Some(connection.clone()),
                    _ => None,
                };
                match self.resolve_remote(node.profile.clone()) {
                    Ok(profile) => job.profile = Some(profile),
                    Err(message) => job.profile_error = Some(message),
                }
                job.password = node.password.clone();
                job.driver = self.registry.get(&node.profile.driver);
                job.dialect = self.driver_dialect(connection_index);
                job
            })
            .collect()
    }

    /// Record a target's connection/execution phase (and its error, when it failed).
    fn batch_set_target_state(
        &mut self,
        index: usize,
        generation: u64,
        target_index: usize,
        state: BatchTargetState,
        error: Option<String>,
        cx: &mut Context<'_, Self>,
    ) {
        if self.queries.get(index).map(|tab| tab.run_generation) != Some(generation) {
            return;
        }
        if let Some(tab) = self.queries.get_mut(index)
            && let Some(batch) = tab.batch.as_mut()
            && let Some(target) = batch.targets.get_mut(target_index)
        {
            target.state = state;
            if error.is_some() {
                target.error = error;
            }
        }
        cx.notify();
    }

    /// Drop a group tab's grids and reset every page to Pending before a new run.
    fn clear_batch_results(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let ids = self
            .queries
            .get(index)
            .map(|tab| tab.all_grid_ids())
            .unwrap_or_default();
        for id in ids {
            if let Some(position) = self
                .grids
                .iter()
                .position(|grid| grid.read(cx).state.id == id)
            {
                self.grids.remove(position);
            }
        }
        if let Some(tab) = self.queries.get_mut(index) {
            tab.grid_id = None;
            tab.active_result = 0;
            tab.result_error = None;
            tab.results.clear();
            tab.result_grids.clear();
            if let Some(batch) = &mut tab.batch {
                for target in &mut batch.targets {
                    target.results.clear();
                    target.state = BatchTargetState::Pending;
                    target.error = None;
                    target.elapsed = None;
                    target.active_result = 0;
                    target.skipped = 0;
                }
            }
        }
        if self.active_query == Some(index) {
            self.active_grid = None;
        }
        cx.notify();
    }

    /// Install one target's statement outcomes: a read-only grid per result set, or an error entry
    /// for a failed statement. The connection page is selected by default when it is the tab's
    /// active page.
    #[allow(clippy::too_many_arguments)]
    fn install_group_query_results(
        &mut self,
        index: usize,
        generation: u64,
        target_index: usize,
        connection: Arc<dyn Connection>,
        dialect: rustgrid_core::DriverDialect,
        elapsed: std::time::Duration,
        outcomes: Vec<GroupQueryOutcome>,
        skipped: usize,
        cx: &mut Context<'_, Self>,
    ) {
        if self.queries.get(index).map(|tab| tab.run_generation) != Some(generation) {
            return;
        }
        let Some(target_name) = self
            .queries
            .get(index)
            .and_then(|tab| tab.batch.as_ref())
            .and_then(|batch| batch.targets.get(target_index))
            .map(|target| target.name.clone())
        else {
            return;
        };

        let mut results: Vec<BatchResult> = Vec::new();
        for outcome in outcomes {
            match outcome.result {
                Ok(query_results) => {
                    for result in query_results {
                        let statement = result.statement.clone();
                        let row_count = result.rows.len();
                        let has_result_set = result.has_result_set;
                        let rows_affected = result.rows_affected;
                        let grid_id = if has_result_set {
                            Some(self.install_group_query_grid(
                                result,
                                connection.clone(),
                                target_name.clone(),
                                dialect,
                                outcome.elapsed,
                                cx,
                            ))
                        } else {
                            None
                        };
                        results.push(BatchResult {
                            statement,
                            elapsed: outcome.elapsed,
                            error: None,
                            grid_id,
                            has_result_set,
                            row_count,
                            rows_affected,
                        });
                    }
                }
                Err(error) => results.push(BatchResult {
                    statement: outcome.statement,
                    elapsed: outcome.elapsed,
                    error: Some(error),
                    grid_id: None,
                    has_result_set: false,
                    row_count: 0,
                    rows_affected: 0,
                }),
            }
        }

        // A failed statement is the most useful page to open on, the same way the single-query
        // result panel switches to 信息 when something failed.
        let active_result = results
            .iter()
            .position(|result| result.error.is_some())
            .unwrap_or(0);
        let mut active_grid = None;
        {
            let Some(tab) = self.queries.get_mut(index) else {
                return;
            };
            let Some(batch) = tab.batch.as_mut() else {
                return;
            };
            let Some(target) = batch.targets.get_mut(target_index) else {
                return;
            };
            target.state = BatchTargetState::Done;
            target.elapsed = Some(elapsed);
            target.results = results;
            target.active_result = active_result;
            target.skipped = skipped;
            if tab.active_result == target_index + 1 {
                let grid_id = target.active_grid_id();
                tab.grid_id = grid_id;
                active_grid = grid_id;
            }
        }
        if self.active_query == Some(index) && active_grid.is_some() {
            self.active_grid = active_grid.and_then(|id| {
                self.grids
                    .iter()
                    .position(|grid| grid.read(cx).state.id == id)
            });
        }
        cx.notify();
    }

    /// Build the read-only grid for one group-query result set. The connection is the target's
    /// own, so the grid's status line and reload paths stay meaningful.
    #[allow(clippy::too_many_arguments)]
    fn install_group_query_grid(
        &mut self,
        result: rustgrid_core::QueryResult,
        connection: Arc<dyn Connection>,
        connection_name: String,
        dialect: rustgrid_core::DriverDialect,
        elapsed: std::time::Duration,
        cx: &mut Context<'_, Self>,
    ) -> u64 {
        let id = self.next_grid_id;
        self.next_grid_id += 1;
        let total = result.rows.len() as u64;
        let column_widths = compute_column_widths(&result.columns, &result.rows);
        let column_count = result.columns.len();
        let selection = (total > 0 && column_count > 0).then(|| CellSelection::new(0, 0));
        let state = GridState {
            id,
            connection,
            dialect,
            connection_name,
            // A query result is not a table, so there is no field layout to key on.
            connection_id: String::new(),
            database: String::new(),
            schema: None,
            table: String::new(),
            is_view: false,
            key_status: None,
            documents: false,
            document_json: None,
            document_key: None,
            document_loading: false,
            document_error: None,
            document_edits: BTreeMap::new(),
            page_index: 0,
            page_size: total.max(1),
            loading: false,
            error: None,
            columns: result.columns.clone(),
            all_columns: result.columns,
            field_layout: GridFieldLayout::default(),
            column_order: (0..column_count).collect(),
            visible_columns: column_count,
            frozen_columns: Vec::new(),
            rows: Arc::new(result.rows),
            column_widths,
            manual_column_widths: false,
            total_rows: Some(total),
            selection,
            edits: BTreeMap::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            sql: Some(result.statement.clone()),
            show_toolbar: true,
            show_footer: true,
            editable: false,
            sort_rules: Vec::new(),
            sort_open: false,
            sort_draft: Vec::new(),
            filters: Vec::new(),
            filter_open: false,
            filter_draft: Vec::new(),
            elapsed: Some(elapsed),
        };
        let app = cx.weak_entity();
        let runtime = self.runtime.clone();
        let theme = self.theme;
        let clipboard = self.grid_clipboard.clone();
        let entity = cx.new(|cx| GridView::new(state, app, runtime, theme, clipboard, cx));
        self.grids.push(entity);
        id
    }

    /// Drop a tab's result grids and reset its result state, recording `error` for the 信息 tab.
    fn clear_query_results(
        &mut self,
        index: usize,
        error: Option<String>,
        cx: &mut Context<'_, Self>,
    ) {
        let ids: Vec<u64> = self
            .queries
            .get(index)
            .map(|tab| tab.result_grids.iter().flatten().copied().collect())
            .unwrap_or_default();
        for id in ids {
            if let Some(position) = self
                .grids
                .iter()
                .position(|grid| grid.read(cx).state.id == id)
            {
                self.grids.remove(position);
            }
        }
        if let Some(tab) = self.queries.get_mut(index) {
            tab.running = false;
            tab.results.clear();
            tab.result_grids.clear();
            tab.active_result = 0;
            tab.grid_id = None;
            tab.result_error = error;
        }
        self.active_grid = None;
        cx.notify();
    }

    /// Switch the bottom result panel to `tab` (`0` is 信息, `1..=n` the `n`-th result set, or the
    /// `n`-th connection page for a group query).
    pub(super) fn select_query_result(&mut self, tab: usize, cx: &mut Context<'_, Self>) {
        let Some(query) = self.active_query else {
            return;
        };
        let Some(state) = self.queries.get_mut(query) else {
            return;
        };
        let grid_id = if let Some(batch) = &state.batch {
            if tab > batch.targets.len() {
                return;
            }
            batch.grid_for_page(tab)
        } else {
            let grid_count = state
                .result_grids
                .iter()
                .filter(|grid| grid.is_some())
                .count();
            if tab > grid_count {
                return;
            }
            if tab == 0 {
                None
            } else {
                state
                    .result_grids
                    .iter()
                    .filter_map(|grid| *grid)
                    .nth(tab - 1)
            }
        };
        state.active_result = tab;
        state.grid_id = grid_id;
        // Reveal the chosen tag in the (paged) strip. 信息 is pinned outside it, so only the
        // 结果 tags are items of its scroll handle.
        if tab > 0 {
            state.result_tabs.scroll.scroll_to_item(tab - 1);
        }
        self.active_grid = grid_id.and_then(|id| {
            self.grids
                .iter()
                .position(|grid| grid.read(cx).state.id == id)
        });
        cx.notify();
    }

    /// Switch one connection page to another statement's result (a group query's page shows one
    /// statement at a time).
    pub(super) fn select_group_statement(
        &mut self,
        query_index: usize,
        target_index: usize,
        statement_index: usize,
        cx: &mut Context<'_, Self>,
    ) {
        let mut grid_id = None;
        {
            let Some(state) = self.queries.get_mut(query_index) else {
                return;
            };
            let Some(batch) = state.batch.as_mut() else {
                return;
            };
            let Some(target) = batch.targets.get_mut(target_index) else {
                return;
            };
            if statement_index >= target.results.len() {
                return;
            }
            target.active_result = statement_index;
            if state.active_result == target_index + 1 {
                grid_id = target.active_grid_id();
                state.grid_id = grid_id;
            }
        }
        if self.active_query == Some(query_index) && grid_id.is_some() {
            self.active_grid = grid_id.and_then(|id| {
                self.grids
                    .iter()
                    .position(|grid| grid.read(cx).state.id == id)
            });
        }
        cx.notify();
    }

    /// Install the result sets of a query run: one grid per result set, plus the per-entry state
    /// that drives the bottom result tabs and the 信息 panel.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_query_results(
        &mut self,
        index: usize,
        generation: u64,
        connection_name: String,
        sql: String,
        elapsed: std::time::Duration,
        result: Result<Vec<RunEntry>, Error>,
        cx: &mut Context<'_, Self>,
    ) {
        // A stopped (or superseded) run's late result must not overwrite the tab.
        if self.queries.get(index).map(|tab| tab.run_generation) != Some(generation) {
            return;
        }
        let dialect = self
            .queries
            .get(index)
            .and_then(|tab| tab.connection_index)
            .map(|connection_index| self.driver_dialect(connection_index))
            .unwrap_or_default();
        let active_id = self.active_grid_id(cx);

        // Drop the previous run's grids for this tab.
        let old_ids: Vec<u64> = self
            .queries
            .get(index)
            .map(|tab| tab.result_grids.iter().flatten().copied().collect())
            .unwrap_or_default();
        for id in old_ids {
            if let Some(position) = self
                .grids
                .iter()
                .position(|grid| grid.read(cx).state.id == id)
            {
                self.grids.remove(position);
            }
        }

        match result {
            Ok(plans) => {
                let Some(connection) = self
                    .queries
                    .get(index)
                    .and_then(|tab| tab.connection_index)
                    .and_then(|i| self.connection_arc(i))
                else {
                    return;
                };
                let mut result_grids: Vec<Option<u64>> = Vec::with_capacity(plans.len());
                let mut results: Vec<QueryResultSummary> = Vec::with_capacity(plans.len());
                for entry in plans {
                    let RunEntry {
                        statement,
                        elapsed,
                        outcome,
                    } = entry;
                    let plan = match outcome {
                        Ok(plan) => plan,
                        Err(error) => {
                            results.push(QueryResultSummary {
                                statement,
                                elapsed,
                                error: Some(error),
                                has_result_set: false,
                                row_count: 0,
                                rows_affected: 0,
                            });
                            result_grids.push(None);
                            continue;
                        }
                    };
                    let QueryResultPlan {
                        result,
                        editable,
                        database,
                        schema,
                        table,
                    } = plan;
                    let summary = QueryResultSummary {
                        statement,
                        elapsed,
                        error: None,
                        has_result_set: result.has_result_set,
                        row_count: result.rows.len(),
                        rows_affected: result.rows_affected,
                    };
                    if result.has_result_set {
                        let id = self.next_grid_id;
                        self.next_grid_id += 1;
                        let total = result.rows.len() as u64;
                        let column_widths = compute_column_widths(&result.columns, &result.rows);
                        let column_count = result.columns.len();
                        let selection =
                            (total > 0 && column_count > 0).then(|| CellSelection::new(0, 0));
                        let state = GridState {
                            id,
                            connection: connection.clone(),
                            dialect,
                            connection_name: connection_name.clone(),
                            // A query result is not a table, so there is no field layout to key on.
                            connection_id: String::new(),
                            database,
                            schema,
                            table,
                            is_view: false,
                            key_status: None,
                            documents: false,
                            document_json: None,
                            document_key: None,
                            document_loading: false,
                            document_error: None,
                            document_edits: BTreeMap::new(),
                            page_index: 0,
                            page_size: total.max(1),
                            loading: false,
                            error: None,
                            columns: result.columns.clone(),
                            all_columns: result.columns,
                            field_layout: GridFieldLayout::default(),
                            column_order: (0..column_count).collect(),
                            visible_columns: column_count,
                            frozen_columns: Vec::new(),
                            rows: Arc::new(result.rows),
                            column_widths,
                            manual_column_widths: false,
                            total_rows: Some(total),
                            selection,
                            edits: BTreeMap::new(),
                            undo: Vec::new(),
                            redo: Vec::new(),
                            sql: Some(result.statement.clone()),
                            show_toolbar: true,
                            show_footer: true,
                            editable,
                            sort_rules: Vec::new(),
                            sort_open: false,
                            sort_draft: Vec::new(),
                            filters: Vec::new(),
                            filter_open: false,
                            filter_draft: Vec::new(),
                            elapsed: Some(elapsed),
                        };
                        let app = cx.weak_entity();
                        let runtime = self.runtime.clone();
                        let theme = self.theme;
                        let clipboard = self.grid_clipboard.clone();
                        let entity =
                            cx.new(|cx| GridView::new(state, app, runtime, theme, clipboard, cx));
                        self.grids.push(entity);
                        result_grids.push(Some(id));
                    } else {
                        result_grids.push(None);
                    }
                    results.push(summary);
                }
                // The 信息 tab is 0; the first result set (if any) is selected by default, unless a
                // statement failed: then 信息 shows which, as in Navicat.
                let has_grid = result_grids.iter().any(|grid| grid.is_some());
                let failed = results.iter().any(|summary| summary.error.is_some())
                    || self
                        .queries
                        .get(index)
                        .is_some_and(|tab| tab.skipped_statements > 0);
                let active_result = if has_grid && !failed { 1 } else { 0 };
                let active_grid_id = result_grids.iter().find_map(|grid| *grid);
                if let Some(tab) = self.queries.get_mut(index) {
                    tab.running = false;
                    tab.run_started = None;
                    tab.run_cancel = None;
                    tab.result_error = None;
                    tab.results = results;
                    tab.result_grids = result_grids;
                    tab.active_result = active_result;
                    // A new run starts the result tab strip from its first tag again.
                    tab.result_tabs.scroll.set_offset(Point::default());
                    tab.grid_id = active_grid_id;
                    tab.last_sql = sql;
                    tab.last_elapsed = Some(elapsed);
                }
                if self.active_query == Some(index) {
                    self.active_grid = active_grid_id.and_then(|id| {
                        self.grids
                            .iter()
                            .position(|grid| grid.read(cx).state.id == id)
                    });
                } else {
                    self.active_grid = active_id.and_then(|id| {
                        self.grids
                            .iter()
                            .position(|grid| grid.read(cx).state.id == id)
                    });
                }
            }
            Err(error) => {
                if let Some(tab) = self.queries.get_mut(index) {
                    tab.running = false;
                    tab.run_started = None;
                    tab.results.clear();
                    tab.result_grids.clear();
                    tab.active_result = 0;
                    tab.grid_id = None;
                    tab.result_error = Some(error.to_string());
                    tab.last_sql = sql;
                    tab.last_elapsed = Some(elapsed);
                }
                self.active_grid = active_id.and_then(|id| {
                    self.grids
                        .iter()
                        .position(|grid| grid.read(cx).state.id == id)
                });
            }
        }

        // A statement may have changed a table's structure (ALTER, DROP, ...): refresh the object
        // info pane so its status and DDL describe the table as it is now.
        self.invalidate_info(cx);
        cx.notify();
    }

    pub(super) fn stop_query(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(index) = self.active_query {
            self.stop_query_at(index, cx);
        }
    }

    pub(super) fn stop_query_at(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if let Some(tab) = self.queries.get_mut(index) {
            if !tab.running {
                return;
            }
            self.mcp.run_stopped(tab.id);
            // Invalidate the in-flight run so its late result is discarded (drivers have no
            // server-side cancel); the 信息 tab reports that the run was stopped.
            tab.run_generation = tab.run_generation.wrapping_add(1);
            tab.running = false;
            if let Some(cancel) = tab.run_cancel.take() {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            tab.last_elapsed = tab.run_started.take().map(|started| started.elapsed());
            tab.result_error = Some(t!("query.stopped").to_string());
            if let Some(batch) = &mut tab.batch {
                for target in &mut batch.targets {
                    if matches!(
                        target.state,
                        BatchTargetState::Pending
                            | BatchTargetState::Connecting
                            | BatchTargetState::Running
                    ) {
                        target.state = BatchTargetState::Stopped;
                    }
                }
            }
        }
        cx.notify();
    }

    /// Which snippets the query tab at `index` offers; the standard SQL ones without a connection.
    pub(super) fn snippet_language(&self, index: usize) -> sql_snippets::SnippetLanguage {
        let Some(connection) = self.queries.get(index).and_then(|tab| tab.connection_index) else {
            return sql_snippets::SnippetLanguage::Sql(DriverDialect::Generic);
        };
        if self.driver_supports(connection, DriverCapability::KeyValue) {
            sql_snippets::SnippetLanguage::KeyValue
        } else if self.driver_supports(connection, DriverCapability::Documents) {
            sql_snippets::SnippetLanguage::Documents
        } else {
            sql_snippets::SnippetLanguage::Sql(self.driver_dialect(connection))
        }
    }

    /// Put a snippet in place of the selection as one undoable edit and select its first part.
    pub(super) fn insert_snippet(
        &mut self,
        index: usize,
        snippet: sql_snippets::Snippet,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let language = self.snippet_language(index);
        if let Some(editor) = self.query_editors.get(index).cloned().flatten() {
            // Deferred: the menu gives the focus back to where it was as it closes.
            cx.defer_in(window, move |_, window, cx| {
                editor.update(cx, |editor, cx| {
                    editor.edit_lines(
                        move |text, selection| Some(snippet.insertion(language, text, selection)),
                        window,
                        cx,
                    );
                });
            });
        }
        cx.notify();
    }

    /// 美化SQL: beautify the editor's SQL as one undoable edit (Ctrl+Z reverts it). Clicked again
    /// with the formatted text untouched, it restores the text as it was before formatting.
    pub(super) fn format_query(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(index) = self.active_query else {
            return;
        };
        let Some(editor) = self.query_editors.get(index).cloned().flatten() else {
            // No editor yet (e.g. a view tab before its first render): format the text directly.
            if let Some(tab) = self.queries.get_mut(index) {
                tab.sql = sql::format(&tab.sql);
                tab.caret = tab.sql.len();
                tab.anchor = tab.caret;
            }
            self.sync_query_editor_text(index, cx);
            cx.notify();
            return;
        };
        let current = editor.read(cx).live_text(cx);
        let restore = self
            .queries
            .get(index)
            .and_then(|tab| tab.format_undo.clone())
            .filter(|(_, formatted)| *formatted == current)
            .map(|(original, _)| original);
        let (replacement, remember) = match restore {
            Some(original) => (original, None),
            None => {
                let formatted = sql::format(&current);
                (formatted.clone(), Some((current.clone(), formatted)))
            }
        };
        if replacement == current {
            return;
        }
        if let Some(tab) = self.queries.get_mut(index) {
            tab.format_undo = remember;
        }
        let end = replacement.len();
        editor.update(cx, |editor, cx| {
            editor.edit_lines(
                move |text, _selection| {
                    Some(line_edit::LineEdit {
                        range: 0..text.len(),
                        text: replacement,
                        selection: end..end,
                    })
                },
                window,
                cx,
            )
        });
        self.caret_visible = true;
        cx.notify();
    }

    /// Load (once) the columns of `table`, so the completion catalog can offer its columns with
    /// types and comments. Cached for the session by `(connection, database, table)`.
    pub(super) fn ensure_query_columns(
        &mut self,
        cx: &mut Context<'_, Self>,
        connection_index: usize,
        database: &str,
        table: &str,
    ) {
        let key = (connection_index, database.to_string(), table.to_string());
        // A completed load is reused for the session; a failed attempt is retried on the next
        // completion/edit instead of leaving the table without columns forever.
        if matches!(
            self.query_column_cache.borrow().get(&key),
            Some(ColumnCacheEntry::Loading | ColumnCacheEntry::Loaded(_))
        ) {
            return;
        }
        let Some(node) = self.connections.get(connection_index) else {
            return;
        };
        let ConnectionStatus::Connected(connection) = &node.status else {
            return;
        };
        let connection = connection.clone();
        self.query_column_cache
            .borrow_mut()
            .insert(key.clone(), ColumnCacheEntry::Loading);
        let database = database.to_string();
        let table = table.to_string();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = match runtime
                .spawn(async move { connection.columns(&database, &table).await })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };
            let _ = this.update(cx, |view, cx| {
                let loaded = result.is_ok();
                view.query_column_cache.borrow_mut().insert(
                    key,
                    match result {
                        Ok(columns) => ColumnCacheEntry::Loaded(columns),
                        Err(_) => ColumnCacheEntry::Failed,
                    },
                );
                if loaded {
                    view.refresh_completion_catalog(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ------------------------------------------------------------------------------------------
    // Saved queries: named SQL documents listed under the Queries main tab.
    // ------------------------------------------------------------------------------------------

    /// Save the active editor tab: overwrite its file in place when it is already bound to one,
    /// otherwise open the "save query" dialog pre-filled with its current name and save location.
    pub(super) fn begin_save_query(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(index) = self.active_query else {
            return;
        };
        let Some(tab) = self.queries.get(index) else {
            return;
        };
        if !tab.is_dirty() && (tab.saved_path.is_some() || tab.sql.trim().is_empty()) {
            self.toast(ToastKind::Info, t!("grid.no_changes").to_string(), cx);
            return;
        }
        let name = tab.name.clone().unwrap_or_default();
        let saved_path = tab.saved_path.clone();
        let tab_connection = tab.connection_index;
        let group_id = tab.batch.as_ref().map(|batch| batch.group_id);
        let tab_database = tab.database.clone();
        let tab_schema = tab.schema.clone();

        // A tab already bound to a saved file overwrites it in place; only an unsaved tab (or one
        // whose file disappeared, e.g. it was renamed or deleted from the list) asks for a location.
        if let Some(path) = saved_path {
            if path.exists() {
                self.save_query_in_place(index, path, cx);
                return;
            }
            if let Some(tab) = self.queries.get_mut(index) {
                tab.saved_path = None;
            }
        }

        // A group query is filed under its group; it has no connection/database/schema location.
        let (connection_index, database, schema) = if group_id.is_some() {
            (None, String::new(), None)
        } else {
            let workspace = self.active_workspace();
            let workspace_connection = workspace.and_then(|workspace| {
                workspace.connection_ids.iter().find_map(|id| {
                    self.connections
                        .iter()
                        .position(|node| &node.profile.id == id)
                })
            });
            let connection_index = if let Some(workspace) = workspace {
                tab_connection
                    .filter(|index| {
                        self.connections.get(*index).is_some_and(|node| {
                            workspace
                                .connection_ids
                                .iter()
                                .any(|id| id == &node.profile.id)
                        })
                    })
                    .or(workspace_connection)
            } else {
                tab_connection
            }
            .or_else(|| self.default_query_connection(cx));
            let keep_tab_context = tab_connection == connection_index;
            let database = tab_database
                .filter(|_| keep_tab_context)
                .or_else(|| connection_index.and_then(|i| self.default_query_database(i, cx)))
                .unwrap_or_default();
            // File the query under the schema its run target already selected, falling back to the
            // schema the tree/object pane currently points at for this database.
            let schema = tab_schema.filter(|_| keep_tab_context).or_else(|| {
                connection_index
                    .and_then(|index| self.default_query_schema(cx, index, Some(database.as_str())))
            });
            (connection_index, database, schema)
        };
        let workspace_id = group_id
            .is_none()
            .then(|| {
                self.active_workspace()
                    .map(|workspace| workspace.id.clone())
            })
            .flatten();

        let theme = self.theme;
        let weak = cx.weak_entity();
        let change = weak.clone();
        let submit = weak.clone();
        let cancel = weak.clone();
        let initial_name = name.clone();
        let input = cx.new(move |cx| {
            TextInput::new(theme, initial_name.clone(), TextInputOptions::default(), cx)
                .on_change(Rc::new(move |text, _window, cx| {
                    let _ = change.update(cx, |app, cx| {
                        if let Some(dialog) = app.save_query_dialog.as_mut() {
                            dialog.name = text.to_string();
                            dialog.overwrite_confirmed = false;
                            dialog.error = None;
                        }
                        cx.notify();
                    });
                }))
                .on_submit(Rc::new(move |_window, cx| {
                    let _ = submit.update(cx, |app, cx| app.submit_save_query(cx));
                }))
                .on_cancel(Rc::new(move |_window, cx| {
                    let _ = cancel.update(cx, |app, cx| app.cancel_save_query(cx));
                }))
        });
        input.update(cx, |input, cx| input.focus_state(window, cx));
        self.query_name_input = Some(input);

        if group_id.is_none() {
            self.ensure_save_dialog_combos(theme, cx);
        }

        self.save_query_dialog = Some(SaveQueryDialog {
            tab_index: index,
            name,
            connection_index,
            group_id,
            workspace_id,
            database,
            schema,
            overwrite_confirmed: false,
            error: None,
        });
        self.save_query_focus_pending = true;
        cx.notify();
    }

    pub(super) fn begin_save_query_as(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(index) = self.active_query else {
            return;
        };
        let Some(path) = self
            .queries
            .get_mut(index)
            .and_then(|tab| tab.saved_path.take())
        else {
            self.begin_save_query(window, cx);
            return;
        };
        self.begin_save_query(window, cx);
        if let Some(tab) = self.queries.get_mut(index) {
            tab.saved_path = Some(path);
        }
    }

    pub(super) fn set_save_query_workspace(
        &mut self,
        workspace_id: Option<String>,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(dialog) = self.save_query_dialog.as_mut() {
            dialog.workspace_id = workspace_id;
            dialog.overwrite_confirmed = false;
            dialog.error = None;
        }
        cx.notify();
    }

    /// Overwrite the `.sql` file an already-saved tab is bound to, without prompting. The file keeps
    /// its name and location even if the tab's run-target connection/database were changed since.
    fn save_query_in_place(
        &mut self,
        tab_index: usize,
        path: std::path::PathBuf,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(sql) = self.queries.get(tab_index).map(|tab| tab.sql.clone()) else {
            return;
        };
        let saved_name = self
            .queries
            .get(tab_index)
            .and_then(|tab| tab.name.clone())
            .or_else(|| {
                path.file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| t!("query.untitled").to_string());
        if let Some(dir) = path.parent()
            && let Err(error) = std::fs::create_dir_all(dir)
        {
            self.error_dialog = Some(error.to_string());
            cx.notify();
            return;
        }
        if let Err(error) = std::fs::write(&path, sql) {
            self.error_dialog = Some(error.to_string());
            cx.notify();
            return;
        }
        if let Some(tab) = self.queries.get_mut(tab_index) {
            tab.baseline = tab.sql.clone();
        }
        self.refresh_query_files(cx);
        if let Some(index) = self.query_files.iter().position(|file| file.path == path) {
            self.select_query_one(index);
            self.sync_query_tree_cursor(cx);
        }
        self.toast(
            ToastKind::Success,
            t!("query.saved", name = saved_name).to_string(),
            cx,
        );
        cx.notify();
    }

    /// Create the save dialog's connection and database pickers once.
    fn ensure_save_dialog_combos(&mut self, theme: Theme, cx: &mut Context<'_, Self>) {
        if self.save_connection_combo.is_none() {
            let weak = cx.weak_entity();
            let combo = cx.new(|cx| {
                ComboBox::new(
                    theme,
                    Vec::new(),
                    String::new(),
                    SAVE_DIALOG_COMBO_WIDTH,
                    cx,
                )
                .on_select(Rc::new(move |value, _window, cx| {
                    let _ = weak.update(cx, |app, cx| app.save_connection_selected(value, cx));
                }))
                .full_width()
            });
            combo.update(cx, |combo, cx| {
                combo.set_icon("icons/connection.svg", theme.icon_connection, cx);
            });
            self.save_connection_combo = Some(combo);
        }
        if self.save_database_combo.is_none() {
            let weak = cx.weak_entity();
            let combo = cx.new(|cx| {
                ComboBox::new(
                    theme,
                    Vec::new(),
                    String::new(),
                    SAVE_DIALOG_COMBO_WIDTH,
                    cx,
                )
                .on_select(Rc::new(move |value, _window, cx| {
                    let _ = weak.update(cx, |app, cx| app.save_database_selected(value, cx));
                }))
                .full_width()
            });
            combo.update(cx, |combo, cx| {
                combo.set_icon("icons/database.svg", theme.icon_database, cx);
            });
            self.save_database_combo = Some(combo);
        }
        if self.save_schema_combo.is_none() {
            let weak = cx.weak_entity();
            let combo = cx.new(|cx| {
                ComboBox::new(
                    theme,
                    Vec::new(),
                    String::new(),
                    SAVE_DIALOG_COMBO_WIDTH,
                    cx,
                )
                .on_select(Rc::new(move |value, _window, cx| {
                    let _ = weak.update(cx, |app, cx| app.save_schema_selected(value, cx));
                }))
                .full_width()
            });
            self.save_schema_combo = Some(combo);
        }
    }

    /// The connection picker's rows: every configured connection profile.
    fn save_connection_options(&self) -> Vec<ComboOption> {
        self.connections
            .iter()
            .enumerate()
            .map(|(index, node)| ComboOption::new(index.to_string(), node.profile.name.clone()))
            .collect()
    }

    /// The database picker's rows: the connection's live databases, falling back to the last list
    /// remembered for it so a database can be picked without opening the connection.
    fn save_database_options(&self, connection_index: usize) -> Vec<ComboOption> {
        let Some(node) = self.connections.get(connection_index) else {
            return Vec::new();
        };
        let names: Vec<String> = match &node.databases {
            Loadable::Loaded(databases) if !databases.is_empty() => databases
                .iter()
                .map(|database| database.name.clone())
                .collect(),
            _ => self
                .database_cache
                .get(&node.profile.id)
                .cloned()
                .unwrap_or_default(),
        };
        names.into_iter().map(ComboOption::plain).collect()
    }

    /// Remember a connection's database names (called when they load) so the save dialog can offer
    /// them without opening the connection.
    pub(super) fn remember_databases(&mut self, connection_index: usize) {
        let Some(node) = self.connections.get(connection_index) else {
            return;
        };
        let Loadable::Loaded(databases) = &node.databases else {
            return;
        };
        let names: Vec<String> = databases
            .iter()
            .map(|database| database.name.clone())
            .collect();
        let id = node.profile.id.clone();
        if self.database_cache.get(&id) == Some(&names) {
            return;
        }
        self.database_cache.insert(id, names);
        let _ = self.config.save_database_cache(&self.database_cache);
    }

    pub(super) fn sync_save_dialog_combos(&mut self, cx: &mut Context<'_, Self>) {
        let Some(dialog) = self.save_query_dialog.as_ref() else {
            return;
        };
        // A group query's dialog shows its group instead of the connection/database pickers.
        if dialog.group_id.is_some() {
            return;
        }
        let connection_index = dialog.connection_index;
        let database = dialog.database.clone();
        let connection_options = self.save_connection_options();
        let connection_selected = connection_index
            .map(|index| index.to_string())
            .unwrap_or_default();
        let database_options = connection_index
            .map(|index| self.save_database_options(index))
            .unwrap_or_default();
        let connection_placeholder = t!("info.connection").to_string();
        let database_placeholder = t!("query.schema").to_string();
        if let Some(combo) = self.save_connection_combo.clone() {
            combo.update(cx, |combo, cx| {
                combo.set_options(connection_options, cx);
                combo.set_placeholder(connection_placeholder, cx);
                combo.set_selected(connection_selected, cx);
            });
        }
        if let Some(combo) = self.save_database_combo.clone() {
            combo.update(cx, |combo, cx| {
                combo.set_options(database_options, cx);
                combo.set_placeholder(database_placeholder, cx);
                combo.set_enabled(connection_index.is_some(), cx);
                combo.set_selected(database.clone(), cx);
            });
        }
        let schema_options = self.save_schema_options(connection_index, &database);
        if let Some(combo) = self.save_schema_combo.clone() {
            combo.update(cx, |combo, cx| {
                combo.set_options(schema_options, cx);
                combo.set_placeholder(t!("query.save.database_level").to_string(), cx);
                combo.set_enabled(connection_index.is_some(), cx);
                combo.set_selected(dialog.schema.clone().unwrap_or_default(), cx);
            });
        }
    }

    fn save_schema_options(
        &self,
        connection_index: Option<usize>,
        database: &str,
    ) -> Vec<ComboOption> {
        let Some(connection_index) = connection_index else {
            return Vec::new();
        };
        let Some(node) = self.connections.get(connection_index) else {
            return Vec::new();
        };
        let connection_id = &node.profile.id;
        let mut schemas = self
            .query_files
            .iter()
            .filter(|file| file.connection_id == *connection_id && file.database == database)
            .filter_map(|file| file.schema.clone())
            .collect::<BTreeSet<_>>();
        if let Loadable::Loaded(databases) = &node.databases
            && let Some(database) = databases.iter().find(|node| node.name == database)
            && let Some(Loadable::Loaded(loaded)) = &database.schemas
        {
            schemas.extend(loaded.iter().cloned());
        }
        if let Some(schema) = self
            .save_query_dialog
            .as_ref()
            .and_then(|dialog| dialog.schema.clone())
        {
            schemas.insert(schema);
        }
        let mut options = vec![ComboOption::new(
            String::new(),
            t!("query.save.database_level").to_string(),
        )];
        options.extend(
            schemas
                .into_iter()
                .map(|schema| ComboOption::new(schema.clone(), schema)),
        );
        options
    }

    pub(super) fn save_schema_selected(&mut self, value: &str, cx: &mut Context<'_, Self>) {
        if let Some(dialog) = self.save_query_dialog.as_mut() {
            dialog.schema = (!value.is_empty()).then(|| value.to_string());
            dialog.overwrite_confirmed = false;
            dialog.error = None;
        }
        cx.notify();
    }

    /// The user picked a connection: keep the database when it still exists, else reset it to the
    /// connection's configured database when that is among the choices.
    pub(super) fn save_connection_selected(&mut self, value: &str, cx: &mut Context<'_, Self>) {
        let Ok(connection_index) = value.parse::<usize>() else {
            return;
        };
        let options = self.save_database_options(connection_index);
        let default = self
            .connections
            .get(connection_index)
            .and_then(|node| node.profile.database.clone())
            .filter(|database| options.iter().any(|option| &option.value == database));
        if let Some(dialog) = self.save_query_dialog.as_mut() {
            let keep = options.iter().any(|option| option.value == dialog.database);
            let connection_changed = dialog.connection_index != Some(connection_index);
            dialog.connection_index = Some(connection_index);
            dialog.overwrite_confirmed = false;
            if connection_changed || !keep {
                dialog.schema = None;
            }
            if !keep {
                dialog.database = default.unwrap_or_default();
                // The schema belonged to the previous database.
                dialog.schema = None;
            }
            dialog.error = None;
        }
        cx.notify();
    }

    pub(super) fn save_database_selected(&mut self, value: &str, cx: &mut Context<'_, Self>) {
        if let Some(dialog) = self.save_query_dialog.as_mut() {
            if dialog.database != value {
                dialog.schema = None;
            }
            dialog.database = value.to_string();
            dialog.overwrite_confirmed = false;
            dialog.error = None;
        }
        cx.notify();
    }

    pub(super) fn cancel_save_query(&mut self, cx: &mut Context<'_, Self>) {
        self.save_query_dialog = None;
        self.query_name_input = None;
        cx.notify();
    }

    pub(super) fn submit_save_query(&mut self, cx: &mut Context<'_, Self>) {
        let Some(dialog) = self.save_query_dialog.as_ref() else {
            return;
        };
        let name = dialog.name.trim().to_string();
        let tab_index = dialog.tab_index;
        let connection_index = dialog.connection_index;
        let workspace_id = dialog.workspace_id.clone();
        let database = dialog.database.clone();
        let schema = dialog.schema.clone();

        if name.is_empty() {
            self.save_query_error(t!("query.name_required").to_string(), cx);
            return;
        }
        let destination = if let Some(group_id) = dialog.group_id {
            Some(self.config.group_query_file_path(group_id, &name))
        } else if let Some(workspace_id) = dialog.workspace_id.as_deref() {
            Some(self.config.workspace_query_file_path(workspace_id, &name))
        } else {
            connection_index
                .and_then(|index| self.connections.get(index))
                .filter(|_| !database.is_empty())
                .map(|node| {
                    self.config.query_file_path(
                        &node.profile.id,
                        &database,
                        schema.as_deref(),
                        &name,
                    )
                })
        };
        let currently_bound = self
            .queries
            .get(tab_index)
            .and_then(|tab| tab.saved_path.as_ref());
        if let Some(destination) = destination.filter(|path| path.exists())
            && currently_bound != Some(&destination)
            && !dialog.overwrite_confirmed
        {
            if let Some(dialog) = self.save_query_dialog.as_mut() {
                dialog.overwrite_confirmed = true;
                dialog.error = Some(t!("query.overwrite_confirm").to_string());
            }
            cx.notify();
            return;
        }
        if let Some(group_id) = dialog.group_id {
            let Some(sql) = self.queries.get(tab_index).map(|tab| tab.sql.clone()) else {
                return;
            };
            let saved = t!("query.saved", name = name.clone()).to_string();
            let query = SavedQuery {
                name: name.clone(),
                sql,
                connection_id: String::new(),
                group_id: Some(group_id),
                workspace_id: None,
                database: String::new(),
                schema: None,
            };
            let saved_path = match self.config.save_query_file(&query) {
                Ok(path) => path,
                Err(error) => {
                    self.save_query_error(error.to_string(), cx);
                    return;
                }
            };
            self.refresh_query_files(cx);
            if let Some(index) = self
                .query_files
                .iter()
                .position(|file| file.path == saved_path)
            {
                self.select_query_one(index);
                self.sync_query_tree_cursor(cx);
            }
            if let Some(tab) = self.queries.get_mut(tab_index) {
                tab.name = Some(name);
                tab.saved_path = Some(saved_path);
                tab.baseline = tab.sql.clone();
            }
            self.save_query_dialog = None;
            self.query_name_input = None;
            self.toast(ToastKind::Success, saved, cx);
            cx.notify();
            return;
        }
        let connection_id = connection_index
            .and_then(|index| self.connections.get(index))
            .map(|node| node.profile.id.clone())
            .unwrap_or_default();
        if workspace_id.is_none() && connection_id.is_empty() {
            self.save_query_error(t!("query.no_location").to_string(), cx);
            return;
        }
        // A saved query always belongs to a database, so the location is not complete without one.
        if workspace_id.is_none() && database.is_empty() {
            self.save_query_error(t!("query.no_database").to_string(), cx);
            return;
        }
        let Some(sql) = self.queries.get(tab_index).map(|tab| tab.sql.clone()) else {
            return;
        };

        let saved = t!("query.saved", name = name.clone()).to_string();
        let query = SavedQuery {
            name: name.clone(),
            sql,
            connection_id,
            group_id: None,
            workspace_id,
            database: database.clone(),
            schema: schema.clone(),
        };
        let saved_path = match self.config.save_query_file(&query) {
            Ok(path) => path,
            Err(error) => {
                self.save_query_error(error.to_string(), cx);
                return;
            }
        };
        self.refresh_query_files(cx);
        if let Some(index) = self
            .query_files
            .iter()
            .position(|file| file.path == saved_path)
        {
            self.select_query_one(index);
            self.sync_query_tree_cursor(cx);
        }

        if let Some(tab) = self.queries.get_mut(tab_index) {
            tab.name = Some(name.clone());
            // Bind the tab to the file it was just written to, so the next Save overwrites this
            // exact file instead of re-asking for a name and location.
            tab.saved_path = Some(saved_path);
            // Keep the editor bound to the location it was filed under, so a later save does not
            // duplicate it under the tab's previous connection.
            tab.connection_index = connection_index;
            tab.database = (!database.is_empty()).then(|| database.clone());
            tab.schema = schema.clone();
            tab.baseline = tab.sql.clone();
        }
        if let Some(connection_index) = connection_index
            && !matches!(
                self.connections
                    .get(connection_index)
                    .map(|node| &node.status),
                Some(ConnectionStatus::Connected(_))
            )
        {
            self.connect(connection_index, cx);
        }
        self.save_query_dialog = None;
        self.query_name_input = None;
        self.toast(ToastKind::Success, saved, cx);
        cx.notify();
    }

    fn save_query_error(&mut self, message: String, cx: &mut Context<'_, Self>) {
        if let Some(dialog) = self.save_query_dialog.as_mut() {
            dialog.error = Some(message);
        }
        cx.notify();
    }

    /// The display name of the connection a saved query belongs to (falls back to the stored id
    /// when the connection no longer exists).
    pub(super) fn query_connection_name(&self, connection_id: &str) -> String {
        self.connections
            .iter()
            .find(|node| node.profile.id == connection_id)
            .map(|node| node.profile.name.clone())
            .unwrap_or_else(|| connection_id.to_string())
    }

    /// Rescan the query directory tree for `.sql` files.
    pub(super) fn refresh_query_files(&mut self, cx: &mut Context<'_, Self>) {
        self.query_files = scan_query_files(&self.config);
        self.queries_dir_missing = self
            .queries_dir
            .as_ref()
            .is_some_and(|path| std::fs::read_dir(path).is_err());
        self.prune_query_selection();
        self.clamp_query_selection();
        cx.notify();
    }

    /// Explicit 刷新 of the query list: rescan and confirm the click with a toast.
    pub(super) fn refresh_query_files_feedback(&mut self, cx: &mut Context<'_, Self>) {
        self.refresh_query_files(cx);
        self.refresh_toast(ToastKind::Success, t!("grid.refreshed").to_string(), cx);
    }

    /// Drop selected keys whose file no longer exists (e.g. after a rescan).
    fn prune_query_selection(&mut self) {
        let keys: std::collections::HashSet<String> =
            self.query_files.iter().map(query_file_key).collect();
        self.query_selection.retain(|key| keys.contains(key));
    }

    fn clamp_query_selection(&mut self) {
        if let Some(index) = self.saved_query_selected
            && index >= self.query_files.len()
        {
            self.saved_query_selected = None;
            self.query_selection.clear();
        }
    }

    /// The visible query entries' selection keys, in the list's current (sorted) order.
    fn query_visible_keys(&self, cx: &App) -> Vec<String> {
        self.sorted_visible_query_files(cx, &self.object_search_text(VIEW_PAGE_QUERIES))
            .into_iter()
            .filter_map(|index| self.query_files.get(index))
            .map(query_file_key)
            .collect()
    }

    /// Keep the single-selection mirror (`saved_query_selected`) in step with the multi-selection.
    pub(super) fn sync_query_selected(&mut self) {
        self.saved_query_selected = self.query_selection.single().and_then(|key| {
            self.query_files
                .iter()
                .position(|file| query_file_key(file) == key)
        });
    }

    /// Move the connection tree's cursor onto the saved query the list has selected.
    ///
    /// A query leaf paints selected when it is either the tree's own cursor or part of
    /// `query_selection`. Leaving the cursor on the row the user clicked in the tree while the
    /// list selects another file painted **two** rows as selected (the same problem backups had).
    pub(super) fn sync_query_tree_cursor(&mut self, cx: &mut Context<'_, Self>) {
        let index = self.saved_query_selected.or_else(|| {
            self.query_selection.items().iter().find_map(|key| {
                self.query_files
                    .iter()
                    .position(|file| &query_file_key(file) == key)
            })
        });
        let Some(index) = index else {
            return;
        };
        let Some(file) = self.query_files.get(index) else {
            return;
        };
        let Some(connection_index) = self
            .connections
            .iter()
            .position(|node| node.profile.id == file.connection_id)
        else {
            return;
        };
        let Some(database_index) = self.database_index_by_name(connection_index, &file.database)
        else {
            return;
        };
        let id = format!("qry-{connection_index}-{database_index}-{index}");
        let pane = self.tree_pane.clone();
        pane.update(cx, |pane, cx| {
            if pane.selected.as_deref() != Some(id.as_str()) {
                pane.selected = Some(id);
                pane.selected_table = None;
                cx.notify();
            }
        });
    }

    /// Replace the query selection with one file (used by right-click and programmatic selects).
    pub(super) fn select_query_one(&mut self, index: usize) {
        if let Some(file) = self.query_files.get(index) {
            self.query_selection.select_one(query_file_key(file));
        }
        self.saved_query_selected = Some(index);
    }

    /// Apply one query row hit (click) under the click's modifier mode.
    pub(super) fn hit_query(
        &mut self,
        key: &str,
        _click_count: usize,
        modifiers: Modifiers,
        cx: &mut Context<'_, Self>,
    ) {
        if self.query_rename.is_some() {
            return;
        }
        let visible = self.query_visible_keys(cx);
        if modifiers.shift {
            self.query_selection.extend_to(&visible, key);
        } else {
            self.query_selection
                .hit(&visible, key, selection_mode(modifiers));
        }
        self.sync_query_selected();
        self.sync_query_tree_cursor(cx);
        cx.notify();
    }

    /// The name shown for whatever owns a saved query: its connection, or the group a group query
    /// belongs to. A file whose owner was deleted keeps the folder name, so it stays findable.
    pub(super) fn query_owner_label(&self, file: &QueryFileInfo) -> String {
        if let Some(group_id) = file.group_id {
            return self
                .group(group_id)
                .map_or_else(|| format!("#{group_id}"), |group| group.name.clone());
        }
        let connection = self
            .connections
            .iter()
            .find(|node| node.profile.id == file.connection_id)
            .map_or_else(
                || file.connection_id.clone(),
                |node| node.profile.name.clone(),
            );
        // Among every query, a workspace's script is told apart from the regular file it may be a
        // copy of.
        let workspace = file
            .workspace_id
            .as_deref()
            .filter(|id| self.workspaces.active_workspace_id.as_deref() != Some(*id))
            .and_then(|id| self.workspaces.workspaces.iter().find(|item| item.id == id));
        match workspace {
            Some(workspace) if connection.is_empty() => workspace.name.clone(),
            Some(workspace) => format!("{connection} · {}", workspace.name),
            None => connection,
        }
    }

    /// The scope the Queries tab is filtered to, taken from the connection tree's selection:
    /// `(connection_id, database, schema)`, where `schema` is `Some` when a schema's Queries
    /// category is selected. Query files do not depend on a live connection.
    pub(super) fn query_scope(&self, cx: &App) -> Option<(String, String, Option<String>)> {
        let selected = self.tree_pane.read(cx).selected.clone()?;
        let (connection_index, database_index, _) = parse_tree_scope(&selected)?;
        let schema = self.tree_selection_schema(connection_index, database_index, cx);
        let node = self.connections.get(connection_index)?;
        let database = match &node.databases {
            Loadable::Loaded(databases) => databases.get(database_index).map(|db| db.name.clone()),
            _ => self
                .database_cache
                .get(&node.profile.id)?
                .get(database_index)
                .cloned(),
        }?;
        Some((node.profile.id.clone(), database, schema))
    }

    /// Whether the Queries list has a scope to draw for the tree's current selection: a database
    /// scope, a selected group, or a connection whose parent group owns saved queries. A group has
    /// no connection/database scope of its own, so the list must not be hidden by `query_scope`
    /// alone.
    pub(super) fn query_list_active(&self, cx: &App) -> bool {
        let _ = cx;
        true
    }

    /// The parent group of the connection row selected in the tree, if any. Used to show a group's
    /// saved queries when one of its connections (rather than the group row) is selected.
    fn selected_connection_group(&self, cx: &App) -> Option<u64> {
        let selected = self.tree_pane.read(cx).selected.clone()?;
        let index = selected.strip_prefix("conn-")?.parse::<usize>().ok()?;
        let connection_id = self.connections.get(index)?.profile.id.clone();
        groups::group_of_connection(&self.tree_layout, &connection_id)
    }

    /// Indices into `query_files` that belong to the current scope, in list order. A schema scope
    /// also shows database-level queries (saved without a schema), which belong to every schema.
    /// A selected group shows the queries saved for that group; a member connection shows its
    /// group's queries when no database scope is active.
    pub(super) fn visible_query_files(&self, cx: &App) -> Vec<usize> {
        if let Some(workspace) = self.active_workspace() {
            return self
                .query_files
                .iter()
                .enumerate()
                .filter(|(_, file)| file.workspace_id.as_deref() == Some(workspace.id.as_str()))
                .map(|(index, _)| index)
                .collect();
        }
        if let Some(group_id) = self.single_selected_group(cx) {
            return self
                .query_files
                .iter()
                .enumerate()
                .filter(|(_, file)| file.group_id == Some(group_id))
                .map(|(index, _)| index)
                .collect();
        }
        if let Some((connection_id, database, schema)) = self.query_scope(cx) {
            return self
                .query_files
                .iter()
                .enumerate()
                .filter(|(_, file)| {
                    file.connection_id == connection_id
                        && file.database == database
                        && query_in_scope(file, schema.as_deref())
                })
                .map(|(index, _)| index)
                .collect();
        }
        if let Some(selected) = self.tree_pane.read(cx).selected.as_deref()
            && let Some(index) = selected
                .strip_prefix("conn-")
                .and_then(|value| value.parse::<usize>().ok())
            && let Some(node) = self.connections.get(index)
        {
            let connection_id = &node.profile.id;
            let group_id = groups::group_of_connection(&self.tree_layout, connection_id);
            return self
                .query_files
                .iter()
                .enumerate()
                .filter(|(_, file)| query_in_connection_scope(file, connection_id, group_id))
                .map(|(index, _)| index)
                .collect();
        }
        self.query_files
            .iter()
            .enumerate()
            .map(|(index, _)| index)
            .collect()
    }

    /// The in-scope query files filtered by `search`, ordered by the Queries 详细列表's current
    /// sort. Returns indices into `query_files`.
    pub(super) fn sorted_visible_query_files(&self, cx: &App, search: &str) -> Vec<usize> {
        let needle = search.trim().to_lowercase();
        let mut indices: Vec<usize> = self
            .visible_query_files(cx)
            .into_iter()
            .filter(|index| {
                needle.is_empty() || {
                    let file = &self.query_files[*index];
                    let connection = self.query_owner_label(file);
                    [
                        file.name.as_str(),
                        connection.as_str(),
                        file.database.as_str(),
                        file.schema.as_deref().unwrap_or(""),
                    ]
                    .iter()
                    .any(|value| value.to_lowercase().contains(&needle))
                }
            })
            .collect();
        let sort = self.query_sort;
        indices.sort_by(|&a, &b| {
            let left = &self.query_files[a];
            let right = &self.query_files[b];
            let ordering = match sort.column {
                QuerySortColumn::Name => left.name.to_lowercase().cmp(&right.name.to_lowercase()),
                QuerySortColumn::Connection => self
                    .query_owner_label(left)
                    .to_lowercase()
                    .cmp(&self.query_owner_label(right).to_lowercase()),
                QuerySortColumn::Database => left
                    .database
                    .to_lowercase()
                    .cmp(&right.database.to_lowercase()),
                QuerySortColumn::Schema => left
                    .schema
                    .as_deref()
                    .unwrap_or("")
                    .to_lowercase()
                    .cmp(&right.schema.as_deref().unwrap_or("").to_lowercase()),
                QuerySortColumn::Modified => left.modified.cmp(&right.modified),
                QuerySortColumn::Size => left.size.cmp(&right.size),
            };
            let ordering = if sort.descending {
                ordering.reverse()
            } else {
                ordering
            };
            ordering.then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
        });
        indices
    }

    /// Sort the Queries 详细列表 by `column`, flipping the direction when it is already active.
    pub(super) fn toggle_query_sort(
        &mut self,
        column: QuerySortColumn,
        cx: &mut Context<'_, Self>,
    ) {
        if self.query_sort.column == column {
            self.query_sort.descending = !self.query_sort.descending;
        } else {
            self.query_sort.column = column;
            self.query_sort.descending = false;
        }
        cx.notify();
    }

    /// Open a saved query file in a new editor tab (or activate the tab that already shows it).
    pub(super) fn open_saved_query(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(file) = self.query_files.get(index) else {
            return;
        };
        let connection_id = file.connection_id.clone();
        let database = file.database.clone();
        let name = file.name.clone();
        let saved_path = file.path.clone();
        let schema = file.schema.clone();
        let workspace_id = file.workspace_id.clone();
        let Ok(sql) = std::fs::read_to_string(&file.path) else {
            self.error_dialog = Some(t!("query.read_failed", name = name).to_string());
            cx.notify();
            return;
        };
        if let Some(group_id) = file.group_id {
            let existing = self.queries.iter().position(|tab| {
                tab.batch
                    .as_ref()
                    .is_some_and(|batch| batch.group_id == group_id)
                    && tab.name.as_deref() == Some(name.as_str())
            });
            if let Some(existing) = existing {
                self.activate_query(existing, cx);
                return;
            }
            self.open_new_query_for_group(group_id, cx);
            if let Some(active) = self.active_query
                && let Some(tab) = self.queries.get_mut(active)
            {
                tab.sql = sql;
                tab.baseline = tab.sql.clone();
                tab.name = Some(name);
                tab.saved_path = Some(saved_path);
                tab.caret = tab.sql.len();
                tab.anchor = tab.caret;
            }
            if let Some(active) = self.active_query {
                self.sync_query_editor_text(active, cx);
            }
            cx.notify();
            return;
        }
        let mut connection_index = self
            .connections
            .iter()
            .position(|node| node.profile.id == connection_id);
        if let Some(workspace_id) = workspace_id.as_deref()
            && !connection_id.is_empty()
            && !self.workspaces.workspaces.iter().any(|workspace| {
                workspace.id == workspace_id
                    && workspace
                        .connection_ids
                        .iter()
                        .any(|id| id == &connection_id)
            })
        {
            connection_index = None;
        }
        let workspace_unbound =
            workspace_id.is_some() && !connection_id.is_empty() && connection_index.is_none();
        let database_option = (!database.is_empty()).then_some(database);

        let existing = self.queries.iter().position(|tab| {
            tab.name.as_deref() == Some(name.as_str())
                && tab.connection_index == connection_index
                && tab.database.as_deref() == database_option.as_deref()
                && tab.schema == schema
        });
        if let Some(existing) = existing {
            self.activate_query(existing, cx);
            if workspace_unbound {
                self.error_dialog = Some(t!("workspace.script_unbound", name = name).to_string());
            }
            return;
        }

        self.open_query_with(connection_index, database_option, schema, cx);
        if let Some(active) = self.active_query
            && let Some(tab) = self.queries.get_mut(active)
        {
            tab.sql = sql;
            tab.baseline = tab.sql.clone();
            tab.name = Some(name.clone());
            tab.saved_path = Some(saved_path);
            tab.caret = tab.sql.len();
            tab.anchor = tab.caret;
        }
        if let Some(active) = self.active_query {
            self.sync_query_editor_text(active, cx);
        }
        if let Some(connection_index) = connection_index
            && !matches!(
                self.connections
                    .get(connection_index)
                    .map(|node| &node.status),
                Some(ConnectionStatus::Connected(_))
            )
        {
            self.connect(connection_index, cx);
        }
        if workspace_unbound {
            self.error_dialog = Some(t!("workspace.script_unbound", name = name).to_string());
        }
        cx.notify();
    }

    /// Select every visible saved query (Ctrl+A), keeping the single-selection mirror in step.
    pub(super) fn select_all_queries(&mut self, cx: &mut Context<'_, Self>) {
        let visible = self.query_visible_keys(cx);
        self.query_selection.select_all(&visible);
        self.sync_query_selected();
        self.sync_query_tree_cursor(cx);
        cx.notify();
    }

    /// Ask for confirmation before deleting a query file.
    pub(super) fn confirm_delete_saved_query(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if index >= self.query_files.len() {
            return;
        }
        self.delete_confirm = Some(DeleteConfirm::SavedQuery { index });
        cx.notify();
    }

    /// The indices of the selected saved queries that belong to the current scope. A scope change
    /// can leave stale keys in the selection, so the toolbar and delete always re-filter.
    pub(super) fn selected_query_indices(&self, cx: &App) -> Vec<usize> {
        let in_scope: std::collections::HashSet<usize> =
            self.visible_query_files(cx).into_iter().collect();
        self.query_selection
            .items()
            .into_iter()
            .filter_map(|key| {
                self.query_files
                    .iter()
                    .position(|file| query_file_key(file) == key)
            })
            .filter(|index| in_scope.contains(index))
            .collect()
    }

    /// Ask for confirmation before deleting every selected query (the list's multi-selection).
    /// A lone selection keeps the specific "delete this query" wording.
    pub(super) fn confirm_delete_selected_queries(&mut self, cx: &mut Context<'_, Self>) {
        let indices = self.selected_query_indices(cx);
        if indices.is_empty() {
            return;
        }
        self.delete_confirm = if indices.len() == 1 {
            Some(DeleteConfirm::SavedQuery { index: indices[0] })
        } else {
            Some(DeleteConfirm::SavedQueries { indices })
        };
        cx.notify();
    }

    /// Delete several saved query files at once.
    pub(super) fn delete_saved_queries(&mut self, indices: Vec<usize>, cx: &mut Context<'_, Self>) {
        let mut indices = indices;
        indices.sort_unstable();
        indices.dedup();
        // Remove from the end so the earlier indices stay valid.
        for index in indices.into_iter().rev() {
            let Some(file) = self.query_files.get(index) else {
                continue;
            };
            let query = SavedQuery {
                name: file.name.clone(),
                sql: String::new(),
                connection_id: file.connection_id.clone(),
                group_id: file.group_id,
                workspace_id: file.workspace_id.clone(),
                database: file.database.clone(),
                schema: file.schema.clone(),
            };
            if let Err(error) = self.config.delete_query_file(&query) {
                self.error_dialog = Some(error.to_string());
            }
        }
        self.saved_query_selected = None;
        self.query_selection.clear();
        self.refresh_query_files(cx);
    }

    pub(super) fn delete_saved_query(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(file) = self.query_files.get(index) else {
            return;
        };
        let query = SavedQuery {
            name: file.name.clone(),
            sql: String::new(),
            connection_id: file.connection_id.clone(),
            group_id: file.group_id,
            workspace_id: file.workspace_id.clone(),
            database: file.database.clone(),
            schema: file.schema.clone(),
        };
        if let Err(error) = self.config.delete_query_file(&query) {
            self.error_dialog = Some(error.to_string());
        }
        self.saved_query_selected = None;
        self.query_selection.clear();
        self.refresh_query_files(cx);
    }

    /// Copy a query file into the app's query clipboard, so Ctrl+V can drop it into any database.
    pub(super) fn copy_query_file(&mut self, index: usize) {
        let Some(file) = self.query_files.get(index) else {
            return;
        };
        self.query_clipboard = Some(QueryClipboard {
            name: file.name.clone(),
            path: file.path.clone(),
        });
    }

    pub(super) fn add_query_file_to_workspace(
        &mut self,
        index: usize,
        workspace_id: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(file) = self.query_files.get(index) else {
            return;
        };
        let path = file.path.clone();
        let old_name = file.name.clone();
        let connection_id = file.connection_id.clone();
        let database = file.database.clone();
        let schema = file.schema.clone();
        let sql = match std::fs::read_to_string(&path) {
            Ok(sql) => sql,
            Err(error) => {
                self.error_dialog = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        let mut name = old_name.clone();
        let mut suffix = 2;
        while self
            .config
            .workspace_query_file_path(workspace_id, &name)
            .exists()
        {
            name = format!("{} ({suffix})", old_name);
            suffix += 1;
        }
        let query = SavedQuery {
            name,
            sql,
            connection_id,
            group_id: None,
            workspace_id: Some(workspace_id.to_string()),
            database,
            schema,
        };
        match self.config.save_query_file(&query) {
            Ok(_) => self.refresh_query_files(cx),
            Err(error) => self.error_dialog = Some(error.to_string()),
        }
        cx.notify();
    }

    /// Paste the copied query file into the current scope: a group's folder when a group is
    /// selected, otherwise the open database's folder.
    pub(super) fn paste_query_file(&mut self, cx: &mut Context<'_, Self>) {
        let Some(clipboard) = self.query_clipboard.clone() else {
            return;
        };
        let (group_id, connection_id, database, schema) =
            if let Some(group_id) = self.single_selected_group(cx) {
                (Some(group_id), String::new(), String::new(), None)
            } else if let Some((connection_id, database, schema)) = self.query_scope(cx) {
                (None, connection_id, database, schema)
            } else if let Some(group_id) = self.selected_connection_group(cx) {
                (Some(group_id), String::new(), String::new(), None)
            } else {
                return;
            };
        let path_of = |name: &str| match group_id {
            Some(group_id) => self.config.group_query_file_path(group_id, name),
            None => self
                .config
                .query_file_path(&connection_id, &database, schema.as_deref(), name),
        };
        let suffix = t!("backup.copy_suffix").to_string();
        let mut name = clipboard.name.clone();
        let mut dest = path_of(&name);
        if dest.exists() {
            let copy = format!("{name} - {suffix}");
            name = copy.clone();
            dest = path_of(&name);
            let mut number = 2u64;
            while dest.exists() {
                name = format!("{copy} ({number})");
                dest = path_of(&name);
                number += 1;
            }
        }
        match std::fs::copy(&clipboard.path, &dest) {
            Ok(_) => {
                self.refresh_query_files(cx);
                if let Some(index) = self.query_files.iter().position(|file| file.path == dest) {
                    self.select_query_one(index);
                    self.sync_query_tree_cursor(cx);
                }
            }
            Err(error) => self.error_dialog = Some(error.to_string()),
        }
        cx.notify();
    }

    /// Start the in-place "rename query" editor on the selected file's row.
    pub(super) fn begin_rename_query(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.query_rename.is_some() {
            return;
        }
        let Some(file) = self.query_files.get(index) else {
            return;
        };
        let old_name = file.name.clone();
        self.select_query_one(index);
        let theme = self.theme;
        let weak = cx.weak_entity();
        let change = weak.clone();
        let submit = weak.clone();
        let cancel = weak.clone();
        let initial = old_name.clone();
        let input = cx.new(move |cx| {
            TextInput::new(
                theme,
                initial,
                TextInputOptions {
                    bare: true,
                    text_size: Some(12.0),
                    // 20px, matching the list row so the framed editor never outgrows it.
                    size: Some(gpui_kit::component::Size::XSmall),
                    ..Default::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = change.update(cx, |app, cx| {
                    if let Some(edit) = app.query_rename.as_mut() {
                        edit.new_name = text.to_string();
                    }
                    cx.notify();
                });
            }))
            .on_submit(Rc::new(move |window, cx| {
                let _ = submit.update(cx, |app, cx| {
                    let focus = app.query_list_focus.clone();
                    app.submit_query_rename(cx);
                    window.focus(&focus, cx);
                });
            }))
            .on_cancel(Rc::new(move |window, cx| {
                let _ = cancel.update(cx, |app, cx| {
                    let focus = app.query_list_focus.clone();
                    app.query_rename = None;
                    app.query_rename_blur = None;
                    window.focus(&focus, cx);
                    cx.notify();
                });
            }))
        });
        let focus = input.read(cx).focus_handle();
        self.query_rename = Some(QueryRenameEdit {
            index,
            old_name: old_name.clone(),
            new_name: old_name,
            input,
        });
        self.query_rename_blur = Some(cx.on_blur(&focus, window, |app, _window, cx| {
            if app.query_rename.is_some() {
                app.submit_query_rename(cx);
            }
        }));
        self.query_rename_focus_pending = true;
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Commit the in-place rename; a taken name is rejected with an error dialog.
    pub(super) fn submit_query_rename(&mut self, cx: &mut Context<'_, Self>) {
        let Some(edit) = self.query_rename.take() else {
            return;
        };
        self.query_rename_blur = None;
        let new_name = edit.new_name.trim().to_string();
        if new_name.is_empty() || new_name == edit.old_name {
            cx.notify();
            return;
        }
        let Some(file) = self.query_files.get(edit.index) else {
            cx.notify();
            return;
        };
        let old_path = file.path.clone();
        let connection_id = file.connection_id.clone();
        let group_id = file.group_id;
        let workspace_id = file.workspace_id.clone();
        let database = file.database.clone();
        let schema = file.schema.clone();
        let new_path = if let Some(workspace_id) = workspace_id.as_deref() {
            self.config
                .workspace_query_file_path(workspace_id, &new_name)
        } else if let Some(group_id) = group_id {
            self.config.group_query_file_path(group_id, &new_name)
        } else {
            self.config
                .query_file_path(&connection_id, &database, schema.as_deref(), &new_name)
        };
        if new_path.exists() {
            self.error_dialog = Some(t!("query.rename_exists", name = new_name).to_string());
            cx.notify();
            return;
        }
        let rename_result = if workspace_id.is_some() {
            // `rename` replaces an existing destination on Unix. A hard link creates the target
            // only when absent, so a concurrent save can never be silently overwritten.
            match std::fs::hard_link(&old_path, &new_path) {
                Ok(()) => std::fs::remove_file(&old_path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(error),
                // No hard links on this volume (exFAT, some network shares). The destination was
                // checked just above.
                Err(_) => std::fs::rename(&old_path, &new_path),
            }
        } else {
            std::fs::rename(&old_path, &new_path)
        };
        match rename_result {
            Ok(()) => {
                if let Some(workspace_id) = workspace_id.as_deref()
                    && let Err(error) = self.config.rename_workspace_script(
                        workspace_id,
                        &edit.old_name,
                        new_path
                            .file_stem()
                            .and_then(|name| name.to_str())
                            .unwrap_or(&new_name),
                    )
                {
                    self.error_dialog = Some(error.to_string());
                }
                self.refresh_query_files(cx);
                if let Some(index) = self
                    .query_files
                    .iter()
                    .position(|file| file.path == new_path)
                {
                    self.select_query_one(index);
                    self.sync_query_tree_cursor(cx);
                }
            }
            Err(error) => self.error_dialog = Some(error.to_string()),
        }
        cx.notify();
    }

    /// Reveal a query file in the OS file manager.
    pub(super) fn reveal_query(&mut self, index: usize) {
        if let Some(file) = self.query_files.get(index) {
            reveal_in_file_manager(&file.path);
        }
    }

    /// Reveal the current scope's saved-query folder in the OS file manager.
    pub(super) fn reveal_query_folder(&mut self, cx: &mut Context<'_, Self>) {
        let dir = if let Some(group_id) = self.single_selected_group(cx) {
            self.config.group_queries_dir().join(group_id.to_string())
        } else if let Some((connection_id, database, schema)) = self.query_scope(cx) {
            self.config
                .query_file_path(&connection_id, &database, schema.as_deref(), "")
                .parent()
                .map(|parent| parent.to_path_buf())
                .unwrap_or_else(|| self.config.queries_dir())
        } else if let Some(group_id) = self.selected_connection_group(cx) {
            self.config.group_queries_dir().join(group_id.to_string())
        } else {
            return;
        };
        let _ = std::fs::create_dir_all(&dir);
        reveal_in_file_manager(&dir);
        cx.notify();
    }

    /// Open the object-info pane for a query file.
    pub(super) fn open_query_info(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        self.select_query_one(index);
        self.sync_query_tree_cursor(cx);
        self.set_info_open(true, cx);
        cx.notify();
    }

    /// Refresh the query file list from disk (also called from the row context menu).
    pub(super) fn refresh_selected_query(&mut self, cx: &mut Context<'_, Self>) {
        self.refresh_query_files_feedback(cx);
    }
}

/// Whether a saved query is part of a scope's list. A schema scope also shows database-level
/// queries (no schema), which belong to the database and therefore to every schema.
fn query_in_scope(file: &QueryFileInfo, schema: Option<&str>) -> bool {
    match schema {
        Some(scope) => file.schema.is_none() || file.schema.as_deref() == Some(scope),
        None => true,
    }
}

fn query_in_connection_scope(
    file: &QueryFileInfo,
    connection_id: &str,
    group_id: Option<u64>,
) -> bool {
    file.connection_id == connection_id
        || group_id.is_some_and(|group_id| file.group_id == Some(group_id))
}

#[cfg(test)]
mod query_scope_tests {
    use super::*;
    use std::path::PathBuf;

    fn file(schema: Option<&str>) -> QueryFileInfo {
        QueryFileInfo {
            path: PathBuf::new(),
            name: String::new(),
            connection_id: "conn".into(),
            group_id: None,
            workspace_id: None,
            database: "db".into(),
            schema: schema.map(str::to_string),
            size: 0,
            created: None,
            modified: None,
        }
    }

    #[test]
    fn database_scope_includes_every_schema_and_schema_scope_includes_database_level() {
        assert!(query_in_scope(&file(None), None));
        assert!(query_in_scope(&file(Some("sales")), None));
        assert!(query_in_scope(&file(None), Some("sales")));
        assert!(query_in_scope(&file(Some("sales")), Some("sales")));
        assert!(!query_in_scope(&file(Some("hr")), Some("sales")));
    }

    #[test]
    fn connection_scope_includes_its_files_and_group_without_leaking_ungrouped_files() {
        let mut own = file(None);
        own.connection_id = "own".into();
        let mut group = file(None);
        group.connection_id.clear();
        group.group_id = Some(9);
        let mut unrelated = file(None);
        unrelated.connection_id = "other".into();
        assert!(query_in_connection_scope(&own, "own", Some(9)));
        assert!(query_in_connection_scope(&group, "own", Some(9)));
        assert!(!query_in_connection_scope(&unrelated, "own", Some(9)));
        assert!(!query_in_connection_scope(&unrelated, "own", None));
    }
}

/// Split a group-query script with the target connection's own scanner. MySQL/MariaDB uses the
/// app's scanner (it understands `DELIMITER` and routine bodies); every other engine uses its
/// driver's splitter. This is deliberately per target: a group may mix engines.
fn group_query_statements(
    source: &str,
    connection: &Arc<dyn Connection>,
    dialect: rustgrid_core::DriverDialect,
) -> Vec<String> {
    if dialect == rustgrid_core::DriverDialect::Mysql {
        let prepared = sql_lex::prepare_for_server(source, true);
        sql_lex::split_script(&prepared, true)
            .into_iter()
            .map(|range| prepared[range].trim().to_string())
            .filter(|statement| sql_lex::has_code(statement, true))
            .collect()
    } else {
        connection.split_statements(&sql_lex::prepare_for_server(source, false))
    }
}

/// The width of the save dialog's connection and database pickers.
const SAVE_DIALOG_COMBO_WIDTH: f32 = 380.0;

/// Scan the config dir's `queries/` tree for `.sql` files, sorted by name. A query is filed under
/// `<connection>/<database>/` or, when it was saved with a schema selected,
/// `<connection>/<database>/<schema>/`; a group query lives under `_groups/<group_id>/`.
pub(super) fn scan_query_files(config: &ConfigStore) -> Vec<QueryFileInfo> {
    let root = config.queries_dir();
    let workspace_file = config.load_workspaces().ok();
    let mut files = Vec::new();
    let Ok(connections) = std::fs::read_dir(&root) else {
        return files;
    };
    for connection in connections.flatten() {
        if !is_dir(&connection) {
            continue;
        }
        let connection_id = connection.file_name().to_string_lossy().into_owned();
        // Group queries live under `_groups/<group_id>/<name>.sql`, not under a connection's
        // `<database>/[schema]/` folders.
        if connection_id == "_groups" {
            let Ok(groups) = std::fs::read_dir(connection.path()) else {
                continue;
            };
            for group in groups.flatten() {
                if !is_dir(&group) {
                    continue;
                }
                let Ok(group_id) = group.file_name().to_string_lossy().parse::<u64>() else {
                    continue;
                };
                scan_query_dir(&group.path(), "", "", None, Some(group_id), &mut files);
            }
            continue;
        }
        // `_workspaces` is a reserved query directory, not a connection id. Hand-added files
        // have no connection metadata but remain visible as workspace scripts.
        if connection_id == "_workspaces" {
            let Ok(workspaces) = std::fs::read_dir(connection.path()) else {
                continue;
            };
            for workspace in workspaces.flatten() {
                if is_dir(&workspace) {
                    let workspace_id = workspace.file_name().to_string_lossy().into_owned();
                    let metadata = workspace_file.as_ref().and_then(|file| {
                        file.workspaces.iter().find(|item| item.id == workspace_id)
                    });
                    scan_workspace_query_dir(&workspace.path(), metadata, &mut files);
                }
            }
            continue;
        }
        let Ok(databases) = std::fs::read_dir(connection.path()) else {
            continue;
        };
        for database in databases.flatten() {
            if !is_dir(&database) {
                continue;
            }
            let database_name = database.file_name().to_string_lossy().into_owned();
            // Database-level queries live directly in the database folder.
            scan_query_dir(
                &database.path(),
                &connection_id,
                &database_name,
                None,
                None,
                &mut files,
            );
            // Each subdirectory is a schema folder holding that schema's queries.
            let Ok(schema_dirs) = std::fs::read_dir(database.path()) else {
                continue;
            };
            for entry in schema_dirs.flatten() {
                if !is_dir(&entry) {
                    continue;
                }
                let schema = entry.file_name().to_string_lossy().into_owned();
                scan_query_dir(
                    &entry.path(),
                    &connection_id,
                    &database_name,
                    Some(&schema),
                    None,
                    &mut files,
                );
            }
        }
    }
    files.sort_by_key(|file| file.name.to_lowercase());
    files
}

/// Whether a directory entry is itself a directory.
fn is_dir(entry: &std::fs::DirEntry) -> bool {
    entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false)
}

/// Collect the `.sql` files directly inside one query folder (a database folder, a schema folder,
/// or a group's folder).
fn scan_query_dir(
    dir: &std::path::Path,
    connection_id: &str,
    database: &str,
    schema: Option<&str>,
    group_id: Option<u64>,
    files: &mut Vec<QueryFileInfo>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("sql") {
            continue;
        }
        let metadata = entry.metadata().ok();
        files.push(QueryFileInfo {
            name: path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default(),
            connection_id: connection_id.to_string(),
            group_id,
            workspace_id: None,
            database: database.to_string(),
            schema: schema.map(str::to_string),
            size: metadata.as_ref().map(|meta| meta.len()).unwrap_or(0),
            created: metadata.as_ref().and_then(|meta| meta.created().ok()),
            modified: metadata.and_then(|meta| meta.modified().ok()),
            path,
        });
    }
}

fn scan_workspace_query_dir(
    dir: &std::path::Path,
    workspace: Option<&rustgrid_config::Workspace>,
    files: &mut Vec<QueryFileInfo>,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("sql") {
            continue;
        }
        let metadata = entry.metadata().ok();
        let name = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let script = workspace
            .and_then(|workspace| workspace.scripts.iter().find(|script| script.name == name));
        files.push(QueryFileInfo {
            name,
            connection_id: script
                .and_then(|script| script.connection_id.clone())
                .unwrap_or_default(),
            group_id: None,
            workspace_id: dir.file_name().map(|id| id.to_string_lossy().into_owned()),
            database: script
                .and_then(|script| script.database.clone())
                .unwrap_or_default(),
            schema: script.and_then(|script| script.schema.clone()),
            size: metadata.as_ref().map(|meta| meta.len()).unwrap_or(0),
            created: metadata.as_ref().and_then(|meta| meta.created().ok()),
            modified: metadata.and_then(|meta| meta.modified().ok()),
            path,
        });
    }
}

/// The selection key of a saved-query row: its file path, unique across scopes.
pub(super) fn query_file_key(file: &QueryFileInfo) -> String {
    format!("q:{}", file.path.display())
}

impl AppView {
    /// The open tabs in tab-bar order (queries, table / view grids, designers). Query result
    /// grids belong to their query tab and are not separate tabs.
    fn tab_order(&self, cx: &App) -> Vec<TabTarget> {
        self.ordered_tabs(cx)
    }

    /// The open tabs (queries, table / view grids, designers) in the order they were opened, as
    /// the tab bar shows them. Query result grids belong to their query tab and are not tabs.
    pub(super) fn ordered_tabs(&self, cx: &App) -> Vec<TabTarget> {
        let mut present: Vec<(TabKey, TabTarget)> = self
            .queries
            .iter()
            .enumerate()
            .map(|(index, tab)| (TabKey::Query(tab.id), TabTarget::Query(index)))
            .collect();
        present.extend(self.grids.iter().enumerate().filter_map(|(index, grid)| {
            let state = &grid.read(cx).state;
            state
                .sql
                .is_none()
                .then_some((TabKey::Grid(state.id), TabTarget::Grid(index)))
        }));
        present.extend(
            self.designs.iter().enumerate().map(|(index, design)| {
                (TabKey::Design(design.read(cx).id), TabTarget::Design(index))
            }),
        );
        let mut sequence = self.tab_sequence.borrow_mut();
        sequence.retain(|key| present.iter().any(|(present, _)| present == key));
        for (key, _) in &present {
            if !sequence.contains(key) {
                sequence.push(*key);
            }
        }
        sequence
            .iter()
            .filter_map(|key| {
                present
                    .iter()
                    .find(|(present, _)| present == key)
                    .map(|(_, target)| *target)
            })
            .collect()
    }

    /// The tab shown now, or `None` for the Objects pane.
    pub(super) fn current_tab(&self, cx: &App) -> Option<TabTarget> {
        if let Some(index) = self.active_query {
            return Some(TabTarget::Query(index));
        }
        if let Some(index) = self.active_design {
            return Some(TabTarget::Design(index));
        }
        self.active_grid
            .filter(|&index| {
                self.grids
                    .get(index)
                    .is_some_and(|grid| grid.read(cx).state.sql.is_none())
            })
            .map(TabTarget::Grid)
    }

    pub(super) fn show_tab(&mut self, target: Option<TabTarget>, cx: &mut Context<'_, Self>) {
        match target {
            Some(TabTarget::Query(index)) => self.activate_query(index, cx),
            Some(TabTarget::Grid(index)) => {
                self.active_query = None;
                self.active_design = None;
                self.activate_grid(Some(index), cx);
            }
            Some(TabTarget::Design(index)) => {
                self.active_query = None;
                self.active_grid = None;
                self.activate_design(Some(index), cx);
            }
            None => {
                self.active_query = None;
                self.active_grid = None;
                self.active_design = None;
                // The Objects pane lists the items of the current section (tables, views,
                // queries, backups, ...), so the section is kept.
                cx.notify();
            }
        }
    }

    /// Ctrl+Tab / Ctrl+Shift+Tab: the next / previous tab, the Objects pane first, wrapping.
    pub(super) fn cycle_tab(&mut self, step: isize, cx: &mut Context<'_, Self>) {
        let mut order: Vec<Option<TabTarget>> = vec![None];
        order.extend(self.tab_order(cx).into_iter().map(Some));
        let current = self.current_tab(cx);
        let position = order.iter().position(|tab| *tab == current).unwrap_or(0) as isize;
        let next = (position + step).rem_euclid(order.len() as isize) as usize;
        self.show_tab(order[next], cx);
    }

    /// Ctrl+W / ⌘W: close the tab shown now. On macOS the Objects pane cannot be closed, so ⌘W
    /// closes the front window instead, matching the platform convention.
    pub(super) fn close_active_tab(&mut self, cx: &mut Context<'_, Self>) {
        #[cfg(target_os = "macos")]
        if let Some(active) = cx.active_window()
            && self
                .main_window_id
                .is_some_and(|id| id != active.window_id())
        {
            self.close_front_child_window(active, cx);
            return;
        }
        if let Some(target) = self.current_tab(cx) {
            self.close_tab(target, cx);
        } else {
            #[cfg(target_os = "macos")]
            self.request_quit_shortcut(cx);
        }
    }

    /// After tabs were closed without a destination (for example a database closed its tabs):
    /// when no content tab is shown any more, fall back to the Objects page instead of opening
    /// another tab.
    pub(super) fn settle_after_tab_closed(&mut self, cx: &mut Context<'_, Self>) {
        if self.current_tab(cx).is_some() {
            return;
        }
        self.show_tab(None, cx);
    }
}

/// The text a run scope executes: the selection when there is one (Run Selected), else the
/// statement at the caret for the statement scopes, otherwise the whole editor. `cursor` is the
/// active caret, so a reversed selection still resolves the statement under the caret.
fn run_source(
    text: &str,
    selection: (usize, usize),
    cursor: usize,
    scope: RunScope,
    mysql: bool,
    connection: Option<&Arc<dyn rustgrid_core::Connection>>,
    dialect: rustgrid_core::DriverDialect,
) -> String {
    let (start, end) = selection;
    let selection_used = start < end && !matches!(scope, RunScope::All | RunScope::StatementAt(_));
    if selection_used && let Some(selected) = text.get(start..end) {
        return selected.to_string();
    }
    match scope {
        RunScope::StatementAt(at) => {
            return statement_at_with(text, at, mysql, connection, dialect);
        }
        RunScope::SelectionOrStatement => {
            return statement_at_with(text, cursor, mysql, connection, dialect);
        }
        _ => {}
    }
    text.to_string()
}

/// The statement at `caret` using the pure scanners (see [`statement_at_with`]).
#[cfg(test)]
fn statement_at(
    text: &str,
    caret: usize,
    mysql: bool,
    dialect: rustgrid_core::DriverDialect,
) -> String {
    statement_at_with(text, caret, mysql, None, dialect)
}

/// The statement at `caret`: the one the caret is in, or the last one before it (the caret just
/// after its `;`). Multi-line statements are kept whole; MySQL honours `DELIMITER` and routine
/// bodies through [`sql_lex::split_script`], other engines use their live connection's own
/// splitter when there is one (SQL Server `GO` batches, Oracle PL/SQL blocks, quotes, comments).
fn statement_at_with(
    text: &str,
    caret: usize,
    mysql: bool,
    connection: Option<&Arc<dyn rustgrid_core::Connection>>,
    dialect: rustgrid_core::DriverDialect,
) -> String {
    let ranges = if !mysql && let Some(connection) = connection {
        connection_statement_ranges(text, connection, dialect)
    } else {
        sql::run_statement_ranges(text, mysql, dialect)
    };
    ranges
        .iter()
        .rev()
        .find(|range| range.start <= caret)
        .or_else(|| ranges.first())
        .map(|range| text[range.clone()].to_string())
        .unwrap_or_default()
}

/// Non-MySQL statement ranges from the connection's own splitter (the same one Run uses), mapped
/// back to byte ranges by finding each trimmed statement in order. Falls back to the pure scanner
/// when the driver rewrote text it returned.
fn connection_statement_ranges(
    text: &str,
    connection: &Arc<dyn rustgrid_core::Connection>,
    dialect: rustgrid_core::DriverDialect,
) -> Vec<std::ops::Range<usize>> {
    let locate = || -> Option<Vec<std::ops::Range<usize>>> {
        let mut ranges = Vec::new();
        let mut from = 0usize;
        for statement in connection.split_statements(text) {
            let statement = statement.trim();
            if statement.is_empty() {
                continue;
            }
            if let Some(offset) = text[from..].find(statement) {
                let start = from + offset;
                let end = start + statement.len();
                ranges.push(start..end);
                from = end;
            } else {
                // `GO n` repeats a batch whose text appears once in the source.
                let previous = ranges.last().cloned()?;
                ranges.push(previous);
            }
        }
        Some(ranges)
    };
    locate().unwrap_or_else(|| sql::run_statement_ranges(text, false, dialect))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext;
    use rustgrid_core::{ConnectionProfile, DriverId, DriverRegistry};
    use rustgrid_postgresql::PostgresDriver;
    use std::sync::Arc;

    #[test]
    fn scan_query_files_keeps_workspaces_out_of_connection_ids() {
        let root =
            std::env::temp_dir().join(format!("rustgrid-query-workspaces-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let config = ConfigStore::with_root(&root);
        let dir = config.workspace_queries_dir("team/green");
        std::fs::create_dir_all(&dir).expect("workspace query dir");
        std::fs::write(dir.join("hand-added.sql"), "select 1").expect("query file");
        let files = scan_query_files(&config);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].connection_id, "");
        assert!(files[0].workspace_id.is_some());
        let _ = std::fs::remove_dir_all(root);
    }

    fn postgres_node() -> ConnectionNode {
        let database = DatabaseNode {
            name: "mydb".into(),
            tables: Loadable::Idle,
            table_statuses: Loadable::Idle,
            routines: Loadable::Idle,
            sequences: Loadable::Idle,
            opened: true,
            expanded: false,
            categories: CategoryExpansion::default(),
            schema_categories: BTreeMap::new(),
            expanded_schemas: std::collections::BTreeSet::new(),
            opened_schemas: std::collections::BTreeSet::new(),
            schemas: Some(Loadable::Loaded(vec!["app".into(), "public".into()])),
            object_cursor: None,
            object_pattern: None,
            namespaces: Loadable::Idle,
        };
        ConnectionNode {
            profile: ConnectionProfile {
                id: "pg".into(),
                name: "pg".into(),
                driver: DriverId::new("postgresql"),
                host: "localhost".into(),
                port: 5432,
                username: "postgres".into(),
                database: Some("mydb".into()),
                options: Default::default(),
                settings: Default::default(),
            },
            password: None,
            password_saved: false,
            status: ConnectionStatus::Disconnected,
            databases: Loadable::Loaded(vec![database]),
            expanded: true,
        }
    }

    #[test]
    fn run_source_uses_the_statement_at_the_caret_across_lines() {
        let mysql = "SELECT\n  a,\n  b\nFROM t\nWHERE x = 1;\n\nUPDATE t\nSET a = 2\nWHERE x = 1;";
        let first = mysql.find("FROM t").unwrap();
        assert_eq!(
            statement_at(mysql, first, true, DriverDialect::Mysql),
            "SELECT\n  a,\n  b\nFROM t\nWHERE x = 1"
        );
        let second = mysql.find("SET a").unwrap();
        assert_eq!(
            statement_at(mysql, second, true, DriverDialect::Mysql),
            "UPDATE t\nSET a = 2\nWHERE x = 1"
        );
        // Run Selected: the selection when there is one, else the statement at the caret.
        assert_eq!(
            run_source(
                mysql,
                (0, 6),
                first,
                RunScope::SelectionOrAll,
                true,
                None,
                DriverDialect::Mysql
            ),
            "SELECT"
        );
        assert_eq!(
            run_source(
                mysql,
                (0, 0),
                first,
                RunScope::SelectionOrAll,
                true,
                None,
                DriverDialect::Mysql
            ),
            mysql
        );
        assert_eq!(
            run_source(
                mysql,
                (0, 0),
                first,
                RunScope::SelectionOrStatement,
                true,
                None,
                DriverDialect::Mysql
            ),
            "SELECT\n  a,\n  b\nFROM t\nWHERE x = 1"
        );
    }

    #[test]
    fn run_source_statement_at_runs_the_clicked_statement_ignoring_selection() {
        let sql = "SELECT 1;\n\nSELECT 2;\n\nSELECT 3;";
        let third = sql.find("SELECT 3").unwrap();
        assert_eq!(
            run_source(
                sql,
                (0, 8),
                0,
                RunScope::StatementAt(third),
                false,
                None,
                DriverDialect::Postgres
            ),
            "SELECT 3"
        );
    }

    #[test]
    fn run_source_keeps_semicolons_in_strings_and_ignores_selection_for_a_gutter_run() {
        let sql = "SELECT a,\n       b\nFROM t\nWHERE x = ';';\nUPDATE t SET a = 2;";
        let caret = sql.find("FROM t").unwrap();
        assert_eq!(
            statement_at(sql, caret, false, DriverDialect::Postgres),
            "SELECT a,\n       b\nFROM t\nWHERE x = ';'"
        );
        // A gutter run follows the clicked statement, not an active selection.
        let selected_end = sql.find("SET a").unwrap();
        assert_eq!(
            run_source(
                sql,
                (0, selected_end),
                0,
                RunScope::StatementAt(0),
                false,
                None,
                DriverDialect::Postgres
            ),
            "SELECT a,\n       b\nFROM t\nWHERE x = ';'"
        );
        assert_eq!(
            run_source(
                sql,
                (0, 6),
                caret,
                RunScope::SelectionOrAll,
                false,
                None,
                DriverDialect::Postgres
            ),
            "SELECT"
        );

        // Right after a `;` still belongs to the statement that just ended; trailing comments
        // drop out and leave the last real statement.
        let two = "SELECT 1;\nSELECT 2;";
        let after_first = two.find(';').unwrap() + 1;
        assert_eq!(
            statement_at(two, after_first, false, DriverDialect::Postgres),
            "SELECT 1"
        );
        assert_eq!(
            statement_at(two, two.len(), false, DriverDialect::Postgres),
            "SELECT 2"
        );
        assert_eq!(
            statement_at(
                two,
                two.find("SELECT 2").unwrap(),
                false,
                DriverDialect::Postgres
            ),
            "SELECT 2"
        );
        let commented = "SELECT 1;\nSELECT 2;\n-- done";
        assert_eq!(
            statement_at(commented, commented.len(), false, DriverDialect::Postgres),
            "SELECT 2"
        );
        // A doubled quote stays inside the string, so its semicolon is not a boundary.
        let quoted = "SELECT 'it''s;ok' AS marker;\nSELECT 2;";
        assert_eq!(
            statement_at(
                quoted,
                quoted.find("marker").unwrap(),
                false,
                DriverDialect::Postgres
            ),
            "SELECT 'it''s;ok' AS marker"
        );
    }

    #[test]
    fn statement_at_keeps_an_oracle_plsql_block_whole() {
        let sql = "BEGIN NULL; END;\nSELECT 1 FROM dual;";
        let inside = sql.find("NULL").unwrap();
        assert_eq!(
            statement_at(sql, inside, false, DriverDialect::Oracle),
            "BEGIN NULL; END"
        );
        assert_eq!(
            statement_at(
                sql,
                sql.find("FROM dual").unwrap(),
                false,
                DriverDialect::Oracle
            ),
            "SELECT 1 FROM dual"
        );
    }

    #[test]
    fn current_statement_keeps_a_mysql_routine_body_whole() {
        let sql =
            "DELIMITER //\nCREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\nEND//\nDELIMITER ;\nSELECT 2;";
        let caret = sql.find("SELECT 1").unwrap();
        assert_eq!(
            statement_at(sql, caret, true, DriverDialect::Mysql),
            "CREATE PROCEDURE p()\nBEGIN\n  SELECT 1;\nEND"
        );
    }

    /// A new query on a schema-aware engine starts with no schema selected, not with the
    /// alphabetically first schema, so the run uses the engine's default (PostgreSQL `public`).
    /// Picking a schema node in the tree still scopes the new query to that schema.
    #[gpui_kit::test]
    fn a_new_query_leaves_an_unset_schema_empty(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "rustgrid-query-schema-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = Arc::new(ConfigStore::with_root(&path));
        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(PostgresDriver::new()));
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| AppView::new(Arc::new(registry), config, Arc::new(Runtime::new()), cx))
        });
        app.update(cx, |app, cx| {
            app.connections.push(postgres_node());
            app.tree_pane.update(cx, |tree, _| {
                tree.selected = Some("db-0-0".into());
            });

            app.open_new_query(cx);
            app.sync_query_combos(cx);
            assert_eq!(app.queries.len(), 1);
            assert_eq!(app.queries[0].connection_index, Some(0));
            assert_eq!(app.queries[0].database.as_deref(), Some("mydb"));
            assert!(
                app.queries[0].schema.is_none(),
                "a new query must not preselect the first schema"
            );
            let shown = app
                .query_schema_combo
                .as_ref()
                .and_then(|combo| combo.read(cx).active_value(cx));
            assert_eq!(shown, None, "the schema combo shows its placeholder");

            // Picking a schema node in the tree shows the Objects pane, leaving the query page.
            app.active_query = None;
            app.tree_pane.update(cx, |tree, _| {
                tree.selected = Some("schema-0-0-app".into());
            });
            app.open_new_query(cx);
            app.sync_query_combos(cx);
            assert_eq!(app.queries.len(), 2);
            assert_eq!(app.queries[1].schema.as_deref(), Some("app"));
        });
        let _ = std::fs::remove_dir_all(path);
    }

    /// A new query inherits the active query page's connection, database and schema, even when
    /// the connection tree still points somewhere else; with no active query page the tree
    /// selection keeps deciding as before.
    #[gpui_kit::test]
    fn a_new_query_inherits_the_active_query_tabs_target(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "rustgrid-query-inherit-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = Arc::new(ConfigStore::with_root(&path));
        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(PostgresDriver::new()));
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| AppView::new(Arc::new(registry), config, Arc::new(Runtime::new()), cx))
        });
        app.update(cx, |app, cx| {
            app.connections.push(postgres_node());
            let mut other = postgres_node();
            other.profile.id = "pg2".into();
            other.profile.name = "pg2".into();
            app.connections.push(other);
            app.tree_pane.update(cx, |tree, _| {
                tree.selected = Some("schema-0-0-app".into());
            });

            app.open_query_with(Some(1), Some("otherdb".into()), Some("sales".into()), cx);
            assert_eq!(app.active_query, Some(0));

            app.open_new_query(cx);
            assert_eq!(app.queries.len(), 2);
            assert_eq!(app.queries[1].connection_index, Some(1));
            assert_eq!(app.queries[1].database.as_deref(), Some("otherdb"));
            assert_eq!(app.queries[1].schema.as_deref(), Some("sales"));

            app.active_query = None;
            app.open_new_query(cx);
            assert_eq!(app.queries.len(), 3);
            assert_eq!(app.queries[2].connection_index, Some(0));
            assert_eq!(app.queries[2].database.as_deref(), Some("mydb"));
            assert_eq!(app.queries[2].schema.as_deref(), Some("app"));
        });
        let _ = std::fs::remove_dir_all(path);
    }

    /// The connection context menu's "New Query" only inherits the active query page's database
    /// and schema when it targets the same connection; another connection uses its own defaults.
    #[gpui_kit::test]
    fn a_connection_new_query_inherits_only_a_matching_active_page(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "rustgrid-query-conn-inherit-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = Arc::new(ConfigStore::with_root(&path));
        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(PostgresDriver::new()));
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| AppView::new(Arc::new(registry), config, Arc::new(Runtime::new()), cx))
        });
        app.update(cx, |app, cx| {
            app.connections.push(postgres_node());
            let mut other = postgres_node();
            other.profile.id = "pg2".into();
            other.profile.name = "pg2".into();
            app.connections.push(other);
            app.tree_pane.update(cx, |tree, _| {
                tree.selected = Some("schema-0-0-app".into());
            });

            app.open_query_with(Some(1), Some("otherdb".into()), Some("sales".into()), cx);

            app.open_new_query_for_connection(1, cx);
            assert_eq!(app.queries.len(), 2);
            assert_eq!(app.queries[1].connection_index, Some(1));
            assert_eq!(app.queries[1].database.as_deref(), Some("otherdb"));
            assert_eq!(app.queries[1].schema.as_deref(), Some("sales"));

            app.open_new_query_for_connection(0, cx);
            assert_eq!(app.queries.len(), 3);
            assert_eq!(app.queries[2].connection_index, Some(0));
            assert_eq!(app.queries[2].database.as_deref(), Some("mydb"));
            assert_eq!(app.queries[2].schema.as_deref(), Some("app"));
        });
        let _ = std::fs::remove_dir_all(path);
    }

    /// Locating a view expands the category that is drawn: the schema's own one, or the database's
    /// when the tree has no schema level.
    #[gpui_kit::test]
    fn locating_a_view_expands_the_category_the_tree_draws(cx: &mut gpui::TestAppContext) {
        for grouped in [true, false] {
            let path = std::env::temp_dir().join(format!(
                "rustgrid-query-locate-{grouped}-{}-{}",
                std::process::id(),
                crate::form::now_nanos()
            ));
            let config = Arc::new(ConfigStore::with_root(&path));
            let mut registry = DriverRegistry::new();
            registry.register(Arc::new(PostgresDriver::new()));
            let app = cx.update(|cx| {
                gpui_kit::init(cx);
                cx.new(|cx| AppView::new(Arc::new(registry), config, Arc::new(Runtime::new()), cx))
            });
            app.update(cx, |app, cx| {
                app.connections.push(postgres_node());
                app.tree_group_schemas = grouped;
                app.open_query_with(Some(0), Some("mydb".into()), None, cx);
                let mut view = ViewTabState::new("app.clients".into());
                view.original_name = Some("app.clients".into());
                app.queries[0].view = Some(view);
                app.locate_active_tab(cx);

                let Loadable::Loaded(databases) = &app.connections[0].databases else {
                    panic!("the database list is loaded");
                };
                let in_schema = databases[0]
                    .schema_categories
                    .get("app")
                    .is_some_and(|expansion| expansion.views);
                assert_eq!(
                    (in_schema, databases[0].categories.views),
                    (grouped, !grouped)
                );
            });
            let _ = std::fs::remove_dir_all(path);
        }
    }

    /// Clicking a gutter run button on an unconnected query must be a no-op: the toolbar's Run
    /// button is disabled, and opening a result panel with only "未连接" would look like a blank
    /// page.
    #[gpui_kit::test]
    fn an_unconnected_gutter_run_does_nothing(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "rustgrid-query-unconnected-gutter-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = Arc::new(ConfigStore::with_root(&path));
        let registry = DriverRegistry::new();
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| AppView::new(Arc::new(registry), config, Arc::new(Runtime::new()), cx))
        });
        app.update(cx, |app, cx| {
            app.open_query_with(None, None, None, cx);
            app.queries[0].sql = "SELECT now()".into();
            app.active_query = None;
            app.run_query_from_gutter(0, 0, cx);
            assert_eq!(app.active_query, None, "the gutter run must be ignored");
            assert!(app.queries[0].result_error.is_none());
            assert!(app.queries[0].results.is_empty());
        });
        let _ = std::fs::remove_dir_all(path);
    }

    /// The editor reports a keystroke from inside its own update: reacting to it must not update
    /// the editor again, which aborts the application.
    #[gpui_kit::test]
    fn typing_and_inserting_a_snippet_work_without_a_connection(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "rustgrid-query-unconnected-typing-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = Arc::new(ConfigStore::with_root(&path));
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| {
                AppView::new(
                    Arc::new(DriverRegistry::new()),
                    config,
                    Arc::new(Runtime::new()),
                    cx,
                )
            })
        });
        app.update(cx, |app, cx| {
            app.open_query_with(None, None, None, cx);
        });
        let (handle, app) = open_test_window(cx, gpui::size(px(1200.0), px(800.0)), app);
        let mut cx = gpui::VisualTestContext::from_window(handle, cx);
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let editor = app.update(cx, |app, cx| app.ensure_query_editor(0, cx).unwrap());
            assert!(editor.update(cx, |editor, cx| editor.focus(window, cx)));
        });
        cx.simulate_input("x");
        cx.run_until_parked();
        app.update(&mut cx, |app, _| assert_eq!(app.queries[0].sql, "x"));

        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let snippet = sql_snippets::snippets(app.snippet_language(0))[0];
                app.insert_snippet(0, snippet, window, cx);
            });
        });
        cx.run_until_parked();
        app.update(&mut cx, |app, _| {
            assert_eq!(
                app.queries[0].sql,
                "xSELECT *\nFROM table_name\nFETCH FIRST 10 ROWS ONLY;"
            );
        });
        let _ = std::fs::remove_dir_all(path);
    }

    /// Closing the shown tab returns to the Objects page (the main page behind the content tabs),
    /// leaving any other open tabs untouched, instead of activating a neighbouring tab.
    #[gpui_kit::test]
    fn closing_the_active_tab_returns_to_the_objects_page(cx: &mut gpui::TestAppContext) {
        let path = std::env::temp_dir().join(format!(
            "rustgrid-query-close-tab-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = Arc::new(ConfigStore::with_root(&path));
        let registry = DriverRegistry::new();
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| AppView::new(Arc::new(registry), config, Arc::new(Runtime::new()), cx))
        });
        app.update(cx, |app, cx| {
            app.open_query_with(None, None, None, cx);
            app.open_query_with(None, None, None, cx);
            assert_eq!(app.active_query, Some(1));

            // Closing the active query tab shows the Objects page; the other query stays open.
            app.close_active_tab(cx);
            assert_eq!(app.queries.len(), 1);
            assert_eq!(app.active_query, None);
            assert_eq!(app.active_grid, None);
            assert_eq!(app.active_design, None);
            assert!(app.current_tab(cx).is_none(), "the Objects page is active");

            // Closing a background tab leaves the active tab in place.
            app.activate_query(0, cx);
            app.open_query_with(None, None, None, cx);
            app.close_query_now(0, cx);
            assert_eq!(app.queries.len(), 1);
            assert_eq!(app.active_query, Some(0));
            assert!(matches!(app.current_tab(cx), Some(TabTarget::Query(0))));
        });
        let _ = std::fs::remove_dir_all(path);
    }
}
