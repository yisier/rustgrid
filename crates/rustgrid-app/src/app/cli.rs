//! The database command-line interface, hosted as a regular main-window tab.
//!
//! Opened from the connection/database context menu. Each line typed at the `database>` prompt is
//! executed with `Connection::execute_query` and its result is appended to the terminal scrollback
//! as an ASCII table; the live prompt stays at the bottom of the scrollback, like Navicat's and
//! mysql's command line.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::base::SelectableText;
use rustgrid_core::QueryResult;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::session::{CliCompletionItem, CliCompletionState, CliTabState};
use crate::sql;

use super::*;

/// Limit rows and cell width so a `SELECT *` on a huge table cannot freeze the terminal.
const CLI_MAX_ROWS: usize = 1000;
const CLI_MAX_CELL_WIDTH: usize = 80;
/// Approximate advance width of a character in the editor's monospace font at 12px, used to
/// size the horizontal scroll range for no-wrap result rows.
const CLI_CHAR_WIDTH: f32 = 7.25;
/// Maximum visible height of the completion popup list, matching the SQL editor's popup.
const CLI_COMPLETION_MAX_HEIGHT: f32 = 240.0;
/// Fixed line height of the output text, matching the `line_height` set on the output block so
/// scrolling can window the scrollback without laying out or painting every line.
const CLI_LINE_HEIGHT: f32 = 16.0;
/// Extra lines kept rendered above and below the viewport while windowing long scrollback.
const CLI_OVERSCAN_LINES: usize = 6;
/// Top padding of the scroll container (`.pt_3()`), in pixels.
const CLI_SCROLL_PADDING_TOP: f32 = 12.0;

impl AppView {
    /// Open a command-line tab for a database (or a connection's default database).
    pub(super) fn open_command_line(
        &mut self,
        connection_index: usize,
        database_index: Option<usize>,
        cx: &mut Context<'_, Self>,
    ) {
        if self.connection_arc(connection_index).is_none() {
            self.error_dialog = Some(t!("sqlfile.not_connected").to_string());
            cx.notify();
            return;
        }
        let connection_name = self
            .connections
            .get(connection_index)
            .map(|node| node.profile.name.clone())
            .unwrap_or_default();
        // A database row opens the CLI scoped to that database; a connection row opens a
        // database-less connection console (the prompt shows the connection name) so the two
        // menu entries do not produce the same database session.
        let database = match database_index {
            Some(database_index) => self.database_name(connection_index, database_index),
            None => None,
        }
        .filter(|name| !name.is_empty());
        let query_id = self.next_query_id;
        self.next_query_id += 1;
        let input = self.new_cli_input(query_id, cx);
        let connection_label = match database.as_deref() {
            Some(database) => format!("{connection_name} / {database}"),
            None => connection_name,
        };
        let welcome = vec![t!("cli.welcome", connection = connection_label).to_string()];
        let mut tab = QueryTab::new(query_id);
        tab.connection_index = Some(connection_index);
        tab.database = database;
        tab.cli = Some(CliTabState::new(welcome));
        self.queries.push(tab);
        self.cli_inputs.insert(query_id, input);
        self.active_query = Some(self.queries.len() - 1);
        self.active_grid = None;
        self.active_design = None;
        self.clear_object_search_unless_kept(cx);
        self.query_focus_pending = true;
        cx.notify();
    }

    fn new_cli_input(&self, query_id: u64, cx: &mut Context<'_, Self>) -> Entity<TextInput> {
        let theme = self.theme;
        let weak = cx.weak_entity();
        let submit_weak = weak.clone();
        let arrow_weak = weak.clone();
        let change_weak = weak.clone();
        let tab_weak = weak.clone();
        let cancel_weak = weak.clone();
        cx.new(|cx| {
            TextInput::new(
                theme,
                String::new(),
                TextInputOptions {
                    bare: true,
                    text_size: Some(12.5),
                    size: Some(gpui_kit::component::Size::Small),
                    ..TextInputOptions::default()
                },
                cx,
            )
            .on_submit(Rc::new(move |_window, cx| {
                let _ = submit_weak.update(cx, |app, cx| app.cli_submit_key(query_id, cx));
            }))
            .on_change(Rc::new(move |text, _window, cx| {
                let text = text.to_string();
                let _ = change_weak.update(cx, |app, cx| {
                    app.cli_input_changed(query_id, &text, cx);
                });
            }))
            .on_arrow(Rc::new(move |down, _window, cx| {
                let _ = arrow_weak.update(cx, |app, cx| app.cli_history_step(query_id, down, cx));
            }))
            .on_tab(Rc::new(move |shift, _window, cx| {
                let _ = tab_weak.update(cx, |app, cx| app.cli_tab_by_id(query_id, shift, cx));
            }))
            .on_cancel(Rc::new(move |_window, cx| {
                let _ = cancel_weak.update(cx, |app, cx| {
                    app.cli_cancel_completion(query_id, cx);
                });
            }))
        })
    }

    fn cli_prompt(&self, query_index: usize) -> String {
        if let Some(database) = self
            .queries
            .get(query_index)
            .and_then(|tab| tab.database.as_deref())
            .filter(|database| !database.is_empty())
        {
            return format!("{database}> ");
        }
        self.queries
            .get(query_index)
            .and_then(|tab| tab.connection_index)
            .and_then(|index| self.connections.get(index))
            .map(|node| format!("{}> ", node.profile.name))
            .unwrap_or_else(|| "sql> ".to_string())
    }

