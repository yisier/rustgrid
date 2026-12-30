//! The SQL query editor and the result 信息 tab.
//!
//! The editor itself is gpui-kit's `Editor`, owned per query tab through [`ui::SqlEditor`]. This
//! module only manages those entities (create on first use, mirror their text into `QueryTab::sql`,
//! re-scope completion to the tab's connection/database) and renders the 信息 tab. Text editing,
//! undo/redo, multi-cursor, search and syntax highlighting all come from the wrapped editor.

use std::rc::Rc;

use super::*;

impl AppView {
    /// Ensure a [`ui::SqlEditor`] exists for the query at `index`, scoped to its connection and
    /// database, and return it.
    pub(super) fn ensure_query_editor(
        &mut self,
        index: usize,
        cx: &mut Context<'_, Self>,
    ) -> Option<Entity<ui::SqlEditor>> {
        let tab = self.queries.get(index)?;
        let sql = tab.sql.clone();
        let batch = tab.batch.is_some();
        let plain_query = tab.routine.is_none() && tab.view.is_none() && tab.sequence.is_none();
        // Gutter run buttons follow the toolbar's Run button: they need a live connection (or a
        // group query, which connects its members on Run). An unconnected query stays editable but
        // its gutter run buttons stay hidden, so clicking one cannot open an empty result panel.
        let runnable = batch
            || tab
                .connection_index
                .is_some_and(|index| self.connection_arc(index).is_some());
        let connection_index = if batch { None } else { tab.connection_index };
        let database = if batch { None } else { tab.database.clone() };
        let schema = if batch { None } else { tab.schema.clone() };
        let supports_schemas = connection_index
            .is_some_and(|index| self.driver_supports(index, DriverCapability::Schemas));
        let key_value = connection_index
            .is_some_and(|index| self.driver_supports(index, DriverCapability::KeyValue));
        let documents = connection_index
            .is_some_and(|index| self.driver_supports(index, DriverCapability::Documents));
        // A group query has no completion scope (no database), but its SQL is highlighted with the
        // first target's dialect.
        let dialect = tab
            .connection_index
            .or_else(|| {
                tab.batch
                    .as_ref()
                    .and_then(|batch| batch.targets.first())
                    .and_then(|target| target.connection_index)
            })
            .map(|index| self.driver_dialect(index))
            .unwrap_or_default();

        if self.query_editors.len() <= index {
            self.query_editors.resize_with(index + 1, || None);
        }
        if self.query_diagnostic_tasks.len() <= index {
            self.query_diagnostic_tasks.resize_with(index + 1, || None);
        }
        if let Some(editor) = self.query_editors[index].clone() {
            // Keep the completion scope in step with the tab's connection/database/schema.
            editor.update(cx, |editor, cx| {
                editor.set_scope(
                    connection_index,
                    database.clone(),
                    schema.clone(),
                    supports_schemas,
                    dialect,
                    key_value,
                    documents,
                    cx,
                );
                editor.set_run_enabled(runnable, cx);
            });
            return Some(editor);
        }

        let source = sql_completion::CompletionSource::new(self.completion_catalog.clone())
            .with_scope(
                connection_index,
                database.clone(),
                schema.clone(),
                supports_schemas,
                dialect,
                key_value,
            );
        let loader_app = cx.weak_entity();
        let source = source.with_column_loader(Rc::new(move |cx, connection, database, table| {
            let _ = loader_app.update(cx, |app, cx| {
                app.ensure_query_columns(cx, connection, &database, &table);
            });
        }));
        let scope_handle = source.scope_handle();
        let provider: Rc<dyn gpui_kit::component::input::CompletionProvider> =
            Rc::new(sql_completion::SqlCompletionProvider::new(source));
        let options = ui::SqlEditorOptions {
            language: if documents {
                "json"
            } else if key_value {
                "redis"
            } else {
                "sql"
            }
            .into(),
            font_family: self.editor_font().into(),
            font_size: self.editor_font_size(),
            line_number: self.editor_line_numbers,
            readonly: false,
        };
        // A document command is JSON, not SQL: attaching the SQL completion provider there would
        // offer keywords that cannot appear in the document.
        let completion = (!documents).then_some((provider, scope_handle));
        let run_buttons = plain_query && !key_value && !documents;
        let weak = cx.weak_entity();
        let zoom_weak = weak.clone();
        let editor = cx.new(|cx| {
            let mut editor = ui::SqlEditor::new(cx).options(options);
            if run_buttons {
                let run_weak = weak.clone();
                editor = editor.run_buttons(move |offset, _window, cx| {
                    let _ =
                        run_weak.update(cx, |app, cx| app.run_query_from_gutter(index, offset, cx));
                });
            }
            let editor = match completion {
                Some((provider, scope)) => editor.provider(provider).scope(scope),
                None => editor,
            };
            editor
                .on_change(Rc::new(move |text, cx| {
                    let _ = weak.update(cx, |app, cx| app.on_query_editor_changed(index, text, cx));
                }))
                // Ctrl + wheel resizes the editor font (Options → 编辑器).
                .on_zoom(Rc::new(move |step, cx| {
                    zoom_weak
                        .update(cx, |app, cx| app.zoom_editor_font(step, cx))
                        .unwrap_or(false)
                }))
        });
        editor.update(cx, |editor, cx| {
            editor.set_run_enabled(runnable, cx);
            editor.set_text(&sql, cx);
        });
        self.query_editors[index] = Some(editor.clone());
        self.on_query_editor_changed(index, &sql, cx);
        Some(editor)
    }

