//! The Tables 详细列表's configurable display columns and remembered default sort.
//!
//! The column layout (which columns are shown and their order) and the default sort are persisted
//! in settings per list page, so they survive switching databases/connections and restarting the
//! app. The toolbar's sliders button opens a small anchored popup to toggle columns and drag them
//! into a new order; clicking a column header changes the persisted default sort.

use super::*;

/// One column the Tables/Views 详细列表 can show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum ObjectDetailColumn {
    #[default]
    Name,
    AutoIncrement,
    Modified,
    DataLength,
    Engine,
    Rows,
    Comment,
    Updatable,
}

impl ObjectDetailColumn {
    /// The stable id stored in settings.
    pub(super) fn id(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::AutoIncrement => "auto_increment",
            Self::Modified => "modified",
            Self::DataLength => "data_length",
            Self::Engine => "engine",
            Self::Rows => "rows",
            Self::Comment => "comment",
            Self::Updatable => "updatable",
        }
    }

    /// Parse a stored column id, ignoring unknown or obsolete ids.
    pub(super) fn from_id(id: &str) -> Option<Self> {
        match id {
            "name" => Some(Self::Name),
            "auto_increment" => Some(Self::AutoIncrement),
            "modified" => Some(Self::Modified),
            "data_length" => Some(Self::DataLength),
            "engine" => Some(Self::Engine),
            "rows" => Some(Self::Rows),
            "comment" => Some(Self::Comment),
            "updatable" => Some(Self::Updatable),
            _ => None,
        }
    }

    /// The localized header label.
    pub(super) fn label(self) -> String {
        match self {
            Self::Name => t!("common.name").to_string(),
            Self::AutoIncrement => t!("table.col.auto_increment").to_string(),
            Self::Modified => t!("table.col.modified").to_string(),
            Self::DataLength => t!("table.col.data_length").to_string(),
            Self::Engine => t!("table.col.engine").to_string(),
            Self::Rows => t!("table.col.rows").to_string(),
            Self::Comment => t!("table.col.comment").to_string(),
            Self::Updatable => t!("view.field.updatable").to_string(),
        }
    }

    /// The narrowest this column may be sized to.
    pub(super) fn min_width(self) -> f32 {
        match self {
            Self::Name => 220.0,
            Self::AutoIncrement => 110.0,
            Self::Modified => 140.0,
            Self::DataLength => 100.0,
            Self::Engine => 90.0,
            Self::Rows => 80.0,
            Self::Comment => 160.0,
            Self::Updatable => 100.0,
        }
    }
}

/// The columns a Tables 详细列表 can show, in their natural (catalog) order.
const TABLE_COLUMNS: [ObjectDetailColumn; 7] = [
    ObjectDetailColumn::Name,
    ObjectDetailColumn::AutoIncrement,
    ObjectDetailColumn::Modified,
    ObjectDetailColumn::DataLength,
    ObjectDetailColumn::Engine,
    ObjectDetailColumn::Rows,
    ObjectDetailColumn::Comment,
];

/// The Columns a Views 详细列表 shows.
const VIEW_COLUMNS: [ObjectDetailColumn; 2] =
    [ObjectDetailColumn::Name, ObjectDetailColumn::Updatable];

/// The default Tables display order: 名称 | 行 | 数据长度 | 注释, followed by 引擎 and the other
/// less common columns (hidden by default, but still listed in the configure popup).
const DEFAULT_TABLE_ORDER: [ObjectDetailColumn; 7] = [
    ObjectDetailColumn::Name,
    ObjectDetailColumn::Rows,
    ObjectDetailColumn::DataLength,
    ObjectDetailColumn::Comment,
    ObjectDetailColumn::Engine,
    ObjectDetailColumn::AutoIncrement,
    ObjectDetailColumn::Modified,
];

