//! The grid's 列列表 quick picker: a searchable list of the columns the grid currently shows,
//! opened with the `grid.columns` shortcut (also available on query results).
//!
//! Unlike 字段筛选 this popup never changes the layout: clicking a row, or moving with Up/Down and
//! pressing Enter, selects that whole column and scrolls it into view, then hands the keyboard back
//! to the grid. It is a navigation aid for wide tables and ad-hoc query results.

use super::grid_fields::field_matches;
use super::*;

/// The popup's width.
const GRID_COLUMNS_POPUP_WIDTH: f32 = 300.0;
/// One column row's height.
const GRID_COLUMNS_ROW_HEIGHT: f32 = 26.0;
/// The tallest the column list grows before it scrolls.
const GRID_COLUMNS_LIST_MAX_HEIGHT: f32 = 320.0;
/// Header, search box, footer and padding around the list (for clamping inside a short pane).
const GRID_COLUMNS_CHROME_HEIGHT: f32 = 96.0;
/// Deferred paint priorities of the picker's click-away backdrop and panel (below the 字段筛选
/// popup, which the two never show at the same time).
const GRID_COLUMNS_BACKDROP_PRIORITY: usize = 94;
const GRID_COLUMNS_POPUP_PRIORITY: usize = 95;

/// The visible columns whose name or comment matches `needle` (already lowercased), as display
/// column indices into `columns`.
pub(super) fn filtered_column_indices(
    columns: &[ColumnInfo],
    visible: usize,
    needle: &str,
) -> Vec<usize> {
    columns
        .iter()
        .take(visible)
        .enumerate()
        .filter(|(_, column)| field_matches(&column.name, &single_line(&column.comment), needle))
        .map(|(index, _)| index)
        .collect()
}

/// The highlighted row after an Up (`down == false`) or Down press over `count` matching columns:
/// clamped to the list ends, and back to zero when the list is empty.
pub(super) fn moved_active(active: usize, count: usize, down: bool) -> usize {
    if count == 0 {
        return 0;
    }
    let last = count - 1;
    let active = active.min(last);
    if down {
        (active + 1).min(last)
    } else {
        active.saturating_sub(1)
    }
}

/// The popup's search field. Built with the grid (not on the first render) because its callbacks
/// update the grid's context.
pub(super) fn make_columns_search_input(
    theme: Theme,
    weak: WeakEntity<GridView>,
    cx: &mut Context<'_, GridView>,
) -> Entity<TextInput> {
    let options = TextInputOptions {
        placeholder: t!("grid.columns_search").to_string().into(),
        icon: Some("icons/search.svg"),
        clearable: true,
        text_size: Some(12.0),
        size: Some(gpui_kit::component::Size::XSmall),
        ..Default::default()
    };
    let change = weak.clone();
    let submit = weak.clone();
    let cancel = weak.clone();
    let arrow = weak;
    cx.new(move |cx| {
        TextInput::new(theme, "", options, cx)
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = change.update(cx, |grid, cx| {
                    grid.columns_search = text.to_string();
                    grid.columns_active = 0;
                    grid.columns_scroll.set_offset(Point::default());
                    cx.notify();
                });
            }))
            .on_submit(Rc::new(move |window, cx| {
                let _ = submit.update(cx, |grid, cx| grid.columns_jump_active(window, cx));
            }))
            .on_cancel(Rc::new(move |window, cx| {
                // Escape closes the picker and hands the keyboard back to the grid.
                let _ = cancel.update(cx, |grid, cx| {
                    grid.close_grid_columns(cx);
                    window.focus(&grid.focus, cx);
                });
            }))
            .on_arrow(Rc::new(move |down, _window, cx| {
                let _ = arrow.update(cx, |grid, cx| grid.columns_move_active(down, cx));
            }))
    })
}

impl GridView {
    /// The visible columns matching the picker's search text, in display order.
    pub(super) fn columns_matching(&self) -> Vec<usize> {
        let needle = self.columns_search.trim().to_lowercase();
        filtered_column_indices(&self.state.columns, self.state.visible_columns, &needle)
    }