    /// Run the statement a query editor's gutter run button points at (`offset` is its starting
    /// byte offset), ignoring the selection and caret.
    pub(super) fn run_query_from_gutter(
        &mut self,
        index: usize,
        offset: usize,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(tab) = self.queries.get(index) else {
            return;
        };
        let runnable = tab.batch.is_some()
            || tab
                .connection_index
                .is_some_and(|connection| self.connection_arc(connection).is_some());
        if !runnable {
            return;
        }
        self.activate_query(index, cx);
        self.run_query(RunScope::StatementAt(offset), cx);
    }

    /// Mirror an edit from the wrapped editor into the tab, so run/save/format read current text.
    pub(super) fn on_query_editor_changed(
        &mut self,
        index: usize,
        text: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let (connection_index, database, schema, generation) = {
            let Some(tab) = self.queries.get_mut(index) else {
                return;
            };
            tab.sql = text.to_string();
            tab.diagnostic_generation = tab.diagnostic_generation.wrapping_add(1);
            (
                tab.connection_index,
                tab.database.clone(),
                tab.schema.clone(),
                tab.diagnostic_generation,
            )
        };
        // Warm the completion catalog's columns for every table the statement now references, so
        // `alias.`/`table.` completion has types and comments ready.
        if let Some(connection_index) = connection_index {
            let key_value = self.driver_supports(connection_index, DriverCapability::KeyValue);
            let documents = self.driver_supports(connection_index, DriverCapability::Documents);
            let scope = sql_completion::CompletionScope {
                connection_index: Some(connection_index),
                database,
                schema,
                supports_schemas: self.driver_supports(connection_index, DriverCapability::Schemas),
                dialect: self.driver_dialect(connection_index),
                key_value,
            };
            // Every statement's tables, not only the last one's: the caret may be in any. Redis
            // commands and MongoDB JSON documents are not SQL, so there are no tables to warm.
            if !key_value && !documents {
                let referenced = sql::referenced_tables(text, scope.dialect);
                for table in referenced {
                    if let Some((database, table)) = sql_completion::catalog_target(&scope, &table)
                    {
                        self.ensure_query_columns(cx, connection_index, &database, &table);
                    }
                }
                let text_snapshot = text.to_string();
                let editor = self
                    .query_editors
                    .get(index)
                    .and_then(Option::as_ref)
                    .cloned();
                let diagnostic_task = cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(300))
                        .await;
                    let snapshot = this
                        .update(cx, |app, _cx| {
                            let tab = app.queries.get(index)?;
                            if tab.diagnostic_generation != generation || tab.sql != text_snapshot {
                                return None;
                            }
                            let connection = tab.connection_index;
                            let current_scope = sql_completion::CompletionScope {
                                connection_index: connection,
                                database: tab.database.clone(),
                                schema: tab.schema.clone(),
                                supports_schemas: connection.is_some_and(|connection| {
                                    app.driver_supports(connection, DriverCapability::Schemas)
                                }),
                                dialect: connection
                                    .map(|connection| app.driver_dialect(connection))
                                    .unwrap_or_default(),
                                key_value: connection.is_some_and(|connection| {
                                    app.driver_supports(connection, DriverCapability::KeyValue)
                                }),
                            };
                            let documents = connection.is_some_and(|connection| {
                                app.driver_supports(connection, DriverCapability::Documents)
                            });
                            let catalog = app.completion_catalog.read().ok()?.clone();
                            Some((tab.caret, current_scope, catalog, documents))
                        })
                        .ok()
                        .flatten();
                    let Some((caret, scope_snapshot, catalog_snapshot, documents)) = snapshot
                    else {
                        return;
                    };
                    let diagnostics = if documents || scope_snapshot.key_value {
                        Vec::new()
                    } else {
                        let text_for_parse = text_snapshot.clone();
                        let dialect = scope_snapshot.dialect;
                        cx.background_executor()
                            .spawn(async move {
                                crate::app::sql_diagnostics::diagnose(
                                    &text_for_parse,
                                    dialect,
                                    &catalog_snapshot,
                                    &scope_snapshot,
                                    caret,
                                )
                            })
                            .await
                    };
                    let _ = this.update(cx, |app, cx| {
                        if app.queries.get(index).is_some_and(|tab| {
                            tab.diagnostic_generation == generation && tab.sql == text_snapshot
                        }) && let Some(editor) = editor
                        {
                            editor
                                .update(cx, |editor, cx| editor.set_diagnostics(&diagnostics, cx));
                        }
                    });
                });
                if self.query_diagnostic_tasks.len() <= index {
                    self.query_diagnostic_tasks.resize_with(index + 1, || None);
                }
                self.query_diagnostic_tasks[index] = Some(diagnostic_task);
            } else {
                if let Some(task) = self.query_diagnostic_tasks.get_mut(index) {
                    task.take();
                }
                if let Some(editor) = self
                    .query_editors
                    .get(index)
                    .and_then(Option::as_ref)
                    .cloned()
                {
                    editor.update(cx, |editor, cx| editor.set_diagnostics(&[], cx));
                }
            }
        } else {
            if let Some(task) = self.query_diagnostic_tasks.get_mut(index) {
                task.take();
            }
            if let Some(editor) = self
                .query_editors
                .get(index)
                .and_then(Option::as_ref)
                .cloned()
            {
                editor.update(cx, |editor, cx| editor.set_diagnostics(&[], cx));
            }
        }
        cx.notify();
    }

    /// Drop a closed tab's editor and shift the ones after it down.
    pub(super) fn remove_query_editor(&mut self, index: usize) {
        if index < self.query_editors.len() {
            self.query_editors.remove(index);
        }
        if index < self.query_diagnostic_tasks.len() {
            self.query_diagnostic_tasks.remove(index);
        }
    }

    /// Push a tab's current text into its editor (after programmatic changes like 美化SQL or
    /// loading a saved query).
    pub(super) fn sync_query_editor_text(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(text) = self.queries.get(index).map(|tab| tab.sql.clone()) else {
            return;
        };
        if let Some(Some(editor)) = self.query_editors.get(index)
            && editor.read(cx).text() != text
        {
            let editor = editor.clone();
            editor.update(cx, |editor, cx| editor.set_text(text, cx));
        }
    }

    /// The active query tab's editor, rendering it as the editor surface.
    pub(super) fn render_query_editor(
        &mut self,
        query_index: usize,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let Some(editor) = self.ensure_query_editor(query_index, cx) else {
            return div().into_any_element();
        };
        let focus = self.query_focus.clone();
        let index = query_index;
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_hidden()
            .bg(rgb(theme.editor_bg))
            .track_focus(&focus)
            .key_context(QUERY_EDITOR_CONTEXT)
            .on_action(cx.listener(move |this, _: &SaveQuery, window, cx| {
                // Bring the tab that owns this editor to the front, then save it (in place when it
                // is already bound to a file, otherwise through the name/location dialog).
                this.activate_query(index, cx);
                // A view/routine designer reuses this editor; Ctrl+S must save the definition
                // (save_view/save_routine), not prompt to save a free-form query file.
                let (is_routine, is_view) = this
                    .queries
                    .get(index)
                    .map(|tab| (tab.routine.is_some(), tab.view.is_some()))
                    .unwrap_or((false, false));
                if is_routine {
                    this.save_routine(cx);
                } else if is_view {
                    this.save_view(cx);
                } else {
                    this.begin_save_query(window, cx);
                }
            }))
            .on_action(cx.listener(move |this, _: &SaveQueryAs, window, cx| {
                this.activate_query(index, cx);
                let (is_routine, is_view) = this
                    .queries
                    .get(index)
                    .map(|tab| (tab.routine.is_some(), tab.view.is_some()))
                    .unwrap_or((false, false));
                if is_routine {
                    this.save_routine(cx);
                } else if is_view {
                    this.save_view(cx);
                } else {
                    this.begin_save_query_as(window, cx);
                }
            }))
            .on_action(cx.listener(move |this, _: &RunQuery, _window, cx| {
                // 运行 (Navicat's Ctrl+R): the selection when there is one, else the whole editor.
                this.activate_query(index, cx);
                this.run_query(RunScope::SelectionOrAll, cx);
            }))
            .on_action(cx.listener(move |this, _: &RunSelectedQuery, _window, cx| {
                // Bring the tab that owns this editor to the front, then run its selection.
                this.activate_query(index, cx);
                this.run_query(RunScope::SelectionOrStatement, cx);
            }))
            .on_action(cx.listener(move |this, _: &AcceptCompletion, window, cx| {
                // Tab confirms the completion popup exactly like Enter. The kit has no Tab
                // handling of its own, so when no popup is open the keystroke is left to
                // propagate and the editor's `IndentInline` binding runs instead.
                let editor = this.query_editors.get(index).cloned().flatten();
                if let Some(editor) = editor
                    && editor.update(cx, |editor, cx| editor.accept_completion(window, cx))
                {
                    cx.stop_propagation();
                }
            }))
            .on_action(
                cx.listener(move |this, _: &SelectAllOccurrences, _window, cx| {
                    // Ctrl+Shift+L: put a cursor on every occurrence of the current word/selection.
                    this.activate_query(index, cx);
                    if let Some(Some(editor)) = this.query_editors.get(index) {
                        let editor = editor.clone();
                        editor.update(cx, |editor, cx| editor.select_all_occurrences(cx));
                    }
                }),
            )
            // Line commands (keymap): each is a pure `line_edit` function applied as one undoable
            // replacement.
            .on_action(cx.listener(move |this, _: &ToggleComment, window, cx| {
                let hash = this.query_uses_hash_comments(index);
                this.edit_query_lines(index, window, cx, move |text, selection| {
                    Some(line_edit::toggle_comment(text, selection, hash))
                });
            }))
            .on_action(cx.listener(move |this, _: &DuplicateLines, window, cx| {
                this.edit_query_lines(index, window, cx, |text, selection| {
                    Some(line_edit::duplicate(text, selection))
                });
            }))
            .on_action(cx.listener(move |this, _: &SwapLineUp, window, cx| {
                this.edit_query_lines(index, window, cx, line_edit::swap_with_previous);
            }))
            .on_action(cx.listener(move |this, _: &MoveLinesUp, window, cx| {
                this.edit_query_lines(index, window, cx, |text, selection| {
                    line_edit::move_lines(text, selection, true)
                });
            }))
            .on_action(cx.listener(move |this, _: &MoveLinesDown, window, cx| {
                this.edit_query_lines(index, window, cx, |text, selection| {
                    line_edit::move_lines(text, selection, false)
                });
            }))
            .child(editor)
            .into_any_element()
    }

    /// A read-only SQL preview (routine/view 预览 tabs), rendered with the wrapped gpui-kit editor.
    /// The entity is cached by `key` so scroll position and syntax highlighting survive re-renders.
    pub(super) fn render_sql_preview(
        &mut self,
        key: &str,
        sql: &str,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        self.render_sql_preview_marked(key, sql, Vec::new(), cx)
    }

    /// A read-only SQL preview with extra highlights (the transfer window's DDL diff panes). The
    /// wrapper implies selection and Ctrl+C, which hand-drawn text rows never got.
    pub(super) fn render_sql_preview_marked(
        &mut self,
        key: &str,
        sql: &str,
        decorations: Vec<(std::ops::Range<usize>, gpui::HighlightStyle)>,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        if let Some(editor) = self.preview_editors.get(key).cloned() {
            let text_changed = editor.read(cx).text() != sql;
            let decorations_changed = self.preview_decorations.get(key) != Some(&decorations);
            if text_changed || decorations_changed {
                let sql = sql.to_string();
                let applied = decorations.clone();
                editor.update(cx, |editor, cx| {
                    if text_changed {
                        editor.set_text(&sql, cx);
                    }
                    editor.set_decorations(applied, cx);
                });
                self.preview_decorations
                    .insert(key.to_string(), decorations);
            }
            return editor.into_any_element();
        }
        let options = ui::SqlEditorOptions {
            language: "sql".into(),
            font_family: self.editor_font().into(),
            font_size: self.editor_font_size(),
            line_number: false,
            readonly: true,
        };
        let sql = sql.to_string();
        let weak = cx.weak_entity();
        let editor = cx.new(|cx| {
            ui::SqlEditor::new(cx)
                .options(options)
                .on_zoom(Rc::new(move |step, cx| {
                    weak.update(cx, |app, cx| app.zoom_editor_font(step, cx))
                        .unwrap_or(false)
                }))
        });
        let applied = decorations.clone();
        editor.update(cx, |editor, cx| {
            editor.set_text(&sql, cx);
            editor.set_decorations(applied, cx);
        });
        self.preview_decorations
            .insert(key.to_string(), decorations);
        self.preview_editors.insert(key.to_string(), editor.clone());
        editor.into_any_element()
    }

    /// Refresh the shared completion catalog from every loaded connection catalog.
    pub(super) fn refresh_completion_catalog(&mut self, cx: &mut Context<'_, Self>) {
        let mut catalog = sql_completion::CompletionCatalog::default();
        for (connection_index, node) in self.connections.iter().enumerate() {
            if let Loadable::Loaded(databases) = &node.databases {
                for database in databases {
                    if let (Some(Loadable::Loaded(_)), Loadable::Loaded(_)) =
                        (&database.schemas, &database.tables)
                    {
                        catalog
                            .loaded_databases
                            .insert((connection_index, database.name.clone()));
                    }
                    if let Some(Loadable::Loaded(schemas)) = &database.schemas {
                        catalog
                            .schemas
                            .insert((connection_index, database.name.clone()), schemas.clone());
                    }
                    if let Loadable::Loaded(tables) = &database.tables {
                        let names: Vec<String> =
                            tables.iter().map(|table| table.name.clone()).collect();
                        for table in tables.iter() {
                            if matches!(table.kind, rustgrid_core::ObjectKind::View) {
                                catalog.view_tables.insert((
                                    connection_index,
                                    database.name.clone(),
                                    table.name.clone(),
                                ));
                            }
                        }
                        catalog
                            .tables
                            .insert((connection_index, database.name.clone()), names);
                        // The overview (and with it the table comments) loads after the names. Only
                        // real tables carry a comment: MySQL's `SHOW TABLE STATUS` answers `VIEW`
                        // for a view, and an engine without comments reports none at all.
                        if let Loadable::Loaded(statuses) = &database.table_statuses {
                            let table_names: std::collections::HashSet<&str> = tables
                                .iter()
                                .filter(|table| {
                                    matches!(table.kind, rustgrid_core::ObjectKind::Table)
                                })
                                .map(|table| table.name.as_str())
                                .collect();
                            for (name, status) in statuses.iter() {
                                if !table_names.contains(name.as_str()) {
                                    continue;
                                }
                                let Some(comment) = status
                                    .comment
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|comment| !comment.is_empty())
                                else {
                                    continue;
                                };
                                catalog.table_comments.insert(
                                    (connection_index, database.name.clone(), name.clone()),
                                    comment.to_string(),
                                );
                            }
                        }
                    }
                    if let Loadable::Loaded(routines) = &database.routines {
                        catalog.functions.insert(
                            connection_index,
                            routines
                                .iter()
                                .filter(|routine| routine.kind == RoutineKind::Function)
                                .map(|routine| routine.name.clone())
                                .collect(),
                        );
                    }
                }
            }
        }
        // Carry over the on-demand column cache (loaded by the editor's completion).
        if let Ok(mut target) = self.completion_catalog.write() {
            for (key, entry) in self.query_column_cache.borrow().iter() {
                if let ColumnCacheEntry::Loaded(columns) = entry {
                    target.columns.insert(
                        key.clone(),
                        columns
                            .iter()
                            .map(|column| {
                                (
                                    column.name.clone(),
                                    column.data_type.clone(),
                                    column.comment.clone(),
                                )
                            })
                            .collect(),
                    );
                }
            }
            catalog.columns = std::mem::take(&mut target.columns);
            *target = catalog;
        }
        let queries: Vec<(usize, String)> = self
            .queries
            .iter()
            .enumerate()
            .filter(|(_, tab)| {
                tab.routine.is_none() && tab.view.is_none() && tab.sequence.is_none()
            })
            .map(|(index, tab)| (index, tab.sql.clone()))
            .collect();
        for (index, text) in queries {
            self.on_query_editor_changed(index, &text, cx);
        }
    }

    /// The 信息 tab: the executed script and one status line per statement result.
    pub(super) fn render_query_info(
        &mut self,
        query_index: usize,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let Some(query) = self.queries.get(query_index) else {
            return div().into_any_element();
        };
        let id = query.id;
        let skipped = query.skipped_statements;
        let ran = query.results.len();
        let mysql = self.query_uses_hash_comments(query_index);
        let (text, spans) = query_info_text(query, mysql);
        let theme = self.theme;
        let decorations = info_decorations(&spans, theme, cx);
        let editor = self
            .query_info_editors
            .entry(id)
            .or_insert_with(|| {
                cx.new(|cx| {
                    ui::SqlEditor::new(cx).options(ui::SqlEditorOptions {
                        language: "text".into(),
                        // The result/信息 log is status text, not the query being edited: it
                        // stays at 12px when the editor font is zoomed or changed in Options.
                        font_size: 12.0,
                        line_number: false,
                        readonly: true,
                        ..Default::default()
                    })
                })
            })
            .clone();
        if editor.read(cx).text() != text {
            editor.update(cx, |editor, cx| {
                editor.set_text(text, cx);
                editor.set_decorations(decorations, cx);
            });
        }
        // The statement limit's notice: what was skipped, and a link to the setting.
        let notice = (skipped > 0).then(|| {
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(rgb(theme.border))
                .bg(rgba(theme.warning << 8 | 0x22))
                .text_size(px(12.0))
                .child(t!("query.limit_notice", ran = ran, skipped = skipped).to_string())
                .child(
                    div()
                        .id("query-limit-link")
                        .text_color(rgb(theme.primary))
                        .underline()
                        .cursor_pointer()
                        .child(t!("query.limit_link").to_string())
                        .on_click(cx.listener(|this, _event, _window, cx| {
                            this.open_options_at(
                                OptionsSection::Execution,
                                super::options::OPTIONS_MAX_STATEMENTS,
                                cx,
                            );
                        })),
                )
        });
        div()
            .id("query-info")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .children(notice)
            .child(editor)
            .into_any_element()
    }
}