    /// Execute the line currently typed at a command-line tab's prompt.
    ///
    /// While the query runs its text stays in the prompt field (read-only) so the caret remains on
    /// the current statement; the echo line and result are appended only when it finishes, after
    /// which the empty prompt is recreated below them and focused.
    pub(super) fn submit_cli_by_id(&mut self, query_id: u64, cx: &mut Context<'_, Self>) {
        let Some(input) = self.cli_inputs.get(&query_id).cloned() else {
            return;
        };
        let Some(query_index) = self
            .queries
            .iter()
            .position(|tab| tab.id == query_id && tab.cli.is_some())
        else {
            return;
        };
        let Some(text) = input.read(cx).current_text(cx) else {
            return;
        };
        let sql = text.trim().to_string();
        if sql.is_empty() {
            return;
        }
        let prompt = self.cli_prompt(query_index);
        let (running, connection_index, database) = {
            let tab = &self.queries[query_index];
            let Some(cli) = tab.cli.as_ref() else {
                return;
            };
            (cli.running, tab.connection_index, tab.database.clone())
        };
        if running {
            return;
        }
        if matches!(sql.to_ascii_lowercase().as_str(), "exit" | "quit" | "\\q") {
            self.close_query(query_index, cx);
            return;
        }
        let Some(connection) = connection_index.and_then(|index| self.connection_arc(index)) else {
            input.update(cx, |input, cx| input.set_text(String::new(), cx));
            if let Some(cli) = self.queries[query_index].cli.as_mut() {
                cli.completion = None;
                cli.push_lines([format!("ERROR {}", t!("sqlfile.not_connected"))]);
                cli.scroll_to_bottom();
            }
            if self.active_query == Some(query_index) {
                self.query_focus_pending = true;
            }
            cx.notify();
            return;
        };
        input.update(cx, |input, cx| input.set_readonly(true, cx));
        if let Some(cli) = self.queries[query_index].cli.as_mut() {
            cli.completion = None;
            if cli.history.last().map(String::as_str) != Some(sql.as_str()) {
                cli.history.push(sql.clone());
            }
            cli.history_index = None;
            cli.running = true;
            cli.reset_output_scroll();
            cli.scroll_to_bottom();
        }
        cx.notify();

        let runtime = self.runtime.clone();
        let task_database = database;
        let task_sql = sql.clone();
        let echo_prompt = prompt;
        let echo_sql = sql;
        let started = Instant::now();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move {
                    connection
                        .execute_query(task_database.as_deref(), &task_sql)
                        .await
                })
                .await;
            let elapsed = started.elapsed();
            let _ = this.update(cx, |app, cx| {
                let Some(query_index) = app.queries.iter().position(|tab| tab.id == query_id)
                else {
                    return;
                };
                {
                    let Some(cli) = app.queries[query_index].cli.as_mut() else {
                        return;
                    };
                    cli.running = false;
                    cli.push_lines([format!("{echo_prompt}{echo_sql}")]);
                    match result {
                        Ok(Ok(result)) => cli.push_lines(format_result(&result, elapsed)),
                        Ok(Err(error)) => cli
                            .push_lines([format!("ERROR {}", super::widgets::error_text(&error))]),
                        Err(error) => cli.push_lines([format!(
                            "ERROR {}",
                            super::widgets::error_text(&Error::other(error))
                        )]),
                    }
                    cli.reset_output_scroll();
                    cli.scroll_to_bottom();
                }
                if let Some(input) = app.cli_inputs.get(&query_id).cloned() {
                    input.update(cx, |input, cx| {
                        input.set_readonly(false, cx);
                        input.set_text(String::new(), cx);
                    });
                }
                if app.active_query == Some(query_index) {
                    app.query_focus_pending = true;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Recompute the command-line completion popup after the prompt text changed.
    pub(super) fn cli_input_changed(
        &mut self,
        query_id: u64,
        text: &str,
        cx: &mut Context<'_, Self>,
    ) {
        self.refresh_cli_completion(query_id, text, false, cx);
    }

    fn refresh_cli_completion(
        &mut self,
        query_id: u64,
        text: &str,
        force: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(query_index) = self
            .queries
            .iter()
            .position(|tab| tab.id == query_id && tab.cli.is_some())
        else {
            return;
        };
        if self.queries[query_index]
            .cli
            .as_ref()
            .is_some_and(|cli| cli.running)
        {
            if let Some(cli) = self.queries[query_index].cli.as_mut() {
                cli.completion = None;
            }
            cx.notify();
            return;
        }
        let (connection_index, database, schema) = {
            let tab = &self.queries[query_index];
            (
                tab.connection_index,
                tab.database.clone(),
                tab.schema.clone(),
            )
        };
        let clear = |this: &mut Self| {
            if let Some(cli) = this.queries[query_index].cli.as_mut() {
                cli.completion = None;
            }
        };
        let trigger = force
            || text.chars().next_back().is_some_and(|character| {
                character.is_alphanumeric() || matches!(character, '_' | '$' | '.' | '`')
            });
        let Some(connection_index) = connection_index.filter(|_| trigger) else {
            clear(self);
            cx.notify();
            return;
        };
        let key_value = self.driver_supports(connection_index, DriverCapability::KeyValue);
        let documents = self.driver_supports(connection_index, DriverCapability::Documents);
        if key_value || documents {
            clear(self);
            cx.notify();
            return;
        }
        let supports_schemas = self.driver_supports(connection_index, DriverCapability::Schemas);
        let dialect = self.driver_dialect(connection_index);
        let scope = sql_completion::CompletionScope {
            connection_index: Some(connection_index),
            database: database.clone(),
            schema: schema.clone(),
            supports_schemas,
            dialect,
            key_value: false,
        };
        for table in sql::referenced_tables(text, dialect) {
            if let Some((database, table)) = sql_completion::catalog_target(&scope, &table) {
                self.ensure_query_columns(cx, connection_index, &database, &table);
            }
        }
        let source = sql_completion::CompletionSource::new(self.completion_catalog.clone())
            .with_scope(
                Some(connection_index),
                database,
                schema,
                supports_schemas,
                dialect,
                false,
            );
        let (prefix_start, items) = sql_completion::cli_completions(&source, text, text.len());
        let completion = if items.is_empty() {
            None
        } else {
            Some(CliCompletionState {
                prefix_start,
                items: items
                    .into_iter()
                    .map(|(label, detail)| CliCompletionItem { label, detail })
                    .collect(),
                selected: 0,
            })
        };
        if let Some(cli) = self.queries[query_index].cli.as_mut() {
            let opened = cli.completion.is_none() && completion.is_some();
            let has_completion = completion.is_some();
            cli.completion = completion;
            if has_completion {
                cli.completion_scroll
                    .set_offset(gpui::point(px(0.0), px(0.0)));
            }
            if opened {
                // The popup renders under the prompt row; keep it in view at the bottom of the
                // scrollback instead of letting it fall below the fold.
                cli.scroll_to_bottom();
            }
        }
        cx.notify();
    }

    /// Enter at the prompt: when the completion menu is open it only chooses the highlighted
    /// candidate (never executes SQL). A second Enter, with the menu closed, submits the line.
    /// Any Enter also brings the viewport back to the prompt, even when the user had scrolled up
    /// through old output and the input is empty.
    pub(super) fn cli_submit_key(&mut self, query_id: u64, cx: &mut Context<'_, Self>) {
        let query_index = self
            .queries
            .iter()
            .position(|tab| tab.id == query_id && tab.cli.is_some());
        if let Some(query_index) = query_index {
            if let Some(cli) = self.queries[query_index].cli.as_mut() {
                cli.reset_output_scroll();
                cli.scroll_to_bottom();
            }
            if self.active_query == Some(query_index) {
                self.query_focus_pending = true;
            }
            cx.notify();
        }
        let has_completion = self
            .queries
            .iter()
            .find(|tab| tab.id == query_id)
            .and_then(|tab| tab.cli.as_ref())
            .and_then(|cli| cli.completion.as_ref())
            .is_some_and(|completion| !completion.items.is_empty());
        if has_completion {
            self.accept_cli_completion(query_id, cx);
        } else {
            self.submit_cli_by_id(query_id, cx);
        }
    }

    /// Tab / Shift+Tab at the prompt: open context completions when closed, accept the highlighted
    /// candidate when open (Shift+Tab cycles backwards). Tab never moves focus out of the prompt.
    pub(super) fn cli_tab_by_id(&mut self, query_id: u64, shift: bool, cx: &mut Context<'_, Self>) {
        if self
            .queries
            .iter()
            .find(|tab| tab.id == query_id)
            .and_then(|tab| tab.cli.as_ref())
            .is_some_and(|cli| cli.running)
        {
            return;
        }
        let has_completion = self
            .queries
            .iter()
            .find(|tab| tab.id == query_id)
            .and_then(|tab| tab.cli.as_ref())
            .and_then(|cli| cli.completion.as_ref())
            .is_some_and(|completion| !completion.items.is_empty());
        if has_completion {
            if shift {
                if let Some(completion) = self
                    .queries
                    .iter_mut()
                    .find(|tab| tab.id == query_id)
                    .and_then(|tab| tab.cli.as_mut())
                    .and_then(|cli| cli.completion.as_mut())
                {
                    completion.step(false);
                    let selected = completion.selected;
                    self.queries
                        .iter_mut()
                        .find(|tab| tab.id == query_id)
                        .and_then(|tab| tab.cli.as_mut())
                        .map(|cli| cli.completion_scroll.scroll_to_item(selected));
                    cx.notify();
                }
            } else {
                self.accept_cli_completion(query_id, cx);
            }
            return;
        }
        let Some(input) = self.cli_inputs.get(&query_id).cloned() else {
            return;
        };
        let text = input.read(cx).current_text(cx).unwrap_or_default();
        self.refresh_cli_completion(query_id, &text, true, cx);
    }

    pub(super) fn accept_cli_completion(&mut self, query_id: u64, cx: &mut Context<'_, Self>) {
        self.accept_cli_completion_at(query_id, None, cx);
    }

    fn accept_cli_completion_at(
        &mut self,
        query_id: u64,
        index: Option<usize>,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(input) = self.cli_inputs.get(&query_id).cloned() else {
            return;
        };
        let Some(cli) = self
            .queries
            .iter_mut()
            .find(|tab| tab.id == query_id)
            .and_then(|tab| tab.cli.as_mut())
        else {
            return;
        };
        let text = input.read(cx).current_text(cx).unwrap_or_default();
        let Some(new_text) = cli
            .completion
            .as_ref()
            .and_then(|completion| completion.accept_text(&text, index))
        else {
            return;
        };
        cli.completion = None;
        cli.scroll_to_bottom();
        input.update(cx, |input, cx| input.set_text(new_text, cx));
        cx.notify();
    }

    pub(super) fn cli_cancel_completion(&mut self, query_id: u64, cx: &mut Context<'_, Self>) {
        if let Some(cli) = self
            .queries
            .iter_mut()
            .find(|tab| tab.id == query_id)
            .and_then(|tab| tab.cli.as_mut())
            && cli.completion.take().is_some()
        {
            cli.scroll_to_bottom();
            cx.notify();
        }
    }

    /// Up/Down at the prompt walks the tab's command history.
    pub(super) fn cli_history_step(
        &mut self,
        query_id: u64,
        down: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(cli) = self
            .queries
            .iter_mut()
            .find(|tab| tab.id == query_id)
            .and_then(|tab| tab.cli.as_mut())
        else {
            return;
        };
        if cli.running {
            return;
        }
        if let Some(completion) = cli.completion.as_mut()
            && !completion.items.is_empty()
        {
            completion.step(down);
            let selected = completion.selected;
            cli.completion_scroll.scroll_to_item(selected);
            cx.notify();
            return;
        }
        if cli.history.is_empty() {
            return;
        }
        let Some(input) = self.cli_inputs.get(&query_id).cloned() else {
            return;
        };
        cli.completion = None;
        let next = match (cli.history_index, down) {
            (None, false) => Some(cli.history.len() - 1),
            (Some(index), false) => index.checked_sub(1),
            (Some(index), true) if index + 1 < cli.history.len() => Some(index + 1),
            (Some(_), true) | (None, true) => None,
        };
        cli.history_index = next;
        let text = next
            .map(|index| cli.history[index].clone())
            .unwrap_or_default();
        input.update(cx, |input, cx| input.set_text(text, cx));
    }

    /// The live input of the active command-line tab, for the shared tab-focus pass.
    pub(super) fn active_cli_input(&self) -> Option<Entity<TextInput>> {
        let tab = self.queries.get(self.active_query?)?;
        tab.cli.as_ref()?;
        self.cli_inputs.get(&tab.id).cloned()
    }

    /// Render one command-line tab as a terminal: scrollback output followed by the inline
    /// `database> ` prompt whose field is the active input.
    pub(super) fn render_cli_view(
        &mut self,
        query_index: usize,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let Some(query_id) = self.queries.get(query_index).map(|tab| tab.id) else {
            return div().into_any_element();
        };
        // Detect that the user wheeled/dragged away from the end so the viewport follows
        // their scroll position instead of re-rendering the tail as if it were still pinned.
        let follow_bottom = {
            let Some(cli) = self
                .queries
                .get(query_index)
                .and_then(|tab| tab.cli.as_ref())
            else {
                return div().into_any_element();
            };
            let mut follow = cli.follow_bottom;
            if follow {
                let max = cli.scroll.max_offset().y;
                let offset = cli.scroll.offset().y;
                if max > px(0.0) && offset > -max + px(1.0) {
                    follow = false;
                }
            }
            follow
        };
        if !follow_bottom
            && let Some(cli) = self
                .queries
                .get_mut(query_index)
                .and_then(|tab| tab.cli.as_mut())
        {
            cli.follow_bottom = false;
        }
        let Some(cli) = self
            .queries
            .get(query_index)
            .and_then(|tab| tab.cli.as_ref())
        else {
            return div().into_any_element();
        };
        let Some(input) = self.cli_inputs.get(&query_id).cloned() else {
            return div().into_any_element();
        };
        let theme = self.theme;
        let editor_font = self.editor_font();
        let prompt = self.cli_prompt(query_index);
        let running = cli.running;
        let scroll = cli.scroll.clone();
        let output_scroll = cli.output_scroll.clone();
        let completion_scroll = cli.completion_scroll.clone();
        // Wide ASCII tables must stay on one line each. The horizontal scroll viewport needs a
        // content width at least as wide as the longest line; GPUI block children otherwise take
        // the viewport width and the overflowing text would never extend the scroll range.
        let output_content_width = cli.max_line_width as f32 * CLI_CHAR_WIDTH + 24.0;
        // Paint only the lines intersecting the viewport. A full SelectableText scrollback is
        // re-painted on every wheel tick, so a few hundred wide result rows made scrolling lag;
        // fixed-height spacers keep the real scroll range while the text stays small.
        let line_count = cli.lines.len();
        let viewport_height = {
            let bounds = scroll.bounds().size.height;
            if bounds > px(0.0) {
                bounds
            } else {
                window.bounds().size.height
            }
        };
        let visible_lines =
            ((viewport_height.as_f32() / CLI_LINE_HEIGHT).ceil() as usize).max(1) + 2;
        let (visible_start, visible_end) = if line_count == 0 {
            (0, 0)
        } else if follow_bottom {
            let needed = visible_lines + CLI_OVERSCAN_LINES * 2;
            (line_count.saturating_sub(needed), line_count)
        } else {
            let scroll_top = (-scroll.offset().y).max(px(0.0)).as_f32();
            let first = ((scroll_top - CLI_SCROLL_PADDING_TOP) / CLI_LINE_HEIGHT)
                .floor()
                .max(0.0) as usize;
            let start = first.saturating_sub(CLI_OVERSCAN_LINES).min(line_count);
            let end = (start + visible_lines + CLI_OVERSCAN_LINES * 2).min(line_count);
            (start, end)
        };
        let visible_output = if visible_start < visible_end {
            cli.lines[visible_start..visible_end].join("\n")
        } else {
            String::new()
        };
        let top_spacer = visible_start as f32 * CLI_LINE_HEIGHT;
        let bottom_spacer = (line_count.saturating_sub(visible_end)) as f32 * CLI_LINE_HEIGHT;
        let output_content_height = line_count as f32 * CLI_LINE_HEIGHT;
        let completion_popup = cli
            .completion
            .as_ref()
            .filter(|completion| !completion.items.is_empty())
            .map(|completion| {
                let selected = completion.selected;
                // Match the SQL editor's completion popover: a compact content-fitted card with
                // 24px rows, a right-aligned muted detail and the same highlight colour. It sits
                // under the prompt row, aligned with the input rather than the prompt label.
                let longest_label = completion
                    .items
                    .iter()
                    .map(|item| UnicodeWidthStr::width(item.label.as_str()))
                    .max()
                    .unwrap_or(0);
                let longest_detail = completion
                    .items
                    .iter()
                    .map(|item| UnicodeWidthStr::width(item.detail.as_str()))
                    .max()
                    .unwrap_or(0);
                let popup_width = ((longest_label + longest_detail) as f32 * CLI_CHAR_WIDTH + 72.0)
                    .clamp(280.0, 760.0);
                let prompt_width = UnicodeWidthStr::width(prompt.as_str()) as f32 * CLI_CHAR_WIDTH;
                let mut rows = div()
                    .id("cli-completion-list")
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_h(px(CLI_COMPLETION_MAX_HEIGHT))
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&completion_scroll);
                for (index, item) in completion.items.iter().enumerate() {
                    let is_selected = index == selected;
                    rows = rows.child(
                        div()
                            .id(SharedString::from(format!(
                                "cli-completion-{query_id}-{index}"
                            )))
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1p5()
                            .h(px(24.0))
                            .px_2()
                            .mb_0p5()
                            .rounded(px(4.0))
                            .cursor_pointer()
                            .when(is_selected, |row| row.bg(rgb(theme.tree_hover_bg)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _event, window, cx| {
                                    this.accept_cli_completion_at(query_id, Some(index), cx);
                                    if let Some(input) = this.cli_inputs.get(&query_id).cloned() {
                                        input.update(cx, |input, cx| {
                                            input.focus_state(window, cx);
                                        });
                                    }
                                }),
                            )
                            .child(
                                div()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(12.0))
                                    .text_color(rgb(theme.text))
                                    .whitespace_nowrap()
                                    .child(item.label.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .flex()
                                    .justify_end()
                                    .overflow_hidden()
                                    .text_size(px(11.0))
                                    .text_color(rgb(theme.text_muted))
                                    .whitespace_nowrap()
                                    .truncate()
                                    .child(item.detail.clone()),
                            ),
                    );
                }
                let popup = div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .ml(px(prompt_width))
                    .w(px(popup_width))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.dialog_bg))
                    .shadow(ui::dialog_shadow())
                    .p_1()
                    // The popup's padding/border area also owns wheel input, not the console.
                    .on_scroll(cx.listener(|_this, _event: &ScrollEvent, _window, cx| {
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .w_full()
                            .max_h(px(CLI_COMPLETION_MAX_HEIGHT))
                            .child(rows)
                            .child(
                                Scrollbar::vertical(&completion_scroll)
                                    .mode(ScrollbarMode::Scrolling)
                                    .id("cli-completion-scrollbar"),
                            ),
                    );
                popup.into_any_element()
            });
        let output_view = div().w_full().flex_none().child(
            div()
                .id("cli-output-scroll")
                .w_full()
                .min_w(px(0.0))
                .overflow_x_scroll()
                // Without this, gpui maps a vertical wheel delta onto the horizontal-only
                // scroller, so scrolling up/down also shifts wide output sideways.
                .restrict_scroll_to_axis()
                .track_scroll(&output_scroll)
                .child(
                    div()
                        .w_full()
                        .min_w(px(output_content_width))
                        .h(px(output_content_height))
                        .flex()
                        .flex_col()
                        .child(div().flex_none().h(px(top_spacer)))
                        .child(
                            div()
                                .w_full()
                                .min_w(px(output_content_width))
                                .whitespace_nowrap()
                                .font_family(editor_font)
                                .line_height(px(CLI_LINE_HEIGHT))
                                .cursor_text()
                                .text_size(px(12.0))
                                .text_color(rgb(theme.text))
                                .child(SelectableText::new(
                                    ("cli-output-text", query_id),
                                    visible_output,
                                )),
                        )
                        .child(div().flex_none().h(px(bottom_spacer))),
                ),
        );
        let mut body = div()
            .flex()
            .flex_col()
            .w_full()
            .min_w(px(0.0))
            .child(output_view)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .w_full()
                    .flex_none()
                    .min_h(px(22.0))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.5))
                            .text_color(rgb(theme.text))
                            .cursor_text()
                            .child(SelectableText::new(("cli-prompt", query_id), prompt)),
                    )
                    .child(div().flex_1().min_w(px(0.0)).h(px(22.0)).child(input)),
            );
        if let Some(popup) = completion_popup {
            body = body.child(popup);
        }
        div()
            .id("cli-view")
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme.editor_bg))
            .text_color(rgb(theme.text))
            .key_context(CLI_CONTEXT)
            // Clicking anywhere in the command-line pane hands keyboard focus to its prompt, so
            // Enter still returns to the prompt after the user came from a link/sidebar/list click.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _event, window, cx| {
                    if let Some(input) = this.cli_inputs.get(&query_id).cloned() {
                        input.update(cx, |input, cx| input.focus_state(window, cx));
                    }
                }),
            )
            .on_action(cx.listener(move |this, _: &CliTabCompletion, _window, cx| {
                cx.stop_propagation();
                this.cli_tab_by_id(query_id, false, cx);
            }))
            .on_action(
                cx.listener(move |this, _: &CliPrevCompletion, _window, cx| {
                    cx.stop_propagation();
                    this.cli_tab_by_id(query_id, true, cx);
                }),
            )
            // Enter while focus is on the output (e.g. after selecting text while scrolled up)
            // returns to the prompt cursor as well; when the input itself has focus the kit's
            // Enter action handles it through `cli_submit_key`.
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key != "enter" {
                    return;
                }
                if let Some(cli) = this
                    .queries
                    .iter_mut()
                    .find(|tab| tab.id == query_id)
                    .and_then(|tab| tab.cli.as_mut())
                {
                    cli.reset_output_scroll();
                    cli.scroll_to_bottom();
                }
                if let Some(input) = this.cli_inputs.get(&query_id).cloned() {
                    input.update(cx, |input, cx| input.focus_state(window, cx));
                }
                cx.notify();
            }))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .child(
                        div()
                            .id("cli-scroll")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h(px(0.0))
                            .min_w(px(0.0))
                            .overflow_y_scroll()
                            .restrict_scroll_to_axis()
                            .track_scroll(&scroll)
                            .px_3()
                            .pt_3()
                            // Leave room for the two viewport-pinned scrollbars so they never
                            // cover the prompt or the last output line.
                            .pb(px(18.0))
                            .pr(px(18.0))
                            .child(body),
                    )
                    .child(
                        Scrollbar::vertical(&scroll)
                            .mode(ScrollbarMode::Always)
                            .id("cli-scrollbar"),
                    )
                    .child(
                        // Anchored to the visible viewport bottom (not the end of the output
                        // content), so wide results can be scrolled horizontally at any time.
                        Scrollbar::horizontal(&output_scroll)
                            .mode(ScrollbarMode::Always)
                            .viewport_from_layout()
                            .id("cli-output-scrollbar"),
                    ),
            )
            .when(running, |element| {
                element.child(
                    div()
                        .px_3()
                        .pb_2()
                        .text_size(px(11.5))
                        .text_color(rgb(theme.text_muted))
                        .child(t!("cli.running").to_string()),
                )
            })
            .into_any_element()
    }
}

