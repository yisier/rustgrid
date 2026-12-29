//! The grid's 字段筛选 popup: an anchored, non-modal panel under the toolbar item that shows, hides
//! and re-orders the table's fields, and jumps to a field's column.
//!
//! Edits land on a draft layout held by [`GridView::field_filter_draft`]; 确定 installs it on the
//! grid, 取消/an Escape/any click outside discards it. Clicking a field name (or moving with
//! Up/Down in the search box and pressing Enter) jumps to that column instead: it closes the popup
//! — discarding the draft like 取消 — selects the whole column and scrolls it into view. The
//! `grid.fields` shortcut opens the popup on both table grids and query results; a query result
//! has no saved field layout, so there the same panel is a jump-only picker over its columns.
//! Applying projects `GridState::columns` (and
//! their widths) out of the table's natural column order — the rows keep the engine's order and are
//! read through `GridState::source_col` — so it re-projects metadata only: no refetch, no row copy.
//! The result is remembered per connection/database/table, so a table reopens with the field set
//! the user last chose.

use super::*;

/// The popup's search field. Built with the grid (not on the first render) because the grid's
/// `Context` is what the change callback updates.
pub(super) fn make_field_filter_search_input(
    theme: Theme,
    weak: WeakEntity<GridView>,
    cx: &mut Context<'_, GridView>,
) -> Entity<TextInput> {
    let options = TextInputOptions {
        placeholder: t!("grid.field_filter_search").to_string().into(),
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
                    grid.field_filter_search = text.to_string();
                    // A narrowed list starts with no keyboard highlight; Down picks the first
                    // match, Enter jumps to it.
                    grid.field_filter_active = None;
                    grid.field_filter_scroll.set_offset(Point::default());
                    cx.notify();
                });
            }))
            .on_submit(Rc::new(move |window, cx| {
                let _ = submit.update(cx, |grid, cx| grid.field_filter_jump_active(window, cx));
            }))
            .on_cancel(Rc::new(move |window, cx| {
                // Escape leaves the search field and closes the popup, handing the keyboard back to
                // the grid.
                let _ = cancel.update(cx, |grid, cx| {
                    grid.close_field_filter(cx);
                    window.focus(&grid.focus, cx);
                });
            }))
            .on_arrow(Rc::new(move |down, _window, cx| {
                let _ = arrow.update(cx, |grid, cx| grid.field_filter_move_active(down, cx));
            }))
    })
}

/// Whether a field's name or comment matches the popup's search text.
pub(super) fn field_matches(name: &str, comment: &str, needle: &str) -> bool {
    name.to_lowercase().contains(needle) || comment.to_lowercase().contains(needle)
}

/// One rendered row of the 字段筛选 popup.
struct FieldFilterRow {
    /// Unique element-id suffix: the field name on a table grid, or index-based on a query result
    /// (where two result columns may share a name).
    id: String,
    name: String,
    comment: String,
    hidden: bool,
    frozen: bool,
    /// The row's position in the draft's field order (the drag/reorder index).
    order_index: usize,
    /// The display column a click/Enter jumps to — the column's place in the grid's current
    /// display order — or `None` when the applied layout hides it (nothing to jump to).
    col: Option<usize>,
}

impl GridView {
    /// The item's colour: the brand accent once fields are hidden or re-ordered, and the plain
    /// chrome text colour while the grid shows the table's natural field set — so the single icon
    /// is colourless by default and only picks up a colour once a layout is set.
    pub(super) fn field_filter_color(&self) -> u32 {
        if self.state.field_layout_configured() {
            self.theme.brand
        } else {
            self.theme.text
        }
    }

    /// Open or close the 字段筛选 popup.
    pub(super) fn toggle_field_filter(&mut self, cx: &mut Context<'_, Self>) {
        if self.field_filter_open {
            self.close_field_filter(cx);
            return;
        }
        if self.state.all_columns.is_empty() {
            return;
        }
        // The popup works on a draft copy: nothing reaches the grid until 确定. The draft shows the
        // effective display order (frozen fields pinned to the front), which is what the grid and
        // the header currently show. On a query result (no saved field layout) the same list is a
        // jump-only picker: search, click a field name or press Enter to jump to its column.
        self.field_filter_draft = self.state.field_layout.clone();
        self.field_filter_draft.order = self.state.effective_field_order();
        self.field_filter_search.clear();
        let input = self.field_filter_search_input.clone();
        input.update(cx, |input, cx| input.set_text(String::new(), cx));
        self.field_filter_drag = None;
        self.field_filter_active = None;
        self.field_filter_scroll.set_offset(Point::default());
        self.field_filter_open = true;
        self.field_filter_focus_pending = true;
        cx.notify();
    }