/// What a span of the 信息 log is, for colouring.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum InfoSpan {
    /// SQL text, coloured like the editor.
    Sql(sql_lex::TokenKind),
    /// Where in the statement the server's error points (`near '…'`).
    ErrorLocation,
    /// An error line.
    Error,
    /// The quoted part of an error line the server points at.
    ErrorFocus,
    /// Outcome and time lines.
    Muted,
}

/// Turn the log's spans into editor decorations in the theme's colours.
fn info_decorations(
    spans: &[(std::ops::Range<usize>, InfoSpan)],
    theme: Theme,
    cx: &App,
) -> Vec<(std::ops::Range<usize>, gpui::HighlightStyle)> {
    let danger: gpui::Hsla = rgb(theme.danger).into();
    let muted: gpui::Hsla = rgb(theme.text_muted).into();
    spans
        .iter()
        .filter_map(|(range, span)| {
            let style = match span {
                InfoSpan::Sql(kind) => ui::syntax_style(
                    cx,
                    match kind {
                        sql_lex::TokenKind::Keyword => "keyword",
                        sql_lex::TokenKind::Function => "function",
                        sql_lex::TokenKind::String => "string",
                        sql_lex::TokenKind::Number => "number",
                        sql_lex::TokenKind::Comment => "comment",
                    },
                )?,
                InfoSpan::ErrorLocation => gpui::HighlightStyle {
                    underline: Some(gpui::UnderlineStyle {
                        color: Some(danger),
                        thickness: px(1.5),
                        wavy: true,
                    }),
                    background_color: Some(danger.opacity(0.15)),
                    ..Default::default()
                },
                InfoSpan::Error => gpui::HighlightStyle {
                    color: Some(danger),
                    ..Default::default()
                },
                InfoSpan::ErrorFocus => gpui::HighlightStyle {
                    color: Some(danger),
                    font_weight: Some(FontWeight::BOLD),
                    background_color: Some(danger.opacity(0.15)),
                    ..Default::default()
                },
                InfoSpan::Muted => gpui::HighlightStyle {
                    color: Some(muted),
                    ..Default::default()
                },
            };
            Some((range.clone(), style))
        })
        .collect()
}