    /// The `grid.columns` shortcut: open the 列列表 picker (or close it when already open).
    pub(super) fn toggle_columns_popup(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.columns_open {
            self.close_grid_columns(cx);
            window.focus(&self.focus, cx);
            return;
        }
        if self.state.visible_columns == 0 || self.document_view_active() {
            return;
        }
        if self.field_filter_open {
            self.close_field_filter(cx);
        }
        self.columns_search.clear();
        let input = self.columns_search_input.clone();
        input.update(cx, |input, cx| input.set_text(String::new(), cx));
        self.columns_active = 0;
        self.columns_scroll.set_offset(Point::default());
        self.columns_open = true;
        self.columns_focus_pending = true;
        cx.notify();
    }

    /// Dismiss the picker (Esc, click-away, a jump, or opening 字段筛选).
    pub(super) fn close_grid_columns(&mut self, cx: &mut Context<'_, Self>) {
        if !self.columns_open && !self.columns_focus_pending {
            return;
        }
        self.columns_open = false;
        self.columns_focus_pending = false;
        cx.notify();
    }

    /// Move the picker's highlighted row with Up/Down, keeping it scrolled into view.
    pub(super) fn columns_move_active(&mut self, down: bool, cx: &mut Context<'_, Self>) {
        let count = self.columns_matching().len();
        if count == 0 {
            return;
        }
        self.columns_active = moved_active(self.columns_active, count, down);
        // `scroll_to_item` reads the tracked child bounds recorded by the next prepaint, so the
        // notify below is what applies the scroll.
        self.columns_scroll.scroll_to_item(self.columns_active);
        cx.notify();
    }

    /// Jump to the picker's highlighted column (Enter in the search field).
    pub(super) fn columns_jump_active(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let matching = self.columns_matching();
        let active = self.columns_active.min(matching.len().saturating_sub(1));
        let Some(col) = matching.get(active).copied() else {
            return;
        };
        self.jump_to_column(col, window, cx);
    }