    /// Re-translate the popup's search placeholder after a language change. The field is built
    /// once with the grid (like the shared search boxes in `AppView`), so the new text has to be
    /// pushed into it; otherwise reopening the popup after switching language still shows the
    /// previous one.
    pub(super) fn sync_search_placeholder(&mut self, cx: &mut Context<'_, Self>) {
        let input = self.field_filter_search_input.clone();
        input.update(cx, |input, cx| {
            input.set_placeholder(t!("grid.field_filter_search").to_string(), cx);
        });
    }

    /// Dismiss the popup, discarding its draft (the applied layout keeps whatever 确定 last set).
    pub(super) fn close_field_filter(&mut self, cx: &mut Context<'_, Self>) {
        self.field_filter_open = false;
        self.field_filter_drag = None;
        self.field_filter_focus_pending = false;
        cx.notify();
    }

    /// 确定: install the popup's draft layout on the grid, remember it per table and close.
    ///
    /// The draft lists the frozen fields first (the order the grid shows). [`GridState::field_layout`]
    /// must keep the unfrozen order, so the frozen names are taken out and put back at the positions
    /// they held before they were frozen: that is what makes 取消冻结 restore the original field
    /// order. A non-frozen field's new position is kept exactly where the user dropped it.
    pub(super) fn field_filter_apply(&mut self, cx: &mut Context<'_, Self>) {
        let layout = self.state.field_layout.with_display_order(
            &self.field_filter_draft.order,
            self.field_filter_draft.hidden.clone(),
            &self.state.frozen_columns,
            &self.state.all_columns,
        );
        self.state.field_layout = layout;
        self.state.reproject_fields();
        self.find.dirty = true;
        self.field_filter_draft = self.state.field_layout.clone();
        self.field_filter_draft.order = self.state.effective_field_order();
        self.persist_field_layout(cx);
        self.close_field_filter(cx);
    }

    /// How many of the fields the draft shows.
    fn field_filter_visible_count(&self) -> usize {
        self.field_filter_draft
            .order
            .iter()
            .filter(|name| !self.field_filter_draft.hidden.contains(*name))
            .count()
    }

    /// Hide or show one field in the draft. The last visible field can never be hidden.
    pub(super) fn field_filter_toggle(&mut self, name: String, cx: &mut Context<'_, Self>) {
        let hide = !self.field_filter_draft.hidden.contains(&name);
        if hide && self.field_filter_visible_count() <= 1 {
            return;
        }
        self.field_filter_draft.set_hidden(&name, hide);
        cx.notify();
    }

    /// 重置: put the draft back the way the engine returns the fields — the table's own order with
    /// every field shown — while keeping the frozen fields pinned to the front, exactly as the grid
    /// displays them.
    pub(super) fn field_filter_reset(&mut self, cx: &mut Context<'_, Self>) {
        let mut order: Vec<String> = self
            .state
            .frozen_columns
            .iter()
            .filter(|name| {
                self.state
                    .all_columns
                    .iter()
                    .any(|column| &column.name == *name)
            })
            .cloned()
            .collect();
        for column in &self.state.all_columns {
            if !order.contains(&column.name) {
                order.push(column.name.clone());
            }
        }
        self.field_filter_draft.order = order;
        self.field_filter_draft.hidden.clear();
        cx.notify();
    }

    /// The draft's fields the popup's search shows, in draft order.
    fn field_filter_matching_names(&self) -> Vec<String> {
        let needle = self.field_filter_search.trim().to_lowercase();
        self.field_filter_draft
            .order
            .iter()
            .filter(|name| {
                if needle.is_empty() {
                    return true;
                }
                let comment = self
                    .state
                    .all_columns
                    .iter()
                    .find(|column| &column.name == *name)
                    .map(|column| single_line(&column.comment))
                    .unwrap_or_default();
                field_matches(name, &comment, &needle)
            })
            .cloned()
            .collect()
    }