/// The part of a server error that points into the statement: MySQL's `near '…' at line N` and
/// PostgreSQL's `at or near "…"`. Returns the byte range of the quoted text inside `error`.
fn error_focus(error: &str) -> Option<std::ops::Range<usize>> {
    for (open, close) in [("near '", '\''), ("near \"", '"')] {
        if let Some(at) = error.find(open) {
            let start = at + open.len();
            // MySQL quotes the rest of the statement, which may itself contain quotes: the
            // closing quote is the one before ` at line`, else the last one.
            let end = error[start..]
                .find(&format!("{close} at line"))
                .map(|offset| start + offset)
                .or_else(|| error.rfind(close).filter(|&end| end >= start))?;
            return Some(start..end);
        }
    }
    None
}

/// A group query's 信息 log: the group, the live target count, the script once, then one line per
/// connection. The detailed error stays in the connection's own result page.
fn batch_info_text(
    query: &QueryTab,
    batch: &BatchQuery,
    mysql: bool,
) -> (String, Vec<(std::ops::Range<usize>, InfoSpan)>) {
    let mut out = String::new();
    let mut spans = Vec::new();
    let push_line = |out: &mut String, spans: &mut Vec<_>, line: &str, span: InfoSpan| {
        let start = out.len();
        out.push_str(line);
        spans.push((start..out.len(), span));
        out.push('\n');
    };
    push_line(
        &mut out,
        &mut spans,
        &format!("{}: {}", t!("query.batch.group"), batch.group_name),
        InfoSpan::Muted,
    );
    push_line(
        &mut out,
        &mut spans,
        t!("query.batch.targets", count = batch.targets.len()).as_ref(),
        InfoSpan::Muted,
    );
    if let Some(error) = &query.result_error {
        push_line(&mut out, &mut spans, error, InfoSpan::Error);
        return (out, spans);
    }
    let script = query.last_sql.trim();
    if !script.is_empty() {
        let start = out.len();
        out.push_str(script);
        for (range, kind) in sql_lex::tokens(script, mysql) {
            spans.push((start + range.start..start + range.end, InfoSpan::Sql(kind)));
        }
        out.push('\n');
    }
    for target in &batch.targets {
        out.push('\n');
        let line = format!(
            "[{}] {}  {}",
            batch_state_label(target.state),
            target.name,
            target
                .elapsed
                .map(format_elapsed)
                .unwrap_or_else(|| "--".to_string())
        );
        push_line(&mut out, &mut spans, &line, InfoSpan::Muted);
        if let Some(error) = &target.error {
            push_line(&mut out, &mut spans, &format!("> {error}"), InfoSpan::Error);
        }
        for result in &target.results {
            if let Some(error) = &result.error {
                push_line(&mut out, &mut spans, &format!("> {error}"), InfoSpan::Error);
            } else {
                let outcome = if result.has_result_set {
                    t!("query.result_rows", count = result.row_count).to_string()
                } else if result.rows_affected > 0 {
                    t!("query.rows_affected", count = result.rows_affected).to_string()
                } else {
                    t!("query.executed").to_string()
                };
                push_line(
                    &mut out,
                    &mut spans,
                    &format!("> {outcome}"),
                    InfoSpan::Muted,
                );
            }
        }
        if target.skipped > 0 {
            push_line(
                &mut out,
                &mut spans,
                t!("query.batch.skipped", count = target.skipped).as_ref(),
                InfoSpan::Muted,
            );
        }
    }
    (out, spans)
}