    /// Select the whole display column `col` and scroll it into view, closing the picker and
    /// returning keyboard focus to the grid. Mirrors 字段筛选's jump-to-field action.
    pub(super) fn jump_to_column(
        &mut self,
        col: usize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if col >= self.state.visible_columns {
            return;
        }
        self.close_grid_columns(cx);
        let rows = self.display_row_count();
        if rows > 0 {
            self.state.selection = Some(CellSelection::single((rows - 1, col), (0, col)));
            self.selection_user_set = true;
        }
        self.selecting_cells = false;
        self.reveal_column(col);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The full-pane click-away backdrop behind the picker.
    pub(super) fn render_grid_columns_backdrop(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        deferred(
            div()
                .id("grid-columns-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _event, window, cx| {
                        this.close_grid_columns(cx);
                        window.focus(&this.focus, cx);
                    }),
                ),
        )
        .with_priority(GRID_COLUMNS_BACKDROP_PRIORITY)
        .into_any_element()
    }

    /// The 列列表 picker panel, centered under the grid's toolbar.
    pub(super) fn render_grid_columns_popup(&mut self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let pane = *self.grid_pane_bounds.borrow();
        let total = self.state.visible_columns;
        let matching = self.columns_matching();
        let count = matching.len();
        let active = self.columns_active.min(count.saturating_sub(1));
        let left = ((f32::from(pane.size.width) - GRID_COLUMNS_POPUP_WIDTH) / 2.0).max(8.0);
        let top = GRID_TOOLBAR_HEIGHT + 2.0;
        let list_max_height = (f32::from(pane.size.height) - top - GRID_COLUMNS_CHROME_HEIGHT)
            .clamp(120.0, GRID_COLUMNS_LIST_MAX_HEIGHT);

        let mut list = div()
            .id("grid-columns-list")
            .flex()
            .flex_col()
            .flex_none()
            .max_h(px(list_max_height))
            .overflow_y_scroll()
            .track_scroll(&self.columns_scroll);
        for (row, col) in matching.iter().enumerate() {
            let column = &self.state.columns[*col];
            let name = column.name.clone();
            let comment = single_line(&column.comment);
            let col_index = *col;
            let is_active = row == active;
            let row = div()
                .id(SharedString::from(format!("grid-columns-row-{col_index}")))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .h(px(GRID_COLUMNS_ROW_HEIGHT))
                .px_2()
                .flex_none()
                .cursor_pointer()
                .when(is_active, move |style| {
                    style.bg(rgb(theme.tree_selected_bg))
                })
                .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _event, window, cx| {
                        this.jump_to_column(col_index, window, cx);
                    }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(rgb(theme.text))
                        .child(name),
                )
                .when(!comment.is_empty(), move |row| {
                    row.child(
                        div()
                            .flex_none()
                            .max_w(px(130.0))
                            .truncate()
                            .text_size(px(11.0))
                            .text_color(rgb(theme.text_muted))
                            .child(comment.clone()),
                    )
                });
            list = list.child(row);
        }
        if count == 0 {
            list = list.child(
                div()
                    .h(px(GRID_COLUMNS_ROW_HEIGHT))
                    .px_2()
                    .flex_none()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .child(t!("grid.columns_empty").to_string()),
            );
        }

        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px_2()
            .h(px(24.0))
            .flex_none()
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(theme.text))
                    .child(t!("grid.columns").to_string()),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .child(format!("{count}/{total}")),
            );

        let footer = div()
            .flex()
            .flex_row()
            .items_center()
            .px_2()
            .py_1()
            .flex_none()
            .border_t_1()
            .border_color(rgb(theme.border))
            .text_size(px(11.0))
            .text_color(rgb(theme.text_muted))
            .child(t!("grid.columns_hint").to_string());

        let panel = ui::popup_panel(theme)
            .id("grid-columns-popup")
            .left(px(left))
            .top(px(top))
            .w(px(GRID_COLUMNS_POPUP_WIDTH))
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .px_2()
                    .py_1()
                    .flex_none()
                    .child(self.columns_search_input.clone()),
            )
            .child(list)
            .child(footer);

        deferred(panel)
            .with_priority(GRID_COLUMNS_POPUP_PRIORITY)
            .beyond_window()
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, comment: &str) -> ColumnInfo {
        ColumnInfo {
            name: name.to_string(),
            data_type: "text".to_string(),
            nullable: true,
            primary_key: false,
            auto_increment: false,
            generated: false,
            comment: comment.to_string(),
        }
    }

    #[test]
    fn filters_visible_columns_by_name_and_comment() {
        let columns = vec![
            column("id", "主键"),
            column("display_name", "Customer-facing name"),
            column("hidden_col", "hidden"),
            column("created_at", ""),
        ];
        // Hidden columns (past `visible`) never appear in the picker.
        assert_eq!(filtered_column_indices(&columns, 3, ""), vec![0, 1, 2]);
        assert_eq!(filtered_column_indices(&columns, 3, "name"), vec![1]);
        assert_eq!(filtered_column_indices(&columns, 3, "主键"), vec![0]);
        assert_eq!(filtered_column_indices(&columns, 3, "hidden"), vec![2]);
        assert_eq!(
            filtered_column_indices(&columns, 3, "zzz"),
            Vec::<usize>::new()
        );
    }

    #[test]
    fn keyboard_navigation_clamps_at_both_ends() {
        assert_eq!(moved_active(0, 0, true), 0);
        assert_eq!(moved_active(0, 3, false), 0);
        assert_eq!(moved_active(0, 3, true), 1);
        assert_eq!(moved_active(1, 3, true), 2);
        assert_eq!(moved_active(2, 3, true), 2);
        assert_eq!(moved_active(2, 3, false), 1);
        // A stale highlight past the filtered count (the search narrowed the list) is clamped.
        assert_eq!(moved_active(9, 3, false), 1);
    }
}
