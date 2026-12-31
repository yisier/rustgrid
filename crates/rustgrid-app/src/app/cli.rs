//! The database command-line interface window (Navicat-style 命令行界面).
//!
//! Opened from the connection/database context menu. The window is a small REPL: each line is
//! executed with `Connection::execute_query` against the selected database, and the result is
//! printed as an ASCII table. The query runs on the app's tokio runtime so the UI stays responsive.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::base::SelectableText;
use rustgrid_core::QueryResult;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::*;

/// Limit rows and cell width so a `SELECT *` on a huge table cannot freeze the terminal.
const CLI_MAX_ROWS: usize = 1000;
const CLI_MAX_CELL_WIDTH: usize = 80;

pub(super) struct CliWindow {
    runtime: Arc<Runtime>,
    theme: Theme,
    connection: Arc<dyn Connection>,
    connection_name: String,
    database: Option<String>,
    focus: FocusHandle,
    input: Entity<TextInput>,
    lines: Vec<String>,
    scroll: ScrollHandle,
    running: bool,
}

impl CliWindow {
    pub(super) fn new(
        connection: Arc<dyn Connection>,
        connection_name: String,
        database: Option<String>,
        runtime: Arc<Runtime>,
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let weak = cx.weak_entity();
        let placeholder: SharedString = t!("cli.placeholder").to_string().into();
        let input = cx.new(|cx| {
            TextInput::new(
                theme,
                String::new(),
                TextInputOptions {
                    placeholder,
                    ..TextInputOptions::default()
                },
                cx,
            )
            .on_submit(Rc::new(move |window, cx| {
                let _ = weak.update(cx, |cli, cx| cli.submit(window, cx));
            }))
            .on_cancel(Rc::new(|window, _cx| window.remove_window()))
        });
        let connection_label = match database.as_deref() {
            Some(database) if !database.is_empty() => {
                format!("{connection_name} / {database}")
            }
            _ => connection_name.clone(),
        };
        let lines = vec![t!("cli.welcome", connection = connection_label).to_string()];
        Self {
            runtime,
            theme,
            connection,
            connection_name,
            database,
            focus: cx.focus_handle(),
            input,
            lines,
            scroll: ScrollHandle::new(),
            running: false,
        }
    }

    fn prompt(&self) -> String {
        match self.database.as_deref() {
            Some(database) if !database.is_empty() => format!("{database}> "),
            _ => "sql> ".to_string(),
        }
    }

    fn title(&self) -> String {
        let title = t!("main.command_line").to_string();
        match self.database.as_deref() {
            Some(database) if !database.is_empty() => {
                format!("{} - {database} - {title}", self.connection_name)
            }
            _ => format!("{} - {title}", self.connection_name),
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(text) = self.input.read(cx).current_text(cx) else {
            return;
        };
        let sql = text.trim().to_string();
        if sql.is_empty() || self.running {
            return;
        }
        self.input
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        if matches!(sql.to_ascii_lowercase().as_str(), "exit" | "quit" | "\\q") {
            window.remove_window();
            return;
        }
        let prompt = self.prompt();
        self.lines.push(format!("{prompt}{sql}"));
        self.running = true;
        self.scroll.scroll_to_bottom();
        cx.notify();

        let connection = self.connection.clone();
        let database = self.database.clone();
        let runtime = self.runtime.clone();
        let started = Instant::now();
        cx.spawn(async move |this, cx| {
            let task_database = database.clone();
            let task_sql = sql.clone();
            let result = runtime
                .spawn(async move {
                    connection
                        .execute_query(task_database.as_deref(), &task_sql)
                        .await
                })
                .await;
            let elapsed = started.elapsed();
            let _ = this.update(cx, |cli, cx| {
                cli.running = false;
                match result {
                    Ok(Ok(result)) => cli.lines.extend(format_result(&result, elapsed)),
                    Ok(Err(error)) => cli
                        .lines
                        .push(format!("ERROR {}", super::widgets::error_text(&error))),
                    Err(error) => cli.lines.push(format!(
                        "ERROR {}",
                        super::widgets::error_text(&Error::other(error))
                    )),
                }
                cli.scroll.scroll_to_bottom();
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for CliWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let radii = ui::window_radii(window, cx);
        let title = self.title();
        let prompt = self.prompt();
        let output = self.lines.join("\n");
        div()
            .id("cli-window")
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme.editor_bg))
            .rounded_tl(radii.top_left)
            .rounded_tr(radii.top_right)
            .rounded_bl(radii.bottom_left)
            .rounded_br(radii.bottom_right)
            .text_color(rgb(theme.text))
            .text_size(px(12.5))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_this, event: &KeyDownEvent, window, _cx| {
                if event.keystroke.key == "escape" {
                    window.remove_window();
                }
            }))
            .child(ui::window_title_bar(title, theme, None))
            .child(
                div()
                    .id("cli-output")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .p_3()
                    .child(
                        div()
                            .w_full()
                            .cursor_text()
                            .text_size(px(12.0))
                            .text_color(rgb(theme.text))
                            .child(SelectableText::new("cli-output-text", output)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .flex_none()
                    .bg(rgb(theme.toolbar_bg))
                    .border_t_1()
                    .border_color(rgb(theme.border))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.0))
                            .text_color(rgb(theme.text_muted))
                            .child(prompt),
                    )
                    .child(div().flex_1().h(px(24.0)).child(self.input.clone()))
                    .when(self.running, |row| {
                        row.child(
                            div()
                                .flex_none()
                                .text_size(px(11.5))
                                .text_color(rgb(theme.text_muted))
                                .child(t!("cli.running").to_string()),
                        )
                    }),
            )
    }
}

impl AppView {
    /// Open the command-line interface for a database (or a connection's default database).
    pub(super) fn open_command_line(
        &mut self,
        connection_index: usize,
        database_index: Option<usize>,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(connection) = self.connection_arc(connection_index) else {
            self.error_dialog = Some(t!("sqlfile.not_connected").to_string());
            cx.notify();
            return;
        };
        let connection_name = self
            .connections
            .get(connection_index)
            .map(|node| node.profile.name.clone())
            .unwrap_or_default();
        let database = match database_index {
            Some(database_index) => self.database_name(connection_index, database_index),
            None => self.default_query_database(connection_index, cx),
        }
        .filter(|name| !name.is_empty());
        let theme = self.theme;
        let runtime = self.runtime.clone();
        let view =
            cx.new(|cx| CliWindow::new(connection, connection_name, database, runtime, theme, cx));
        let title = view.read(cx).title();
        let weak = cx.weak_entity();
        cx.defer(move |cx: &mut App| {
            let Some(_app) = weak.upgrade() else {
                return;
            };
            let bounds = Bounds::centered(None, size(px(900.0), px(560.0)), cx);
            let view = view.clone();
            let opened = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..ui::window_options(title)
                },
                move |window, cx| {
                    #[cfg(target_os = "windows")]
                    crate::win_resize::install(window);
                    window.activate_window();
                    let input = view.read(cx).input.clone();
                    let root = cx.new(|cx| gpui_kit::component::Root::new(view, window, cx));
                    input.update(cx, |input, cx| input.focus_state(window, cx));
                    root
                },
            );
            store_opened_window(weak.clone(), opened, cx, |_app, _handle| {});
        });
        cx.notify();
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
}