/// The localized label of one connection's state in a group query.
pub(super) fn batch_state_label(state: BatchTargetState) -> String {
    match state {
        BatchTargetState::Pending => t!("query.batch.state_pending").to_string(),
        BatchTargetState::Connecting => t!("query.batch.state_connecting").to_string(),
        BatchTargetState::Running => t!("query.batch.state_running").to_string(),
        BatchTargetState::Done => t!("query.batch.state_done").to_string(),
        BatchTargetState::Failed => t!("query.batch.state_failed").to_string(),
        BatchTargetState::NeedsPassword => t!("query.batch.state_needs_password").to_string(),
        BatchTargetState::Stopped => t!("query.batch.state_stopped").to_string(),
    }
}

/// The 信息 tab's text, as Navicat's Message tab writes it: each statement, then right under it
/// its outcome (rows, affected rows or the error, in red) and its time; plus the spans to colour.
fn query_info_text(
    query: &QueryTab,
    mysql: bool,
) -> (String, Vec<(std::ops::Range<usize>, InfoSpan)>) {
    if let Some(batch) = &query.batch {
        return batch_info_text(query, batch, mysql);
    }
    let mut out = String::new();
    let mut spans = Vec::new();
    let push_line = |out: &mut String, spans: &mut Vec<_>, line: &str, span: InfoSpan| {
        let start = out.len();
        out.push_str(line);
        spans.push((start..out.len(), span));
        out.push('\n');
    };
    if let Some(error) = &query.result_error {
        push_line(&mut out, &mut spans, error, InfoSpan::Error);
        if let Some(elapsed) = query.last_elapsed {
            let line = format!("> {}: {}", t!("query.elapsed"), format_elapsed(elapsed));
            push_line(&mut out, &mut spans, &line, InfoSpan::Muted);
        }
        return (out, spans);
    }
    for result in &query.results {
        let statement = result.statement.trim();
        let statement_start = out.len();
        out.push_str(statement);
        for (range, kind) in sql_lex::tokens(statement, mysql) {
            spans.push((
                statement_start + range.start..statement_start + range.end,
                InfoSpan::Sql(kind),
            ));
        }
        out.push('\n');
        match &result.error {
            Some(error) => {
                let line = format!("> {error}");
                let line_start = out.len();
                push_line(&mut out, &mut spans, &line, InfoSpan::Error);
                if let Some(focus) = error_focus(&line) {
                    let quoted = &line[focus.clone()];
                    spans.push((
                        line_start + focus.start..line_start + focus.end,
                        InfoSpan::ErrorFocus,
                    ));
                    // Point at the same place in the statement (MySQL quotes the statement from
                    // there on; an empty quote means its end).
                    let location = if quoted.is_empty() {
                        statement.len().saturating_sub(1)..statement.len()
                    } else {
                        let first_line = quoted.lines().next().unwrap_or(quoted);
                        match statement.find(first_line) {
                            Some(at) => at..at + first_line.len(),
                            None => 0..0,
                        }
                    };
                    if !location.is_empty() {
                        spans.push((
                            statement_start + location.start..statement_start + location.end,
                            InfoSpan::ErrorLocation,
                        ));
                    }
                }
            }
            None => {
                let outcome = if result.has_result_set {
                    t!("query.result_rows", count = result.row_count).to_string()
                } else if result.rows_affected > 0 {
                    t!("query.rows_affected", count = result.rows_affected).to_string()
                } else {
                    t!("query.executed").to_string()
                };
                push_line(
                    &mut out,
                    &mut spans,
                    &format!("> {outcome}"),
                    InfoSpan::Muted,
                );
            }
        }
        let time = format!(
            "> {}: {}",
            t!("query.elapsed"),
            format_elapsed(result.elapsed)
        );
        push_line(&mut out, &mut spans, &time, InfoSpan::Muted);
        out.push('\n');
    }
    if query.results.len() > 1
        && let Some(elapsed) = query.last_elapsed
    {
        let line = format!("{}: {}", t!("query.total_elapsed"), format_elapsed(elapsed));
        push_line(&mut out, &mut spans, &line, InfoSpan::Muted);
    }
    (out, spans)
}