    /// The rows the popup currently lists, in display order. On a table grid they are the draft's
    /// fields (the applied layout decides whether each has a jump target); on a query result the
    /// popup is a jump-only picker over the result's visible columns.
    fn field_filter_rows(&self) -> Vec<FieldFilterRow> {
        let needle = self.field_filter_search.trim().to_lowercase();
        if self.state.sql.is_some() {
            return self
                .state
                .columns
                .iter()
                .take(self.state.visible_columns)
                .enumerate()
                .filter_map(|(col, column)| {
                    let comment = single_line(&column.comment);
                    field_matches(&column.name, &comment, &needle).then(|| FieldFilterRow {
                        id: format!("col-{col}"),
                        name: column.name.clone(),
                        comment,
                        hidden: false,
                        frozen: false,
                        order_index: col,
                        col: Some(col),
                    })
                })
                .collect();
        }
        self.field_filter_draft
            .order
            .iter()
            .enumerate()
            .filter_map(|(order_index, name)| {
                let comment = self
                    .state
                    .all_columns
                    .iter()
                    .find(|column| &column.name == name)
                    .map(|column| single_line(&column.comment))
                    .unwrap_or_default();
                if !needle.is_empty() && !field_matches(name, &comment, &needle) {
                    return None;
                }
                Some(FieldFilterRow {
                    id: name.clone(),
                    name: name.clone(),
                    comment,
                    hidden: self.field_filter_draft.hidden.contains(name),
                    frozen: self.state.frozen_columns.contains(name),
                    order_index,
                    col: self.visible_column_index(name),
                })
            })
            .collect()
    }

    /// Indices into `rows` of the rows that have a jump target, in display order.
    fn field_filter_jump_targets(rows: &[FieldFilterRow]) -> Vec<usize> {
        rows.iter()
            .enumerate()
            .filter(|(_, row)| row.col.is_some())
            .map(|(index, _)| index)
            .collect()
    }

    /// Move the highlighted jump target with Up (`down == false`) or Down, keeping it in view. The
    /// highlight only appears once the keyboard navigates: the first Down picks the first target,
    /// the first Up picks the last.
    pub(super) fn field_filter_move_active(&mut self, down: bool, cx: &mut Context<'_, Self>) {
        let rows = self.field_filter_rows();
        let targets = Self::field_filter_jump_targets(&rows);
        if targets.is_empty() {
            self.field_filter_active = None;
            return;
        }
        let last = targets.len() - 1;
        let active = match (self.field_filter_active, down) {
            (Some(active), true) => (active.min(last) + 1).min(last),
            (Some(active), false) => active.min(last).saturating_sub(1),
            (None, true) => 0,
            (None, false) => last,
        };
        self.field_filter_active = Some(active);
        // Jump targets skip rows hidden by the applied layout, so scroll by rendered row index.
        self.field_filter_scroll.scroll_to_item(targets[active]);
        cx.notify();
    }

    /// Jump to the highlighted field (Enter in the search field; with no keyboard highlight, the
    /// first jump target).
    pub(super) fn field_filter_jump_active(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let rows = self.field_filter_rows();
        let targets = Self::field_filter_jump_targets(&rows);
        let active = self
            .field_filter_active
            .unwrap_or(0)
            .min(targets.len().saturating_sub(1));
        let Some(col) = targets
            .get(active)
            .and_then(|index| rows.get(*index))
            .and_then(|row| row.col)
        else {
            return;
        };
        self.field_filter_jump_to_col(col, window, cx);
    }

    /// Close the popup and hand the keyboard back to the grid (the 字段 shortcut again while the
    /// popup is open, or Esc from its search field).
    pub(super) fn dismiss_field_filter(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.close_field_filter(cx);
        window.focus(&self.focus, cx);
    }

    /// 全选: show the fields the search currently lists (every field when the search is empty),
    /// keeping the current order. Non-matching fields keep their own visibility.
    pub(super) fn field_filter_show_all(&mut self, cx: &mut Context<'_, Self>) {
        let mut changed = false;
        for name in self.field_filter_matching_names() {
            changed |= self.field_filter_draft.hidden.remove(&name);
        }
        if changed {
            cx.notify();
        }
    }

    /// 反选: flip the visibility of the fields the search currently lists (every field when the
    /// search is empty), never hiding the last visible field of the whole layout.
    pub(super) fn field_filter_invert(&mut self, cx: &mut Context<'_, Self>) {
        if self.field_filter_search.trim().is_empty() {
            self.field_filter_draft.invert_visibility();
        } else {
            let names = self
                .field_filter_matching_names()
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>();
            self.field_filter_draft.invert_visibility_in(&names);
        }
        cx.notify();
    }

    /// The display index of a field the applied layout currently shows, or `None` when it is
    /// hidden (or unknown).
    fn visible_column_index(&self, name: &str) -> Option<usize> {
        self.state
            .columns
            .iter()
            .take(self.state.visible_columns)
            .position(|column| column.name == name)
    }