/// The columns hidden by default in the Tables 详细列表, in the same display order.
const DEFAULT_TABLE_HIDDEN: [ObjectDetailColumn; 3] = [
    ObjectDetailColumn::Engine,
    ObjectDetailColumn::AutoIncrement,
    ObjectDetailColumn::Modified,
];

/// The 详细列表's active sort, keyed by stable column id instead of display position so reordering
/// or hiding other columns never changes what the list is sorted by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ObjectSort {
    pub(super) column: ObjectDetailColumn,
    pub(super) descending: bool,
}

impl ObjectSort {
    /// Order `items` by the active column's key, descending when the sort asks for it.
    pub(super) fn sort_by<T>(&self, items: &mut [T], mut key: impl FnMut(&T) -> SortKey) {
        if self.descending {
            items.sort_by_cached_key(|item| std::cmp::Reverse(key(item)));
        } else {
            items.sort_by_cached_key(|item| key(item));
        }
    }
}

/// The columns the Views 详细列表 shows, in display order.
pub(super) fn view_columns() -> Vec<ObjectDetailColumn> {
    VIEW_COLUMNS.to_vec()
}

/// The built-in Tables layout: 名称 | 行 | 数据长度 | 注释 shown, the rest hidden.
pub(super) fn default_table_layout() -> FieldLayout {
    FieldLayout {
        order: DEFAULT_TABLE_ORDER
            .iter()
            .map(|column| column.id().to_string())
            .collect(),
        hidden: DEFAULT_TABLE_HIDDEN
            .iter()
            .map(|column| column.id().to_string())
            .collect(),
    }
}

/// Normalize a saved Tables layout against the available columns: unknown ids are dropped, missing
/// columns are appended in catalog order, hidden ids are filtered to known columns and kept in
/// display order, and at least one column always stays visible. An empty layout means the built-in
/// default.
pub(super) fn merge_table_layout(layout: &FieldLayout) -> FieldLayout {
    if layout.order.is_empty() && layout.hidden.is_empty() {
        return default_table_layout();
    }
    let mut order: Vec<ObjectDetailColumn> = Vec::new();
    for id in &layout.order {
        if let Some(column) = ObjectDetailColumn::from_id(id)
            && TABLE_COLUMNS.contains(&column)
            && !order.contains(&column)
        {
            order.push(column);
        }
    }
    for column in TABLE_COLUMNS {
        if !order.contains(&column) {
            order.push(column);
        }
    }
    let hidden_ids: BTreeSet<&str> = layout.hidden.iter().map(String::as_str).collect();
    let mut hidden: Vec<String> = order
        .iter()
        .filter(|column| hidden_ids.contains(column.id()))
        .map(|column| column.id().to_string())
        .collect();
    if hidden.len() >= order.len() {
        hidden.pop();
    }
    FieldLayout {
        order: order.iter().map(|column| column.id().to_string()).collect(),
        hidden,
    }
}

/// Whether `column` is hidden in a merged Tables layout.
pub(super) fn column_hidden(layout: &FieldLayout, column: ObjectDetailColumn) -> bool {
    layout.hidden.iter().any(|id| id == column.id())
}

/// The visible Tables columns in display order for a merged layout.
pub(super) fn visible_table_columns(layout: &FieldLayout) -> Vec<ObjectDetailColumn> {
    layout
        .order
        .iter()
        .filter_map(|id| ObjectDetailColumn::from_id(id))
        .filter(|column| !column_hidden(layout, *column))
        .collect()
}

/// The effective sort of a list whose visible columns are `columns`: a sort on a hidden/unknown
/// column falls back to the first visible column, ascending.
pub(super) fn effective_object_sort(
    columns: &[ObjectDetailColumn],
    sort: ObjectSort,
) -> ObjectSort {
    if columns.contains(&sort.column) {
        return sort;
    }
    match columns.first() {
        Some(column) => ObjectSort {
            column: *column,
            descending: false,
        },
        None => ObjectSort::default(),
    }
}