impl AppView {
    /// Apply a line edit to query tab `index`'s editor (see [`line_edit`]).
    fn edit_query_lines(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        edit: impl FnOnce(&str, std::ops::Range<usize>) -> Option<line_edit::LineEdit>,
    ) {
        if let Some(Some(editor)) = self.query_editors.get(index) {
            let editor = editor.clone();
            editor.update(cx, |editor, cx| editor.edit_lines(edit, window, cx));
        }
    }

    /// Whether query tab `index` runs against MySQL / MariaDB, where `#` also starts a comment
    /// (so the comment toggle removes it).
    pub(super) fn query_uses_hash_comments(&self, index: usize) -> bool {
        self.queries
            .get(index)
            .and_then(|tab| {
                tab.connection_index.or_else(|| {
                    tab.batch
                        .as_ref()
                        .and_then(|batch| batch.targets.first())
                        .and_then(|target| target.connection_index)
                })
            })
            .is_some_and(|connection| {
                self.driver_dialect(connection) == rustgrid_core::DriverDialect::Mysql
            })
    }

    /// The toolbar's run timer: live while the query runs, then how long the last run took.
    pub(super) fn query_timer(&mut self, index: usize, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let Some(tab) = self.queries.get(index) else {
            return div().into_any_element();
        };
        let (elapsed, running) = match (tab.run_started, tab.last_elapsed) {
            (Some(started), _) if tab.running => (Some(started.elapsed()), true),
            (_, last) => (last, false),
        };
        if running && !self.query_timer_scheduled {
            // Tick about ten times a second while the query runs.
            self.query_timer_scheduled = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.query_timer_scheduled = false;
                    cx.notify();
                });
            })
            .detach();
        }
        div()
            .flex_none()
            .px_2()
            .text_size(px(11.5))
            .text_color(rgb(if running {
                theme.text
            } else {
                theme.text_muted
            }))
            .children(elapsed.map(format_elapsed))
            .into_any_element()
    }
}