fn format_result(result: &QueryResult, elapsed: Duration) -> Vec<String> {
    if !result.has_result_set {
        let mut line = format!("Query OK, {} row(s) affected", result.rows_affected);
        if let Some(id) = result.last_insert_id {
            line.push_str(&format!(", last insert id: {id}"));
        }
        return vec![line, format!("({:.3} sec)", elapsed.as_secs_f64())];
    }
    let headers: Vec<String> = result
        .columns
        .iter()
        .map(|column| clip_cell(&column.name))
        .collect();
    if headers.is_empty() {
        return vec![
            "Empty set".to_string(),
            format!("({:.3} sec)", elapsed.as_secs_f64()),
        ];
    }
    let total_rows = result.rows.len();
    let shown_rows = total_rows.min(CLI_MAX_ROWS);
    let rows: Vec<Vec<String>> = result
        .rows
        .iter()
        .take(shown_rows)
        .map(|row| {
            headers
                .iter()
                .enumerate()
                .map(|(index, _)| {
                    let value = row
                        .get(index)
                        .map(|cell| cell.as_display())
                        .unwrap_or_default();
                    clip_cell(&value.replace('\r', "").replace('\n', "\\n"))
                })
                .collect()
        })
        .collect();
    let mut widths: Vec<usize> = headers
        .iter()
        .map(|header| UnicodeWidthStr::width(header.as_str()))
        .collect();
    for row in &rows {
        for (index, cell) in row.iter().enumerate() {
            if let Some(width) = widths.get_mut(index) {
                *width = (*width).max(UnicodeWidthStr::width(cell.as_str()));
            }
        }
    }
    let border = format!(
        "+{}+",
        widths
            .iter()
            .map(|width| "-".repeat(width + 2))
            .collect::<Vec<_>>()
            .join("+")
    );
    let mut lines = Vec::new();
    lines.push(border.clone());
    lines.push(format_row(&headers, &widths));
    lines.push(border.clone());
    for row in &rows {
        lines.push(format_row(row, &widths));
    }
    lines.push(border);
    if total_rows > shown_rows {
        lines.push(format!(
            "... ({total_rows} rows total, showing first {shown_rows})"
        ));
    } else if total_rows == 0 {
        lines.push("Empty set".to_string());
    } else {
        lines.push(format!("{total_rows} row(s) in set"));
    }
    lines.push(format!("({:.3} sec)", elapsed.as_secs_f64()));
    lines
}