/// An active drag of a column row in the 配置显示列 popup.
#[derive(Clone, Copy, Debug)]
pub(super) struct ObjectColumnsDrag {
    from: usize,
    current: usize,
    start_y: f32,
}

/// The width of the 配置显示列 popup.
const OBJECT_COLUMNS_POPUP_WIDTH: f32 = 216.0;
/// The height of one column row of the popup's list.
const OBJECT_COLUMNS_ROW_HEIGHT: f32 = 28.0;
/// Deferred paint priorities of the popup's click-away backdrop and panel.
const OBJECT_COLUMNS_BACKDROP_PRIORITY: usize = 96;
const OBJECT_COLUMNS_POPUP_PRIORITY: usize = 97;

impl AppView {
    /// The effective Tables display-column layout: the saved one normalized against the available
    /// columns, or the built-in default (名称 / 行 / 数据长度 / 注释) when never configured.
    pub(super) fn object_table_layout(&self) -> FieldLayout {
        let stored = self
            .object_list_layouts
            .get(VIEW_PAGE_TABLES)
            .cloned()
            .unwrap_or_default();
        merge_table_layout(&stored)
    }

    /// The Tables 详细列表's visible columns, in display order.
    pub(super) fn object_table_visible_columns(&self) -> Vec<ObjectDetailColumn> {
        visible_table_columns(&self.object_table_layout())
    }

    /// The remembered default sort for one object detail list page.
    pub(super) fn object_detail_sort(&self, page: &str) -> ObjectSort {
        let stored = self.object_list_sorts.get(page);
        ObjectSort {
            column: stored
                .and_then(|sort| ObjectDetailColumn::from_id(&sort.column))
                .unwrap_or_default(),
            descending: stored.is_some_and(|sort| sort.descending),
        }
    }

    /// Remember one object detail list's default sort. The natural Name-ascending order is the
    /// default, so it clears the saved entry instead of storing it.
    pub(super) fn set_object_detail_sort(
        &mut self,
        page: &str,
        column: ObjectDetailColumn,
        descending: bool,
    ) {
        let changed = if column == ObjectDetailColumn::Name && !descending {
            self.object_list_sorts.remove(page).is_some()
        } else {
            let setting = ListSortSetting {
                column: column.id().to_string(),
                descending,
            };
            if self.object_list_sorts.get(page) == Some(&setting) {
                false
            } else {
                self.object_list_sorts.insert(page.to_string(), setting);
                true
            }
        };
        if changed {
            self.persist_settings();
        }
    }

    /// Persist a normalized Tables column layout, removing the entry when it matches the default.
    fn store_object_table_layout(&mut self, layout: FieldLayout) {
        let layout = merge_table_layout(&layout);
        let default = default_table_layout();
        let changed = if layout == default {
            self.object_list_layouts.remove(VIEW_PAGE_TABLES).is_some()
        } else if self.object_list_layouts.get(VIEW_PAGE_TABLES) == Some(&layout) {
            false
        } else {
            self.object_list_layouts
                .insert(VIEW_PAGE_TABLES.to_string(), layout);
            true
        };
        if changed {
            self.persist_settings();
        }
    }

    /// Whether the 配置显示列 popup belongs to what is currently shown.
    fn object_columns_available(&self, cx: &App) -> bool {
        if self.main_tab != MainTab::Tables
            || self.active_grid.is_some()
            || self.active_query.is_some()
            || self.active_design.is_some()
            || self.view_mode(VIEW_PAGE_TABLES) != ViewMode::Detail
        {
            return false;
        }
        self.object_pane.as_ref().is_some_and(|pane| {
            let pane = pane.read(cx);
            pane.category == Category::Tables && !pane.key_value
        })
    }

