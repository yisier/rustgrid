use super::*;

/// Which operation the database dialog's OK button triggers. Resolved from `db_dialog` before the
/// branch runs, because the `match` scrutinee's borrow would otherwise outlive the `&mut self` call.
enum DbOp {
    Create,
    Alter,
}

impl AppView {
    pub(super) fn close_database(
        &mut self,
        connection_index: usize,
        database_index: usize,
        cx: &mut Context<'_, Self>,
    ) {
        // Closing a database also closes the tabs it opened: its table/key pages and its
        // table/routine/view designers. Query tabs (and their result grids) are the user's
        // documents and stay open.
        let connection = self.connection_arc(connection_index);
        let database_name = self.database_name(connection_index, database_index);
        if let (Some(connection), Some(database)) = (connection, database_name) {
            self.close_database_grids(&connection, &database, cx);
            self.close_database_designs(&connection, &database, cx);
            self.settle_after_tab_closed(cx);
        }
        if let Some(node) = self.connections.get_mut(connection_index)
            && let Loadable::Loaded(databases) = &mut node.databases
            && let Some(database) = databases.get_mut(database_index)
        {
            database.opened = false;
            database.expanded = false;
            database.tables = Loadable::Idle;
            database.routines = Loadable::Idle;
            database.categories = CategoryExpansion::default();
            database.schemas = None;
        }
        self.completion_generation = self.completion_generation.wrapping_add(1);
        self.refresh_completion_catalog();
        if let Some(pane) = self.object_pane.as_ref() {
            let matches = {
                let pane = pane.read(cx);
                pane.connection_index == connection_index && pane.database_index == database_index
            };
            if matches {
                self.object_pane = None;
            }
        }
        cx.notify();
    }

    pub(super) fn open_new_database(
        &mut self,
        connection_index: usize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let weak = cx.weak_entity();
        let input = make_db_name_input(self.theme, &weak, cx);
        let focus = input.read(cx).focus_handle();
        self.db_name_input = Some(input);
        let spec = self.database_editor_spec(connection_index);
        self.db_collection_input = if spec.first_collection {
            Some(make_db_collection_input(self.theme, &weak, cx))
        } else {
            None
        };
        let recovery_model = if spec.recovery_model {
            "SIMPLE".to_string()
        } else {
            String::new()
        };
        let compatibility_level = self
            .database_compatibility_levels(connection_index)
            .first()
            .map(|level| level.to_string())
            .unwrap_or_default();
        self.db_dialog = Some(DbDialog::Edit(Box::new(DatabaseForm {
            connection_index,
            database_index: None,
            name: String::new(),
            original_charset: String::new(),
            original_collation: String::new(),
            original_owner: String::new(),
            original_recovery_model: String::new(),
            original_compatibility_level: String::new(),
            charset: String::new(),
            collation: String::new(),
            owner: String::new(),
            recovery_model,
            compatibility_level,
            first_collection: String::new(),
            charsets: Vec::new(),
            collations: Vec::new(),
            owners: Vec::new(),
            spec,
            tab: DbTab::General,
            loading: true,
            error: None,
        })));
        self.ensure_db_combos(cx);
        window.focus(&focus, cx);
        self.load_db_form(connection_index, None, cx);
        cx.notify();
    }

    pub(super) fn open_edit_database(
        &mut self,
        connection_index: usize,
        database_index: usize,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(name) = self.database_name(connection_index, database_index) else {
            return;
        };
        let spec = self.database_editor_spec(connection_index);
        self.db_collection_input = None;
        self.db_dialog = Some(DbDialog::Edit(Box::new(DatabaseForm {
            connection_index,
            database_index: Some(database_index),
            name: name.clone(),
            original_charset: String::new(),
            original_collation: String::new(),
            original_owner: String::new(),
            original_recovery_model: String::new(),
            original_compatibility_level: String::new(),
            charset: String::new(),
            collation: String::new(),
            owner: String::new(),
            recovery_model: String::new(),
            compatibility_level: String::new(),
            first_collection: String::new(),
            charsets: Vec::new(),
            collations: Vec::new(),
            owners: Vec::new(),
            spec,
            tab: DbTab::General,
            loading: true,
            error: None,
        })));
        self.ensure_db_combos(cx);
        self.load_db_form(connection_index, Some(name), cx);
        cx.notify();
    }