/// A run time as the query toolbar and the 信息 tab show it: milliseconds under a minute
/// (`835 ms`, `12450 ms`), then minutes and seconds (`2 min 05 s`).
pub(super) fn format_elapsed(elapsed: std::time::Duration) -> String {
    let millis = elapsed.as_millis();
    if millis < 60_000 {
        format!("{millis} ms")
    } else {
        let seconds = elapsed.as_secs();
        format!("{} min {:02} s", seconds / 60, seconds % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::format_elapsed;
    use std::time::Duration;

    #[test]
    fn the_error_points_at_the_quoted_part() {
        let error = "1064 (42000): You have an error in your SQL syntax; check the manual that \
                     corresponds to your MySQL server version for the right syntax to use near \
                     'FORM t' at line 1";
        let focus = super::error_focus(error).expect("focus");
        assert_eq!(&error[focus], "FORM t");
        let error = "syntax error at or near \"FORM\"";
        assert_eq!(&error[super::error_focus(error).expect("focus")], "FORM");
        assert!(super::error_focus("Table 'x' doesn't exist").is_none());
    }

    #[test]
    fn run_times_read_in_milliseconds_then_minutes() {
        assert_eq!(format_elapsed(Duration::from_micros(835_400)), "835 ms");
        assert_eq!(format_elapsed(Duration::from_millis(12_450)), "12450 ms");
        assert_eq!(format_elapsed(Duration::from_secs(125)), "2 min 05 s");
    }

    /// The editor reads a copy of the loaded catalog: every part of it has to arrive, or schemas
    /// are not offered after `FROM` and unknown tables are not reported.
    #[gpui_kit::test]
    fn the_editor_catalog_receives_schemas_and_tables(cx: &mut gpui::TestAppContext) {
        use super::*;
        use crate::{
            app::sql_diagnostics::{Severity, diagnose},
            runtime::Runtime,
            session::{ConnectionNode, ConnectionStatus, DatabaseNode},
        };
        use rustgrid_config::ConfigStore;
        use rustgrid_core::{
            ConnectionProfile, DriverDialect, DriverId, DriverRegistry, ObjectKind, TableInfo,
        };

        let path = std::env::temp_dir().join(format!(
            "rustgrid-editor-catalog-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = Arc::new(ConfigStore::with_root(&path));
        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(rustgrid_postgresql::PostgresDriver::new()));
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| AppView::new(Arc::new(registry), config, Arc::new(Runtime::new()), cx))
        });
        app.update(cx, |app, cx| {
            let database = DatabaseNode {
                name: "appdb".into(),
                tables: Loadable::Loaded(Rc::new(vec![TableInfo {
                    name: "ventas.pedidos".into(),
                    kind: ObjectKind::Table,
                    updatable: false,
                }])),
                table_statuses: Loadable::Idle,
                routines: Loadable::Idle,
                sequences: Loadable::Idle,
                opened: true,
                expanded: false,
                categories: Default::default(),
                expanded_schemas: Default::default(),
                opened_schemas: Default::default(),
                schemas: Some(Loadable::Loaded(vec!["public".into(), "ventas".into()])),
                object_cursor: None,
                object_pattern: None,
                namespaces: Loadable::Idle,
            };
            app.connections = vec![ConnectionNode {
                profile: ConnectionProfile {
                    id: "a".into(),
                    name: "a".into(),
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
                databases: Loadable::Loaded(vec![database]),
                expanded: false,
            }];
            app.refresh_completion_catalog(cx);

            let catalog = app.completion_catalog.read().expect("catalog").clone();
            let key = (0, "appdb".to_string());
            assert_eq!(catalog.schemas[&key], ["public", "ventas"]);
            assert_eq!(catalog.tables[&key], ["ventas.pedidos"]);
            let scope = sql_completion::CompletionScope {
                connection_index: Some(0),
                database: Some("appdb".into()),
                schema: None,
                supports_schemas: true,
                dialect: DriverDialect::Postgres,
                key_value: false,
            };
            let sql = "SELECT * FROM ventas.missing;";
            let found = diagnose(sql, DriverDialect::Postgres, &catalog, &scope, sql.len());
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].severity, Severity::Warning);
        });
        let _ = std::fs::remove_dir_all(path);
    }
}