    /// Open or close the Tables 详细列表's 配置显示列 popup.
    pub(super) fn toggle_object_columns_popup(&mut self, cx: &mut Context<'_, Self>) {
        self.object_columns_open = !self.object_columns_open;
        self.object_columns_drag = None;
        cx.notify();
    }

    /// Close the 配置显示列 popup and cancel any active drag.
    pub(super) fn close_object_columns(&mut self, cx: &mut Context<'_, Self>) {
        self.object_columns_open = false;
        self.object_columns_drag = None;
        cx.notify();
    }

    /// Toggle one column's visibility in the Tables 详细列表. The last visible column can never be
    /// hidden; hiding the active sort column resets the default sort to Name ascending.
    pub(super) fn toggle_object_table_column(
        &mut self,
        column: ObjectDetailColumn,
        cx: &mut Context<'_, Self>,
    ) {
        let mut layout = self.object_table_layout();
        let visible = visible_table_columns(&layout);
        let is_hidden = column_hidden(&layout, column);
        if is_hidden {
            layout.hidden.retain(|id| id != column.id());
        } else {
            if visible.len() <= 1 {
                return;
            }
            layout.hidden.push(column.id().to_string());
            if self.object_detail_sort(VIEW_PAGE_TABLES).column == column
                && self.object_list_sorts.remove(VIEW_PAGE_TABLES).is_some()
            {
                self.persist_settings();
            }
        }
        self.store_object_table_layout(layout);
        self.object_columns_drag = None;
        self.notify_object_pane(cx);
        cx.notify();
    }

    /// Restore the Tables 详细列表's default columns (名称 / 行 / 数据长度 / 注释) and clear any
    /// saved layout. A sort on a column that the default hides falls back to Name.
    pub(super) fn reset_object_table_columns(&mut self, cx: &mut Context<'_, Self>) {
        let had_layout = self.object_list_layouts.remove(VIEW_PAGE_TABLES).is_some();
        let default_visible = visible_table_columns(&default_table_layout());
        let sort = self.object_detail_sort(VIEW_PAGE_TABLES);
        let reset_sort = !default_visible.contains(&sort.column)
            && self.object_list_sorts.remove(VIEW_PAGE_TABLES).is_some();
        if had_layout || reset_sort {
            self.persist_settings();
        }
        self.object_columns_drag = None;
        self.notify_object_pane(cx);
        cx.notify();
    }

    /// Begin dragging a row of the 配置显示列 popup.
    pub(super) fn object_columns_press(
        &mut self,
        index: usize,
        position_y: f32,
        cx: &mut Context<'_, Self>,
    ) {
        self.object_columns_drag = Some(ObjectColumnsDrag {
            from: index,
            current: index,
            start_y: position_y,
        });
        cx.notify();
    }