    /// Jump the grid to display column `col` (a field it currently shows): close the popup
    /// (discarding the draft like 取消/click-away), select the whole column and scroll it into
    /// view, then hand the keyboard back to the grid.
    pub(super) fn field_filter_jump_to_col(
        &mut self,
        col: usize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if col >= self.state.visible_columns {
            return;
        }
        self.close_field_filter(cx);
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

    /// The frozen fields the draft still shows, in the order they are pinned at the top.
    fn field_filter_frozen_count(&self) -> usize {
        self.field_filter_draft
            .order
            .iter()
            .filter(|name| {
                !self.field_filter_draft.hidden.contains(*name)
                    && self
                        .state
                        .frozen_columns
                        .iter()
                        .any(|frozen| frozen == *name)
            })
            .count()
    }

    /// Start dragging a field row's handle. Frozen fields are pinned to the front, so their rows
    /// cannot be dragged; the lock beside their name says why.
    pub(super) fn field_filter_press(
        &mut self,
        index: usize,
        position_y: f32,
        cx: &mut Context<'_, Self>,
    ) {
        let frozen = self
            .field_filter_draft
            .order
            .get(index)
            .is_some_and(|name| self.state.is_frozen_column(name));
        if frozen {
            return;
        }
        self.field_filter_drag = Some(FieldFilterDrag {
            from: index,
            current: index,
            start_y: position_y,
        });
        cx.notify();
    }

    /// Reorder the field being dragged as the pointer crosses row boundaries — in the draft only;
    /// the grid picks the new order up when 确定 is pressed. The list has a fixed row height, so the
    /// target position is where the pointer has travelled from the press.
    pub(super) fn field_filter_drag_move(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(drag) = self.field_filter_drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.field_filter_drag = None;
            cx.notify();
            return;
        }
        let len = self.field_filter_draft.order.len();
        if len == 0 {
            return;
        }
        let steps = ((f32::from(event.position.y) - drag.start_y) / FIELD_FILTER_ROW_HEIGHT).round()
            as isize;
        // The frozen fields are pinned to the top, so a normal field can never be dropped into
        // (or above) their block.
        let floor = self.field_filter_frozen_count();
        if floor >= len {
            return;
        }
        let target = (drag.from as isize + steps).clamp(floor as isize, len as isize - 1) as usize;
        if target == drag.current {
            return;
        }
        let order = self.field_filter_draft.order.clone();
        self.field_filter_draft
            .move_field(&order, drag.current, target);
        self.field_filter_drag = Some(FieldFilterDrag {
            current: target,
            ..drag
        });
        cx.notify();
    }

    /// Finish a drag.
    pub(super) fn field_filter_drag_end(&mut self, cx: &mut Context<'_, Self>) {
        if self.field_filter_drag.take().is_some() {
            cx.notify();
        }
    }

    /// The applied layout in the persisted shape, for callers that store it through `AppView`.
    pub(super) fn field_layout_snapshot(&self) -> FieldLayout {
        FieldLayout {
            order: self.state.field_layout.order.clone(),
            hidden: self.state.field_layout.hidden.iter().cloned().collect(),
        }
    }

    /// Write the applied layout to settings so the next open of this table restores it.
    pub(super) fn persist_field_layout(&mut self, cx: &mut Context<'_, Self>) {
        let connection_id = self.state.connection_id.clone();
        if connection_id.is_empty() {
            return;
        }
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let database = self.state.database.clone();
        let table = self.state.table.clone();
        let layout = self.field_layout_snapshot();
        app.update(cx, |app, cx| {
            app.set_field_layout(&connection_id, &database, &table, layout);
            cx.notify();
        });
    }