fn clip_cell(value: &str) -> String {
    if UnicodeWidthStr::width(value) <= CLI_MAX_CELL_WIDTH {
        return value.to_string();
    }
    let mut out = String::new();
    let mut width = 0;
    for character in value.chars() {
        let char_width = UnicodeWidthChar::width(character).unwrap_or(0);
        if width + char_width + 1 > CLI_MAX_CELL_WIDTH {
            out.push('…');
            break;
        }
        out.push(character);
        width += char_width;
    }
    out
}

fn format_row(cells: &[String], widths: &[usize]) -> String {
    let mut line = String::from("|");
    for (index, width) in widths.iter().enumerate() {
        let cell = cells.get(index).map(String::as_str).unwrap_or("");
        let padding = width.saturating_sub(UnicodeWidthStr::width(cell));
        line.push(' ');
        line.push_str(cell);
        line.push_str(&" ".repeat(padding + 1));
        line.push('|');
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustgrid_core::{CellValue, ColumnInfo};

    #[test]
    fn formats_query_result_as_table() {
        let result = QueryResult {
            statement: "SELECT 1".to_string(),
            columns: vec![
                ColumnInfo {
                    name: "id".to_string(),
                    data_type: "int".to_string(),
                    nullable: false,
                    primary_key: true,
                    auto_increment: false,
                    generated: false,
                    comment: String::new(),
                },
                ColumnInfo {
                    name: "name".to_string(),
                    data_type: "varchar".to_string(),
                    nullable: true,
                    primary_key: false,
                    auto_increment: false,
                    generated: false,
                    comment: String::new(),
                },
            ],
            rows: vec![vec![
                CellValue::Int(1),
                CellValue::Text("alice".to_string()),
            ]],
            rows_affected: 0,
            has_result_set: true,
            last_insert_id: None,
        };
        let lines = format_result(&result, Duration::from_millis(5));
        assert_eq!(lines[0], "+----+-------+");
        assert_eq!(lines[1], "| id | name  |");
        assert_eq!(lines[2], "+----+-------+");
        assert_eq!(lines[3], "| 1  | alice |");
        assert_eq!(lines[4], "+----+-------+");
        assert_eq!(lines[5], "1 row(s) in set");
        assert_eq!(lines[6], "(0.005 sec)");
    }

    #[test]
    fn completion_accept_replaces_only_the_typed_fragment() {
        let completion = CliCompletionState {
            prefix_start: "SELECT * FROM ".len(),
            items: vec![
                CliCompletionItem {
                    label: "orders".to_string(),
                    detail: String::new(),
                },
                CliCompletionItem {
                    label: "orders_archive".to_string(),
                    detail: String::new(),
                },
            ],
            selected: 0,
        };
        assert_eq!(
            completion.accept_text("SELECT * FROM ord", None).as_deref(),
            Some("SELECT * FROM orders")
        );
        assert_eq!(
            completion
                .accept_text("SELECT * FROM ord", Some(1))
                .as_deref(),
            Some("SELECT * FROM orders_archive")
        );
        assert_eq!(
            completion
                .accept_text("SELECT * FROM ord", Some(99))
                .as_deref(),
            Some("SELECT * FROM orders_archive"),
            "an out-of-range mouse row clamps to the last candidate"
        );
    }

    #[gpui_kit::test]
    fn long_and_wide_output_scrolls_instead_of_wrapping(cx: &mut gpui::TestAppContext) {
        use gpui::{AppContext, VisualTestContext, size};
        use rustgrid_core::{ConnectionProfile, DriverId, DriverRegistry};
        use rustgrid_postgresql::PostgresDriver;
        use std::sync::Arc;

        let path = std::env::temp_dir().join(format!(
            "rustgrid-cli-scroll-{}-{}",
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
        let query_id = 9;
        app.update(cx, |app, cx| {
            app.connections.push(ConnectionNode {
                profile: ConnectionProfile {
                    id: "cli-test".into(),
                    name: "cli-test".into(),
                    driver: DriverId::new("postgresql"),
                    host: "localhost".into(),
                    port: 5432,
                    username: "postgres".into(),
                    database: Some("appdb".into()),
                    options: Default::default(),
                    settings: Default::default(),
                },
                password: None,
                password_saved: false,
                status: ConnectionStatus::Disconnected,
                databases: Loadable::Loaded(Vec::new()),
                expanded: true,
            });
            let input = app.new_cli_input(query_id, cx);
            let wide = format!("+{}+", "0123456789abcdefghij".repeat(12));
            let mut lines: Vec<String> = std::iter::repeat_n(wide, 120).collect();
            lines.push("| final row |".to_string());
            let mut tab = QueryTab::new(query_id);
            tab.connection_index = Some(0);
            tab.database = Some("appdb".to_string());
            tab.cli = Some(CliTabState::new(lines));
            app.queries.push(tab);
            app.active_query = Some(0);
            app.cli_inputs.insert(query_id, input);
        });
        let (handle, _) = crate::app::open_test_window(cx, size(px(420.), px(280.)), app.clone());
        let mut cx = VisualTestContext::from_window(handle, cx);
        for _ in 0..2 {
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        }
        cx.run_until_parked();
        cx.update(|_window, cx| {
            let cli = app.read(cx).queries[0].cli.as_ref().unwrap();
            assert!(
                cli.scroll.max_offset().y > px(0.0),
                "long output should scroll vertically, got {:?}",
                cli.scroll.max_offset()
            );
            assert!(
                cli.output_scroll.max_offset().x > px(0.0),
                "wide output should scroll horizontally, got {:?}",
                cli.output_scroll.max_offset()
            );
        });

        // A vertical wheel over the wide output must only scroll vertically; before the
        // axis-restricted horizontal viewport existed, gpui mapped delta.y onto delta.x here.
        let scroll_position = cx.update(|_window, cx| {
            app.read(cx).queries[0]
                .cli
                .as_ref()
                .unwrap()
                .scroll
                .bounds()
                .center()
        });
        cx.simulate_event(gpui::ScrollEvent {
            position: scroll_position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.0), px(-40.0))),
            ..Default::default()
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.update(|_window, cx| {
            let cli = app.read(cx).queries[0].cli.as_ref().unwrap();
            assert_eq!(
                cli.output_scroll.offset().x,
                px(0.0),
                "vertical wheel must not shift wide output sideways"
            );
            assert_ne!(
                cli.scroll.offset().y,
                px(0.0),
                "vertical wheel should still scroll the scrollback"
            );
        });
        let _ = std::fs::remove_dir_all(path);
    }

    #[gpui_kit::test]
    fn running_statement_stays_in_prompt_until_result_then_focuses_new_prompt(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{AppContext, VisualTestContext, size};
        use rustgrid_core::{
            Connection, ConnectionConfig, ConnectionProfile, Driver, DriverId, DriverRegistry,
        };
        use rustgrid_sqlite::SqliteDriver;
        use std::sync::Arc;

        cx.executor().allow_parking();
        let dir = std::env::temp_dir().join(format!(
            "rustgrid-cli-running-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("cli.db");
        std::fs::File::create(&db_path).expect("create test database file");
        let connection_config = ConnectionConfig {
            driver: DriverId::new("sqlite"),
            host: String::new(),
            port: 0,
            username: String::new(),
            password: None,
            database: Some(db_path.to_string_lossy().into_owned()),
            options: Default::default(),
            settings: Default::default(),
        };
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let connection: Arc<dyn Connection> = Arc::from(
            tokio
                .block_on(async {
                    Ok::<_, rustgrid_core::Error>(
                        SqliteDriver::new()
                            .connect(&connection_config)
                            .await
                            .expect("connect sqlite"),
                    )
                })
                .expect("sqlite connection"),
        );
        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(SqliteDriver::new()));
        let config = Arc::new(ConfigStore::with_root(&dir));
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| AppView::new(Arc::new(registry), config, Arc::new(Runtime::new()), cx))
        });
        let query_id = 11;
        let input = app.update(cx, |app, cx| {
            app.connections.push(ConnectionNode {
                profile: ConnectionProfile {
                    id: "cli-test".into(),
                    name: "cli-test".into(),
                    driver: DriverId::new("sqlite"),
                    host: String::new(),
                    port: 0,
                    username: String::new(),
                    database: Some("main".into()),
                    options: Default::default(),
                    settings: Default::default(),
                },
                password: None,
                password_saved: false,
                status: ConnectionStatus::Connected(connection),
                databases: Loadable::Loaded(Vec::new()),
                expanded: true,
            });
            let input = app.new_cli_input(query_id, cx);
            let mut tab = QueryTab::new(query_id);
            tab.connection_index = Some(0);
            tab.database = Some("main".to_string());
            tab.cli = Some(CliTabState::new(vec!["welcome".to_string()]));
            app.queries.push(tab);
            app.active_query = Some(0);
            app.cli_inputs.insert(query_id, input.clone());
            input
        });
        let (handle, _) = crate::app::open_test_window(cx, size(px(700.), px(400.)), app.clone());
        let mut cx = VisualTestContext::from_window(handle, cx);
        let draw = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        };
        draw(&mut cx);
        input.update(&mut cx, |input, cx| {
            input.set_text("SELECT 1 AS v", cx);
        });
        draw(&mut cx);

        // Submit without pumping the runtime: the statement stays in the prompt field, is
        // read-only and no echo/result line has been appended yet.
        app.update(&mut cx, |app, cx| {
            app.submit_cli_by_id(query_id, cx);
            let cli = app.queries[0].cli.as_ref().unwrap();
            assert!(cli.running, "query is running");
            assert_eq!(
                cli.lines.len(),
                1,
                "the submitted statement must stay on the current line while running"
            );
            let input = app.cli_inputs.get(&query_id).unwrap();
            assert_eq!(
                input.read(cx).current_text(cx).as_deref(),
                Some("SELECT 1 AS v"),
                "the current statement stays in the prompt field"
            );
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            cx.run_until_parked();
            draw(&mut cx);
            let running =
                cx.update(|_window, cx| app.read(cx).queries[0].cli.as_ref().unwrap().running);
            if !running {
                break;
            }
            assert!(Instant::now() < deadline, "timed out waiting for the query");
            std::thread::sleep(Duration::from_millis(10));
        }
        draw(&mut cx);
        draw(&mut cx);

        cx.update(|window, cx| {
            let app_ref = app.read(cx);
            let cli = app_ref.queries[0].cli.as_ref().unwrap();
            assert!(!cli.running);
            assert!(
                cli.lines.len() > 2,
                "echo and result are appended after completion: {:?}",
                cli.lines
            );
            assert_eq!(cli.lines[1], "main> SELECT 1 AS v");
            assert!(
                cli.lines
                    .iter()
                    .any(|line| line.contains("1 row(s) in set")),
                "result summary is shown: {:?}",
                cli.lines
            );
            assert!(!app_ref.query_focus_pending, "the focus pass ran");
            let input = app_ref.cli_inputs.get(&query_id).unwrap();
            assert_eq!(
                input.read(cx).current_text(cx).as_deref(),
                Some(""),
                "the next prompt is cleared after completion"
            );
            assert!(
                input.read(cx).is_focused(window, cx),
                "the new prompt receives focus automatically"
            );
        });
        drop(tokio);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[gpui_kit::test]
    fn completion_popup_scroll_stays_inside_the_popup(cx: &mut gpui::TestAppContext) {
        use gpui::{AppContext, VisualTestContext, point, size};
        use rustgrid_core::{ConnectionProfile, DriverId, DriverRegistry};
        use rustgrid_postgresql::PostgresDriver;
        use std::sync::Arc;

        let path = std::env::temp_dir().join(format!(
            "rustgrid-cli-completion-scroll-{}-{}",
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
        let query_id = 17;
        let input = app.update(cx, |app, cx| {
            app.connections.push(ConnectionNode {
                profile: ConnectionProfile {
                    id: "cli-test".into(),
                    name: "cli-test".into(),
                    driver: DriverId::new("postgresql"),
                    host: "localhost".into(),
                    port: 5432,
                    username: "postgres".into(),
                    database: Some("appdb".into()),
                    options: Default::default(),
                    settings: Default::default(),
                },
                password: None,
                password_saved: false,
                status: ConnectionStatus::Disconnected,
                databases: Loadable::Loaded(Vec::new()),
                expanded: true,
            });
            {
                let mut catalog = app.completion_catalog.write().expect("catalog lock");
                catalog.tables.insert(
                    (0, "appdb".to_string()),
                    (0..20).map(|index| format!("orders_{index:02}")).collect(),
                );
            }
            let input = app.new_cli_input(query_id, cx);
            let lines: Vec<String> = (0..80).map(|index| format!("row {index}")).collect();
            let mut tab = QueryTab::new(query_id);
            tab.connection_index = Some(0);
            tab.database = Some("appdb".to_string());
            tab.cli = Some(CliTabState::new(lines));
            app.queries.push(tab);
            app.active_query = Some(0);
            app.cli_inputs.insert(query_id, input.clone());
            input
        });
        let (handle, _) = crate::app::open_test_window(cx, size(px(800.), px(500.)), app.clone());
        let mut cx = VisualTestContext::from_window(handle, cx);
        let draw = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        };
        draw(&mut cx);
        cx.update(|window, cx| {
            input.update(cx, |input, cx| input.focus_state(window, cx));
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
        cx.simulate_input("SELECT * FROM ");
        draw(&mut cx);
        cx.simulate_keystrokes("tab");
        draw(&mut cx);
        draw(&mut cx);
        cx.update(|_window, cx| {
            let cli = app.read(cx).queries[0].cli.as_ref().unwrap();
            let slightly_above_bottom = -cli.scroll.max_offset().y + px(40.0);
            cli.scroll.set_offset(point(px(0.0), slightly_above_bottom));
        });
        draw(&mut cx);
        let (popup_center, list_max, outer_before) = cx.update(|_window, cx| {
            let cli = app.read(cx).queries[0].cli.as_ref().unwrap();
            (
                cli.completion_scroll.bounds().center(),
                cli.completion_scroll.max_offset().y,
                cli.scroll.offset().y,
            )
        });
        assert!(list_max > px(0.0), "popup list must be scrollable");
        cx.simulate_mouse_move(popup_center, None, gpui::Modifiers::default());
        cx.simulate_event(gpui::ScrollEvent {
            position: popup_center,
            delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-40.0))),
            ..Default::default()
        });
        draw(&mut cx);
        cx.update(|_window, cx| {
            let cli = app.read(cx).queries[0].cli.as_ref().unwrap();
            assert!(
                cli.completion_scroll.offset().y < px(0.0),
                "the popup list should scroll under the wheel"
            );
            assert_eq!(
                cli.scroll.offset().y,
                outer_before,
                "scrolling the popup must not move the console scrollback"
            );
        });
        let _ = std::fs::remove_dir_all(path);
    }

    #[gpui_kit::test]
    fn enter_returns_to_prompt_after_scrolling_up(cx: &mut gpui::TestAppContext) {
        use gpui::{AppContext, VisualTestContext, point, size};
        use rustgrid_core::{ConnectionProfile, DriverId, DriverRegistry};
        use rustgrid_postgresql::PostgresDriver;
        use std::sync::Arc;

        let path = std::env::temp_dir().join(format!(
            "rustgrid-cli-enter-scroll-{}-{}",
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
        let query_id = 13;
        let input = app.update(cx, |app, cx| {
            app.connections.push(ConnectionNode {
                profile: ConnectionProfile {
                    id: "cli-test".into(),
                    name: "cli-test".into(),
                    driver: DriverId::new("postgresql"),
                    host: "localhost".into(),
                    port: 5432,
                    username: "postgres".into(),
                    database: Some("appdb".into()),
                    options: Default::default(),
                    settings: Default::default(),
                },
                password: None,
                password_saved: false,
                status: ConnectionStatus::Disconnected,
                databases: Loadable::Loaded(Vec::new()),
                expanded: true,
            });
            let input = app.new_cli_input(query_id, cx);
            let lines: Vec<String> = (0..80)
                .map(|index| format!("row {index} {}", "x".repeat(240)))
                .collect();
            let mut tab = QueryTab::new(query_id);
            tab.connection_index = Some(0);
            tab.database = Some("appdb".to_string());
            tab.cli = Some(CliTabState::new(lines));
            app.queries.push(tab);
            app.active_query = Some(0);
            app.cli_inputs.insert(query_id, input.clone());
            input
        });
        let (handle, _) = crate::app::open_test_window(cx, size(px(700.), px(280.)), app.clone());
        let mut cx = VisualTestContext::from_window(handle, cx);
        let draw = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        };
        draw(&mut cx);
        cx.update(|window, cx| {
            input.update(cx, |input, cx| input.focus_state(window, cx));
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
        let (max_y, max_x) = cx.update(|_window, cx| {
            let app_ref = app.read(cx);
            let cli = app_ref.queries[0].cli.as_ref().unwrap();
            cli.scroll.set_offset(point(px(0.0), px(0.0)));
            (cli.scroll.max_offset().y, cli.output_scroll.max_offset().x)
        });
        assert!(max_y > px(0.0), "output must be tall enough to scroll");
        assert!(
            max_x > px(0.0),
            "output must be wide enough to scroll sideways"
        );
        draw(&mut cx);
        cx.update(|_window, cx| {
            let cli = app.read(cx).queries[0].cli.as_ref().unwrap();
            assert_eq!(
                cli.scroll.offset().y,
                px(0.0),
                "view is scrolled to the top"
            );
            cli.output_scroll.set_offset(point(-max_x, px(0.0)));
        });

        // Empty input + Enter: do not submit anything, but return the viewport to the prompt.
        cx.simulate_keystrokes("enter");
        draw(&mut cx);
        cx.update(|window, cx| {
            let app_ref = app.read(cx);
            let cli = app_ref.queries[0].cli.as_ref().unwrap();
            assert_eq!(
                cli.scroll.offset().y,
                -max_y,
                "Enter scrolls the viewport back to the prompt at the bottom"
            );
            assert_eq!(
                cli.output_scroll.offset().x,
                px(0.0),
                "Enter also resets the horizontal scrollbar to the far left"
            );
            assert!(
                app_ref
                    .cli_inputs
                    .get(&query_id)
                    .unwrap()
                    .read(cx)
                    .is_focused(window, cx),
                "the prompt input keeps focus"
            );
        });

        // Move key focus elsewhere (as after clicking a link/sidebar/list), scroll back up and
        // sideways, click inside the command-line output, then press Enter: the click must give
        // the prompt the keyboard focus so Enter returns to the bottom-left prompt.
        let other_focus = cx.update(|_window, cx| app.read(cx).query_focus.clone());
        cx.update(|window, cx| {
            let app_ref = app.read(cx);
            let cli = app_ref.queries[0].cli.as_ref().unwrap();
            cli.scroll.set_offset(point(px(0.0), px(0.0)));
            cli.output_scroll.set_offset(point(-max_x, px(0.0)));
            window.focus(&other_focus, cx);
        });
        draw(&mut cx);
        let click_position = cx.update(|_window, cx| {
            app.read(cx).queries[0]
                .cli
                .as_ref()
                .unwrap()
                .scroll
                .bounds()
                .center()
        });
        cx.simulate_mouse_move(click_position, None, gpui::Modifiers::default());
        cx.simulate_mouse_down(
            click_position,
            MouseButton::Left,
            gpui::Modifiers::default(),
        );
        cx.simulate_mouse_up(
            click_position,
            MouseButton::Left,
            gpui::Modifiers::default(),
        );
        draw(&mut cx);
        cx.update(|window, cx| {
            assert!(
                app.read(cx)
                    .cli_inputs
                    .get(&query_id)
                    .unwrap()
                    .read(cx)
                    .is_focused(window, cx),
                "clicking the command-line pane hands focus back to the prompt"
            );
        });
        cx.simulate_keystrokes("enter");
        draw(&mut cx);
        cx.update(|_window, cx| {
            let cli = app.read(cx).queries[0].cli.as_ref().unwrap();
            assert_eq!(
                cli.scroll.offset().y,
                -max_y,
                "Enter after clicking the pane returns to the bottom prompt"
            );
            assert_eq!(
                cli.output_scroll.offset().x,
                px(0.0),
                "Enter after clicking the pane also resets horizontal scroll"
            );
        });
        let _ = std::fs::remove_dir_all(path);
    }

    #[gpui_kit::test]
    fn tab_opens_completions_and_enter_only_accepts_candidate(cx: &mut gpui::TestAppContext) {
        use gpui::{AppContext, VisualTestContext, size};
        use rustgrid_core::{ConnectionProfile, DriverId, DriverRegistry};
        use rustgrid_postgresql::PostgresDriver;
        use std::sync::Arc;

        let path = std::env::temp_dir().join(format!(
            "rustgrid-cli-keys-{}-{}",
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
        let query_id = 7;
        let input = app.update(cx, |app, cx| {
            app.connections.push(ConnectionNode {
                profile: ConnectionProfile {
                    id: "cli-test".into(),
                    name: "cli-test".into(),
                    driver: DriverId::new("postgresql"),
                    host: "localhost".into(),
                    port: 5432,
                    username: "postgres".into(),
                    database: Some("appdb".into()),
                    options: Default::default(),
                    settings: Default::default(),
                },
                password: None,
                password_saved: false,
                status: ConnectionStatus::Disconnected,
                databases: Loadable::Loaded(Vec::new()),
                expanded: true,
            });
            {
                let mut catalog = app.completion_catalog.write().expect("catalog lock");
                let mut tables = vec!["orders".to_string(), "orders_archive".to_string()];
                for index in 0..12 {
                    tables.push(format!("orders_{index:02}"));
                }
                catalog.tables.insert((0, "appdb".to_string()), tables);
                catalog.columns.insert(
                    (0, "appdb".to_string(), "orders".to_string()),
                    vec![
                        ("id".to_string(), "bigint".to_string(), String::new()),
                        (
                            "updated_at".to_string(),
                            "datetime".to_string(),
                            String::new(),
                        ),
                    ],
                );
            }
            let input = app.new_cli_input(query_id, cx);
            let mut tab = QueryTab::new(query_id);
            tab.connection_index = Some(0);
            tab.database = Some("appdb".to_string());
            tab.cli = Some(CliTabState::new(vec!["welcome".to_string()]));
            app.queries.push(tab);
            app.active_query = Some(0);
            app.cli_inputs.insert(query_id, input.clone());
            input
        });
        let (handle, _) = crate::app::open_test_window(cx, size(px(900.), px(600.)), app.clone());
        let mut cx = VisualTestContext::from_window(handle, cx);
        let draw = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        };
        draw(&mut cx);
        cx.update(|window, cx| {
            input.update(cx, |input, cx| input.focus_state(window, cx));
            let _ = window.draw(cx);
        });
        cx.run_until_parked();

        let selected_label = |cx: &mut VisualTestContext| {
            cx.update(|_window, cx| {
                let app = app.read(cx);
                app.queries[0]
                    .cli
                    .as_ref()
                    .and_then(|cli| cli.completion.as_ref())
                    .and_then(|completion| completion.items.get(completion.selected))
                    .map(|item| item.label.clone())
            })
        };
        let completion_len = |cx: &mut VisualTestContext| {
            cx.update(|_window, cx| {
                let app = app.read(cx);
                app.queries[0]
                    .cli
                    .as_ref()
                    .and_then(|cli| cli.completion.as_ref())
                    .map_or(0, |completion| completion.items.len())
            })
        };
        let input_text = |cx: &mut VisualTestContext| {
            cx.update(|_window, cx| input.read(cx).current_text(cx).unwrap_or_default())
        };

        // Typing at a clause boundary (trailing space) keeps the auto popup closed; Tab summons
        // context completions instead of moving focus.
        cx.simulate_input("SELECT * FROM ");
        draw(&mut cx);
        assert_eq!(input_text(&mut cx), "SELECT * FROM ");
        assert_eq!(
            completion_len(&mut cx),
            0,
            "trailing space hides auto popup"
        );
        cx.simulate_keystrokes("tab");
        draw(&mut cx);
        assert!(
            completion_len(&mut cx) >= 2,
            "Tab opens the completion popup"
        );
        let accepted = selected_label(&mut cx).expect("a highlighted candidate");
        cx.simulate_keystrokes("tab");
        draw(&mut cx);
        assert_eq!(input_text(&mut cx), format!("SELECT * FROM {accepted}"));
        assert_eq!(completion_len(&mut cx), 0, "accepting closes the popup");

        // Continue with a column prefix. Enter with the popup open only inserts the candidate:
        // no SQL is sent and the command line is not submitted.
        cx.simulate_input(" WHERE up");
        draw(&mut cx);
        let lines_before =
            cx.update(|_window, cx| app.read(cx).queries[0].cli.as_ref().unwrap().lines.len());
        assert!(
            completion_len(&mut cx) >= 1,
            "column completion is open before Enter"
        );
        let column = selected_label(&mut cx).expect("a highlighted column");
        cx.simulate_keystrokes("enter");
        draw(&mut cx);
        draw(&mut cx);
        cx.run_until_parked();
        assert!(
            input_text(&mut cx).ends_with(&column),
            "Enter accepted the completion: {}",
            input_text(&mut cx)
        );
        assert_eq!(completion_len(&mut cx), 0, "Enter closed the popup");
        cx.update(|_window, cx| {
            let cli = app.read(cx).queries[0].cli.as_ref().unwrap();
            assert_eq!(
                cli.lines.len(),
                lines_before,
                "Enter on the popup must not execute SQL"
            );
            assert!(!cli.running);
        });

        // A second Enter, with the popup gone, does submit the line (the disconnected test
        // connection reports the error into the scrollback).
        cx.simulate_keystrokes("enter");
        draw(&mut cx);
        draw(&mut cx);
        cx.run_until_parked();
        cx.update(|_window, cx| {
            let cli = app.read(cx).queries[0].cli.as_ref().unwrap();
            assert_eq!(cli.lines.len(), lines_before + 1, "second Enter submits");
            assert!(cli.lines.last().unwrap().contains("ERROR"));
        });
        let _ = std::fs::remove_dir_all(path);
    }

    #[gpui_kit::test]
    fn cli_prompt_completion_tracks_catalog_selection_and_cancel(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        use rustgrid_core::{ConnectionProfile, DriverId, DriverRegistry};
        use rustgrid_postgresql::PostgresDriver;
        use std::sync::Arc;

        let path = std::env::temp_dir().join(format!(
            "rustgrid-cli-completion-{}-{}",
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
            app.connections.push(ConnectionNode {
                profile: ConnectionProfile {
                    id: "cli-test".into(),
                    name: "cli-test".into(),
                    driver: DriverId::new("postgresql"),
                    host: "localhost".into(),
                    port: 5432,
                    username: "postgres".into(),
                    database: Some("appdb".into()),
                    options: Default::default(),
                    settings: Default::default(),
                },
                password: None,
                password_saved: false,
                status: ConnectionStatus::Disconnected,
                databases: Loadable::Loaded(Vec::new()),
                expanded: true,
            });
            {
                let mut catalog = app.completion_catalog.write().expect("catalog lock");
                catalog.tables.insert(
                    (0, "appdb".to_string()),
                    vec!["orders".to_string(), "orders_archive".to_string()],
                );
                catalog.columns.insert(
                    (0, "appdb".to_string(), "orders".to_string()),
                    vec![
                        ("id".to_string(), "bigint".to_string(), String::new()),
                        (
                            "updated_at".to_string(),
                            "datetime".to_string(),
                            String::new(),
                        ),
                    ],
                );
            }
            let query_id = 7;
            let mut tab = QueryTab::new(query_id);
            tab.connection_index = Some(0);
            tab.database = Some("appdb".to_string());
            tab.cli = Some(CliTabState::new(Vec::new()));
            app.queries.push(tab);
            app.active_query = Some(0);

            app.cli_input_changed(query_id, "SELECT * FROM ord", cx);
            let completion = app.queries[0]
                .cli
                .as_ref()
                .and_then(|cli| cli.completion.as_ref())
                .expect("table completion popup");
            assert_eq!(completion.prefix_start, "SELECT * FROM ".len());
            assert!(
                completion
                    .items
                    .iter()
                    .any(|item| item.label == "orders_archive"),
                "typing `ord` offers matching tables"
            );
            let count = completion.items.len();
            assert!(
                count > 8,
                "completion keeps the full ranked list instead of a fixed 8-item limit"
            );

            app.cli_history_step(query_id, true, cx);
            assert_eq!(
                app.queries[0]
                    .cli
                    .as_ref()
                    .unwrap()
                    .completion
                    .as_ref()
                    .unwrap()
                    .selected,
                1 % count,
                "Down moves the highlighted candidate"
            );
            app.cli_history_step(query_id, false, cx);
            assert_eq!(
                app.queries[0]
                    .cli
                    .as_ref()
                    .unwrap()
                    .completion
                    .as_ref()
                    .unwrap()
                    .selected,
                0,
                "Up wraps back to the first candidate"
            );

            app.cli_cancel_completion(query_id, cx);
            assert!(
                app.queries[0].cli.as_ref().unwrap().completion.is_none(),
                "Esc clears the popup"
            );

            app.cli_input_changed(query_id, "SELECT * FROM orders WHERE up", cx);
            let completion = app.queries[0]
                .cli
                .as_ref()
                .and_then(|cli| cli.completion.as_ref())
                .expect("column completion popup");
            assert_eq!(completion.prefix_start, "SELECT * FROM orders WHERE ".len());
            assert!(
                completion
                    .items
                    .iter()
                    .any(|item| item.label == "updated_at"),
                "typing `up` after a referenced table offers its columns"
            );

            app.cli_input_changed(query_id, "SELECT * FROM ord ", cx);
            assert!(
                app.queries[0].cli.as_ref().unwrap().completion.is_none(),
                "a trailing space hides the popup"
            );
        });
        let _ = std::fs::remove_dir_all(path);
    }
}