    /// Load the option catalogues (and, when `options_for` is set, the current options of that
    /// existing database) into the already-open database dialog. Shared by the new- and
    /// edit-database paths.
    fn load_db_form(
        &mut self,
        connection_index: usize,
        options_for: Option<String>,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(connection) = self.connection_arc(connection_index) else {
            if let Some(DbDialog::Edit(form)) = self.db_dialog.as_mut() {
                form.loading = false;
            }
            cx.notify();
            return;
        };
        let spec = self.database_editor_spec(connection_index);
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let options = match options_for {
                Some(name) => {
                    let connection = connection.clone();
                    match runtime
                        .spawn(async move { connection.database_options(&name).await })
                        .await
                    {
                        Ok(inner) => inner.map(Some),
                        Err(error) => Err(Error::other(error)),
                    }
                }
                None => Ok(None),
            };
            // Only fetch the catalogues the engine's dialog actually shows.
            let charsets = if spec.charset {
                match runtime
                    .spawn({
                        let connection = connection.clone();
                        async move { connection.character_sets().await }
                    })
                    .await
                {
                    Ok(inner) => inner,
                    Err(error) => Err(Error::other(error)),
                }
            } else {
                Ok(Vec::new())
            };
            let collations = if spec.collation {
                match runtime
                    .spawn({
                        let connection = connection.clone();
                        async move { connection.collations().await }
                    })
                    .await
                {
                    Ok(inner) => inner,
                    Err(error) => Err(Error::other(error)),
                }
            } else {
                Ok(Vec::new())
            };
            let owners = if spec.owner {
                match runtime
                    .spawn(async move { connection.database_owners().await })
                    .await
                {
                    Ok(inner) => inner,
                    Err(error) => Err(Error::other(error)),
                }
            } else {
                Ok(Vec::new())
            };

            let _ = this.update(cx, |view, cx| {
                if let Some(DbDialog::Edit(form)) = view.db_dialog.as_mut() {
                    form.loading = false;
                    match options {
                        Ok(Some(options)) => {
                            form.charset = options.charset.clone();
                            form.collation = options.collation.clone();
                            form.owner = options.owner.clone();
                            form.recovery_model = options.recovery_model.clone();
                            form.compatibility_level = options.compatibility_level.clone();
                            form.original_charset = options.charset;
                            form.original_collation = options.collation;
                            form.original_owner = options.owner;
                            form.original_recovery_model = options.recovery_model;
                            form.original_compatibility_level = options.compatibility_level;
                            // Creating a new database: default the owner to the current login.
                            if form.database_index.is_none() && form.owner.is_empty() {
                                form.owner = form.owners.first().cloned().unwrap_or_default();
                            }
                        }
                        Ok(None) => {}
                        Err(error) => form.error = Some(error.to_string()),
                    }
                    match charsets {
                        Ok(values) => form.charsets = values,
                        Err(error) => form.error = Some(error.to_string()),
                    }
                    match collations {
                        Ok(values) => form.collations = values,
                        Err(error) => form.error = Some(error.to_string()),
                    }
                    match owners {
                        Ok(values) => {
                            form.owners = values;
                            if form.database_index.is_none() && form.owner.is_empty() {
                                form.owner = form.owners.first().cloned().unwrap_or_default();
                            }
                        }
                        Err(error) => form.error = Some(error.to_string()),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn open_delete_database(
        &mut self,
        connection_index: usize,
        database_index: usize,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(name) = self.database_name(connection_index, database_index) else {
            return;
        };
        // Dropping a database is a destructive action like dropping a table or a schema, so it
        // goes through the shared confirmation instead of the (much wider) database edit form.
        self.delete_confirm = Some(DeleteConfirm::Database {
            connection_index,
            name,
            deleting: false,
        });
        cx.notify();
    }

    /// Dispatch the dialog's OK button to whichever database operation is in flight.
    ///
    /// The dialog deliberately stays in `db_dialog` for the whole round-trip: `db_dialog_body`
    /// renders an empty div whenever it is `None`, so taking it out here would blank the entire
    /// form (name field, charset/collation combos) from the moment OK is pressed until the
    /// request returns. Each branch carries its busy state in `loading` / `submitting` instead.
    pub(super) fn db_submit(&mut self, cx: &mut Context<'_, Self>) {
        // Resolve the operation first: the scrutinee borrow of `db_dialog` lives for the whole
        // `match`, so it must end before the `&mut self` branch runs.
        let op = match self.db_dialog.as_ref() {
            Some(DbDialog::Edit(form)) if form.database_index.is_none() => DbOp::Create,
            Some(DbDialog::Edit(_)) => DbOp::Alter,
            None => return,
        };
        match op {
            DbOp::Create => self.db_create(cx),
            DbOp::Alter => self.db_alter(cx),
        }
    }

    /// Create the database named in the dialog (`database_index == None`).
    fn db_create(&mut self, cx: &mut Context<'_, Self>) {
        // Read what the request needs first, so the borrow of `db_dialog` ends before
        // `connection_arc` borrows `self` again.
        let (name, connection_index, mut options, loading, needs_collection) = {
            let Some(DbDialog::Edit(form)) = self.db_dialog.as_ref() else {
                return;
            };
            (
                form.name.trim().to_string(),
                form.connection_index,
                form.options(),
                form.loading,
                form.spec.first_collection,
            )
        };
        if loading {
            return;
        }
        if !is_valid_identifier(&name) {
            let Some(DbDialog::Edit(form)) = self.db_dialog.as_mut() else {
                return;
            };
            form.name = name;
            form.error = Some(t!("database.invalid_name").to_string());
            cx.notify();
            return;
        }
        if needs_collection && options.first_collection.trim().is_empty() {
            let Some(DbDialog::Edit(form)) = self.db_dialog.as_mut() else {
                return;
            };
            form.error = Some(t!("database.first_collection_required").to_string());
            cx.notify();
            return;
        }
        options.first_collection = options.first_collection.trim().to_string();
        let Some(connection) = self.connection_arc(connection_index) else {
            return;
        };
        {
            let Some(DbDialog::Edit(form)) = self.db_dialog.as_mut() else {
                return;
            };
            form.loading = true;
            form.error = None;
        }
        let runtime = self.runtime.clone();
        let created_name = name.clone();
        cx.spawn(async move |this, cx| {
            let result = match runtime
                .spawn(async move { connection.create_database(&name, &options).await })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };

            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(()) => {
                        view.db_name_input = None;
                        view.db_collection_input = None;
                        view.db_dialog = None;
                        let added =
                            view.connections
                                .get_mut(connection_index)
                                .is_some_and(|node| {
                                    let visible = &mut node.profile.settings.visible_databases;
                                    if !visible.is_empty()
                                        && !visible.iter().any(|db| db == &created_name)
                                    {
                                        visible.push(created_name);
                                        true
                                    } else {
                                        false
                                    }
                                });
                        if added {
                            view.persist_profiles(cx);
                        }
                        view.load_databases(connection_index, cx);
                    }
                    Err(error) => {
                        // The dialog may have been cancelled while the request was in flight.
                        if let Some(DbDialog::Edit(form)) = view.db_dialog.as_mut() {
                            form.loading = false;
                            form.error = Some(error.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Apply the edited options to an existing database.
    fn db_alter(&mut self, cx: &mut Context<'_, Self>) {
        let (name, connection_index, modified, original, loading) = {
            let Some(DbDialog::Edit(form)) = self.db_dialog.as_ref() else {
                return;
            };
            (
                form.name.clone(),
                form.connection_index,
                form.options(),
                form.original_options(),
                form.loading,
            )
        };
        if loading {
            return;
        }
        if modified == original {
            cx.notify();
            return;
        }
        let Some(connection) = self.connection_arc(connection_index) else {
            return;
        };
        {
            let Some(DbDialog::Edit(form)) = self.db_dialog.as_mut() else {
                return;
            };
            form.loading = true;
            form.error = None;
        }
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = match runtime
                .spawn(async move {
                    connection
                        .alter_database_options(&name, &original, &modified)
                        .await
                })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };

            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(()) => view.db_dialog = None,
                    Err(error) => {
                        if let Some(DbDialog::Edit(form)) = view.db_dialog.as_mut() {
                            form.loading = false;
                            form.error = Some(error.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Drop a database after the shared confirmation, then clean up whatever showed it: its tabs,
    /// the object/info panes scoped to it, its tree row, and finally the connection's database list.
    pub(super) fn delete_database(
        &mut self,
        connection_index: usize,
        name: String,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(connection) = self.connection_arc(connection_index) else {
            if matches!(
                self.delete_confirm,
                Some(DeleteConfirm::Database { deleting: true, .. })
            ) {
                self.delete_confirm = None;
                cx.notify();
            }
            return;
        };
        let runtime = self.runtime.clone();
        let close_connection = connection.clone();
        let close_database = name.clone();
        cx.spawn(async move |this, cx| {
            let result = match runtime
                .spawn(async move { connection.drop_database(&name).await })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };

            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(()) => {
                        // Close the busy confirmation dialog before refreshing the tree.
                        view.delete_confirm = None;
                        if let Some(database_index) =
                            view.database_index_by_name(connection_index, &close_database)
                        {
                            view.reconcile_after_database_dropped(
                                connection_index,
                                database_index,
                                &close_connection,
                                &close_database,
                                cx,
                            );
                        }
                        let removed =
                            view.connections
                                .get_mut(connection_index)
                                .is_some_and(|node| {
                                    let visible = &mut node.profile.settings.visible_databases;
                                    let before = visible.len();
                                    visible.retain(|db| db != &close_database);
                                    visible.len() != before
                                });
                        if removed {
                            view.persist_profiles(cx);
                        }
                        let remark_removed = view
                            .connections
                            .get(connection_index)
                            .map(|node| node.profile.id.clone())
                            .is_some_and(|connection_id| {
                                let removed = view
                                    .database_remarks
                                    .get_mut(&connection_id)
                                    .and_then(|remarks| remarks.remove(&close_database))
                                    .is_some();
                                if removed
                                    && view
                                        .database_remarks
                                        .get(&connection_id)
                                        .is_some_and(BTreeMap::is_empty)
                                {
                                    view.database_remarks.remove(&connection_id);
                                }
                                removed
                            });
                        if remark_removed {
                            view.persist_settings();
                        }
                        view.load_databases(connection_index, cx);
                    }
                    // Dismiss the busy confirmation and report a failed drop through the shared
                    // error dialog like every other destructive action.
                    Err(error) => {
                        view.delete_confirm = None;
                        view.error_dialog = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// After a database was dropped, its tree row falls back to its parent (the connection), and
    /// the object pane, info pane and tabs scoped to it are closed before the list reloads. The
    /// list's indices shift once the database is gone, so leaving them pointing at the old index
    /// would silently retarget another database.
    fn reconcile_after_database_dropped(
        &mut self,
        connection_index: usize,
        database_index: usize,
        connection: &Arc<dyn Connection>,
        database: &str,
        cx: &mut Context<'_, Self>,
    ) {
        self.tree_selection_fell_back_from(&format!("db-{connection_index}-{database_index}"), cx);
        let showing = self.object_pane.as_ref().is_some_and(|pane| {
            let pane = pane.read(cx);
            pane.connection_index == connection_index && pane.database_index == database_index
        });
        if showing {
            self.object_pane = None;
            self.objects_selection.clear();
        }
        let info_in_database = self
            .info_table_selected
            .as_ref()
            .is_some_and(|(ci, di, _)| *ci == connection_index && *di == database_index)
            || self
                .info_routine_selected
                .as_ref()
                .is_some_and(|(ci, di, _, _)| *ci == connection_index && *di == database_index);
        if info_in_database {
            self.clear_info_selection();
        }
        self.close_database_grids(connection, database, cx);
        self.close_database_designs(connection, database, cx);
        self.settle_after_tab_closed(cx);
    }

    /// Create (once) the two editable drop-downs of the edit-database dialog. Their options and
    /// value are pushed in by [`AppView::sync_db_combos`]; selection flows back through the
    /// callbacks.
    pub(super) fn ensure_db_combos(&mut self, cx: &mut Context<'_, Self>) {
        let theme = self.theme;
        if self.db_charset_combo.is_none() {
            let weak = cx.weak_entity();
            let combo = cx.new(|cx| {
                ComboBox::new(theme, Vec::new(), String::new(), 300.0, cx)
                    .field_width(300.0)
                    .on_select(Rc::new(move |value, _window, cx| {
                        let _ = weak.update(cx, |app, cx| app.db_charset_selected(value, cx));
                    }))
            });
            self.db_charset_combo = Some(combo);
        }
        if self.db_collation_combo.is_none() {
            let weak = cx.weak_entity();
            let combo = cx.new(|cx| {
                ComboBox::new(theme, Vec::new(), String::new(), 300.0, cx)
                    .field_width(300.0)
                    .on_select(Rc::new(move |value, _window, cx| {
                        let _ = weak.update(cx, |app, cx| app.db_collation_selected(value, cx));
                    }))
            });
            self.db_collation_combo = Some(combo);
        }
        let spec = self
            .db_dialog
            .as_ref()
            .map(|DbDialog::Edit(form)| form.spec.clone())
            .unwrap_or_default();
        if spec.owner && self.db_owner_combo.is_none() {
            let weak = cx.weak_entity();
            let combo = cx.new(|cx| {
                ComboBox::new(theme, Vec::new(), String::new(), 300.0, cx)
                    .field_width(300.0)
                    .on_select(Rc::new(move |value, _window, cx| {
                        let _ = weak.update(cx, |app, cx| app.db_owner_selected(value, cx));
                    }))
            });
            self.db_owner_combo = Some(combo);
        }
        if spec.recovery_model && self.db_recovery_combo.is_none() {
            let weak = cx.weak_entity();
            let combo = cx.new(|cx| {
                ComboBox::new(theme, Vec::new(), String::new(), 300.0, cx)
                    .field_width(300.0)
                    .on_select(Rc::new(move |value, _window, cx| {
                        let _ = weak.update(cx, |app, cx| app.db_recovery_selected(value, cx));
                    }))
            });
            self.db_recovery_combo = Some(combo);
        }
        if spec.compatibility_level && self.db_compat_combo.is_none() {
            let weak = cx.weak_entity();
            let combo = cx.new(|cx| {
                ComboBox::new(theme, Vec::new(), String::new(), 300.0, cx)
                    .field_width(300.0)
                    .on_select(Rc::new(move |value, _window, cx| {
                        let _ = weak.update(cx, |app, cx| app.db_compat_selected(value, cx));
                    }))
            });
            self.db_compat_combo = Some(combo);
        }
    }

    /// Push the dialog's charsets/collations into the two combo entities. Called every frame (the
    /// setters are idempotent) so the list always reflects the loaded schema.
    pub(super) fn sync_db_combos(&mut self, cx: &mut Context<'_, Self>) {
        let Some(DbDialog::Edit(form)) = self.db_dialog.as_ref() else {
            return;
        };
        if form.loading {
            return;
        }
        let charset = form.charset.clone();
        let collation = form.collation.clone();
        let charset_options: Vec<ComboOption> = form
            .charsets
            .iter()
            .cloned()
            .map(ComboOption::plain)
            .collect();
        let prefix = format!("{charset}_");
        let collation_options: Vec<ComboOption> = if charset.is_empty() {
            form.collations
                .iter()
                .cloned()
                .map(ComboOption::plain)
                .collect()
        } else {
            form.collations
                .iter()
                .filter(|candidate| candidate.starts_with(&prefix))
                .cloned()
                .map(ComboOption::plain)
                .collect()
        };
        if let Some(combo) = self.db_charset_combo.clone() {
            combo.update(cx, |combo, cx| {
                combo.set_options(charset_options, cx);
                combo.set_selected(charset, cx);
            });
        }
        if let Some(combo) = self.db_collation_combo.clone() {
            combo.update(cx, |combo, cx| {
                combo.set_options(collation_options, cx);
                combo.set_selected(collation, cx);
            });
        }
    }

    /// Push the SQL Server owner/recovery/compatibility values into their combos.
    pub(super) fn sync_db_option_combos(&mut self, cx: &mut Context<'_, Self>) {
        let Some(DbDialog::Edit(form)) = self.db_dialog.as_ref() else {
            return;
        };
        if form.loading {
            return;
        }
        if form.spec.owner
            && let Some(combo) = self.db_owner_combo.clone()
        {
            let options: Vec<ComboOption> = form
                .owners
                .iter()
                .cloned()
                .map(ComboOption::plain)
                .collect();
            let selected = form.owner.clone();
            combo.update(cx, |combo, cx| {
                combo.set_options(options, cx);
                combo.set_selected(selected, cx);
            });
        }
        if form.spec.recovery_model
            && let Some(combo) = self.db_recovery_combo.clone()
        {
            let options: Vec<ComboOption> = self
                .database_recovery_models(form.connection_index)
                .into_iter()
                .map(|value| ComboOption::plain(value.to_string()))
                .collect();
            let selected = form.recovery_model.clone();
            combo.update(cx, |combo, cx| {
                combo.set_options(options, cx);
                combo.set_selected(selected, cx);
            });
        }
        if form.spec.compatibility_level
            && let Some(combo) = self.db_compat_combo.clone()
        {
            let options: Vec<ComboOption> = self
                .database_compatibility_levels(form.connection_index)
                .into_iter()
                .map(|value| ComboOption::plain(value.to_string()))
                .collect();
            let selected = form.compatibility_level.clone();
            combo.update(cx, |combo, cx| {
                combo.set_options(options, cx);
                combo.set_selected(selected, cx);
            });
        }
    }

    pub(super) fn db_charset_selected(&mut self, value: &str, cx: &mut Context<'_, Self>) {
        if let Some(DbDialog::Edit(form)) = self.db_dialog.as_mut() {
            form.charset = value.to_string();
            let prefix = format!("{value}_");
            if let Some(first) = form
                .collations
                .iter()
                .find(|candidate| candidate.starts_with(&prefix))
                .cloned()
            {
                form.collation = first;
            } else {
                form.collation.clear();
            }
        }
        self.db_sql_anchor = 0;
        self.db_sql_cursor = 0;
        cx.notify();
    }

    pub(super) fn db_collation_selected(&mut self, value: &str, cx: &mut Context<'_, Self>) {
        if let Some(DbDialog::Edit(form)) = self.db_dialog.as_mut() {
            form.collation = value.to_string();
        }
        self.db_sql_anchor = 0;
        self.db_sql_cursor = 0;
        cx.notify();
    }

    pub(super) fn db_owner_selected(&mut self, value: &str, cx: &mut Context<'_, Self>) {
        if let Some(DbDialog::Edit(form)) = self.db_dialog.as_mut() {
            form.owner = value.to_string();
        }
        self.db_sql_anchor = 0;
        self.db_sql_cursor = 0;
        cx.notify();
    }

    pub(super) fn db_recovery_selected(&mut self, value: &str, cx: &mut Context<'_, Self>) {
        if let Some(DbDialog::Edit(form)) = self.db_dialog.as_mut() {
            form.recovery_model = value.to_string();
        }
        self.db_sql_anchor = 0;
        self.db_sql_cursor = 0;
        cx.notify();
    }

    pub(super) fn db_compat_selected(&mut self, value: &str, cx: &mut Context<'_, Self>) {
        if let Some(DbDialog::Edit(form)) = self.db_dialog.as_mut() {
            form.compatibility_level = value.to_string();
        }
        self.db_sql_anchor = 0;
        self.db_sql_cursor = 0;
        cx.notify();
    }

    /// The visible sub-tabs of the database dialog: 常规, any engine-declared informational tabs,
    /// then SQL 预览.
    pub(super) fn db_tabs(&self) -> Vec<DbTab> {
        let mut tabs = vec![DbTab::General];
        if let Some(DbDialog::Edit(form)) = self.db_dialog.as_ref() {
            tabs.extend(form.spec.extra_tabs.iter().copied().map(DbTab::Extra));
        }
        tabs.push(DbTab::Sql);
        tabs
    }

    pub(super) fn db_tab_button(&self, tab: DbTab, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let active = matches!(
            self.db_dialog,
            Some(DbDialog::Edit(ref form)) if form.tab == tab
        );
        let label = match tab {
            DbTab::General => t!("database.tab.general").to_string(),
            DbTab::Extra(kind) => t!(database_editor_tab_key(kind)).to_string(),
            DbTab::Sql => {
                // A document store previews a JSON command, not SQL.
                let command = matches!(
                    self.db_dialog,
                    Some(DbDialog::Edit(ref form)) if form.spec.first_collection
                );
                if command {
                    t!("database.tab.command").to_string()
                } else {
                    t!("database.tab.sql").to_string()
                }
            }
        };
        let id = match tab {
            DbTab::General => "db-tab-general",
            DbTab::Extra(DatabaseEditorTab::Filegroups) => "db-tab-filegroups",
            DbTab::Extra(DatabaseEditorTab::Files) => "db-tab-files",
            DbTab::Extra(DatabaseEditorTab::Advanced) => "db-tab-advanced",
            DbTab::Extra(DatabaseEditorTab::Comment) => "db-tab-comment",
            DbTab::Sql => "db-tab-sql",
        };

        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .px_4()
            .h(px(24.0))
            .text_size(px(12.0))
            .cursor_pointer()
            .when(active, move |style| {
                style
                    .bg(rgb(theme.dialog_bg))
                    .border_t_1()
                    .border_l_1()
                    .border_r_1()
                    .border_color(rgb(theme.border))
                    .text_color(rgb(theme.text))
                    .font_weight(FontWeight::SEMIBOLD)
                    .mb(px(-1.0))
            })
            .when(!active, move |style| {
                style
                    .bg(rgb(theme.button_bg))
                    .border_1()
                    .border_color(rgb(theme.border))
                    .text_color(rgb(theme.text_muted))
                    .hover(move |style| style.text_color(rgb(theme.text)))
            })
            .on_click(cx.listener(move |this, _event, _window, cx| this.db_select_tab(tab, cx)))
            .child(label)
    }

    pub(super) fn db_select_tab(&mut self, tab: DbTab, cx: &mut Context<'_, Self>) {
        if let Some(DbDialog::Edit(form)) = self.db_dialog.as_mut() {
            form.tab = tab;
        }
        self.db_sql_anchor = 0;
        self.db_sql_cursor = 0;
        cx.notify();
    }

    /// The SQL the dialog would run: `CREATE DATABASE ...` while creating, `ALTER DATABASE ...`
    /// while editing. `None` when there is nothing to preview.
    pub(super) fn db_sql_preview(&self) -> Option<String> {
        let Some(DbDialog::Edit(form)) = self.db_dialog.as_ref() else {
            return None;
        };
        if form.loading {
            return None;
        }
        let connection = self.connection_arc(form.connection_index)?;

        if form.database_index.is_none() {
            let name = form.name.trim();
            if name.is_empty() {
                return None;
            }
            let mut sql = connection.create_database_sql(name, &form.options());
            if let Some(owner) = non_empty_owner(&form.owner) {
                if !sql.is_empty() {
                    sql.push('\n');
                }
                sql.push_str(&format!(
                    "ALTER AUTHORIZATION ON DATABASE::[{name}] TO [{owner}];"
                ));
            }
            if sql.is_empty() {
                return None;
            }
            return Some(sql);
        }

        if form.options() == form.original_options() {
            return None;
        }

        let sql =
            connection.alter_database_sql(&form.name, &form.original_options(), &form.options());
        if sql.is_empty() {
            return None;
        }
        let owner_changed = form.owner != form.original_owner;
        let mut script = sql;
        if owner_changed && let Some(owner) = non_empty_owner(&form.owner) {
            script.push_str(&format!(
                "; ALTER AUTHORIZATION ON DATABASE::{} TO [{}]",
                form.name, owner
            ));
        }
        Some(script)
    }

    pub(super) fn db_sql_selection_range(&self) -> (usize, usize) {
        (
            self.db_sql_anchor.min(self.db_sql_cursor),
            self.db_sql_anchor.max(self.db_sql_cursor),
        )
    }

    pub(super) fn db_sql_index_for_position(&self, position: Point<Pixels>) -> usize {
        let layout = self.db_sql_layout.borrow();
        match layout.index_for_position(position) {
            Ok(index) | Err(index) => index,
        }
    }

    pub(super) fn db_sql_key(&mut self, event: &KeyDownEvent, cx: &mut Context<'_, Self>) {
        let keystroke = &event.keystroke;
        if !(keystroke.modifiers.control || keystroke.modifiers.platform) {
            return;
        }

        match keystroke.key.as_str() {
            "a" => {
                let len = self.db_sql_text.borrow().len();
                self.db_sql_anchor = 0;
                self.db_sql_cursor = len;
                cx.notify();
            }
            "c" => {
                let (start, end) = self.db_sql_selection_range();
                if start < end {
                    let selected = self
                        .db_sql_text
                        .borrow()
                        .get(start..end)
                        .unwrap_or_default()
                        .to_string();
                    cx.write_to_clipboard(ClipboardItem::new_string(selected));
                }
            }
            _ => {}
        }
    }

    // ----- Schema management (SQL Server) --------------------------------------------------------

    /// Load a database's list of schemas into its node, so an empty (newly created) schema is
    /// visible in the tree. Only engines that declare schema support do this.
    pub(super) fn load_schemas(
        &mut self,
        connection_index: usize,
        database_index: usize,
        connection: Arc<dyn Connection>,
        database_name: String,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(node) = self.connections.get_mut(connection_index)
            && let Loadable::Loaded(databases) = &mut node.databases
            && let Some(database) = databases.get_mut(database_index)
        {
            database.schemas = Some(Loadable::Loading);
        }

        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = match runtime
                .spawn(async move { connection.list_schemas(&database_name).await })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };

            let _ = this.update(cx, |view, cx| {
                if let Some(node) = view.connections.get_mut(connection_index)
                    && let Loadable::Loaded(databases) = &mut node.databases
                    && let Some(database) = databases.get_mut(database_index)
                {
                    database.schemas = Some(match result {
                        Ok(schemas) => Loadable::Loaded(schemas),
                        Err(error) => Loadable::Failed(error.to_string()),
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Open the "New Schema" dialog for a database (SQL Server).
    pub(super) fn open_new_schema(
        &mut self,
        connection_index: usize,
        database_index: usize,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let weak = cx.weak_entity();
        let input = make_schema_name_input(self.theme, &weak, cx);
        self.schema_name_input = Some(input);
        self.schema_dialog = Some(SchemaDialog {
            connection_index,
            database_index,
            name: String::new(),
            submitting: false,
            error: None,
        });
        // The field's inner gpui-kit state is created on the dialog's first render, so focus is
        // requested there via `schema_focus_pending` rather than here.
        self.schema_focus_pending = true;
        cx.notify();
    }

    pub(super) fn schema_cancel(&mut self, cx: &mut Context<'_, Self>) {
        self.schema_dialog = None;
        self.schema_name_input = None;
        cx.notify();
    }

    pub(super) fn schema_name_changed(&mut self, value: &str, cx: &mut Context<'_, Self>) {
        if let Some(dialog) = self.schema_dialog.as_mut() {
            dialog.name = value.to_string();
            dialog.error = None;
        }
        cx.notify();
    }

    /// Create the schema named in the dialog and reload the database's schema list.
    pub(super) fn schema_submit(&mut self, cx: &mut Context<'_, Self>) {
        // The dialog deliberately stays in place for the whole round-trip: the body renders an
        // empty div whenever `schema_dialog` is `None`, so taking it here would blank the name
        // field (and its hint) from the moment OK is pressed until the request returns.
        //
        // Read what the request needs first, so the borrow of `schema_dialog` ends before
        // `connection_arc` / `database_name` borrow `self` again.
        let (name, connection_index, database_index, submitting) = {
            let Some(dialog) = self.schema_dialog.as_ref() else {
                return;
            };
            (
                dialog.name.trim().to_string(),
                dialog.connection_index,
                dialog.database_index,
                dialog.submitting,
            )
        };
        // The footer is built once when the dialog opens, so its `submitting` check cannot go
        // stale-proof: guard re-entry here instead.
        if submitting {
            return;
        }
        if !is_valid_identifier(&name) {
            let Some(dialog) = self.schema_dialog.as_mut() else {
                return;
            };
            dialog.submitting = false;
            dialog.error = Some(t!("database.invalid_name").to_string());
            cx.notify();
            return;
        }
        let Some(connection) = self.connection_arc(connection_index) else {
            self.schema_name_input = None;
            cx.notify();
            return;
        };
        let Some(database) = self.database_name(connection_index, database_index) else {
            self.schema_name_input = None;
            cx.notify();
            return;
        };
        {
            let Some(dialog) = self.schema_dialog.as_mut() else {
                return;
            };
            dialog.submitting = true;
            dialog.error = None;
        }
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = match runtime
                .spawn({
                    let connection = connection.clone();
                    let database = database.clone();
                    let name = name.clone();
                    async move { connection.create_schema(&database, &name).await }
                })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };

            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(()) => {
                        view.schema_name_input = None;
                        view.schema_dialog = None;
                        let connection = view.connection_arc(connection_index);
                        let database_name = view.database_name(connection_index, database_index);
                        if let (Some(connection), Some(database_name)) = (connection, database_name)
                        {
                            view.load_schemas(
                                connection_index,
                                database_index,
                                connection,
                                database_name,
                                cx,
                            );
                        }
                    }
                    Err(error) => {
                        // Clear `submitting` and keep the name field where it is, so the user can
                        // fix the name and retry without losing what they typed. The dialog may
                        // have been cancelled while the request was in flight.
                        if let Some(dialog) = view.schema_dialog.as_mut() {
                            dialog.submitting = false;
                            dialog.error = Some(error.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Open the shared confirm dialog to drop a schema.
    pub(super) fn confirm_delete_schema(
        &mut self,
        connection_index: usize,
        database_index: usize,
        schema: String,
        cx: &mut Context<'_, Self>,
    ) {
        self.context_menu = None;
        self.delete_confirm = Some(DeleteConfirm::Schema {
            connection_index,
            database_index,
            schema,
        });
        cx.notify();
    }

    /// Drop a schema and reload the database's schema list.
    pub(super) fn delete_schema(
        &mut self,
        connection_index: usize,
        database_index: usize,
        schema: String,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(connection) = self.connection_arc(connection_index) else {
            return;
        };
        let Some(database) = self.database_name(connection_index, database_index) else {
            return;
        };
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = match runtime
                .spawn({
                    let connection = connection.clone();
                    let database = database.clone();
                    let schema = schema.clone();
                    async move { connection.drop_schema(&database, &schema).await }
                })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };

            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(()) => {
                        let connection = view.connection_arc(connection_index);
                        let database_name = view.database_name(connection_index, database_index);
                        if let (Some(connection), Some(database_name)) = (connection, database_name)
                        {
                            view.load_schemas(
                                connection_index,
                                database_index,
                                connection,
                                database_name,
                                cx,
                            );
                        }
                    }
                    Err(error) => view.error_dialog = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Open the "Set Remark" dialog for a database in the connection tree.
    pub(super) fn open_database_remark(
        &mut self,
        connection_index: usize,
        database_index: usize,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(node) = self.connections.get(connection_index) else {
            return;
        };
        let connection_id = node.profile.id.clone();
        let Some(database_name) = self.database_name(connection_index, database_index) else {
            return;
        };
        let initial = self
            .database_remark(&connection_id, &database_name)
            .unwrap_or_default()
            .to_string();
        let weak = cx.weak_entity();
        self.db_remark_input = Some(make_db_remark_input(self.theme, initial.clone(), &weak, cx));
        self.db_remark_dialog = Some(DatabaseRemarkDialog {
            connection_id,
            database_name,
            remark: initial,
        });
        self.db_remark_focus_pending = true;
        cx.notify();
    }

    pub(super) fn db_remark_changed(&mut self, value: &str, _cx: &mut Context<'_, Self>) {
        if let Some(dialog) = self.db_remark_dialog.as_mut() {
            dialog.remark = value.to_string();
        }
    }

    pub(super) fn db_remark_cancel(&mut self, cx: &mut Context<'_, Self>) {
        self.db_remark_dialog = None;
        self.db_remark_input = None;
        self.db_remark_focus_pending = false;
        cx.notify();
    }

    pub(super) fn db_remark_submit(&mut self, cx: &mut Context<'_, Self>) {
        let Some(dialog) = self.db_remark_dialog.take() else {
            return;
        };
        let raw = self
            .db_remark_input
            .as_ref()
            .and_then(|input| input.read(cx).current_text(cx))
            .unwrap_or(dialog.remark);
        self.db_remark_input = None;
        self.db_remark_focus_pending = false;
        self.set_database_remark(&dialog.connection_id, &dialog.database_name, &raw, cx);
        cx.notify();
    }
}

fn make_db_remark_input(
    theme: Theme,
    initial: String,
    app: &WeakEntity<AppView>,
    cx: &mut Context<'_, AppView>,
) -> Entity<TextInput> {
    let change = app.clone();
    let submit = app.clone();
    let cancel = app.clone();
    let options = TextInputOptions {
        placeholder: t!("database.remark_placeholder").to_string().into(),
        clearable: true,
        ..Default::default()
    };
    cx.new(move |cx| {
        TextInput::new(theme, initial, options, cx)
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = change.update(cx, |app, cx| app.db_remark_changed(text, cx));
            }))
            .on_submit(Rc::new(move |_window, cx| {
                let _ = submit.update(cx, |app, cx| app.db_remark_submit(cx));
            }))
            .on_cancel(Rc::new(move |_window, cx| {
                let _ = cancel.update(cx, |app, cx| app.db_remark_cancel(cx));
            }))
    })
}

/// The i18n key for an engine-declared database-dialog tab.
pub(super) fn database_editor_tab_key(kind: DatabaseEditorTab) -> &'static str {
    match kind {
        DatabaseEditorTab::Filegroups => "database.tab.filegroups",
        DatabaseEditorTab::Files => "database.tab.files",
        DatabaseEditorTab::Advanced => "database.tab.advanced",
        DatabaseEditorTab::Comment => "database.tab.comment",
    }
}

/// A trimmed owner name, or `None`.
fn non_empty_owner(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}