    /// The full-pane backdrop behind the popup: one click anywhere outside dismisses it.
    pub(super) fn render_field_filter_backdrop(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        deferred(
            div()
                .id("field-filter-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _event, _window, cx| {
                        this.close_field_filter(cx);
                    }),
                )
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                    this.field_filter_drag_move(event, cx);
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _event: &MouseUpEvent, _window, cx| {
                        this.field_filter_drag_end(cx);
                    }),
                ),
        )
        .with_priority(FIELD_FILTER_BACKDROP_PRIORITY)
        .into_any_element()
    }

    /// The 字段筛选 panel, anchored under its toolbar item. On a table grid it edits a draft layout
    /// (hide / reorder) while clicking a field name jumps to its column; on a query result it is a
    /// jump-only picker over the result columns (search, click a name or press Enter).
    pub(super) fn render_field_filter_popup(&mut self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let jump_only = self.state.sql.is_some();
        let pane = *self.grid_pane_bounds.borrow();
        let anchor = *self.field_filter_anchor.borrow();
        let max_left = (f32::from(pane.size.width) - FIELD_FILTER_POPUP_WIDTH - 8.0).max(0.0);
        let left = (f32::from(anchor.x) - f32::from(pane.left())).clamp(0.0, max_left);
        let top = GRID_TOOLBAR_HEIGHT + 2.0;
        // Keep the whole panel inside the pane — the header, search box and footer take roughly
        // this much — while letting a tall pane show as many fields as fit.
        let list_max_height = (f32::from(pane.size.height) - top - FIELD_FILTER_CHROME_HEIGHT)
            .clamp(140.0, FIELD_FILTER_LIST_MAX_HEIGHT);

        let dragged = self.field_filter_drag.map(|drag| drag.current);
        let weak = self.self_weak.clone();
        let rows = self.field_filter_rows();
        let targets = Self::field_filter_jump_targets(&rows);
        let active_row = self.field_filter_active.and_then(|active| {
            targets
                .get(active.min(targets.len().saturating_sub(1)))
                .copied()
        });
        let total = if jump_only {
            self.state.visible_columns
        } else {
            self.field_filter_draft.order.len()
        };
        let visible_total = if jump_only {
            total
        } else {
            self.field_filter_visible_count()
        };

        let mut list = div()
            .id("field-filter-list")
            .flex()
            .flex_col()
            .flex_none()
            // Keep the whole panel inside the pane: the list shrinks when the pane is short, and
            // scrolls instead.
            .max_h(px(list_max_height))
            .overflow_y_scroll()
            .track_scroll(&self.field_filter_scroll);
        let mut shown = 0usize;
        for (row_index, field) in rows.iter().enumerate() {
            shown += 1;
            let active = active_row == Some(row_index) && field.col.is_some();
            let dragged_here = dragged == Some(field.order_index);
            let row_name = field.name.clone();
            let toggle_name = field.name.clone();
            let toggle_weak = weak.clone();
            let jump_col = field.col;
            let mut row = div()
                .id(SharedString::from(format!("field-filter-row-{}", field.id)))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .h(px(FIELD_FILTER_ROW_HEIGHT))
                .px_2()
                .flex_none()
                .when(dragged_here, move |style| {
                    style.bg(rgb(theme.tree_selected_bg))
                })
                .when(active && !dragged_here, move |style| {
                    style.bg(rgb(theme.tree_selected_bg))
                });
            if !jump_only {
                let order_index = field.order_index;
                row = row
                    .child(
                        // The drag handle is the only place a press starts a reorder.
                        div()
                            .id(SharedString::from(format!(
                                "field-filter-handle-{}",
                                field.id
                            )))
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(14.0))
                            .h_full()
                            .flex_none()
                            .cursor_grab()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                                    this.field_filter_press(
                                        order_index,
                                        f32::from(event.position.y),
                                        cx,
                                    );
                                }),
                            )
                            .child(
                                svg()
                                    .path("icons/drag_handle.svg")
                                    .w(px(14.0))
                                    .h(px(14.0))
                                    .flex_none()
                                    .text_color(rgb(theme.text_muted)),
                            ),
                    )
                    .child(
                        // The check box is the only place a click toggles the field's visibility, so
                        // clicking the field name itself stays free to jump to the column.
                        div()
                            .id(SharedString::from(format!(
                                "field-filter-check-{}",
                                field.id
                            )))
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_none()
                            .w(px(20.0))
                            .h_full()
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
                            .on_click(move |_event, _window, cx| {
                                let _ = toggle_weak.update(cx, |grid, cx| {
                                    grid.field_filter_toggle(toggle_name.clone(), cx);
                                });
                            })
                            .child(checkbox_box(!field.hidden, theme)),
                    );
            }
            let mut label = div()
                .id(SharedString::from(format!(
                    "field-filter-jump-{}",
                    field.id
                )))
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .rounded_sm()
                .child(
                    div()
                        .flex_none()
                        .text_size(px(12.0))
                        .text_color(rgb(theme.text))
                        .child(row_name.clone()),
                )
                .when(field.frozen, |row| {
                    row.child(
                        svg()
                            .path("icons/lock.svg")
                            .w(px(11.0))
                            .h(px(11.0))
                            .flex_none()
                            .text_color(rgb(theme.primary)),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(11.0))
                        .text_color(rgb(theme.text_muted))
                        .child(field.comment.clone()),
                );
            if let Some(col) = jump_col {
                // A single click on the field name jumps to its column (table grids and query
                // results alike); it closes the popup, discarding draft edits like 取消 does.
                label = label
                    .cursor_pointer()
                    .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
                    .on_click(cx.listener(move |this, _event, window, cx| {
                        this.field_filter_jump_to_col(col, window, cx);
                    }));
            }
            list = list.child(row.child(label));
        }
        if shown == 0 {
            list = list.child(
                div()
                    .h(px(FIELD_FILTER_ROW_HEIGHT))
                    .px_2()
                    .flex_none()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .child(t!("grid.field_filter_empty").to_string()),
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
                    .child(
                        if jump_only {
                            t!("grid.fields")
                        } else {
                            t!("grid.field_filter")
                        }
                        .to_string(),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .child(format!("{visible_total}/{total}")),
            );

        // The hint line lives in the footer for both modes: the row tooltip that used to explain
        // the jump was painted under this deferred panel, so it was invisible.
        let hint = div()
            .px_2()
            .pt_1()
            .flex_none()
            .text_size(px(11.0))
            .text_color(rgb(theme.text_muted))
            .child(t!("grid.field_filter_jump_hint").to_string());
        let mut footer = div()
            .flex()
            .flex_col()
            .flex_none()
            .border_t_1()
            .border_color(rgb(theme.border))
            .child(hint);
        if !jump_only {
            // The layout-editing actions belong to table grids only; a query result's picker is
            // jump-only (Esc, click-away or clicking a field closes it).
            footer = footer.child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .flex_none()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap_1()
                            .child(self.field_filter_action(
                                "field-filter-reset",
                                t!("grid.field_filter_reset").to_string(),
                                cx.listener(|this, _event, _window, cx| {
                                    this.field_filter_reset(cx)
                                }),
                            ))
                            .child(self.field_filter_action(
                                "field-filter-select-all",
                                t!("grid.field_filter_select_all").to_string(),
                                cx.listener(|this, _event, _window, cx| {
                                    this.field_filter_show_all(cx)
                                }),
                            ))
                            .child(self.field_filter_action(
                                "field-filter-invert",
                                t!("grid.field_filter_invert").to_string(),
                                cx.listener(|this, _event, _window, cx| {
                                    this.field_filter_invert(cx)
                                }),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .flex_1()
                            .items_center()
                            .justify_end()
                            .gap_1()
                            .child(ui::popup_button(
                                "field-filter-cancel",
                                t!("form.cancel").to_string(),
                                false,
                                theme,
                                cx.listener(|this, _event, _window, cx| {
                                    this.close_field_filter(cx)
                                }),
                            ))
                            .child(ui::popup_button(
                                "field-filter-ok",
                                t!("form.ok").to_string(),
                                true,
                                theme,
                                cx.listener(|this, _event, _window, cx| {
                                    this.field_filter_apply(cx)
                                }),
                            )),
                    ),
            );
        }

        let panel = ui::popup_panel(theme)
            .id("field-filter-popup")
            .left(px(left))
            .top(px(top))
            .w(px(FIELD_FILTER_POPUP_WIDTH))
            .flex()
            .flex_col()
            // While the popup's search field holds focus the grid's context is not active, so the
            // popup carries GRID_CONTEXT itself: pressing the 字段 shortcut again closes it.
            .key_context(GRID_CONTEXT)
            .on_action(cx.listener(|this, _: &GridFields, window, cx| {
                this.dismiss_field_filter(window, cx);
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                this.field_filter_drag_move(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _event: &MouseUpEvent, _window, cx| {
                    this.field_filter_drag_end(cx);
                }),
            )
            .child(header)
            .child(
                div()
                    .px_2()
                    .py_1()
                    .flex_none()
                    .child(self.field_filter_search_input.clone()),
            )
            .child(list)
            .child(footer);

        deferred(panel)
            .with_priority(FIELD_FILTER_POPUP_PRIORITY)
            .beyond_window()
            .into_any_element()
    }

    /// One footer action of the 字段筛选 popup.
    fn field_filter_action(
        &self,
        id: &'static str,
        label: String,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let theme = self.theme;
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .h(px(20.0))
            .px_1()
            .rounded_sm()
            .flex_none()
            .text_size(px(11.0))
            .text_color(rgb(theme.text))
            .cursor_pointer()
            .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
            .on_click(on_click)
            .child(label)
    }
}