    /// Reorder the dragged column row as the pointer crosses row boundaries.
    pub(super) fn object_columns_drag_move(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(drag) = self.object_columns_drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.object_columns_drag = None;
            cx.notify();
            return;
        }
        let len = self.object_table_layout().order.len();
        if len == 0 {
            return;
        }
        let steps = ((f32::from(event.position.y) - drag.start_y) / OBJECT_COLUMNS_ROW_HEIGHT)
            .round() as isize;
        let target = (drag.from as isize + steps).clamp(0, len as isize - 1) as usize;
        if target == drag.current {
            return;
        }
        let mut layout = self.object_table_layout();
        if drag.current >= layout.order.len() || target >= layout.order.len() {
            self.object_columns_drag = None;
            return;
        }
        let item = layout.order.remove(drag.current);
        layout.order.insert(target, item);
        self.store_object_table_layout(layout);
        self.object_columns_drag = Some(ObjectColumnsDrag {
            current: target,
            ..drag
        });
        self.notify_object_pane(cx);
        cx.notify();
    }

    /// Finish a column-row drag.
    pub(super) fn object_columns_drag_end(&mut self, cx: &mut Context<'_, Self>) {
        if self.object_columns_drag.take().is_some() {
            cx.notify();
        }
    }

    /// The 配置显示列 popup layer (backdrop + panel), added to the window root while open.
    pub(super) fn render_object_columns_layer(&mut self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let anchor = *self.object_columns_anchor.borrow();
        let width = OBJECT_COLUMNS_POPUP_WIDTH;
        let left = (f32::from(anchor.x) - width).max(8.0);
        let top = f32::from(anchor.y) + 2.0;

        let backdrop = deferred(
            div()
                .id("object-columns-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _event, _window, cx| this.close_object_columns(cx)),
                )
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                    this.object_columns_drag_move(event, cx);
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _event, _window, cx| this.object_columns_drag_end(cx)),
                ),
        )
        .with_priority(OBJECT_COLUMNS_BACKDROP_PRIORITY);

        let layout = self.object_table_layout();
        let default = default_table_layout();
        let dragged = self.object_columns_drag.map(|drag| drag.current);

        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .px_2()
            .h(px(30.0))
            .flex_none()
            .border_b_1()
            .border_color(rgb(theme.border))
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(theme.text))
            .child(t!("object.columns.configure").to_string());

        let mut list = div()
            .id("object-columns-list")
            .flex()
            .flex_col()
            .py_1()
            .flex_none();
        for (index, id) in layout.order.iter().enumerate() {
            let Some(column) = ObjectDetailColumn::from_id(id) else {
                continue;
            };
            let checked = !column_hidden(&layout, column);
            let label = column.label();
            let hover_group = SharedString::from(format!("object-column-hover-{}", column.id()));
            let row = div()
                .id(SharedString::from(format!(
                    "object-column-row-{}",
                    column.id()
                )))
                .group(hover_group.clone())
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .h(px(OBJECT_COLUMNS_ROW_HEIGHT))
                .px_2()
                .flex_none()
                .when(dragged == Some(index), move |style| {
                    style.bg(rgb(theme.tree_selected_bg))
                })
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "object-column-handle-{}",
                            column.id()
                        )))
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(16.0))
                        .h_full()
                        .flex_none()
                        .cursor_grab()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                                this.object_columns_press(index, f32::from(event.position.y), cx);
                            }),
                        )
                        .child(
                            svg()
                                .path("icons/drag_handle.svg")
                                .w(px(14.0))
                                .h(px(14.0))
                                .flex_none()
                                .text_color(rgb(theme.text_muted))
                                .opacity(0.0)
                                .group_hover(hover_group.clone(), |style| style.opacity(1.0)),
                        ),
                )
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "object-column-toggle-{}",
                            column.id()
                        )))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .rounded_sm()
                        .cursor_pointer()
                        .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
                        .on_click(cx.listener(move |this, _event, _window, cx| {
                            this.toggle_object_table_column(column, cx);
                        }))
                        .child(ui::checkbox_box(checked, theme))
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(12.0))
                                .text_color(rgb(theme.text))
                                .child(label),
                        ),
                );
            list = list.child(row);
        }

        let reset_enabled = layout != default;
        let reset_color = if reset_enabled {
            theme.text
        } else {
            theme.text_muted
        };
        let footer = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px_2()
            .h(px(30.0))
            .flex_none()
            .border_t_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .id("object-columns-reset")
                    .flex()
                    .items_center()
                    .h(px(22.0))
                    .px_1()
                    .rounded_sm()
                    .text_size(px(11.0))
                    .text_color(rgb(reset_color))
                    .when(reset_enabled, move |style| {
                        style
                            .cursor_pointer()
                            .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
                    })
                    .when(reset_enabled, |button| {
                        button.on_click(cx.listener(|this, _event, _window, cx| {
                            this.reset_object_table_columns(cx);
                        }))
                    })
                    .child(t!("object.columns.reset").to_string()),
            );

        let panel = ui::popup_panel(theme)
            .id("object-columns-popup")
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .flex()
            .flex_col()
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                this.object_columns_drag_move(event, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _event, _window, cx| this.object_columns_drag_end(cx)),
            )
            .child(header)
            .child(list)
            .child(footer);

        div()
            .absolute()
            .inset_0()
            .child(backdrop)
            .child(
                deferred(panel)
                    .with_priority(OBJECT_COLUMNS_POPUP_PRIORITY)
                    .beyond_window(),
            )
            .into_any_element()
    }
}

/// Ensure the render layer is only drawn while the popup still belongs to the active page.
impl AppView {
    pub(super) fn close_object_columns_if_unavailable(&mut self, cx: &App) -> bool {
        if self.object_columns_open && !self.object_columns_available(cx) {
            self.object_columns_open = false;
            self.object_columns_drag = None;
        }
        self.object_columns_open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_table_columns_show_name_rows_data_length_comment() {
        let layout = default_table_layout();
        assert_eq!(
            visible_table_columns(&layout),
            vec![
                ObjectDetailColumn::Name,
                ObjectDetailColumn::Rows,
                ObjectDetailColumn::DataLength,
                ObjectDetailColumn::Comment,
            ]
        );
        assert!(column_hidden(&layout, ObjectDetailColumn::AutoIncrement));
        assert!(column_hidden(&layout, ObjectDetailColumn::Modified));
        assert!(column_hidden(&layout, ObjectDetailColumn::Engine));
        let order: Vec<ObjectDetailColumn> = layout
            .order
            .iter()
            .filter_map(|id| ObjectDetailColumn::from_id(id))
            .collect();
        let engine = order
            .iter()
            .position(|column| *column == ObjectDetailColumn::Engine)
            .expect("engine column listed");
        let comment = order
            .iter()
            .position(|column| *column == ObjectDetailColumn::Comment)
            .expect("comment column listed");
        assert_eq!(engine, comment + 1, "引擎 sits right after 注释");
        assert_eq!(merge_table_layout(&layout), layout);
    }

    #[test]
    fn saved_layout_keeps_order_and_appends_unknown_or_missing_columns() {
        let stored = FieldLayout {
            order: vec![
                "comment".to_string(),
                "rows".to_string(),
                "bogus".to_string(),
                "name".to_string(),
            ],
            hidden: vec!["rows".to_string(), "bogus".to_string()],
        };
        let merged = merge_table_layout(&stored);
        assert_eq!(
            visible_table_columns(&merged),
            vec![
                ObjectDetailColumn::Comment,
                ObjectDetailColumn::Name,
                ObjectDetailColumn::AutoIncrement,
                ObjectDetailColumn::Modified,
                ObjectDetailColumn::DataLength,
                ObjectDetailColumn::Engine,
            ]
        );
        assert_eq!(merged.hidden, vec!["rows"]);
        assert_eq!(merged.order.len(), 7);
    }

    #[test]
    fn merged_layout_never_hides_every_column() {
        let stored = FieldLayout {
            order: TABLE_COLUMNS.iter().map(|c| c.id().to_string()).collect(),
            hidden: TABLE_COLUMNS.iter().map(|c| c.id().to_string()).collect(),
        };
        let merged = merge_table_layout(&stored);
        assert!(!visible_table_columns(&merged).is_empty());
    }

    #[test]
    fn sort_falls_back_when_saved_column_is_hidden() {
        let columns = vec![ObjectDetailColumn::Name, ObjectDetailColumn::Rows];
        let sort = ObjectSort {
            column: ObjectDetailColumn::Comment,
            descending: true,
        };
        assert_eq!(
            effective_object_sort(&columns, sort),
            ObjectSort {
                column: ObjectDetailColumn::Name,
                descending: false,
            }
        );
        let kept = ObjectSort {
            column: ObjectDetailColumn::Rows,
            descending: true,
        };
        assert_eq!(effective_object_sort(&columns, kept), kept);
    }
}
