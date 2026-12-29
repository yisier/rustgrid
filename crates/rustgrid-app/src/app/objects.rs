use std::collections::HashMap;

use super::object_columns::{ObjectDetailColumn, ObjectSort, effective_object_sort, view_columns};
use super::table_paste::PasteTarget;
use super::*;

/// The object pane's current selection plus its database coordinates and whether it is a view.
fn object_selection(pane: &Entity<ObjectPane>, cx: &App) -> Option<(usize, usize, String, bool)> {
    let pane = pane.read(cx);
    pane.selected.clone().map(|name| {
        (
            pane.connection_index,
            pane.database_index,
            name,
            pane.category == Category::Views,
        )
    })
}

/// The object pane's database coordinates (even with no selection) plus its view flag.
fn object_scope(pane: &Entity<ObjectPane>, cx: &App) -> (usize, usize, bool) {
    let pane = pane.read(cx);
    (
        pane.connection_index,
        pane.database_index,
        pane.category == Category::Views,
    )
}

/// The objects a toolbar 打开 click should open: the whole multi-selection when there is one,
/// otherwise the pane's single cursor.
fn object_list_open_names(
    pane: &Entity<ObjectPane>,
    app: &AppView,
    cx: &App,
) -> (usize, usize, Vec<String>, bool) {
    let (connection_index, database_index, is_view) = object_scope(pane, cx);
    let names = if app.objects_selection.is_empty() {
        pane.read(cx).selected.clone().into_iter().collect()
    } else {
        app.objects_selection.items()
    };
    (connection_index, database_index, names, is_view)
}

/// The Functions pane's selection plus its database coordinates and routine kind.
fn routine_selection(
    pane: &Entity<ObjectPane>,
    cx: &App,
) -> Option<(usize, usize, String, RoutineKind)> {
    let pane = pane.read(cx);
    let name = pane.selected.clone()?;
    let kind = pane.selected_routine?;
    Some((pane.connection_index, pane.database_index, name, kind))
}

/// The remembered-layout page key for an object category.
fn view_page_for_category(category: Category) -> &'static str {
    match category {
        Category::Tables => VIEW_PAGE_TABLES,
        Category::Views => VIEW_PAGE_VIEWS,
        Category::Functions => VIEW_PAGE_FUNCTIONS,
        Category::Sequences => VIEW_PAGE_SEQUENCES,
        Category::Queries => VIEW_PAGE_QUERIES,
        Category::Backups => VIEW_PAGE_BACKUPS,
    }
}

/// A padded list message (loading/failed/empty) coloured by `color`.
fn object_message(color: u32, text: String) -> AnyElement {
    div()
        .p_3()
        .text_color(rgb(color))
        .child(text)
        .into_any_element()
}

/// The per-render snapshot the object list draws from: the remembered layout, the loaded
/// tables/routines, the search text, the current multi-selection and the rename editor. The loaded
/// lists are shared `Rc`s so taking this snapshot on every frame does not copy thousands of
/// tables or their overview rows.
struct ObjectRenderData {
    mode: ViewMode,
    schema: Option<String>,
    /// Whether the engine is schema-qualified (SQL Server/PostgreSQL). When true, objects are only
    /// listed once a schema is selected.
    supports_schemas: bool,
    /// Whether every schema's objects are listed together under their qualified names.
    flat_schemas: bool,
    tables: Option<Loadable<Rc<Vec<rustgrid_core::TableInfo>>>>,
    table_statuses: Option<Rc<Vec<(String, rustgrid_core::TableStatus)>>>,
    routines: Option<Loadable<Rc<Vec<RoutineInfo>>>>,
    sequences: Option<Loadable<Rc<Vec<rustgrid_core::SequenceInfo>>>>,
    search: String,
    selected: std::collections::HashSet<String>,
    rename: Option<RenameRow>,
    /// The visible columns of the Tables/Views 详细列表, in display order.
    table_columns: Vec<ObjectDetailColumn>,
    /// The remembered default sort of the Tables/Views 详细列表.
    table_sort: ObjectSort,
}

/// Identity of the inputs that shape the prepared object list. The `*_ptr` fields are `Rc`
/// addresses; [`PreparedObjects`] keeps the matching `Rc`s alive so an address cannot be reused
/// while the cache entry exists.
#[derive(Clone, PartialEq, Eq)]
struct PreparedKey {
    connection_index: usize,
    database_index: usize,
    category: Category,
    schema: Option<String>,
    flat_schemas: bool,
    query: String,
    key_value: bool,
    mode: ViewMode,
    locale: String,
    table_columns: Vec<ObjectDetailColumn>,
    table_sort: ObjectSort,
    key_sort: DetailSort,
    routine_sort: DetailSort,
    sequence_sort: DetailSort,
    tables_ptr: usize,
    statuses_ptr: usize,
    routines_ptr: usize,
    sequences_ptr: usize,
}

/// The filtered/sorted object list and its fitted widths, rebuilt only when the inputs in
/// [`PreparedKey`] change. Scrolling, hover and selection repaints reuse it, so a database with
/// 5000+ tables stays responsive.
pub(super) struct PreparedObjects {
    key: PreparedKey,
    _tables: Option<Rc<Vec<rustgrid_core::TableInfo>>>,
    _statuses: Option<Rc<Vec<(String, rustgrid_core::TableStatus)>>>,
    _routines: Option<Rc<Vec<RoutineInfo>>>,
    _sequences: Option<Rc<Vec<rustgrid_core::SequenceInfo>>>,
    /// `(index into the source list, index into table_statuses)` for every visible object.
    entries: Vec<(usize, Option<usize>)>,
    /// Keys of the visible objects, in display order.
    keys: Rc<Vec<String>>,
    /// The tile width of the 平铺网格.
    grid_width: f32,
    /// Content-fitted widths of the 详细列表 columns.
    detail_widths: Vec<f32>,
}

fn rc_ptr<T>(value: Option<&Rc<T>>) -> usize {
    value.map_or(0, |items| Rc::as_ptr(items) as *const () as usize)
}

fn loaded_rc_ptr<T>(value: Option<&Loadable<Rc<T>>>) -> usize {
    match value {
        Some(Loadable::Loaded(items)) => Rc::as_ptr(items) as *const () as usize,
        _ => 0,
    }
}

fn loaded_rc<T>(value: Option<&Loadable<Rc<T>>>) -> Option<Rc<T>> {
    match value {
        Some(Loadable::Loaded(items)) => Some(items.clone()),
        _ => None,
    }
}

/// The status of one table by its index in the loaded statuses list.
fn entry_status(
    statuses: Option<&[(String, rustgrid_core::TableStatus)]>,
    status_index: Option<usize>,
) -> Option<&rustgrid_core::TableStatus> {
    status_index.and_then(|index| statuses.and_then(|list| list.get(index)).map(|(_, s)| s))
}

/// A fixed-height spacer that stands in for skipped rows in a virtualized 详细列表.
fn detail_spacer(rows: usize) -> Div {
    div()
        .flex_none()
        .w_full()
        .h(px(rows as f32 * ui::DETAIL_ROW_HEIGHT))
}

/// A fixed-width spacer standing in for skipped columns in a virtualized 平铺网格.
fn grid_spacer(columns: usize, width: f32) -> Div {
    div()
        .flex_none()
        .h(px(0.0))
        .w(px(ui::grid_skip_width(columns, width)))
}

/// The sort value of one Tables/Views 详细列表 cell, for the stable `column` id.
fn table_sort_key(
    table: &rustgrid_core::TableInfo,
    status: Option<&rustgrid_core::TableStatus>,
    column: ObjectDetailColumn,
    flat: bool,
) -> SortKey {
    let yes = t!("common.yes").to_string();
    let no = t!("common.no").to_string();
    match column {
        ObjectDetailColumn::Name => SortKey::text(object_label(&table.name, flat)),
        ObjectDetailColumn::AutoIncrement => {
            SortKey::number(status.and_then(|s| s.auto_increment).map(|v| v as f64))
        }
        ObjectDetailColumn::Modified => {
            SortKey::opt_text(status.and_then(|s| s.updated.as_deref()))
        }
        ObjectDetailColumn::DataLength => {
            SortKey::number(status.and_then(|s| s.data_length).map(|v| v as f64))
        }
        ObjectDetailColumn::Engine => SortKey::opt_text(status.and_then(|s| s.engine.as_deref())),
        ObjectDetailColumn::Rows => SortKey::number(status.and_then(|s| s.rows).map(|v| v as f64)),
        ObjectDetailColumn::Comment => SortKey::opt_text(status.and_then(|s| s.comment.as_deref())),
        ObjectDetailColumn::Updatable => SortKey::text(if table.updatable { &yes } else { &no }),
    }
}

/// The text of one Tables/Views 详细列表 data cell (everything except the Name cell, which has an
/// icon / rename editor).
fn table_column_text(
    column: ObjectDetailColumn,
    table: &rustgrid_core::TableInfo,
    status: Option<&rustgrid_core::TableStatus>,
    flat: bool,
) -> String {
    match column {
        ObjectDetailColumn::Name => object_label(&table.name, flat).to_string(),
        ObjectDetailColumn::AutoIncrement => status
            .and_then(|status| status.auto_increment)
            .map(|value| value.to_string())
            .unwrap_or_default(),
        ObjectDetailColumn::Modified => status
            .and_then(|status| status.updated.clone())
            .unwrap_or_default(),
        ObjectDetailColumn::DataLength => status
            .and_then(|status| status.data_length)
            .map(human_size)
            .unwrap_or_default(),
        ObjectDetailColumn::Engine => status
            .and_then(|status| status.engine.clone())
            .unwrap_or_default(),
        ObjectDetailColumn::Rows => status
            .and_then(|status| status.rows)
            .map(|value| value.to_string())
            .unwrap_or_default(),
        ObjectDetailColumn::Comment => single_line(
            &status
                .and_then(|status| status.comment.clone())
                .unwrap_or_default(),
        ),
        ObjectDetailColumn::Updatable => {
            if table.updatable {
                t!("common.yes").to_string()
            } else {
                t!("common.no").to_string()
            }
        }
    }
}

/// The content-fitted widths of the Tables/Views 详细列表 columns, in display order.
fn fit_table_detail_widths(
    tables: &[rustgrid_core::TableInfo],
    entries: &[(usize, Option<usize>)],
    statuses: Option<&[(String, rustgrid_core::TableStatus)]>,
    columns: &[ObjectDetailColumn],
    flat: bool,
) -> Vec<f32> {
    let mut longest: Vec<f32> = columns
        .iter()
        .map(|column| {
            let icon_room = if *column == ObjectDetailColumn::Name {
                30.0
            } else {
                0.0
            };
            ui::approx_text_width(&column.label()) + icon_room
        })
        .collect();
    for &(index, status_index) in entries {
        let table = &tables[index];
        let status = entry_status(statuses, status_index);
        for (column_index, column) in columns.iter().enumerate() {
            let icon_room = if *column == ObjectDetailColumn::Name {
                30.0
            } else {
                0.0
            };
            let text = table_column_text(*column, table, status, flat);
            longest[column_index] =
                longest[column_index].max(ui::approx_text_width(&text) + icon_room);
        }
    }
    columns
        .iter()
        .zip(longest)
        .map(|(column, longest)| ui::detail_column_width(longest, column.min_width()))
        .collect()
}

/// The content-fitted widths of the key-value list columns (分组 / 键名 / 类型 / TTL / 内存 / 值).
fn fit_key_detail_widths(
    tables: &[rustgrid_core::TableInfo],
    entries: &[(usize, Option<usize>)],
    statuses: Option<&[(String, rustgrid_core::TableStatus)]>,
) -> Vec<f32> {
    let labels = [
        t!("redis.key.group").to_string(),
        t!("redis.key.name").to_string(),
        t!("redis.key.type").to_string(),
        t!("redis.key.ttl").to_string(),
        t!("redis.key.memory").to_string(),
        t!("redis.key.value").to_string(),
    ];
    let mut longest = [
        ui::approx_text_width(&labels[0]),
        ui::approx_text_width(&labels[1]) + 30.0,
        ui::approx_text_width(&labels[2]),
        ui::approx_text_width(&labels[3]),
        ui::approx_text_width(&labels[4]),
        ui::approx_text_width(&labels[5]),
    ];
    for &(index, status_index) in entries {
        let table = &tables[index];
        let status = entry_status(statuses, status_index);
        longest[0] = longest[0].max(ui::approx_text_width(&key_group(&table.name)));
        longest[1] = longest[1].max(ui::approx_text_width(&object_display(&table.name)) + 30.0);
        longest[2] = longest[2].max(ui::approx_text_width(
            status
                .and_then(|status| status.engine.as_deref())
                .unwrap_or_default(),
        ));
        longest[3] = longest[3].max(ui::approx_text_width(
            &status
                .and_then(|status| status.ttl)
                .map(|ttl| ttl.to_string())
                .unwrap_or_default(),
        ));
        longest[4] = longest[4].max(ui::approx_text_width(
            &status
                .and_then(|status| status.data_length)
                .map(human_size)
                .unwrap_or_default(),
        ));
        longest[5] = longest[5].max(ui::approx_text_width(&key_preview(status)));
    }
    let mins: [f32; 6] = [120.0, 220.0, 90.0, 80.0, 100.0, 160.0];
    longest
        .iter()
        .zip(mins)
        .map(|(longest, min)| ui::detail_column_width(*longest, min))
        .collect()
}

/// The content-fitted widths of the Functions 详细列表 columns (名 / 修改日期 / 函数类型 / 决定性 /
/// 注释).
fn fit_routine_detail_widths(
    routines: &[RoutineInfo],
    entries: &[(usize, Option<usize>)],
    flat: bool,
) -> Vec<f32> {
    let yes = t!("common.yes").to_string();
    let no = t!("common.no").to_string();
    let mut longest = [
        ui::approx_text_width(&t!("common.name")) + 30.0,
        ui::approx_text_width(&t!("routine.col.modified")),
        ui::approx_text_width(&t!("routine.col.kind")),
        ui::approx_text_width(&t!("routine.col.deterministic")),
        ui::approx_text_width(&t!("routine.field.comment")),
    ];
    for &(index, _) in entries {
        let routine = &routines[index];
        longest[0] =
            longest[0].max(ui::approx_text_width(object_label(&routine.name, flat)) + 30.0);
        longest[1] = longest[1].max(ui::approx_text_width(
            &routine.modified.clone().unwrap_or_default(),
        ));
        longest[2] = longest[2].max(ui::approx_text_width(routine.kind.sql_name()));
        longest[3] = longest[3].max(ui::approx_text_width(if routine.deterministic {
            &yes
        } else {
            &no
        }));
        longest[4] = longest[4].max(ui::approx_text_width(&single_line(&routine.comment)));
    }
    vec![
        ui::detail_column_width(longest[0], 220.0),
        ui::detail_column_width(longest[1], 140.0),
        ui::detail_column_width(longest[2], 100.0),
        ui::detail_column_width(longest[3], 90.0),
        ui::detail_column_width(longest[4], 160.0),
    ]
}

/// The content-fitted widths of the Sequences 详细列表 columns: 名称 / 数据类型 / 起始值 /
/// 最小值 / 最大值 / 步长 / 缓存 / 循环 / 已存储值.
fn fit_sequence_detail_widths(
    sequences: &[rustgrid_core::SequenceInfo],
    entries: &[(usize, Option<usize>)],
    flat: bool,
) -> Vec<f32> {
    let dash = "—".to_string();
    let number = |value: Option<i128>| {
        value
            .map(|value| value.to_string())
            .unwrap_or_else(|| dash.clone())
    };
    let yes = t!("common.yes").to_string();
    let no = t!("common.no").to_string();
    let mut longest = [
        ui::approx_text_width(&t!("common.name")) + 30.0,
        ui::approx_text_width(&t!("sequence.field.data_type")),
        ui::approx_text_width(&t!("sequence.field.start")),
        ui::approx_text_width(&t!("sequence.field.min")),
        ui::approx_text_width(&t!("sequence.field.max")),
        ui::approx_text_width(&t!("sequence.field.increment")),
        ui::approx_text_width(&t!("sequence.field.cache")),
        ui::approx_text_width(&t!("sequence.field.cycle")),
        ui::approx_text_width(&t!("sequence.field.last_value")),
    ];
    for &(index, _) in entries {
        let sequence = &sequences[index];
        longest[0] =
            longest[0].max(ui::approx_text_width(object_label(&sequence.name, flat)) + 30.0);
        longest[1] = longest[1].max(ui::approx_text_width(&sequence.data_type));
        longest[2] = longest[2].max(ui::approx_text_width(&number(sequence.start)));
        longest[3] = longest[3].max(ui::approx_text_width(&number(sequence.minimum)));
        longest[4] = longest[4].max(ui::approx_text_width(&number(sequence.maximum)));
        longest[5] = longest[5].max(ui::approx_text_width(&number(sequence.increment)));
        longest[6] = longest[6].max(ui::approx_text_width(&number(sequence.cache)));
        longest[7] = longest[7].max(ui::approx_text_width(if sequence.cycle {
            &yes
        } else {
            &no
        }));
        longest[8] = longest[8].max(ui::approx_text_width(&number(sequence.last_value)));
    }
    let mins: [f32; 9] = [220.0, 110.0, 100.0, 100.0, 100.0, 90.0, 90.0, 80.0, 140.0];
    longest
        .iter()
        .zip(mins)
        .map(|(longest, min)| ui::detail_column_width(*longest, min))
        .collect()
}

/// The small type badge before a key name in the key list (`S`/`H`/`L`/`E`/`Z`/`X`, like the
/// HTML prototype's type icons).
pub(super) fn key_type_badge(kind: &str, theme: Theme) -> AnyElement {
    let lower = kind.to_ascii_lowercase();
    let (letter, color) = match lower.as_str() {
        "string" => ("S", theme.brand),
        "hash" => ("H", theme.icon_database),
        "list" => ("L", theme.icon_functions),
        "set" => ("E", theme.icon_view),
        "zset" => ("Z", theme.danger),
        "stream" => ("X", theme.icon_tables),
        "json" => ("J", theme.brand),
        _ => {
            return div().w(px(16.0)).flex_none().into_any_element();
        }
    };
    div()
        .w(px(16.0))
        .h(px(16.0))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .border_1()
        .border_color(rgb(color))
        .text_size(px(9.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color))
        .child(letter)
        .into_any_element()
}

/// The 分组 of one key: the prefix through its first `:`, the same split the tree's namespace
/// folders use (`sys_dict:cache` belongs to `sys_dict:`). A key without a colon has no group.
fn key_group(name: &str) -> String {
    match name.find(':') {
        Some(index) => name[..=index].to_string(),
        None => String::new(),
    }
}

/// The sort value of one key-value key-list cell: 分组 / 键名 / 类型 / TTL / 内存 / 值.
fn key_sort_key(
    table: &rustgrid_core::TableInfo,
    status: Option<&rustgrid_core::TableStatus>,
    column: usize,
) -> SortKey {
    match column {
        0 => SortKey::text(&key_group(&table.name)),
        2 => SortKey::opt_text(status.and_then(|s| s.engine.as_deref())),
        3 => SortKey::number(status.and_then(|s| s.ttl).map(|v| v as f64)),
        4 => SortKey::number(status.and_then(|s| s.data_length).map(|v| v as f64)),
        5 => SortKey::text(&key_preview(status)),
        _ => SortKey::text(&object_display(&table.name)),
    }
}

/// The 值 column's one-line preview of one key: a string key's leading characters, or a
/// collection's entry count (a collection has no single value to show). The cell truncates what
/// does not fit and offers the rest on hover.
fn key_preview(status: Option<&rustgrid_core::TableStatus>) -> String {
    let Some(status) = status else {
        return String::new();
    };
    if let Some(preview) = status.preview.as_deref() {
        return single_line(preview);
    }
    match status.rows {
        Some(rows) => format!("{rows} {}", t!("redis.key.entries")),
        None => String::new(),
    }
}

/// The sort value of one Functions 详细列表 cell: 名 / 修改日期 / 函数类型 / 决定性 / 注释.
fn routine_sort_key(routine: &RoutineInfo, column: usize, flat: bool) -> SortKey {
    let yes = t!("common.yes").to_string();
    let no = t!("common.no").to_string();
    match column {
        1 => SortKey::opt_text(routine.modified.as_deref()),
        2 => SortKey::text(routine.kind.sql_name()),
        3 => SortKey::text(if routine.deterministic { &yes } else { &no }),
        4 => SortKey::text(&single_line(&routine.comment)),
        _ => SortKey::text(object_label(&routine.name, flat)),
    }
}

/// The sort value of one Sequences 详细列表 cell: 名称 / 数据类型 / 起始值 / 最小值 / 最大值 /
/// 步长 / 缓存 / 循环 / 已存储值.
fn sequence_sort_key(sequence: &rustgrid_core::SequenceInfo, column: usize, flat: bool) -> SortKey {
    let yes = t!("common.yes").to_string();
    let no = t!("common.no").to_string();
    let as_number = |value: Option<i128>| SortKey::number(value.map(|v| v as f64));
    match column {
        1 => SortKey::text(&sequence.data_type),
        2 => as_number(sequence.start),
        3 => as_number(sequence.minimum),
        4 => as_number(sequence.maximum),
        5 => as_number(sequence.increment),
        6 => as_number(sequence.cache),
        7 => SortKey::text(if sequence.cycle { &yes } else { &no }),
        8 => as_number(sequence.last_value),
        _ => SortKey::text(object_label(&sequence.name, flat)),
    }
}

/// The schema prefix of a schema-qualified object name (`dbo` in `dbo.users`).
fn schema_of(name: &str) -> Option<&str> {
    name.split_once('.')
        .filter(|(schema, object)| !schema.is_empty() && !object.is_empty())
        .map(|(schema, _)| schema)
}

/// The bare object name (`wes_station` for `dbo.wes_station`), borrowed from the stored name.
pub(super) fn object_bare_name(name: &str) -> &str {
    name.split_once('.')
        .filter(|(schema, object)| !schema.is_empty() && !object.is_empty())
        .map(|(_, object)| object)
        .unwrap_or(name)
}

/// The bare object name shown in lists (`wes_station` for `dbo.wes_station`); the schema is
/// already implied by the selected schema node. Shared with the in-place rename editor, which must
/// prefill the bare name rather than the internal `schema.object` identity.
pub(super) fn object_display(name: &str) -> String {
    object_bare_name(name).to_string()
}

/// The name an object list shows: the bare name, or the qualified one when the list mixes every
/// schema's objects (`flat`), where the bare name alone would be ambiguous.
fn object_label(name: &str, flat: bool) -> &str {
    if flat { name } else { object_bare_name(name) }
}

/// Wrap an object row/tile so it publishes its window-space rectangle for the marquee.
fn object_row_with_rect(
    app: WeakEntity<AppView>,
    row: impl IntoElement + 'static,
    key: String,
) -> AnyElement {
    super::list_ops::row_with_rect(app, row, MarqueeTarget::Objects, key)
}

/// One object-list navigation key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ObjectStep {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
}

/// Where `step` moves the selection in a list of `count` objects laid out column-major with
/// `per_column` items per column (`usize::MAX` for the single-column 详细列表), paging by `page`
/// items. With nothing selected any key starts at the first object. `None` means "stay".
fn object_nav_target(
    current: Option<usize>,
    count: usize,
    step: ObjectStep,
    per_column: usize,
    page: usize,
) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let last = count - 1;
    let Some(index) = current else {
        return Some(0);
    };
    let target = match step {
        ObjectStep::Up => index.checked_sub(1)?,
        ObjectStep::Down => (index + 1).min(last),
        // Left / Right move one column in the 平铺网格; the 详细列表 has a single column.
        ObjectStep::Left if per_column != usize::MAX => index.checked_sub(per_column)?,
        ObjectStep::Right if per_column != usize::MAX => {
            // Into the next column's same row, or its last item when that column is shorter.
            if index / per_column == last / per_column {
                return None;
            }
            (index + per_column).min(last)
        }
        ObjectStep::Left | ObjectStep::Right => return None,
        ObjectStep::PageUp => index.saturating_sub(page.max(1)),
        ObjectStep::PageDown => (index + page.max(1)).min(last),
        ObjectStep::Home => 0,
        ObjectStep::End => last,
    };
    (target != index).then_some(target)
}

/// The tree leaf an object list row stands for, so selecting the row can move the connection
/// tree's cursor onto the same object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ObjectLeafKind {
    Table,
    View,
    Routine,
    Sequence,
}

impl AppView {
    /// Put the connection tree's cursor on an object list row's leaf. Returns `false` when the
    /// database is not loaded (the caller may fall back to the database row).
    pub(super) fn reveal_object_in_tree(
        &mut self,
        connection_index: usize,
        database_index: usize,
        name: &str,
        kind: ObjectLeafKind,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some(node) = self.connections.get(connection_index) else {
            return false;
        };
        let Loadable::Loaded(databases) = &node.databases else {
            return false;
        };
        let Some(database) = databases.get(database_index) else {
            return false;
        };
        // Only an object the tree actually lists has a leaf to highlight: a tab restored before
        // the catalog loaded (or one whose object was dropped) falls back to the database row.
        let present = match kind {
            ObjectLeafKind::Table | ObjectLeafKind::View => {
                let want_view = matches!(kind, ObjectLeafKind::View);
                matches!(
                    &database.tables,
                    Loadable::Loaded(tables) if tables.iter().any(|table| {
                        table.name == name
                            && matches!(table.kind, rustgrid_core::ObjectKind::View) == want_view
                    })
                )
            }
            ObjectLeafKind::Routine => matches!(
                &database.routines,
                Loadable::Loaded(routines) if routines.iter().any(|routine| routine.name == name)
            ),
            ObjectLeafKind::Sequence => matches!(
                &database.sequences,
                Loadable::Loaded(sequences) if sequences.iter().any(|sequence| sequence.name == name)
            ),
        };
        if !present {
            return false;
        }
        // Do not expand anything: selecting a row in a list never opens the tree. The cursor
        // moves, and the leaf only paints where the user already has its path expanded — the
        // same rule the query and backup lists follow.
        let id = match kind {
            ObjectLeafKind::Table | ObjectLeafKind::View => {
                format!("tbl-{connection_index}-{database_index}-{name}")
            }
            ObjectLeafKind::Routine => format!("rtn-{connection_index}-{database_index}-{name}"),
            ObjectLeafKind::Sequence => format!("seq-{connection_index}-{database_index}-{name}"),
        };
        let selected_table = match kind {
            ObjectLeafKind::Table | ObjectLeafKind::View => Some((
                connection_index,
                database_index,
                name.to_string(),
                kind == ObjectLeafKind::View,
            )),
            ObjectLeafKind::Routine | ObjectLeafKind::Sequence => None,
        };
        // The cursor update touches the tree entity, which may already be updating when this is
        // reached from a tree row's own listener; defer it like the tree's other row actions.
        let pane = self.tree_pane.clone();
        cx.defer(move |cx| {
            pane.update(cx, |pane, cx| {
                if pane.selected.as_deref() != Some(id.as_str()) {
                    pane.selected = Some(id);
                    pane.selected_table = selected_table;
                    cx.notify();
                }
            });
        });
        cx.notify();
        true
    }

    /// The Redis key-list toolbar: the same flat icon+label toolbar items as the other object
    /// lists, plus the active namespace chip.
    fn render_key_object_toolbar(
        &self,
        pane: &Entity<ObjectPane>,
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> Div {
        let (connection_index, database_index, category, selected) = {
            let pane = pane.read(cx);
            (
                pane.connection_index,
                pane.database_index,
                pane.category,
                pane.selected.clone(),
            )
        };
        let selected_key = selected.or_else(|| self.objects_selection.items().first().cloned());
        let namespace = self
            .connections
            .get(connection_index)
            .and_then(|node| match &node.databases {
                Loadable::Loaded(databases) => databases.get(database_index),
                _ => None,
            })
            .and_then(|database| database.object_pattern.clone());
        // A key created while a namespace is active starts inside it (`login_tokens:*` becomes
        // `login_tokens:` in the name field).
        let new_key_group = namespace
            .as_deref()
            .map(|pattern| pattern.trim_end_matches('*').to_string());
        let pane_for_delete = pane.clone();

        let ttl_connection = connection_index;
        let ttl_database = database_index;
        let ttl_key = selected_key.clone();
        let mut left = div()
            .flex()
            .flex_row()
            .items_center()
            .child(self.toolbar_item(
                "obj-new-key",
                "icons/new_table.svg",
                t!("redis.key.new").to_string(),
                true,
                cx.listener(move |this, _event, _window, cx| {
                    this.start_new_key_dialog(
                        connection_index,
                        database_index,
                        new_key_group.clone(),
                        cx,
                    );
                }),
            ))
            .child(toolbar_separator(theme))
            .child(self.toolbar_item_action(
                "obj-delete",
                "icons/delete_table.svg",
                t!("connection.delete").to_string(),
                true,
                &ObjectDelete,
                Some(OBJECT_LIST_CONTEXT),
                cx.listener(move |this, _event, _window, cx| {
                    let (connection_index, database_index, is_view) =
                        object_scope(&pane_for_delete, cx);
                    if is_view {
                        return;
                    }
                    let mut names = this.objects_selection.items();
                    if names.is_empty() {
                        let Some((_, _, name, _)) = object_selection(&pane_for_delete, cx) else {
                            return;
                        };
                        names.push(name);
                    }
                    this.delete_confirm = Some(DeleteConfirm::Tables {
                        connection_index,
                        database_index,
                        names,
                    });
                    cx.notify();
                }),
            ))
            .child(toolbar_separator(theme))
            .child(self.toolbar_item(
                "obj-key-ttl",
                "icons/clock.svg",
                t!("redis.tools.key_apply_ttl").to_string(),
                ttl_key.is_some(),
                cx.listener(move |this, _event, _window, cx| {
                    let Some(key) = ttl_key.clone() else {
                        return;
                    };
                    this.start_key_ttl_dialog(ttl_connection, ttl_database, key, cx);
                }),
            ))
            .child(toolbar_separator(theme))
            .child(self.toolbar_item_action(
                "obj-refresh",
                "icons/refresh.svg",
                t!("common.refresh").to_string(),
                true,
                &RefreshPage,
                Some(PAGE_CONTEXT),
                cx.listener(move |this, _event, _window, cx| {
                    this.refresh_object_category(
                        Category::Tables,
                        connection_index,
                        database_index,
                        cx,
                    );
                }),
            ));
        if let Some(namespace) = namespace {
            left = left.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .ml_2()
                    .pl_2()
                    .pr_1()
                    .py_0p5()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.toolbar_bg))
                    .text_size(px(11.5))
                    .text_color(rgb(theme.text_muted))
                    .child(format!("{}: {namespace}*", t!("redis.key.directory")))
                    .child(
                        div()
                            .id("obj-key-namespace-clear")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(14.0))
                            .h(px(14.0))
                            .rounded_sm()
                            .cursor_pointer()
                            .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
                            .on_click(cx.listener(move |this, _event, _window, cx| {
                                this.select_key_namespace(
                                    connection_index,
                                    database_index,
                                    None,
                                    cx,
                                );
                            }))
                            .child("✕"),
                    ),
            );
        }

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2()
            .py_1()
            .bg(rgb(theme.toolbar_bg))
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(left)
            .child(self.render_object_view_controls(category, cx))
    }

    pub(super) fn render_object_toolbar(
        &self,
        pane: &Entity<ObjectPane>,
        cx: &mut Context<'_, Self>,
    ) -> Div {
        let theme = self.theme;
        let (category, single_selected, connection_index, database_index) = {
            let pane = pane.read(cx);
            (
                pane.category,
                pane.selected.is_some(),
                pane.connection_index,
                pane.database_index,
            )
        };
        if category == Category::Queries {
            return self.render_query_object_toolbar(cx);
        }
        if category == Category::Functions {
            return self.render_routine_object_toolbar(pane, cx);
        }
        if category == Category::Sequences {
            return self.render_sequence_object_toolbar(pane, cx);
        }
        if category == Category::Views {
            return self.render_view_object_toolbar(pane, cx);
        }
        let designer_enabled = self.driver_supports_table_designer(connection_index);
        let key_value = self.driver_supports(connection_index, DriverCapability::KeyValue);
        let documents = self.driver_supports(connection_index, DriverCapability::Documents);
        if key_value {
            return self.render_key_object_toolbar(pane, theme, cx);
        }
        let open_label = if key_value {
            t!("redis.key.open").to_string()
        } else if documents {
            t!("object.open_collection").to_string()
        } else {
            t!("object.open_table").to_string()
        };
        let delete_label = if key_value {
            t!("redis.key.delete").to_string()
        } else if documents {
            t!("object.delete_collection").to_string()
        } else {
            t!("object.delete_table").to_string()
        };
        let has_selection = single_selected || !self.objects_selection.is_empty();
        // Opening, deleting and exporting work off the multi-selection; designing a table only
        // makes sense for the single selected object.
        let open_enabled = category == Category::Tables && has_selection;
        let design_enabled =
            category == Category::Tables && single_selected && (designer_enabled || documents);
        let new_enabled = category == Category::Tables && (designer_enabled || documents);
        let delete_enabled = category == Category::Tables && has_selection;
        let export_enabled = category == Category::Tables && has_selection;
        let import_enabled = category == Category::Tables
            && self
                .database_name(connection_index, database_index)
                .is_some();
        let pane_for_open = pane.clone();
        let pane_for_design = pane.clone();
        let pane_for_new = pane.clone();
        let pane_for_export = pane.clone();
        let pane_for_import = pane.clone();
        let pane_for_delete = pane.clone();
        let pane_for_refresh = pane.clone();
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2()
            .py_1()
            .bg(rgb(theme.toolbar_bg))
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(self.toolbar_item_action(
                        "obj-open",
                        "icons/open_table.svg",
                        open_label.clone(),
                        open_enabled,
                        &ObjectOpen,
                        Some(OBJECT_LIST_CONTEXT),
                        cx.listener(move |this, _event, _window, cx| {
                            let (connection_index, database_index, names, is_view) =
                                object_list_open_names(&pane_for_open, this, cx);
                            if names.is_empty() {
                                return;
                            }
                            this.open_selected_objects(
                                connection_index,
                                database_index,
                                names,
                                is_view,
                                cx,
                            );
                        }),
                    ))
                    .when(!key_value, |bar| {
                        bar.child(toolbar_separator(theme))
                            .child(self.toolbar_item_action(
                                "obj-design",
                                "icons/design_table.svg",
                                if documents {
                                    t!("object.design_collection").to_string()
                                } else {
                                    t!("object.design_table").to_string()
                                },
                                design_enabled,
                                &ObjectDesign,
                                Some(OBJECT_LIST_CONTEXT),
                                cx.listener(move |this, _event, _window, cx| {
                                    let Some((connection_index, database_index, name, is_view)) =
                                        object_selection(&pane_for_design, cx)
                                    else {
                                        return;
                                    };
                                    if documents {
                                        if !is_view {
                                            this.open_design_collection(
                                                connection_index,
                                                database_index,
                                                name,
                                                cx,
                                            );
                                        }
                                        return;
                                    }
                                    let Some(database) =
                                        this.database_name(connection_index, database_index)
                                    else {
                                        return;
                                    };
                                    this.open_design_table(
                                        connection_index,
                                        database,
                                        name,
                                        is_view,
                                        cx,
                                    );
                                }),
                            ))
                            .child(toolbar_separator(theme))
                            .child(self.toolbar_item_action(
                                "obj-new",
                                "icons/new_table.svg",
                                if documents {
                                    t!("object.new_collection").to_string()
                                } else {
                                    t!("object.new_table").to_string()
                                },
                                new_enabled,
                                &ObjectNew,
                                Some(OBJECT_LIST_CONTEXT),
                                cx.listener(move |this, _event, _window, cx| {
                                    let (connection_index, database_index) = {
                                        let pane = pane_for_new.read(cx);
                                        (pane.connection_index, pane.database_index)
                                    };
                                    if documents {
                                        this.open_new_collection(
                                            connection_index,
                                            database_index,
                                            cx,
                                        );
                                        return;
                                    }
                                    let Some(database) =
                                        this.database_name(connection_index, database_index)
                                    else {
                                        return;
                                    };
                                    this.open_new_table(connection_index, database, cx);
                                }),
                            ))
                    })
                    .child(toolbar_separator(theme))
                    .child(self.toolbar_item_action(
                        "obj-delete",
                        "icons/delete_table.svg",
                        delete_label.clone(),
                        delete_enabled,
                        &ObjectDelete,
                        Some(OBJECT_LIST_CONTEXT),
                        cx.listener(move |this, _event, _window, cx| {
                            let (connection_index, database_index, is_view) =
                                object_scope(&pane_for_delete, cx);
                            // Views are dropped from the Views toolbar; here only tables.
                            if is_view {
                                return;
                            }
                            let mut names = this.objects_selection.items();
                            if names.is_empty() {
                                let Some((_, _, name, _)) = object_selection(&pane_for_delete, cx)
                                else {
                                    return;
                                };
                                names.push(name);
                            }
                            this.delete_confirm = Some(DeleteConfirm::Tables {
                                connection_index,
                                database_index,
                                names,
                            });
                            cx.notify();
                        }),
                    ))
                    .when(!key_value, |bar| {
                        bar.child(toolbar_separator(theme)).child(self.toolbar_item(
                            "obj-import",
                            "icons/import.svg",
                            t!("object.import").to_string(),
                            import_enabled,
                            cx.listener(move |this, _event, _window, cx| {
                                let (connection_index, database_index, schema) = {
                                    let pane = pane_for_import.read(cx);
                                    (
                                        pane.connection_index,
                                        pane.database_index,
                                        pane.schema.clone(),
                                    )
                                };
                                this.open_import_wizard(
                                    connection_index,
                                    database_index,
                                    schema,
                                    None,
                                    cx,
                                );
                            }),
                        ))
                    })
                    .when(!key_value, |bar| {
                        bar.child(toolbar_separator(theme)).child(self.toolbar_item(
                            "obj-export",
                            "icons/export.svg",
                            t!("object.export").to_string(),
                            export_enabled,
                            cx.listener(move |this, _event, _window, cx| {
                                let (connection_index, database_index, is_view) =
                                    object_scope(&pane_for_export, cx);
                                if is_view {
                                    return;
                                }
                                let names = this.objects_selection.items();
                                let names = if names.is_empty() {
                                    let Some((_, _, name, _)) =
                                        object_selection(&pane_for_export, cx)
                                    else {
                                        return;
                                    };
                                    vec![name]
                                } else {
                                    names
                                };
                                this.open_export_wizard(
                                    connection_index,
                                    database_index,
                                    &names,
                                    cx,
                                );
                            }),
                        ))
                    })
                    .child(toolbar_separator(theme))
                    .child(self.toolbar_item_action(
                        "obj-refresh",
                        "icons/refresh.svg",
                        t!("common.refresh").to_string(),
                        true,
                        &RefreshPage,
                        Some(PAGE_CONTEXT),
                        cx.listener(move |this, _event, _window, cx| {
                            let (connection_index, database_index) = {
                                let pane = pane_for_refresh.read(cx);
                                (pane.connection_index, pane.database_index)
                            };
                            this.refresh_object_category(
                                Category::Tables,
                                connection_index,
                                database_index,
                                cx,
                            );
                        }),
                    )),
            )
            .child(self.render_object_view_controls(category, cx))
    }

    /// The object toolbar shown for the `Queries` category, including when no database is open.
    pub(super) fn render_query_object_toolbar(&self, cx: &mut Context<'_, Self>) -> Div {
        let theme = self.theme;
        let delete_enabled = !self.selected_query_indices(cx).is_empty();
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2()
            .py_1()
            .bg(rgb(theme.toolbar_bg))
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(self.toolbar_item_action(
                        "obj-new-query",
                        "icons/new_query.svg",
                        t!("main.new_query").to_string(),
                        true,
                        &NewQueryTab,
                        Some(WORKSPACE_CONTEXT),
                        cx.listener(|this, _event, _window, cx| this.open_new_query(cx)),
                    ))
                    .child(toolbar_separator(theme))
                    .child(self.toolbar_item(
                        "obj-delete-query",
                        "icons/delete_table.svg",
                        t!("connection.delete").to_string(),
                        delete_enabled,
                        cx.listener(|this, _event, _window, cx| {
                            this.confirm_delete_selected_queries(cx);
                        }),
                    ))
                    .child(toolbar_separator(theme))
                    .child(self.toolbar_item_action(
                        "obj-refresh-query",
                        "icons/refresh.svg",
                        t!("common.refresh").to_string(),
                        true,
                        &RefreshPage,
                        Some(PAGE_CONTEXT),
                        cx.listener(|this, _event, _window, cx| {
                            this.refresh_query_files_feedback(cx)
                        }),
                    )),
            )
            .child(self.render_object_view_controls(Category::Queries, cx))
    }

    /// The toolbar for the Functions object list (Navicat's 设计函数 / 新建函数 / 删除函数 /
    /// 运行函数).
    fn render_routine_object_toolbar(
        &self,
        pane: &Entity<ObjectPane>,
        cx: &mut Context<'_, Self>,
    ) -> Div {
        let theme = self.theme;
        let has_selection = {
            let pane = pane.read(cx);
            pane.selected.is_some() && pane.selected_routine.is_some()
        };
        let has_database = {
            let pane = pane.read(cx);
            self.database_name(pane.connection_index, pane.database_index)
                .is_some()
        };
        let pane_for_design = pane.clone();
        let pane_for_new = pane.clone();
        let pane_for_delete = pane.clone();
        let pane_for_run = pane.clone();
        let pane_for_refresh = pane.clone();

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2()
            .py_1()
            .bg(rgb(theme.toolbar_bg))
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(self.toolbar_item(
                        "routine-design",
                        "icons/design_table.svg",
                        t!("routine.design").to_string(),
                        has_selection,
                        cx.listener(move |this, _event, _window, cx| {
                            let Some((connection_index, database_index, name, kind)) =
                                routine_selection(&pane_for_design, cx)
                            else {
                                return;
                            };
                            let Some(database) =
                                this.database_name(connection_index, database_index)
                            else {
                                return;
                            };
                            this.open_routine_by_name(connection_index, database, name, kind, cx);
                        }),
                    ))
                    .child(toolbar_separator(theme))
                    .child(self.toolbar_item(
                        "routine-new",
                        "icons/new_table.svg",
                        t!("routine.new").to_string(),
                        has_database,
                        cx.listener(move |this, event: &ClickEvent, _window, cx| {
                            let (connection_index, database_index) = {
                                let pane = pane_for_new.read(cx);
                                (pane.connection_index, pane.database_index)
                            };
                            let position = match event {
                                ClickEvent::Mouse(mouse) => mouse.down.position,
                                _ => return,
                            };
                            this.context_menu = Some(ContextMenu {
                                target: ContextTarget::NewRoutine {
                                    connection_index,
                                    database_index,
                                },
                                position,
                            });
                            cx.notify();
                        }),
                    ))
                    .child(toolbar_separator(theme))
                    .child(self.toolbar_item(
                        "routine-delete",
                        "icons/delete_table.svg",
                        t!("routine.delete").to_string(),
                        has_selection,
                        cx.listener(move |this, _event, _window, cx| {
                            let Some((connection_index, database_index, name, kind)) =
                                routine_selection(&pane_for_delete, cx)
                            else {
                                return;
                            };
                            this.confirm_delete_routine(
                                connection_index,
                                database_index,
                                name,
                                kind,
                                cx,
                            );
                        }),
                    ))
                    .child(toolbar_separator(theme))
                    .child(self.toolbar_item(
                        "routine-run",
                        "icons/run.svg",
                        t!("routine.run").to_string(),
                        has_selection,
                        cx.listener(move |this, _event, _window, cx| {
                            let Some((connection_index, database_index, name, kind)) =
                                routine_selection(&pane_for_run, cx)
                            else {
                                return;
                            };
                            let Some(database) =
                                this.database_name(connection_index, database_index)
                            else {
                                return;
                            };
                            this.run_routine_by_name(connection_index, database, kind, name, cx);
                        }),
                    ))
                    .child(toolbar_separator(theme))
                    .child(self.toolbar_item_action(
                        "routine-refresh",
                        "icons/refresh.svg",
                        t!("common.refresh").to_string(),
                        true,
                        &RefreshPage,
                        Some(PAGE_CONTEXT),
                        cx.listener(move |this, _event, _window, cx| {
                            let (connection_index, database_index) = {
                                let pane = pane_for_refresh.read(cx);
                                (pane.connection_index, pane.database_index)
                            };
                            this.refresh_object_category(
                                Category::Functions,
                                connection_index,
                                database_index,
                                cx,
                            );
                        }),
                    )),
            )
            .child(self.render_object_view_controls(Category::Functions, cx))
    }

    /// The toolbar for the Sequences object list (设计序列 / 刷新).
    fn render_sequence_object_toolbar(
        &self,
        pane: &Entity<ObjectPane>,
        cx: &mut Context<'_, Self>,
    ) -> Div {
        let theme = self.theme;
        let has_selection = pane.read(cx).selected.is_some();
        let pane_for_design = pane.clone();
        let pane_for_refresh = pane.clone();
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2()
            .py_1()
            .bg(rgb(theme.toolbar_bg))
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(self.toolbar_item(
                        "sequence-design",
                        "icons/design_table.svg",
                        t!("sequence.design").to_string(),
                        has_selection,
                        cx.listener(move |this, _event, _window, cx| {
                            let Some((connection_index, database_index, name)) = ({
                                let pane = pane_for_design.read(cx);
                                pane.selected
                                    .clone()
                                    .map(|name| (pane.connection_index, pane.database_index, name))
                            }) else {
                                return;
                            };
                            let Some(database) =
                                this.database_name(connection_index, database_index)
                            else {
                                return;
                            };
                            this.open_sequence_by_name(connection_index, database, name, cx);
                        }),
                    ))
                    .child(toolbar_separator(theme))
                    .child(self.toolbar_item_action(
                        "sequence-refresh",
                        "icons/refresh.svg",
                        t!("common.refresh").to_string(),
                        true,
                        &RefreshPage,
                        Some(PAGE_CONTEXT),
                        cx.listener(move |this, _event, _window, cx| {
                            let (connection_index, database_index) = {
                                let pane = pane_for_refresh.read(cx);
                                (pane.connection_index, pane.database_index)
                            };
                            this.refresh_object_category(
                                Category::Sequences,
                                connection_index,
                                database_index,
                                cx,
                            );
                        }),
                    )),
            )
            .child(self.render_object_view_controls(Category::Sequences, cx))
    }

    /// The toolbar for the Views object list (Navicat's 打开视图 / 设计视图 / 新建视图 /
    /// 删除视图 / 导出向导).
    fn render_view_object_toolbar(
        &self,
        pane: &Entity<ObjectPane>,
        cx: &mut Context<'_, Self>,
    ) -> Div {
        let theme = self.theme;
        let single_selected = {
            let pane = pane.read(cx);
            pane.selected.is_some()
        };
        // Opening and exporting work off the multi-selection; designing and deleting a view only
        // make sense for the single selected object.
        let has_selection = single_selected || !self.objects_selection.is_empty();
        let export_enabled = has_selection;
        let has_database = {
            let pane = pane.read(cx);
            self.database_name(pane.connection_index, pane.database_index)
                .is_some()
        };
        let pane_for_open = pane.clone();
        let pane_for_design = pane.clone();
        let pane_for_new = pane.clone();
        let pane_for_delete = pane.clone();
        let pane_for_export = pane.clone();
        let pane_for_refresh = pane.clone();

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_2()
            .px_2()
            .py_1()
            .bg(rgb(theme.toolbar_bg))
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(self.toolbar_item_action(
                        "view-open",
                        "icons/views.svg",
                        t!("view.open").to_string(),
                        has_selection,
                        &ObjectOpen,
                        Some(OBJECT_LIST_CONTEXT),
                        cx.listener(move |this, _event, _window, cx| {
                            let (connection_index, database_index, names, is_view) =
                                object_list_open_names(&pane_for_open, this, cx);
                            if names.is_empty() {
                                return;
                            }
                            this.open_selected_objects(
                                connection_index,
                                database_index,
                                names,
                                is_view,
                                cx,
                            );
                        }),
                    ))
                    .child(toolbar_separator(theme))
                    .child(self.toolbar_item_action(
                        "view-design",
                        "icons/design_table.svg",
                        t!("view.design").to_string(),
                        single_selected,
                        &ObjectDesign,
                        Some(OBJECT_LIST_CONTEXT),
                        cx.listener(move |this, _event, _window, cx| {
                            let Some((connection_index, database_index, name, _)) =
                                object_selection(&pane_for_design, cx)
                            else {
                                return;
                            };
                            let Some(database) =
                                this.database_name(connection_index, database_index)
                            else {
                                return;
                            };
                            this.open_view(connection_index, database, name, cx);
                        }),
                    ))
                    .child(toolbar_separator(theme))
                    .child(self.toolbar_item_action(
                        "view-new",
                        "icons/new_table.svg",
                        t!("view.new").to_string(),
                        has_database,
                        &ObjectNew,
                        Some(OBJECT_LIST_CONTEXT),
                        cx.listener(move |this, _event, _window, cx| {
                            let (connection_index, database_index) = {
                                let pane = pane_for_new.read(cx);
                                (pane.connection_index, pane.database_index)
                            };
                            let Some(database) =
                                this.database_name(connection_index, database_index)
                            else {
                                return;
                            };
                            this.open_new_view(connection_index, database, cx);
                        }),
                    ))
                    .child(toolbar_separator(theme))
                    .child(self.toolbar_item_action(
                        "view-delete",
                        "icons/delete_table.svg",
                        t!("view.delete").to_string(),
                        single_selected,
                        &ObjectDelete,
                        Some(OBJECT_LIST_CONTEXT),
                        cx.listener(move |this, _event, _window, cx| {
                            let Some((connection_index, database_index, name, _)) =
                                object_selection(&pane_for_delete, cx)
                            else {
                                return;
                            };
                            this.confirm_delete_view(connection_index, database_index, name, cx);
                        }),
                    ))
                    .child(toolbar_separator(theme))
                    .child(self.toolbar_item(
                        "view-export",
                        "icons/export.svg",
                        t!("object.export").to_string(),
                        export_enabled,
                        cx.listener(move |this, _event, _window, cx| {
                            let (connection_index, database_index, _) =
                                object_scope(&pane_for_export, cx);
                            let names = this.objects_selection.items();
                            let names = if names.is_empty() {
                                let Some((_, _, name, _)) = object_selection(&pane_for_export, cx)
                                else {
                                    return;
                                };
                                vec![name]
                            } else {
                                names
                            };
                            this.open_export_wizard(connection_index, database_index, &names, cx);
                        }),
                    ))
                    .child(toolbar_separator(theme))
                    .child(self.toolbar_item_action(
                        "view-refresh",
                        "icons/refresh.svg",
                        t!("common.refresh").to_string(),
                        true,
                        &RefreshPage,
                        Some(PAGE_CONTEXT),
                        cx.listener(move |this, _event, _window, cx| {
                            let (connection_index, database_index) = {
                                let pane = pane_for_refresh.read(cx);
                                (pane.connection_index, pane.database_index)
                            };
                            this.refresh_object_category(
                                Category::Views,
                                connection_index,
                                database_index,
                                cx,
                            );
                        }),
                    )),
            )
            .child(self.render_object_view_controls(Category::Views, cx))
    }

    /// The 详细列表 / 平铺网格 switch plus the search box, shared by the object toolbars. The
    /// switch sits to the left of, and adjacent to, the search box.
    pub(super) fn render_object_view_controls(
        &self,
        category: Category,
        cx: &mut Context<'_, Self>,
    ) -> Div {
        let theme = self.theme;
        let page = view_page_for_category(category);
        let weak = cx.weak_entity();
        let on_select = Rc::new(
            move |mode: ViewMode, _event: &ClickEvent, _window: &mut Window, cx: &mut App| {
                let _ = weak.update(cx, |app, cx| app.set_view_mode(page, mode, cx));
            },
        );
        let view_mode = self.view_mode(page);
        // The key list has one layout (the detailed key table), so its 详细列表 / 平铺网格 toggle
        // is not shown at all.
        let key_list = category == Category::Tables
            && self
                .object_pane
                .as_ref()
                .is_some_and(|pane| pane.read(cx).key_value);
        let mut controls = div().flex().flex_row().items_center().gap_2();
        if !key_list {
            controls = controls.child(ui::view_mode_toggle(theme, view_mode, on_select));
        }
        controls = controls.child(self.render_object_search(cx));
        // The Tables 详细列表's 配置显示列 button sits at the far right of the toolbar.
        if category == Category::Tables && !key_list && view_mode == ViewMode::Detail {
            let anchor = self.object_columns_anchor.clone();
            let active = self.object_columns_open;
            controls = controls.child(
                div()
                    .flex()
                    .flex_none()
                    .on_children_prepainted(move |bounds, _window, _cx| {
                        if let Some(first) = bounds.first() {
                            *anchor.borrow_mut() = Point::new(first.right(), first.bottom());
                        }
                    })
                    .child(
                        ui::icon_button(
                            "object-columns-toggle",
                            "icons/columns.svg",
                            if active { theme.brand } else { theme.text },
                            24.0,
                            24.0,
                            false,
                            theme,
                            cx.listener(|this, _event, _window, cx| {
                                this.toggle_object_columns_popup(cx);
                            }),
                        )
                        .tooltip(ui::text_tooltip(t!("object.columns.configure").to_string())),
                    ),
            );
        }
        controls
    }

    pub(super) fn render_object_search(&self, _cx: &mut Context<'_, Self>) -> impl IntoElement {
        div()
            .w(px(220.0))
            .h(px(24.0))
            .child(self.object_search_input.clone())
    }

    /// The list page whose search the shared box currently edits: the saved-query list on the 查询
    /// main tab, otherwise the object list's category (表 / 视图 / 函数). `None` when the shown page
    /// keeps its own search box (用户, 备份) or the content pane shows something else entirely.
    fn object_search_page(&self, cx: &App) -> Option<&'static str> {
        if self.effective_main_tab(cx) == MainTab::Queries {
            return Some(VIEW_PAGE_QUERIES);
        }
        let category = self
            .object_pane
            .as_ref()
            .map(|pane| pane.read(cx).category)?;
        match category {
            Category::Tables | Category::Views | Category::Functions | Category::Sequences => {
                Some(view_page_for_category(category))
            }
            _ => None,
        }
    }

    /// One list's search text (`VIEW_PAGE_*`), empty when nothing was typed there.
    pub(super) fn object_search_text(&self, page: &str) -> String {
        self.object_searches.get(page).cloned().unwrap_or_default()
    }

    /// Store the search box's text under the page it edits. The box is one field shared by several
    /// lists, so the text is filed per page: 表's search never filters 查询, and so on.
    pub(super) fn set_object_search(&mut self, text: String, cx: &mut Context<'_, Self>) {
        if let Some(page) = self.object_search_page(cx) {
            if text.is_empty() {
                self.object_searches.remove(page);
            } else {
                self.object_searches.insert(page.to_string(), text);
            }
        }
        self.notify_object_pane(cx);
        cx.notify();
    }

    /// Keep the search box showing the active list's own text: switching 表 ↔ 视图 ↔ 函数 ↔ 查询
    /// swaps the field's content instead of letting one list's search filter another.
    pub(super) fn sync_object_search(&mut self, cx: &mut Context<'_, Self>) {
        let page = self.object_search_page(cx);
        if self.search_box_page == page {
            return;
        }
        self.search_box_page = page;
        let Some(page) = page else {
            return;
        };
        let text = self.object_search_text(page);
        self.object_search_input
            .update(cx, |input, cx| input.set_text(text, cx));
    }

    /// Clear the shown list's search and list every object again.
    pub(super) fn clear_object_search(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(page) = self.object_search_page(cx) {
            self.object_searches.remove(page);
        }
        self.object_search_input
            .update(cx, |input, cx| input.set_text("", cx));
        self.notify_object_pane(cx);
        cx.notify();
    }

    /// Ctrl/Cmd+F while the object list holds focus moves the caret into the toolbar's search box,
    /// so filtering the list never needs the mouse. The toolbar — and so the box — renders inside
    /// the list's key context, so pressing the shortcut again just re-focuses the same field.
    pub(super) fn focus_object_search(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.object_search_input
            .update(cx, |input, cx| input.focus_state(window, cx));
        cx.notify();
    }

    /// Clear every list's search unless 保留对象搜索 is on: the searches are then kept while the
    /// shown tab, database, schema or connection changes. With the setting off a switch forgets
    /// them all, so coming back shows every object again.
    pub(super) fn clear_object_search_unless_kept(&mut self, cx: &mut Context<'_, Self>) {
        if self.preserve_object_search || self.object_searches.is_empty() {
            return;
        }
        self.object_searches.clear();
        self.object_search_input
            .update(cx, |input, cx| input.set_text("", cx));
        self.notify_object_pane(cx);
        cx.notify();
    }

    /// Clear one main tab's own search. Every click on a main tab runs this, so re-entering 表
    /// after filtering shows the whole list again — Navicat's behaviour — no matter what
    /// 保留对象搜索 says. That setting now only decides whether a database/connection switch keeps
    /// the searches; it no longer makes a tab's box impossible to clear.
    pub(super) fn clear_main_tab_search(&mut self, tab: MainTab, cx: &mut Context<'_, Self>) {
        let page = match tab {
            MainTab::Tables => Some(VIEW_PAGE_TABLES),
            MainTab::Views => Some(VIEW_PAGE_VIEWS),
            MainTab::Functions => Some(VIEW_PAGE_FUNCTIONS),
            MainTab::Sequences => Some(VIEW_PAGE_SEQUENCES),
            MainTab::Queries => Some(VIEW_PAGE_QUERIES),
            _ => None,
        };
        if let Some(page) = page {
            let had = self.object_searches.remove(page).is_some();
            if self.search_box_page == Some(page) {
                self.object_search_input
                    .update(cx, |input, cx| input.set_text("", cx));
            }
            if had {
                self.notify_object_pane(cx);
                cx.notify();
            }
        }
        if tab == MainTab::Users && !self.user_search.is_empty() {
            self.user_search.clear();
            self.user_search_input
                .update(cx, |input, cx| input.set_text("", cx));
            cx.notify();
        }
        if tab == MainTab::Backups && !self.backup_search.is_empty() {
            self.backup_search.clear();
            self.backup_search_input
                .update(cx, |input, cx| input.set_text("", cx));
            cx.notify();
        }
    }

    /// The content of the object status shown in the window's bottom status bar: item count on the
    /// left, connection and database on the right (Navicat layout).
    pub(super) fn render_object_status(
        &self,
        pane: &Entity<ObjectPane>,
        cx: &Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let (connection_index, database_index, schema, category) = {
            let pane = pane.read(cx);
            (
                pane.connection_index,
                pane.database_index,
                pane.schema.clone(),
                pane.category,
            )
        };
        let connection_name = self
            .connections
            .get(connection_index)
            .map(|node| node.profile.name.clone())
            .unwrap_or_default();
        let database_name = self
            .database_name(connection_index, database_index)
            .unwrap_or_default();
        let count = if category == Category::Queries {
            self.sorted_visible_query_files(cx, &self.object_search_text(VIEW_PAGE_QUERIES))
                .len()
        } else {
            self.object_count(
                connection_index,
                database_index,
                schema.as_deref(),
                category,
            )
        };
        let noun = if category == Category::Tables
            && self.driver_supports(connection_index, DriverCapability::KeyValue)
        {
            t!("redis.key.noun").to_string()
        } else if category == Category::Tables
            && self.driver_supports(connection_index, DriverCapability::Documents)
        {
            t!("common.collections").to_string()
        } else {
            t!(category.label()).to_string()
        };

        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .w_full()
            .px_2()
            .text_size(px(12.0))
            .child(
                div()
                    .text_color(rgb(theme.text))
                    .child(format!("{count} {noun}")),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .text_color(rgb(theme.text))
                            .child(tree_icon("icons/connection.svg", theme.icon_connection))
                            .child(connection_name),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .text_color(rgb(theme.text))
                            .child(tree_icon("icons/database.svg", theme.icon_database))
                            .child(database_name),
                    ),
            )
    }

    fn object_count(
        &self,
        connection_index: usize,
        database_index: usize,
        schema: Option<&str>,
        category: Category,
    ) -> usize {
        let Some(node) = self.connections.get(connection_index) else {
            return 0;
        };
        let Loadable::Loaded(databases) = &node.databases else {
            return 0;
        };
        let Some(database) = databases.get(database_index) else {
            return 0;
        };
        let in_schema = |name: &str| schema.is_none_or(|scope| schema_of(name) == Some(scope));
        if category == Category::Functions {
            return match &database.routines {
                Loadable::Loaded(routines) => routines
                    .iter()
                    .filter(|routine| in_schema(&routine.name))
                    .count(),
                _ => 0,
            };
        }
        if category == Category::Sequences {
            return match &database.sequences {
                Loadable::Loaded(sequences) => sequences
                    .iter()
                    .filter(|sequence| in_schema(&sequence.name))
                    .count(),
                _ => 0,
            };
        }
        let Loadable::Loaded(tables) = &database.tables else {
            return 0;
        };
        let want_view = match category {
            Category::Tables => false,
            Category::Views => true,
            _ => return 0,
        };
        tables
            .iter()
            .filter(|table| {
                matches!(table.kind, rustgrid_core::ObjectKind::View) == want_view
                    && in_schema(&table.name)
            })
            .count()
    }

    /// Mirror a table/view/routine leaf click from the connection tree into the object list: select
    /// the same row and bring it into view, so the tree and the list show one cursor.
    ///
    /// Only a pane already listing that database and category can highlight it; a pane showing a
    /// different category (or database) keeps its own selection, exactly as it does for the other
    /// object lists.
    pub(super) fn select_object_from_tree(
        &mut self,
        connection_index: usize,
        database_index: usize,
        name: &str,
        kind: Option<bool>,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(pane) = self.object_pane.as_ref() else {
            return;
        };
        let (pane_connection, pane_database, pane_category, pane_schema) = {
            let pane = pane.read(cx);
            (
                pane.connection_index,
                pane.database_index,
                pane.category,
                pane.schema.clone(),
            )
        };
        if pane_connection != connection_index || pane_database != database_index {
            return;
        }
        // A schema-qualified engine lists one schema at a time; a leaf from another schema has no
        // row here to move the cursor to.
        if pane_schema.as_deref() != schema_of(name) {
            return;
        }
        let shows_it = match kind {
            Some(is_view) => match pane_category {
                Category::Tables => !is_view,
                Category::Views => is_view,
                _ => false,
            },
            None => pane_category == Category::Functions,
        };
        if !shows_it {
            return;
        }
        self.objects_selection.select_one(name.to_string());
        let pane = self.object_pane.clone();
        if let Some(pane) = pane {
            cx.defer(move |cx| {
                pane.update(cx, |pane, cx| pane.select_from_tree(cx));
            });
        }
        cx.notify();
    }

    /// Mirror a sequence leaf click from the connection tree into the Sequences object list.
    pub(super) fn select_sequence_from_tree(
        &mut self,
        connection_index: usize,
        database_index: usize,
        name: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(pane) = self.object_pane.as_ref() else {
            return;
        };
        let (pane_connection, pane_database, pane_category, pane_schema) = {
            let pane = pane.read(cx);
            (
                pane.connection_index,
                pane.database_index,
                pane.category,
                pane.schema.clone(),
            )
        };
        if pane_connection != connection_index
            || pane_database != database_index
            || pane_category != Category::Sequences
        {
            return;
        }
        if let Some(scope) = pane_schema.as_deref()
            && schema_of(name) != Some(scope)
        {
            return;
        }
        self.objects_selection.select_one(name.to_string());
        let pane = self.object_pane.clone();
        if let Some(pane) = pane {
            cx.defer(move |cx| {
                pane.update(cx, |pane, cx| pane.select_from_tree(cx));
            });
        }
        cx.notify();
    }
}

impl ObjectPane {
    fn display_name(&self, name: &str) -> String {
        let flat = self
            .prepared
            .as_ref()
            .is_some_and(|prepared| prepared.key.flat_schemas);
        object_label(name, flat).to_string()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        app: WeakEntity<AppView>,
        connection_index: usize,
        database_index: usize,
        schema: Option<String>,
        category: Category,
        key_value: bool,
        theme: Theme,
        grid_viewport: f32,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        Self {
            app,
            connection_index,
            database_index,
            schema,
            category,
            key_value,
            selected: None,
            selected_routine: None,
            grid: ColumnGrid::with_viewport(grid_viewport),
            detail_scroll: DetailScroll::default(),
            table_columns: Rc::new(RefCell::new(DetailColumns::default())),
            table_columns_key: Vec::new(),
            routine_columns: Rc::new(RefCell::new(DetailColumns::default())),
            sequence_columns: Rc::new(RefCell::new(DetailColumns::default())),
            table_sort: DetailSort::default(),
            routine_sort: DetailSort::default(),
            sequence_sort: DetailSort::default(),
            visible_keys: Rc::new(Vec::new()),
            prepared: None,
            focus: cx.focus_handle(),
            theme,
            mode: ViewMode::default(),
            typeahead: String::new(),
            typeahead_at: None,
            nav_generation: 0,
        }
    }

    /// The Tables/Views 详细列表's active sort, ignoring a column the current category does not
    /// show (the pane stays while the main tab switches Tables ↔ Views).
    fn effective_table_sort(&self) -> DetailSort {
        let columns = if self.category == Category::Views {
            2
        } else if self.key_value {
            6
        } else {
            7
        };
        if self.table_sort.column < columns {
            self.table_sort
        } else {
            DetailSort::default()
        }
    }

    /// Rebuild the cached filtered/sorted list and fitted widths when any input changed, then
    /// point `visible_keys` at the cached keys.
    fn ensure_prepared(&mut self, data: &ObjectRenderData, query: &str) {
        let key = PreparedKey {
            connection_index: self.connection_index,
            database_index: self.database_index,
            category: self.category,
            schema: data.schema.clone(),
            flat_schemas: data.flat_schemas,
            query: query.to_string(),
            key_value: self.key_value,
            mode: data.mode,
            locale: rust_i18n::locale().to_string(),
            table_columns: data.table_columns.clone(),
            table_sort: data.table_sort,
            key_sort: self.effective_table_sort(),
            routine_sort: self.routine_sort,
            sequence_sort: self.sequence_sort,
            tables_ptr: loaded_rc_ptr(data.tables.as_ref()),
            statuses_ptr: rc_ptr(data.table_statuses.as_ref()),
            routines_ptr: loaded_rc_ptr(data.routines.as_ref()),
            sequences_ptr: loaded_rc_ptr(data.sequences.as_ref()),
        };
        if !self
            .prepared
            .as_ref()
            .is_some_and(|cached| cached.key == key)
        {
            let mut entries: Vec<(usize, Option<usize>)> = Vec::new();
            let mut keys: Vec<String> = Vec::new();
            let mut grid_width = ui::GRID_ITEM_WIDTH;
            let mut detail_widths: Vec<f32> = Vec::new();
            let schema = key.schema.as_deref();
            let flat = key.flat_schemas;
            let query = key.query.as_str();
            match self.category {
                Category::Functions => {
                    if let Some(Loadable::Loaded(routines)) = data.routines.as_ref() {
                        let mut order: Vec<usize> = routines
                            .iter()
                            .enumerate()
                            .filter(|(_, routine)| {
                                schema.is_none_or(|scope| schema_of(&routine.name) == Some(scope))
                                    && (query.is_empty()
                                        || routine.name.to_lowercase().contains(query))
                            })
                            .map(|(index, _)| index)
                            .collect();
                        let sort = self.routine_sort;
                        sort.sort_by(&mut order, |&index| {
                            routine_sort_key(&routines[index], sort.column, flat)
                        });
                        let longest = order
                            .iter()
                            .map(|&index| {
                                ui::approx_text_width(object_label(&routines[index].name, flat))
                            })
                            .fold(0.0, f32::max);
                        grid_width = ui::grid_item_width(longest);
                        entries = order.into_iter().map(|index| (index, None)).collect();
                        keys = entries
                            .iter()
                            .map(|&(index, _)| routines[index].name.clone())
                            .collect();
                        if data.mode == ViewMode::Detail {
                            detail_widths = fit_routine_detail_widths(routines, &entries, flat);
                        }
                    }
                }
                Category::Sequences => {
                    if let Some(Loadable::Loaded(sequences)) = data.sequences.as_ref() {
                        let mut order: Vec<usize> = sequences
                            .iter()
                            .enumerate()
                            .filter(|(_, sequence)| {
                                schema.is_none_or(|scope| schema_of(&sequence.name) == Some(scope))
                                    && (query.is_empty()
                                        || sequence.name.to_lowercase().contains(query))
                            })
                            .map(|(index, _)| index)
                            .collect();
                        let sort = self.sequence_sort;
                        sort.sort_by(&mut order, |&index| {
                            sequence_sort_key(&sequences[index], sort.column, flat)
                        });
                        let longest = order
                            .iter()
                            .map(|&index| {
                                ui::approx_text_width(object_label(&sequences[index].name, flat))
                            })
                            .fold(0.0, f32::max);
                        grid_width = ui::grid_item_width(longest);
                        entries = order.into_iter().map(|index| (index, None)).collect();
                        keys = entries
                            .iter()
                            .map(|&(index, _)| sequences[index].name.clone())
                            .collect();
                        if data.mode == ViewMode::Detail {
                            detail_widths = fit_sequence_detail_widths(sequences, &entries, flat);
                        }
                    }
                }
                Category::Tables | Category::Views => {
                    let want_view = self.category == Category::Views;
                    if let Some(Loadable::Loaded(tables)) = data.tables.as_ref() {
                        let statuses = data.table_statuses.as_deref().map(Vec::as_slice);
                        let status_lookup: HashMap<&str, usize> = statuses
                            .map(|list| {
                                list.iter()
                                    .enumerate()
                                    .map(|(index, (name, _))| (name.as_str(), index))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let mut order: Vec<usize> = tables
                            .iter()
                            .enumerate()
                            .filter(|(_, table)| {
                                matches!(table.kind, rustgrid_core::ObjectKind::View) == want_view
                                    && schema
                                        .is_none_or(|scope| schema_of(&table.name) == Some(scope))
                                    && (query.is_empty()
                                        || table.name.to_lowercase().contains(query))
                            })
                            .map(|(index, _)| index)
                            .collect();
                        let key_value = self.key_value && self.category == Category::Tables;
                        if key_value {
                            let sort = self.effective_table_sort();
                            sort.sort_by(&mut order, |&index| {
                                let table = &tables[index];
                                let status = status_lookup.get(table.name.as_str()).and_then(
                                    |&status_index| {
                                        statuses
                                            .and_then(|list| list.get(status_index))
                                            .map(|(_, s)| s)
                                    },
                                );
                                key_sort_key(table, status, sort.column)
                            });
                        } else {
                            let sort = effective_object_sort(&data.table_columns, data.table_sort);
                            sort.sort_by(&mut order, |&index| {
                                let table = &tables[index];
                                let status = status_lookup.get(table.name.as_str()).and_then(
                                    |&status_index| {
                                        statuses
                                            .and_then(|list| list.get(status_index))
                                            .map(|(_, s)| s)
                                    },
                                );
                                table_sort_key(table, status, sort.column, flat)
                            });
                        }
                        entries = order
                            .into_iter()
                            .map(|index| {
                                let status_index =
                                    status_lookup.get(tables[index].name.as_str()).copied();
                                (index, status_index)
                            })
                            .collect();
                        keys = entries
                            .iter()
                            .map(|&(index, _)| tables[index].name.clone())
                            .collect();
                        let longest = entries
                            .iter()
                            .map(|&(index, _)| {
                                ui::approx_text_width(object_label(&tables[index].name, flat))
                            })
                            .fold(0.0, f32::max);
                        grid_width = ui::grid_item_width(longest);
                        if key_value {
                            detail_widths = fit_key_detail_widths(tables, &entries, statuses);
                        } else if data.mode == ViewMode::Detail {
                            detail_widths = fit_table_detail_widths(
                                tables,
                                &entries,
                                statuses,
                                &data.table_columns,
                                flat,
                            );
                        }
                    }
                }
                _ => {}
            }
            self.prepared = Some(PreparedObjects {
                key,
                _tables: loaded_rc(data.tables.as_ref()),
                _statuses: data.table_statuses.clone(),
                _routines: loaded_rc(data.routines.as_ref()),
                _sequences: loaded_rc(data.sequences.as_ref()),
                entries,
                keys: Rc::new(keys),
                grid_width,
                detail_widths,
            });
        }
        self.visible_keys = self
            .prepared
            .as_ref()
            .expect("prepared list was just ensured")
            .keys
            .clone();
    }

    /// Ask `AppView` to re-render, e.g. so the toolbar's Open button reflects the selection.
    fn notify_app(&self, cx: &mut Context<'_, Self>) {
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |_, cx| cx.notify());
        }
    }

    /// Render the list body from a snapshot of the database's tables or routines.
    fn render_body(&mut self, data: ObjectRenderData, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        // A schema-qualified engine lists nothing until a schema is selected: showing every
        // schema's objects would look like the schema was never opened.
        if data.supports_schemas
            && !data.flat_schemas
            && data.schema.is_none()
            && self.category != Category::Queries
        {
            self.visible_keys = Rc::new(Vec::new());
            return object_message(theme.text_muted, t!("object.select_schema").to_string());
        }
        let query = data.search.trim().to_lowercase();
        if self.category == Category::Functions {
            let Some(routines) = data.routines.as_ref() else {
                self.visible_keys = Rc::new(Vec::new());
                return div().into_any_element();
            };
            return match routines {
                Loadable::Idle => {
                    self.visible_keys = Rc::new(Vec::new());
                    div().into_any_element()
                }
                Loadable::Loading => {
                    self.visible_keys = Rc::new(Vec::new());
                    object_message(theme.text_muted, t!("common.loading").to_string())
                }
                Loadable::Failed(error) => {
                    self.visible_keys = Rc::new(Vec::new());
                    object_message(theme.danger, error.clone())
                }
                Loadable::Loaded(routines) => {
                    self.ensure_prepared(&data, &query);
                    let prepared = self
                        .prepared
                        .as_ref()
                        .expect("prepared list was just ensured");
                    match data.mode {
                        ViewMode::Detail => self.render_routine_detail(
                            routines,
                            &prepared.entries,
                            &prepared.detail_widths,
                            &data.selected,
                            theme,
                            cx,
                        ),
                        ViewMode::Grid => self.render_routine_grid(
                            routines,
                            &prepared.entries,
                            prepared.grid_width,
                            &data.selected,
                            theme,
                            cx,
                        ),
                    }
                }
            };
        }
        if self.category == Category::Sequences {
            let Some(sequences) = data.sequences.as_ref() else {
                self.visible_keys = Rc::new(Vec::new());
                return div().into_any_element();
            };
            return match sequences {
                Loadable::Idle => {
                    self.visible_keys = Rc::new(Vec::new());
                    div().into_any_element()
                }
                Loadable::Loading => {
                    self.visible_keys = Rc::new(Vec::new());
                    object_message(theme.text_muted, t!("common.loading").to_string())
                }
                Loadable::Failed(error) => {
                    self.visible_keys = Rc::new(Vec::new());
                    object_message(theme.danger, error.clone())
                }
                Loadable::Loaded(sequences) => {
                    self.ensure_prepared(&data, &query);
                    let prepared = self
                        .prepared
                        .as_ref()
                        .expect("prepared list was just ensured");
                    match data.mode {
                        ViewMode::Detail => self.render_sequence_detail(
                            sequences,
                            &prepared.entries,
                            &prepared.detail_widths,
                            &data.selected,
                            theme,
                            cx,
                        ),
                        ViewMode::Grid => self.render_sequence_grid(
                            sequences,
                            &prepared.entries,
                            prepared.grid_width,
                            &data.selected,
                            theme,
                            cx,
                        ),
                    }
                }
            };
        }
        let Some(tables) = data.tables.as_ref() else {
            self.visible_keys = Rc::new(Vec::new());
            return div().into_any_element();
        };
        match tables {
            Loadable::Idle => {
                self.visible_keys = Rc::new(Vec::new());
                div().into_any_element()
            }
            Loadable::Loading => {
                self.visible_keys = Rc::new(Vec::new());
                match data.mode {
                    // Lay the empty 平铺网格 out while the tables load: its scroller then reports
                    // the real viewport height before the first row arrives, so the loaded list
                    // wraps its columns correctly on its very first frame instead of reflowing.
                    ViewMode::Grid => {
                        let placeholder = ui::grid_columns().child(ui::grid_column().child(
                            object_message(theme.text_muted, t!("common.loading").to_string()),
                        ));
                        self.render_grid(placeholder, theme, cx)
                    }
                    ViewMode::Detail => {
                        object_message(theme.text_muted, t!("common.loading").to_string())
                    }
                }
            }
            Loadable::Failed(error) => {
                self.visible_keys = Rc::new(Vec::new());
                object_message(theme.danger, error.clone())
            }
            Loadable::Loaded(tables) => {
                if !matches!(self.category, Category::Tables | Category::Views) {
                    self.visible_keys = Rc::new(Vec::new());
                    return div().into_any_element();
                }
                self.ensure_prepared(&data, &query);
                let key_value = self.key_value && self.category == Category::Tables;
                let statuses = data.table_statuses.as_deref().map(Vec::as_slice);
                if key_value {
                    let prepared = self
                        .prepared
                        .as_ref()
                        .expect("prepared list was just ensured");
                    return match data.mode {
                        ViewMode::Detail => self.render_key_detail(
                            tables,
                            &prepared.entries,
                            statuses,
                            &prepared.detail_widths,
                            &data.selected,
                            data.rename.as_ref(),
                            theme,
                            cx,
                        ),
                        ViewMode::Grid => self.render_table_grid(
                            tables,
                            &prepared.entries,
                            prepared.grid_width,
                            &data.selected,
                            data.rename.as_ref(),
                            theme,
                            cx,
                        ),
                    };
                }
                match data.mode {
                    ViewMode::Detail => {
                        if self.table_columns_key != data.table_columns {
                            self.table_columns_key = data.table_columns.clone();
                            *self.table_columns.borrow_mut() = DetailColumns::default();
                        }
                        let sort = effective_object_sort(&data.table_columns, data.table_sort);
                        let prepared = self
                            .prepared
                            .as_ref()
                            .expect("prepared list was just ensured");
                        self.render_table_detail(
                            tables,
                            &prepared.entries,
                            statuses,
                            &prepared.detail_widths,
                            &data.table_columns,
                            sort,
                            &data.selected,
                            data.rename.as_ref(),
                            theme,
                            cx,
                        )
                    }
                    ViewMode::Grid => {
                        let prepared = self
                            .prepared
                            .as_ref()
                            .expect("prepared list was just ensured");
                        self.render_table_grid(
                            tables,
                            &prepared.entries,
                            prepared.grid_width,
                            &data.selected,
                            data.rename.as_ref(),
                            theme,
                            cx,
                        )
                    }
                }
            }
        }
    }

    /// The Tables/Views 详细列表. Tables show the user's configured columns (默认: 名称 / 行 /
    /// 数据长度 / 注释); views show 名 + 可以更新.
    #[allow(clippy::too_many_arguments)]
    fn render_table_detail(
        &self,
        tables: &[rustgrid_core::TableInfo],
        entries: &[(usize, Option<usize>)],
        statuses: Option<&[(String, rustgrid_core::TableStatus)]>,
        fitted: &[f32],
        columns: &[ObjectDetailColumn],
        sort: ObjectSort,
        selected: &std::collections::HashSet<String>,
        rename: Option<&RenameRow>,
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let widths = self.table_columns.borrow_mut().resolve(fitted);
        let page = if self.category == Category::Views {
            VIEW_PAGE_VIEWS
        } else {
            VIEW_PAGE_TABLES
        };
        let mut header = ui::detail_header_row(theme);
        for (index, column) in columns.iter().copied().enumerate() {
            let width = widths[index];
            let label = column.label();
            let indicator = (sort.column == column).then_some(sort.descending);
            let descending = if sort.column == column {
                !sort.descending
            } else {
                false
            };
            let cell = ui::detail_header_cell(
                SharedString::from(format!("object-sort-{}", column.id())),
                label,
                indicator,
                theme,
                cx.listener(move |this, _event, _window, cx| {
                    if let Some(app) = this.app.upgrade() {
                        app.update(cx, |app, cx| {
                            app.set_object_detail_sort(page, column, descending);
                            cx.notify();
                        });
                    }
                    cx.notify();
                }),
            );
            header = header.child(ui::detail_header_column(
                SharedString::from(format!("object-resize-{}", column.id())),
                width,
                self.table_columns.borrow().resizing(index),
                theme,
                cell,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    this.table_columns
                        .borrow_mut()
                        .begin_resize(index, event.position.x, width);
                    cx.notify();
                }),
            ));
        }

        let mut list = ui::DetailList::new(
            "object-detail",
            &self.detail_scroll,
            ui::detail_content_width(&widths),
            header,
        )
        .on_vscroll(cx.listener(|_this, _event: &ScrollEvent, _window, cx| cx.notify()))
        .on_scroll_change({
            let pane = cx.entity();
            move |_window, cx| {
                pane.update(cx, |_, cx| cx.notify());
            }
        });
        let (start, end) = self
            .detail_scroll
            .visible_rows(entries.len(), ui::DETAIL_ROW_HEIGHT);
        if start > 0 {
            list = list.child(detail_spacer(start));
        }
        for &(table_index, status_index) in &entries[start..end] {
            let table = &tables[table_index];
            let key = table.name.clone();
            let status = entry_status(statuses, status_index);
            let row = self.table_row(
                table,
                status,
                selected.contains(&key),
                rename,
                columns,
                &widths,
                theme,
                cx,
            );
            list = list.child(object_row_with_rect(self.app.clone(), row, key));
        }
        if end < entries.len() {
            list = list.child(detail_spacer(entries.len() - end));
        }
        list.render(theme)
    }

    /// The key-value list: 键名 / 类型 / TTL / 内存 / 值 (the HTML prototype's key table).
    #[allow(clippy::too_many_arguments)]
    fn render_key_detail(
        &self,
        tables: &[rustgrid_core::TableInfo],
        entries: &[(usize, Option<usize>)],
        statuses: Option<&[(String, rustgrid_core::TableStatus)]>,
        fitted: &[f32],
        selected: &std::collections::HashSet<String>,
        rename: Option<&RenameRow>,
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let labels = vec![
            t!("redis.key.group").to_string(),
            t!("redis.key.name").to_string(),
            t!("redis.key.type").to_string(),
            t!("redis.key.ttl").to_string(),
            t!("redis.key.memory").to_string(),
            t!("redis.key.value").to_string(),
        ];
        let widths = self.table_columns.borrow_mut().resolve(fitted);
        let sort = self.effective_table_sort();
        let mut header = ui::detail_header_row(theme);
        for (index, label) in labels.into_iter().enumerate() {
            let width = widths[index];
            let cell = ui::detail_header_cell(
                SharedString::from(format!("key-sort-{index}")),
                label,
                sort.indicator(index),
                theme,
                cx.listener(move |this, _event, _window, cx| {
                    this.table_sort.toggle(index);
                    cx.notify();
                }),
            );
            header = header.child(ui::detail_header_column(
                SharedString::from(format!("key-resize-{index}")),
                width,
                self.table_columns.borrow().resizing(index),
                theme,
                cell,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    this.table_columns
                        .borrow_mut()
                        .begin_resize(index, event.position.x, width);
                    cx.notify();
                }),
            ));
        }

        let mut list = ui::DetailList::new(
            "key-detail",
            &self.detail_scroll,
            ui::detail_content_width(&widths),
            header,
        )
        .on_vscroll(cx.listener(|_this, _event: &ScrollEvent, _window, cx| cx.notify()))
        .on_scroll_change({
            let pane = cx.entity();
            move |_window, cx| {
                pane.update(cx, |_, cx| cx.notify());
            }
        });
        let (start, end) = self
            .detail_scroll
            .visible_rows(entries.len(), ui::DETAIL_ROW_HEIGHT);
        if start > 0 {
            list = list.child(detail_spacer(start));
        }
        for &(table_index, status_index) in &entries[start..end] {
            let table = &tables[table_index];
            let key = table.name.clone();
            let status = entry_status(statuses, status_index);
            let row = self.key_row(
                table,
                status,
                selected.contains(&key),
                rename,
                &widths,
                theme,
                cx,
            );
            list = list.child(object_row_with_rect(self.app.clone(), row, key));
        }
        if end < entries.len() {
            list = list.child(detail_spacer(entries.len() - end));
        }
        list.render(theme)
    }

    /// One key row of the key list, with its type badge, TTL, memory and value preview.
    #[allow(clippy::too_many_arguments)]
    fn key_row(
        &self,
        table: &rustgrid_core::TableInfo,
        status: Option<&rustgrid_core::TableStatus>,
        selected: bool,
        rename: Option<&RenameRow>,
        widths: &[f32],
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let connection_index = self.connection_index;
        let database_index = self.database_index;
        let name = table.name.clone();
        let label_name = self.display_name(&name);
        let hit_key = name.clone();
        let open_name = name.clone();
        let menu_name = name.clone();
        let menu_app = self.app.clone();
        let rename = rename.filter(|row| {
            row.connection_index == connection_index
                && row.database_index == database_index
                && row.old_name == table.name
        });
        let editing_here = rename.is_some();
        let label: AnyElement = match rename {
            Some(row) => div()
                .flex_1()
                .min_w(px(0.0))
                .h(px(22.0))
                .child(ui::rename_field(theme, row.input.clone()))
                .into_any_element(),
            None => div()
                .min_w(px(0.0))
                .child(ui::detail_cell_text(
                    SharedString::from(format!(
                        "key-name-{connection_index}-{database_index}-{name}"
                    )),
                    label_name,
                ))
                .into_any_element(),
        };
        let kind = status
            .and_then(|status| status.engine.clone())
            .unwrap_or_default();
        let badge = key_type_badge(&kind, theme);
        let name_cell = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .w(px(widths[1]))
            .flex_none()
            .overflow_hidden()
            .child(badge)
            .child(label);
        let kind_text = status
            .and_then(|status| status.engine.as_deref())
            .unwrap_or_default()
            .to_string();
        let ttl = status.and_then(|status| status.ttl);
        let ttl_text = ttl.map(|ttl| ttl.to_string()).unwrap_or_default();
        let ttl_color = if ttl.is_some_and(|ttl| ttl >= 0) {
            theme.warning
        } else {
            theme.text_muted
        };
        let memory = status
            .and_then(|status| status.data_length)
            .map(human_size)
            .unwrap_or_default();
        let cell = |column: usize, width: f32, text: String, color: u32| {
            div()
                .w(px(width))
                .flex_none()
                .text_color(rgb(color))
                .child(ui::detail_cell_text(
                    SharedString::from(format!(
                        "key-cell-{connection_index}-{database_index}-{name}-{column}"
                    )),
                    text,
                ))
        };

        ui::detail_row(
            SharedString::from(format!("key-{connection_index}-{database_index}-{name}")),
            selected,
            theme,
        )
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            if editing_here {
                return;
            }
            let opens = this.click_opens(event.click_count(), event.modifiers(), cx);
            this.commit_pending_rename(cx);
            window.focus(&this.focus, cx);
            this.hit_object(&hit_key, event.modifiers(), cx);
            if opens {
                this.open_object_named(open_name.clone(), cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                if editing_here {
                    return;
                }
                cx.stop_propagation();
                window.focus(&this.focus, cx);
                this.ensure_object_selected(&menu_name, cx);
                let _ = menu_app.update(cx, |app, cx| {
                    app.context_menu = Some(ContextMenu {
                        target: ContextTarget::Table {
                            connection_index,
                            database_index,
                            name: menu_name.clone(),
                            is_view: false,
                            pane: RowPane::Objects,
                        },
                        position: event.position,
                    });
                    cx.notify();
                });
            }),
        )
        .child(cell(0, widths[0], key_group(&name), theme.text_muted))
        .child(name_cell)
        .child(cell(2, widths[2], kind_text, theme.text_muted))
        .child(cell(3, widths[3], ttl_text, ttl_color))
        .child(cell(4, widths[4], memory, theme.text_muted))
        .child(cell(5, widths[5], key_preview(status), theme.text_muted))
    }

    /// One table/view row of the 详细列表.
    #[allow(clippy::too_many_arguments)]
    fn table_row(
        &self,
        table: &rustgrid_core::TableInfo,
        status: Option<&rustgrid_core::TableStatus>,
        selected: bool,
        rename: Option<&RenameRow>,
        columns: &[ObjectDetailColumn],
        widths: &[f32],
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let is_view = matches!(table.kind, rustgrid_core::ObjectKind::View);
        let connection_index = self.connection_index;
        let database_index = self.database_index;
        let name = table.name.clone();
        let label_name = self.display_name(&name);
        let hit_key = name.clone();
        let open_name = name.clone();
        let menu_name = name.clone();
        let cell_key = name.clone();
        let menu_app = self.app.clone();
        // The row being renamed draws the in-place editor instead of its label. Its own label is
        // skipped so a bare (transparent) editor never ghosts the old name behind the caret.
        let rename = rename.filter(|row| {
            row.connection_index == connection_index
                && row.database_index == database_index
                && row.old_name == table.name
        });
        let editing_here = rename.is_some();
        let label: AnyElement = match rename {
            Some(row) => div()
                .flex_1()
                .min_w(px(0.0))
                .h(px(22.0))
                .child(ui::rename_field(theme, row.input.clone()))
                .into_any_element(),
            None => div()
                .min_w(px(0.0))
                .child(ui::detail_cell_text(
                    SharedString::from(format!(
                        "obj-name-{connection_index}-{database_index}-{name}"
                    )),
                    label_name,
                ))
                .into_any_element(),
        };
        let name_width = columns
            .iter()
            .position(|column| *column == ObjectDetailColumn::Name)
            .and_then(|index| widths.get(index))
            .copied()
            .unwrap_or_default();
        let name_cell = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .w(px(name_width))
            .flex_none()
            .overflow_hidden()
            .child(ui::leading_icon_badge(
                if is_view {
                    "icons/views.svg"
                } else {
                    "icons/tables.svg"
                },
                if is_view {
                    theme.icon_view
                } else {
                    theme.icon_table
                },
                ui::DETAIL_BADGE_SIZE,
            ))
            .child(label);
        let mut row = ui::detail_row(
            SharedString::from(format!("obj-{connection_index}-{database_index}-{name}")),
            selected,
            theme,
        )
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            if editing_here {
                return;
            }
            let opens = this.click_opens(event.click_count(), event.modifiers(), cx);
            this.commit_pending_rename(cx);
            window.focus(&this.focus, cx);
            this.hit_object(&hit_key, event.modifiers(), cx);
            if opens {
                this.open_object_named(open_name.clone(), cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                if editing_here {
                    return;
                }
                this.commit_pending_rename(cx);
                window.focus(&this.focus, cx);
                this.ensure_object_selected(&menu_name, cx);
                let _ = menu_app.update(cx, |app, cx| {
                    app.context_menu = Some(ContextMenu {
                        target: ContextTarget::Table {
                            connection_index,
                            database_index,
                            name: menu_name.clone(),
                            is_view,
                            pane: RowPane::Objects,
                        },
                        position: event.position,
                    });
                    cx.notify();
                });
                // The blank-area menu on the ObjectPane container is a fallback; a row's own
                // menu must win.
                cx.stop_propagation();
                cx.notify();
            }),
        );
        let mut name_cell = Some(name_cell);
        for (index, column) in columns.iter().copied().enumerate() {
            let width = widths.get(index).copied().unwrap_or_default();
            if column == ObjectDetailColumn::Name {
                if let Some(cell) = name_cell.take() {
                    row = row.child(cell);
                }
                continue;
            }
            // The Name cell is drawn above, so the label style does not matter here.
            let text = table_column_text(column, table, status, false);
            row = row.child(
                div()
                    .w(px(width))
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(rgb(theme.text_muted))
                    .child(ui::detail_cell_text(
                        SharedString::from(format!(
                            "obj-cell-{connection_index}-{database_index}-{cell_key}-{}",
                            column.id()
                        )),
                        text,
                    )),
            );
        }
        row
    }

    /// The Tables/Views 平铺网格: the column-major icon+name tiles. Only the columns around the
    /// viewport are built; skipped columns become fixed-width spacers.
    #[allow(clippy::too_many_arguments)]
    fn render_table_grid(
        &self,
        tables: &[rustgrid_core::TableInfo],
        entries: &[(usize, Option<usize>)],
        width: f32,
        selected: &std::collections::HashSet<String>,
        rename: Option<&RenameRow>,
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let rows = self.grid.rows_per_column().max(1);
        let total_columns = entries.len().div_ceil(rows);
        let (start_column, end_column) = self.grid.visible_columns(total_columns, width);
        let mut columns = ui::grid_columns();
        if start_column > 0 {
            columns = columns.child(grid_spacer(start_column, width));
        }
        for column_index in start_column..end_column {
            let mut column = ui::grid_column();
            let start = column_index * rows;
            let end = ((column_index + 1) * rows).min(entries.len());
            for &(table_index, _) in &entries[start..end] {
                let table = &tables[table_index];
                let key = table.name.clone();
                let tile =
                    self.table_tile(table, selected.contains(&key), rename, theme, width, cx);
                column = column.child(object_row_with_rect(self.app.clone(), tile, key));
            }
            columns = columns.child(column);
        }
        if end_column < total_columns {
            columns = columns.child(grid_spacer(total_columns - end_column, width));
        }
        self.render_grid(columns, theme, cx)
    }

    /// One table/view tile of the 平铺网格.
    #[allow(clippy::too_many_arguments)]
    fn table_tile(
        &self,
        table: &rustgrid_core::TableInfo,
        selected: bool,
        rename: Option<&RenameRow>,
        theme: Theme,
        width: f32,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let is_view = matches!(table.kind, rustgrid_core::ObjectKind::View);
        let connection_index = self.connection_index;
        let database_index = self.database_index;
        let name = table.name.clone();
        let label_name = self.display_name(&name);
        let hit_key = name.clone();
        let open_name = name.clone();
        let menu_name = name.clone();
        let menu_app = self.app.clone();
        let rename = rename.filter(|row| {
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
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(rgb(theme.text))
                .child(label_name)
                .into_any_element(),
        };
        ui::grid_item_sized(
            SharedString::from(format!(
                "obj-tile-{connection_index}-{database_index}-{name}"
            )),
            selected,
            theme,
            width,
        )
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            if editing_here {
                return;
            }
            let opens = this.click_opens(event.click_count(), event.modifiers(), cx);
            this.commit_pending_rename(cx);
            window.focus(&this.focus, cx);
            this.hit_object(&hit_key, event.modifiers(), cx);
            if opens {
                this.open_object_named(open_name.clone(), cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                if editing_here {
                    return;
                }
                this.commit_pending_rename(cx);
                window.focus(&this.focus, cx);
                this.ensure_object_selected(&menu_name, cx);
                let _ = menu_app.update(cx, |app, cx| {
                    app.context_menu = Some(ContextMenu {
                        target: ContextTarget::Table {
                            connection_index,
                            database_index,
                            name: menu_name.clone(),
                            is_view,
                            pane: RowPane::Objects,
                        },
                        position: event.position,
                    });
                    cx.notify();
                });
                // The blank-area menu on the ObjectPane container is a fallback; a row's own
                // menu must win.
                cx.stop_propagation();
                cx.notify();
            }),
        )
        .child(ui::leading_icon_badge(
            if is_view {
                "icons/views.svg"
            } else {
                "icons/tables.svg"
            },
            if is_view {
                theme.icon_view
            } else {
                theme.icon_table
            },
            16.0,
        ))
        .child(label)
    }

    /// The Functions 详细列表: an icon plus the routine name.
    fn render_routine_detail(
        &self,
        routines: &[RoutineInfo],
        entries: &[(usize, Option<usize>)],
        fitted: &[f32],
        selected: &std::collections::HashSet<String>,
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let widths = self.routine_columns.borrow_mut().resolve(fitted);
        let mut header = ui::detail_header_row(theme);
        for (index, label) in [
            t!("common.name").to_string(),
            t!("routine.col.modified").to_string(),
            t!("routine.col.kind").to_string(),
            t!("routine.col.deterministic").to_string(),
            t!("routine.field.comment").to_string(),
        ]
        .into_iter()
        .enumerate()
        {
            let width = widths[index];
            let cell = ui::detail_header_cell(
                SharedString::from(format!("routine-sort-{index}")),
                label,
                self.routine_sort.indicator(index),
                theme,
                cx.listener(move |this, _event, _window, cx| {
                    this.routine_sort.toggle(index);
                    cx.notify();
                }),
            );
            header = header.child(ui::detail_header_column(
                SharedString::from(format!("routine-resize-{index}")),
                width,
                self.routine_columns.borrow().resizing(index),
                theme,
                cell,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    this.routine_columns
                        .borrow_mut()
                        .begin_resize(index, event.position.x, width);
                    cx.notify();
                }),
            ));
        }
        let mut list = ui::DetailList::new(
            "routine-detail",
            &self.detail_scroll,
            ui::detail_content_width(&widths),
            header,
        )
        .on_vscroll(cx.listener(|_this, _event: &ScrollEvent, _window, cx| cx.notify()))
        .on_scroll_change({
            let pane = cx.entity();
            move |_window, cx| {
                pane.update(cx, |_, cx| cx.notify());
            }
        });
        let (start, end) = self
            .detail_scroll
            .visible_rows(entries.len(), ui::DETAIL_ROW_HEIGHT);
        if start > 0 {
            list = list.child(detail_spacer(start));
        }
        for &(routine_index, _) in &entries[start..end] {
            let routine = &routines[routine_index];
            let key = routine.name.clone();
            let row = self.routine_row(routine, selected.contains(&key), &widths, theme, cx);
            list = list.child(object_row_with_rect(self.app.clone(), row, key));
        }
        if end < entries.len() {
            list = list.child(detail_spacer(entries.len() - end));
        }
        list.render(theme)
    }

    /// One routine row of the Functions 详细列表.
    fn routine_row(
        &self,
        routine: &RoutineInfo,
        selected: bool,
        widths: &[f32],
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let connection_index = self.connection_index;
        let database_index = self.database_index;
        let name = routine.name.clone();
        let label_name = self.display_name(&name);
        let hit_key = name.clone();
        let open_name = name.clone();
        let menu_name = name.clone();
        let kind = routine.kind;
        let menu_app = self.app.clone();
        ui::detail_row(
            SharedString::from(format!(
                "obj-routine-{connection_index}-{database_index}-{name}"
            )),
            selected,
            theme,
        )
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            let opens = this.click_opens(event.click_count(), event.modifiers(), cx);
            window.focus(&this.focus, cx);
            this.hit_object(&hit_key, event.modifiers(), cx);
            if opens {
                this.open_routine_named(open_name.clone(), kind, cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.ensure_object_selected(&menu_name, cx);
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
                // The blank-area menu on the ObjectPane container is a fallback; a row's own
                // menu must win.
                cx.stop_propagation();
                cx.notify();
            }),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .w(px(widths[0]))
                .flex_none()
                .overflow_hidden()
                .child(ui::leading_icon_badge(
                    routine_icon(kind),
                    routine_icon_color(kind, theme),
                    ui::DETAIL_BADGE_SIZE,
                ))
                .child(ui::detail_cell_text(
                    SharedString::from(format!(
                        "routine-cell-{connection_index}-{database_index}-{name}-0"
                    )),
                    label_name,
                )),
        )
        .child(
            div()
                .w(px(widths[1]))
                .flex_none()
                .text_color(rgb(theme.text_muted))
                .child(ui::detail_cell_text(
                    SharedString::from(format!(
                        "routine-cell-{connection_index}-{database_index}-{name}-1"
                    )),
                    routine.modified.clone().unwrap_or_default(),
                )),
        )
        .child(
            div()
                .w(px(widths[2]))
                .flex_none()
                .text_color(rgb(theme.text_muted))
                .child(ui::detail_cell_text(
                    SharedString::from(format!(
                        "routine-cell-{connection_index}-{database_index}-{name}-2"
                    )),
                    kind.sql_name(),
                )),
        )
        .child(
            div()
                .w(px(widths[3]))
                .flex_none()
                .whitespace_nowrap()
                .text_color(rgb(theme.text_muted))
                .child(if routine.deterministic {
                    t!("common.yes").to_string()
                } else {
                    t!("common.no").to_string()
                }),
        )
        .child(
            div()
                .w(px(widths[4]))
                .flex_none()
                .text_color(rgb(theme.text_muted))
                .child(ui::detail_cell_text(
                    SharedString::from(format!(
                        "routine-cell-{connection_index}-{database_index}-{name}-4"
                    )),
                    single_line(&routine.comment),
                )),
        )
    }

    /// The Functions 平铺网格: the column-major routine tiles.
    fn render_routine_grid(
        &self,
        routines: &[RoutineInfo],
        entries: &[(usize, Option<usize>)],
        width: f32,
        selected: &std::collections::HashSet<String>,
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let rows = self.grid.rows_per_column().max(1);
        let total_columns = entries.len().div_ceil(rows);
        let (start_column, end_column) = self.grid.visible_columns(total_columns, width);
        let mut columns = ui::grid_columns();
        if start_column > 0 {
            columns = columns.child(grid_spacer(start_column, width));
        }
        for column_index in start_column..end_column {
            let mut column = ui::grid_column();
            let start = column_index * rows;
            let end = ((column_index + 1) * rows).min(entries.len());
            for &(routine_index, _) in &entries[start..end] {
                let routine = &routines[routine_index];
                let key = routine.name.clone();
                let tile = self.routine_tile(routine, selected.contains(&key), theme, width, cx);
                column = column.child(object_row_with_rect(self.app.clone(), tile, key));
            }
            columns = columns.child(column);
        }
        if end_column < total_columns {
            columns = columns.child(grid_spacer(total_columns - end_column, width));
        }
        self.render_grid(columns, theme, cx)
    }

    /// One routine tile of the Functions 平铺网格.
    fn routine_tile(
        &self,
        routine: &RoutineInfo,
        selected: bool,
        theme: Theme,
        width: f32,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let connection_index = self.connection_index;
        let database_index = self.database_index;
        let name = routine.name.clone();
        let label_name = self.display_name(&name);
        let hit_key = name.clone();
        let open_name = name.clone();
        let menu_name = name.clone();
        let kind = routine.kind;
        let menu_app = self.app.clone();
        ui::grid_item_sized(
            SharedString::from(format!(
                "obj-routine-tile-{connection_index}-{database_index}-{name}"
            )),
            selected,
            theme,
            width,
        )
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            let opens = this.click_opens(event.click_count(), event.modifiers(), cx);
            window.focus(&this.focus, cx);
            this.hit_object(&hit_key, event.modifiers(), cx);
            if opens {
                this.open_routine_named(open_name.clone(), kind, cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.ensure_object_selected(&menu_name, cx);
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
                // The blank-area menu on the ObjectPane container is a fallback; a row's own
                // menu must win.
                cx.stop_propagation();
                cx.notify();
            }),
        )
        .child(ui::leading_icon_badge(
            routine_icon(kind),
            routine_icon_color(kind, theme),
            16.0,
        ))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(rgb(theme.text))
                .child(label_name),
        )
    }

    /// Wrap a 平铺网格's columns in the shared horizontal scroller plus its scrollbar.
    fn render_grid(&self, columns: Div, theme: Theme, cx: &mut Context<'_, Self>) -> AnyElement {
        let mut grid = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .overflow_hidden();
        grid = grid.child(self.grid.scroller_on_scroll(
            "object-grid-scroll",
            columns,
            cx.listener(|_this, _event: &ScrollEvent, _window, cx| cx.notify()),
        ));
        if self.grid.overflows() {
            grid = grid.child(
                self.grid
                    .scrollbar("object-grid-hscrollbar", theme)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                            // The scrollbar must not also start a marquee.
                            cx.stop_propagation();
                            if this.grid.begin(event.position.x) {
                                cx.notify();
                            }
                        }),
                    ),
            );
        }
        grid.into_any_element()
    }

    /// Commit an open in-place rename (e.g. before the click moves selection elsewhere).
    fn commit_pending_rename(&self, cx: &mut Context<'_, Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        app.update(cx, |app, cx| app.submit_rename(cx));
    }

    /// Keys no command claims: typing a name jumps to the first object starting with it. The
    /// navigation keys, Enter, F2 and Ctrl+A are keymap commands (the `Object*` actions).
    fn object_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform || self.renaming(cx) {
            return;
        }
        let Some(character) = keystroke
            .key_char
            .as_ref()
            .and_then(|text| text.chars().next())
            .filter(|character| !character.is_control())
        else {
            return;
        };
        // The list only reads the key to move its highlight; claiming it would stop the platform
        // from delivering the character to the in-place rename editor drawn inside this pane.
        let now = std::time::Instant::now();
        if self
            .typeahead_at
            .is_none_or(|at| now.duration_since(at) > super::sidebar::TYPEAHEAD_RESET)
        {
            self.typeahead.clear();
        }
        self.typeahead_at = Some(now);
        self.typeahead.push(character);
        let labels: Vec<&str> = self
            .visible_keys
            .iter()
            .map(|key| object_bare_name(key))
            .collect();
        if let Some(target) =
            super::sidebar::typeahead_target(&labels, self.object_index(), &self.typeahead)
        {
            self.object_select(target, cx);
        }
    }

    /// Whether this pane's in-place rename editor is open (typing then belongs to it).
    fn renaming(&self, cx: &App) -> bool {
        self.app
            .upgrade()
            .is_some_and(|app| app.read(cx).rename_row(RowPane::Objects).is_some())
    }

    /// The index of the selected object in the last render's order.
    fn object_index(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.visible_keys.iter().position(|key| key == selected)
    }

    /// Scroll item `index` into view in the current layout. The geometry is derived from the
    /// fixed row height / tile width instead of measured bounds, so rows skipped by the render
    /// window can still be brought into view.
    fn reveal_object_index(&self, index: usize) {
        match self.mode {
            ViewMode::Detail => self.detail_scroll.reveal_row(index, ui::DETAIL_ROW_HEIGHT),
            ViewMode::Grid => {
                let rows = self.grid.rows_per_column().max(1);
                let width = self
                    .prepared
                    .as_ref()
                    .map_or(ui::GRID_ITEM_WIDTH, |prepared| prepared.grid_width);
                self.grid.reveal_column(index / rows, width);
            }
        }
    }

    /// Select object `index` from the keyboard (replacing the multi-selection) and scroll it into
    /// view.
    fn object_select(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(key) = self.visible_keys.get(index).cloned() else {
            return;
        };
        // Move the highlight now (only this list redraws); the info pane and toolbar follow once
        // the keys settle, so holding an arrow key does not load every object it passes.
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, _| app.objects_selection.select_one(key.clone()));
        }
        self.selected = Some(key.clone());
        self.nav_generation += 1;
        let generation = self.nav_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NAV_SETTLE).await;
            let _ = this.update(cx, |pane, cx| {
                if pane.nav_generation == generation {
                    pane.sync_single_from_app(cx);
                    pane.notify_app(cx);
                }
            });
        })
        .detach();
        self.reveal_object_index(index);
        cx.notify();
    }

    /// Move the selection for one navigation key, following the current layout.
    fn object_step(&mut self, step: ObjectStep, cx: &mut Context<'_, Self>) {
        let count = self.visible_keys.len();
        if count == 0 {
            return;
        }
        let (per_column, page) = match self.mode {
            ViewMode::Detail => {
                let rows = (self.detail_scroll.viewport_height() / ui::DETAIL_ROW_HEIGHT) as usize;
                (usize::MAX, rows.saturating_sub(1).max(1))
            }
            ViewMode::Grid => {
                let per_column = self.grid.rows_per_column().max(1);
                let width = self
                    .prepared
                    .as_ref()
                    .map_or(ui::GRID_ITEM_WIDTH, |prepared| prepared.grid_width);
                let columns = (self.grid.viewport_width() / width.max(1.0)) as usize;
                (per_column, per_column * columns.max(1))
            }
        };
        if let Some(target) = object_nav_target(self.object_index(), count, step, per_column, page)
        {
            self.object_select(target, cx);
        }
    }

    /// Ctrl/Cmd+A selects every visible object.
    fn object_select_all(&mut self, cx: &mut Context<'_, Self>) {
        let visible = self.visible_keys.clone();
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, _| {
                app.objects_selection.select_all(visible.as_slice())
            });
        }
        self.sync_single_from_app(cx);
        self.notify_app(cx);
        cx.notify();
    }

    /// F2 starts editing the selected object's name in place.
    fn object_rename(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if let Some(name) = self.selected.clone() {
            self.begin_rename(name, window, cx);
        }
    }

    /// Ctrl/Cmd+C copies the selected object name(s) to the system clipboard (one per line for a
    /// multi-selection) and, for SQL tables, remembers all selected tables for Ctrl/Cmd+V
    /// duplication.
    fn object_copy(&mut self, cx: &mut Context<'_, Self>) {
        let mut names = self
            .app
            .upgrade()
            .map(|app| app.read(cx).objects_selection.items())
            .unwrap_or_default();
        if names.is_empty()
            && let Some(name) = self.selected.clone()
        {
            names.push(name);
        }
        if names.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(names.join("\n")));
        if self.category != Category::Tables {
            return;
        }
        let connection_index = self.connection_index;
        let database_index = self.database_index;
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, cx| {
                if !app.driver_supports(connection_index, DriverCapability::KeyValue)
                    && !app.driver_supports(connection_index, DriverCapability::Documents)
                {
                    app.set_table_clipboard(connection_index, database_index, names, true, cx);
                }
            });
        }
    }

    /// Ctrl/Cmd+V pastes the remembered tables into the list's database (duplicating them there,
    /// or copying them across when the clipboard came from another database/connection).
    fn object_paste(&mut self, cx: &mut Context<'_, Self>) {
        if self.category != Category::Tables {
            return;
        }
        let target = PasteTarget {
            connection_index: self.connection_index,
            database_index: self.database_index,
            schema: self.schema.clone(),
        };
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, cx| app.paste_table_clipboard(target, cx));
        }
    }

    /// Delete asks for confirmation on the selected object(s), like the toolbar's delete button.
    fn object_delete(&mut self, cx: &mut Context<'_, Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let connection_index = self.connection_index;
        let database_index = self.database_index;
        let single = self.selected.clone();
        let selected = app.read(cx).objects_selection.items();
        match self.category {
            Category::Tables => {
                let mut names = selected;
                if names.is_empty() {
                    let Some(name) = single else {
                        return;
                    };
                    names.push(name);
                }
                app.update(cx, |app, cx| {
                    app.delete_confirm = Some(DeleteConfirm::Tables {
                        connection_index,
                        database_index,
                        names,
                    });
                    cx.notify();
                });
            }
            Category::Views => {
                if let Some(name) = single {
                    app.update(cx, |app, cx| {
                        app.confirm_delete_view(connection_index, database_index, name, cx);
                    });
                }
            }
            Category::Functions => {
                if let (Some(name), Some(kind)) = (single, self.selected_routine) {
                    app.update(cx, |app, cx| {
                        app.confirm_delete_routine(
                            connection_index,
                            database_index,
                            name,
                            kind,
                            cx,
                        );
                    });
                }
            }
            _ => {}
        }
    }

    /// Ctrl/Cmd+D designs the single selected table, view or collection.
    fn object_design(&mut self, cx: &mut Context<'_, Self>) {
        if self.key_value || self.renaming(cx) {
            return;
        }
        let Some(name) = self.selected.clone() else {
            return;
        };
        let is_view = match self.category {
            Category::Tables => false,
            Category::Views => true,
            _ => return,
        };
        let connection_index = self.connection_index;
        let database_index = self.database_index;
        let Some(app) = self.app.upgrade() else {
            return;
        };
        app.update(cx, |app, cx| {
            app.open_object_design(connection_index, database_index, name, is_view, cx);
        });
    }

    /// Ctrl/Cmd+N creates a new table, view or collection in the current category.
    fn object_new(&mut self, cx: &mut Context<'_, Self>) {
        if self.key_value || self.renaming(cx) {
            return;
        }
        let category = self.category;
        let connection_index = self.connection_index;
        let database_index = self.database_index;
        let Some(app) = self.app.upgrade() else {
            return;
        };
        app.update(cx, |app, cx| match category {
            Category::Tables => {
                let Some(database) = app.database_name(connection_index, database_index) else {
                    return;
                };
                if app.driver_supports(connection_index, DriverCapability::Documents) {
                    app.open_new_collection(connection_index, database_index, cx);
                } else {
                    app.open_new_table(connection_index, database, cx);
                }
            }
            Category::Views => {
                let Some(database) = app.database_name(connection_index, database_index) else {
                    return;
                };
                app.open_new_view(connection_index, database, cx);
            }
            _ => {}
        });
    }

    /// Enter opens the selected object(s) as a double-click does.
    fn object_open(&mut self, cx: &mut Context<'_, Self>) {
        if matches!(self.category, Category::Tables | Category::Views) {
            let names = self
                .app
                .upgrade()
                .map(|app| app.read(cx).objects_selection.items())
                .unwrap_or_default();
            if names.len() > 1 {
                if let Some(app) = self.app.upgrade() {
                    let connection_index = self.connection_index;
                    let database_index = self.database_index;
                    let is_view = self.category == Category::Views;
                    app.update(cx, |app, cx| {
                        app.open_selected_objects(
                            connection_index,
                            database_index,
                            names,
                            is_view,
                            cx,
                        );
                    });
                }
                return;
            }
        }
        let Some(name) = self.selected.clone() else {
            return;
        };
        match (self.category, self.selected_routine) {
            (Category::Functions, Some(kind)) => self.open_routine_named(name, kind, cx),
            (Category::Functions, None) => {}
            (Category::Sequences, _) => self.open_sequence_named(name, cx),
            _ => self.open_object_named(name, cx),
        }
    }

    /// Ask `AppView` to open the in-place rename editor for `name` in this pane's row.
    fn begin_rename(&mut self, name: String, window: &mut Window, cx: &mut Context<'_, Self>) {
        let connection_index = self.connection_index;
        let database_index = self.database_index;
        let is_view = self.category == Category::Views;
        let Some(app) = self.app.upgrade() else {
            return;
        };
        app.update(cx, |app, cx| {
            app.begin_rename_table(
                RowPane::Objects,
                connection_index,
                database_index,
                name,
                is_view,
                window,
                cx,
            );
            app.notify_rename_pane(RowPane::Objects, cx);
        });
        cx.notify();
    }

    fn render_sequence_detail(
        &self,
        sequences: &[rustgrid_core::SequenceInfo],
        entries: &[(usize, Option<usize>)],
        fitted: &[f32],
        selected: &std::collections::HashSet<String>,
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let labels = vec![
            t!("common.name").to_string(),
            t!("sequence.field.data_type").to_string(),
            t!("sequence.field.start").to_string(),
            t!("sequence.field.min").to_string(),
            t!("sequence.field.max").to_string(),
            t!("sequence.field.increment").to_string(),
            t!("sequence.field.cache").to_string(),
            t!("sequence.field.cycle").to_string(),
            t!("sequence.field.last_value").to_string(),
        ];
        let widths = self.sequence_columns.borrow_mut().resolve(fitted);
        let sort = self.sequence_sort;
        let mut header = ui::detail_header_row(theme);
        for (index, label) in labels.into_iter().enumerate() {
            let width = widths[index];
            let cell = ui::detail_header_cell(
                SharedString::from(format!("sequence-sort-{index}")),
                label,
                sort.indicator(index),
                theme,
                cx.listener(move |this, _event, _window, cx| {
                    this.sequence_sort.toggle(index);
                    cx.notify();
                }),
            );
            header = header.child(ui::detail_header_column(
                SharedString::from(format!("sequence-resize-{index}")),
                width,
                self.sequence_columns.borrow().resizing(index),
                theme,
                cell,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    this.sequence_columns
                        .borrow_mut()
                        .begin_resize(index, event.position.x, width);
                    cx.notify();
                }),
            ));
        }
        let mut list = ui::DetailList::new(
            "sequence-detail",
            &self.detail_scroll,
            ui::detail_content_width(&widths),
            header,
        )
        .on_vscroll(cx.listener(|_this, _event: &ScrollEvent, _window, cx| cx.notify()))
        .on_scroll_change({
            let pane = cx.entity();
            move |_window, cx| {
                pane.update(cx, |_, cx| cx.notify());
            }
        });
        let (start, end) = self
            .detail_scroll
            .visible_rows(entries.len(), ui::DETAIL_ROW_HEIGHT);
        if start > 0 {
            list = list.child(detail_spacer(start));
        }
        for &(sequence_index, _) in &entries[start..end] {
            let sequence = &sequences[sequence_index];
            let key = sequence.name.clone();
            let row = self.sequence_row(sequence, selected.contains(&key), &widths, theme, cx);
            list = list.child(object_row_with_rect(self.app.clone(), row, key));
        }
        if end < entries.len() {
            list = list.child(detail_spacer(entries.len() - end));
        }
        list.render(theme)
    }

    fn sequence_row(
        &self,
        sequence: &rustgrid_core::SequenceInfo,
        selected: bool,
        widths: &[f32],
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let connection_index = self.connection_index;
        let database_index = self.database_index;
        let name = sequence.name.clone();
        let label_name = self.display_name(&name);
        let hit_key = name.clone();
        let open_name = name.clone();
        let menu_name = name.clone();
        let menu_app = self.app.clone();
        let dash = "—".to_string();
        let number = |value: Option<i128>| {
            value
                .map(|value| value.to_string())
                .unwrap_or_else(|| dash.clone())
        };
        let yes = t!("common.yes").to_string();
        let no = t!("common.no").to_string();
        let values = [
            sequence.data_type.clone(),
            number(sequence.start),
            number(sequence.minimum),
            number(sequence.maximum),
            number(sequence.increment),
            number(sequence.cache),
            if sequence.cycle { yes } else { no },
            number(sequence.last_value),
        ];
        let cell = |column: usize, text: String| {
            div()
                .w(px(widths[column + 1]))
                .flex_none()
                .text_color(rgb(theme.text_muted))
                .child(ui::detail_cell_text(
                    SharedString::from(format!(
                        "sequence-cell-{connection_index}-{database_index}-{name}-{column}"
                    )),
                    text,
                ))
        };
        let mut row = ui::detail_row(
            SharedString::from(format!(
                "obj-sequence-{connection_index}-{database_index}-{name}"
            )),
            selected,
            theme,
        )
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            let opens = this.click_opens(event.click_count(), event.modifiers(), cx);
            window.focus(&this.focus, cx);
            this.hit_object(&hit_key, event.modifiers(), cx);
            if opens {
                this.open_sequence_named(open_name.clone(), cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.ensure_object_selected(&menu_name, cx);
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
                cx.stop_propagation();
                cx.notify();
            }),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .w(px(widths[0]))
                .flex_none()
                .overflow_hidden()
                .child(ui::leading_icon_badge(
                    "icons/sequences.svg",
                    theme.icon_sequences,
                    ui::DETAIL_BADGE_SIZE,
                ))
                .child(ui::detail_cell_text(
                    SharedString::from(format!(
                        "sequence-cell-{connection_index}-{database_index}-{name}-name"
                    )),
                    label_name,
                )),
        );
        for (column, value) in values.into_iter().enumerate() {
            row = row.child(cell(column, value));
        }
        row
    }

    fn render_sequence_grid(
        &self,
        sequences: &[rustgrid_core::SequenceInfo],
        entries: &[(usize, Option<usize>)],
        width: f32,
        selected: &std::collections::HashSet<String>,
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let rows = self.grid.rows_per_column().max(1);
        let total_columns = entries.len().div_ceil(rows);
        let (start_column, end_column) = self.grid.visible_columns(total_columns, width);
        let mut columns = ui::grid_columns();
        if start_column > 0 {
            columns = columns.child(grid_spacer(start_column, width));
        }
        for column_index in start_column..end_column {
            let mut column = ui::grid_column();
            let start = column_index * rows;
            let end = ((column_index + 1) * rows).min(entries.len());
            for &(sequence_index, _) in &entries[start..end] {
                let sequence = &sequences[sequence_index];
                let key = sequence.name.clone();
                let tile = self.sequence_tile(sequence, selected.contains(&key), theme, width, cx);
                column = column.child(object_row_with_rect(self.app.clone(), tile, key));
            }
            columns = columns.child(column);
        }
        if end_column < total_columns {
            columns = columns.child(grid_spacer(total_columns - end_column, width));
        }
        self.render_grid(columns, theme, cx)
    }

    fn sequence_tile(
        &self,
        sequence: &rustgrid_core::SequenceInfo,
        selected: bool,
        theme: Theme,
        width: f32,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let connection_index = self.connection_index;
        let database_index = self.database_index;
        let name = sequence.name.clone();
        let label_name = self.display_name(&name);
        let hit_key = name.clone();
        let open_name = name.clone();
        let menu_name = name.clone();
        let menu_app = self.app.clone();
        ui::grid_item_sized(
            SharedString::from(format!(
                "obj-sequence-tile-{connection_index}-{database_index}-{name}"
            )),
            selected,
            theme,
            width,
        )
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            let opens = this.click_opens(event.click_count(), event.modifiers(), cx);
            window.focus(&this.focus, cx);
            this.hit_object(&hit_key, event.modifiers(), cx);
            if opens {
                this.open_sequence_named(open_name.clone(), cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.ensure_object_selected(&menu_name, cx);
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
                cx.stop_propagation();
                cx.notify();
            }),
        )
        .child(ui::leading_icon_badge(
            "icons/sequences.svg",
            theme.icon_sequences,
            16.0,
        ))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(rgb(theme.text))
                .child(label_name),
        )
    }

    /// Open a sequence property page (used by the row double-click / Enter handler).
    fn open_sequence_named(&mut self, name: String, cx: &mut Context<'_, Self>) {
        let connection_index = self.connection_index;
        let database_index = self.database_index;
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, cx| {
                let Some(database) = app.database_name(connection_index, database_index) else {
                    return;
                };
                app.reveal_object_in_tree(
                    connection_index,
                    database_index,
                    &name,
                    ObjectLeafKind::Sequence,
                    cx,
                );
                app.open_sequence_by_name(connection_index, database, name, cx);
            });
        }
    }

    pub(super) fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// Apply one row click to the object list's multi-selection (plain click replaces, Ctrl
    /// toggles, Shift extends from the anchor).
    fn hit_object(&mut self, key: &str, modifiers: Modifiers, cx: &mut Context<'_, Self>) {
        let visible = self.visible_keys.clone();
        let mode = selection_mode(modifiers);
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, _| {
                app.hit_object_selection(visible.as_slice(), key, mode, modifiers.shift);
            });
        }
        self.sync_single_from_app(cx);
        self.notify_app(cx);
        cx.notify();
    }

    /// Replace the object selection with one row (used by the right-click handler).
    fn set_object_selection_one(&mut self, key: &str, cx: &mut Context<'_, Self>) {
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, _| {
                app.objects_selection.select_one(key.to_string());
            });
        }
        self.sync_single_from_app(cx);
        self.notify_app(cx);
        cx.notify();
    }

    /// Keep the right-clicked row selected: a click on a row that is already part of the
    /// multi-selection keeps it, otherwise the selection is replaced by that row.
    fn ensure_object_selected(&mut self, key: &str, cx: &mut Context<'_, Self>) {
        let contains = self
            .app
            .upgrade()
            .is_some_and(|app| app.read(cx).objects_selection.contains(key));
        if !contains {
            self.set_object_selection_one(key, cx);
        }
    }

    /// Sync the pane's single-selection mirror (`selected` / `selected_routine`) and the info pane
    /// with `AppView`'s multi-selection.
    pub(super) fn sync_single_from_app(&mut self, cx: &mut Context<'_, Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let (single, kind) = {
            let app_ref = app.read(cx);
            let single = app_ref.objects_selection.single().map(str::to_string);
            let kind = if self.category == Category::Functions {
                single.as_deref().and_then(|name| {
                    let database = app_ref.connections.get(self.connection_index).and_then(
                        |node| match &node.databases {
                            Loadable::Loaded(databases) => databases.get(self.database_index),
                            _ => None,
                        },
                    )?;
                    match &database.routines {
                        Loadable::Loaded(routines) => routines
                            .iter()
                            .find(|routine| routine.name == name)
                            .map(|routine| routine.kind),
                        _ => None,
                    }
                })
            } else {
                None
            };
            (single, kind)
        };
        let changed = self.selected != single || self.selected_routine != kind;
        self.selected = single.clone();
        self.selected_routine = kind;
        if changed {
            let connection_index = self.connection_index;
            let database_index = self.database_index;
            let sequences = self.category == Category::Sequences;
            let leaf = match self.category {
                Category::Views => Some(ObjectLeafKind::View),
                Category::Functions => Some(ObjectLeafKind::Routine),
                Category::Sequences => Some(ObjectLeafKind::Sequence),
                Category::Tables if !self.key_value => Some(ObjectLeafKind::Table),
                _ => None,
            };
            if sequences {
                app.update(cx, |app, _| app.clear_info_selection());
            } else {
                app.update(cx, |app, _| match (single, kind) {
                    (Some(name), Some(kind)) => {
                        app.set_info_routine(connection_index, database_index, name, kind);
                    }
                    (Some(name), None) => {
                        app.set_info_table(connection_index, database_index, name);
                    }
                    (None, _) => app.clear_info_selection(),
                });
            }
            // Selecting a table/view/routine in the object list puts the tree's cursor on the same
            // leaf, so opening it (double-click or 单击模式) highlights the object there too.
            if let (Some(name), Some(kind)) = (self.selected.clone(), leaf) {
                app.update(cx, |app, cx| {
                    app.reveal_object_in_tree(connection_index, database_index, &name, kind, cx);
                });
            }
        }
        cx.notify();
    }

    /// Apply a connection-tree leaf click: `AppView` already put the row's key into
    /// `objects_selection`, so mirror it into this pane's cursor and reveal the row.
    pub(super) fn select_from_tree(&mut self, cx: &mut Context<'_, Self>) {
        self.sync_single_from_app(cx);
        let Some(key) = self.selected.clone() else {
            return;
        };
        if let Some(index) = self
            .visible_keys
            .iter()
            .position(|candidate| candidate == &key)
        {
            self.reveal_object_index(index);
        }
        cx.notify();
    }

    /// Whether this click opens the object: double-click normally, a single click with 单击模式
    /// enabled in Options → General.
    fn click_opens(
        &self,
        click_count: usize,
        modifiers: Modifiers,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        self.app
            .upgrade()
            .is_some_and(|app| app.read(cx).click_opens(click_count, modifiers))
    }

    /// Open a table or view (used by the double-click handler).
    fn open_object_named(&mut self, name: String, cx: &mut Context<'_, Self>) {
        let connection_index = self.connection_index;
        let database_index = self.database_index;
        let is_view = self.category == Category::Views;
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, cx| {
                let Some(database) = app.database_name(connection_index, database_index) else {
                    return;
                };
                app.select_table(connection_index, database, name, is_view, cx);
            });
        }
    }

    /// Open a stored routine (used by the double-click handler).
    fn open_routine_named(&mut self, name: String, kind: RoutineKind, cx: &mut Context<'_, Self>) {
        let connection_index = self.connection_index;
        let database_index = self.database_index;
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, cx| {
                let Some(database) = app.database_name(connection_index, database_index) else {
                    return;
                };
                // Opening a routine keeps its leaf as the tree's cursor, even when the row was
                // already selected (a click on it would not change the selection again).
                app.reveal_object_in_tree(
                    connection_index,
                    database_index,
                    &name,
                    ObjectLeafKind::Routine,
                    cx,
                );
                app.open_routine_by_name(connection_index, database, name, kind, cx);
            });
        }
    }
}

impl Render for ObjectPane {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        // Snapshot the rubber band from the rectangles published last frame, then clear them so
        // rows that disappeared stop matching the marquee.
        let marquee = self
            .app
            .upgrade()
            .and_then(|app| app.read(cx).marquee_rect_for(MarqueeTarget::Objects));
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, _| app.clear_row_rects(MarqueeTarget::Objects));
        }

        let (
            search,
            tables,
            table_statuses,
            routines,
            sequences,
            rename,
            mode,
            selected,
            supports_schemas,
            flat_schemas,
            table_columns,
            table_sort,
        ) = {
            let Some(app) = self.app.upgrade() else {
                return div().into_any_element();
            };
            let app = app.read(cx);
            // The pane is a cached child: AppView pushes the theme on a change, but reading it here
            // as well means a pane that is repainted for any other reason can never keep painting
            // with a stale palette (e.g. the washed-out list right after a light/dark switch).
            self.theme = app.theme;
            let database = app
                .connections
                .get(self.connection_index)
                .and_then(|node| match &node.databases {
                    Loadable::Loaded(databases) => databases.get(self.database_index),
                    _ => None,
                });
            let tables = database.map(|database| match &database.tables {
                Loadable::Idle => Loadable::Idle,
                Loadable::Loading => Loadable::Loading,
                Loadable::Failed(error) => Loadable::Failed(error.clone()),
                Loadable::Loaded(items) => Loadable::Loaded(items.clone()),
            });
            let table_statuses = database.and_then(|database| match &database.table_statuses {
                Loadable::Loaded(items) => Some(items.clone()),
                _ => None,
            });
            let routines = database.map(|database| match &database.routines {
                Loadable::Idle => Loadable::Idle,
                Loadable::Loading => Loadable::Loading,
                Loadable::Failed(error) => Loadable::Failed(error.clone()),
                Loadable::Loaded(items) => Loadable::Loaded(items.clone()),
            });
            let sequences = database.map(|database| match &database.sequences {
                Loadable::Idle => Loadable::Idle,
                Loadable::Loading => Loadable::Loading,
                Loadable::Failed(error) => Loadable::Failed(error.clone()),
                Loadable::Loaded(items) => Loadable::Loaded(items.clone()),
            });
            // A key list is always the detailed key table (键名 / 类型 / TTL / 内存); the SQL
            // tile grid is not one of its layouts.
            let mode = if self.key_value && self.category == Category::Tables {
                ViewMode::Detail
            } else {
                app.view_mode_or(view_page_for_category(self.category), ViewMode::default())
            };
            let selected: std::collections::HashSet<String> =
                app.objects_selection.items().into_iter().collect();
            let supports_schemas =
                app.driver_supports(self.connection_index, DriverCapability::Schemas);
            let flat_schemas = app.lists_schemas_flat(self.connection_index);
            let table_columns = match self.category {
                Category::Views => view_columns(),
                Category::Tables if !self.key_value => app.object_table_visible_columns(),
                _ => Vec::new(),
            };
            let table_sort = app.object_detail_sort(view_page_for_category(self.category));
            (
                // The pane filters by its own category's search, not by whatever another list's
                // search box holds.
                app.object_search_text(view_page_for_category(self.category)),
                tables,
                table_statuses,
                routines,
                sequences,
                app.rename_row(RowPane::Objects),
                mode,
                selected,
                supports_schemas,
                flat_schemas,
                table_columns,
                table_sort,
            )
        };

        self.mode = mode;
        let body = self.render_body(
            ObjectRenderData {
                mode,
                schema: self.schema.clone(),
                supports_schemas,
                flat_schemas,
                tables,
                table_statuses,
                routines,
                sequences,
                search,
                selected,
                rename,
                table_columns,
                table_sort,
            },
            cx,
        );

        let mut container = div()
            .id("object-list")
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .overflow_hidden()
            .key_context(OBJECT_LIST_CONTEXT)
            .track_focus(&self.focus)
            // Keyboard navigation: keymap commands, rebindable from Options → Shortcuts.
            .on_action(
                cx.listener(|this, _: &ObjectUp, _window, cx| this.object_step(ObjectStep::Up, cx)),
            )
            .on_action(cx.listener(|this, _: &ObjectDown, _window, cx| {
                this.object_step(ObjectStep::Down, cx)
            }))
            .on_action(cx.listener(|this, _: &ObjectLeft, _window, cx| {
                this.object_step(ObjectStep::Left, cx)
            }))
            .on_action(cx.listener(|this, _: &ObjectRight, _window, cx| {
                this.object_step(ObjectStep::Right, cx)
            }))
            .on_action(cx.listener(|this, _: &ObjectPageUp, _window, cx| {
                this.object_step(ObjectStep::PageUp, cx)
            }))
            .on_action(cx.listener(|this, _: &ObjectPageDown, _window, cx| {
                this.object_step(ObjectStep::PageDown, cx)
            }))
            .on_action(cx.listener(|this, _: &ObjectHome, _window, cx| {
                this.object_step(ObjectStep::Home, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ObjectEnd, _window, cx| {
                    this.object_step(ObjectStep::End, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ObjectOpen, _window, cx| this.object_open(cx)))
            .on_action(cx.listener(|this, _: &ObjectDesign, _window, cx| this.object_design(cx)))
            .on_action(cx.listener(|this, _: &ObjectNew, _window, cx| this.object_new(cx)))
            .on_action(
                cx.listener(|this, _: &ObjectRename, window, cx| this.object_rename(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ObjectCopy, _window, cx| this.object_copy(cx)))
            .on_action(cx.listener(|this, _: &ObjectPaste, _window, cx| this.object_paste(cx)))
            .on_action(cx.listener(|this, _: &ObjectDelete, _window, cx| this.object_delete(cx)))
            .on_action(
                cx.listener(|this, _: &ObjectSelectAll, _window, cx| this.object_select_all(cx)),
            )
            .on_action(cx.listener(|this, _: &ObjectFocusSearch, window, cx| {
                if let Some(app) = this.app.upgrade() {
                    app.update(cx, |app, cx| app.focus_object_search(window, cx));
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.object_key(event, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    // Clicking outside the in-place rename commits it (the editor swallows clicks
                    // on itself, so this only sees the row/background), then the list takes focus
                    // so F2 works.
                    this.commit_pending_rename(cx);
                    window.focus(&this.focus, cx);
                    if let Some(app) = this.app.upgrade() {
                        app.update(cx, |app, cx| {
                            app.begin_marquee(
                                MarqueeTarget::Objects,
                                event.position,
                                event.modifiers,
                                cx,
                            );
                        });
                    }
                }),
            )
            // Right-clicking the blank area of the object list offers the same category menu as
            // the connection tree's category node: new table / import / export / refresh for
            // 表, or refresh for the other categories.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.commit_pending_rename(cx);
                    window.focus(&this.focus, cx);
                    let target = match this.category {
                        Category::Tables => ContextTarget::TableCategory {
                            connection_index: this.connection_index,
                            database_index: this.database_index,
                            schema: this.schema.clone(),
                        },
                        category => ContextTarget::ObjectCategory {
                            connection_index: this.connection_index,
                            database_index: this.database_index,
                            category,
                        },
                    };
                    if let Some(app) = this.app.upgrade() {
                        app.update(cx, |app, cx| {
                            app.context_menu = Some(ContextMenu {
                                target,
                                position: event.position,
                            });
                            cx.notify();
                        });
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                let resized = match this.category {
                    Category::Functions => this.routine_columns.borrow_mut().drag_resize(event),
                    Category::Sequences => this.sequence_columns.borrow_mut().drag_resize(event),
                    _ => this.table_columns.borrow_mut().drag_resize(event),
                };
                if resized {
                    cx.notify();
                }
                if this.grid.drag(event) {
                    cx.notify();
                }
                if let Some(app) = this.app.upgrade() {
                    app.update(cx, |app, cx| {
                        app.drag_marquee(MarqueeTarget::Objects, event, cx);
                    });
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _event: &MouseUpEvent, _window, cx| {
                    let table = this.table_columns.borrow_mut().end_resize();
                    let routine = this.routine_columns.borrow_mut().end_resize();
                    let sequence = this.sequence_columns.borrow_mut().end_resize();
                    if table || routine || sequence {
                        cx.notify();
                    }
                    if this.grid.end() {
                        cx.notify();
                    }
                    if let Some(app) = this.app.upgrade() {
                        app.update(cx, |app, cx| app.end_marquee(cx));
                    }
                }),
            )
            .child(body);
        if let Some(rect) = marquee {
            container = container.child(rect);
        }
        container.into_any_element()
    }
}

#[cfg(test)]
mod nav_tests {
    use super::{ObjectStep, key_group, object_display, object_nav_target};

    const DETAIL: usize = usize::MAX;

    #[test]
    fn a_key_belongs_to_the_namespace_before_its_first_colon() {
        assert_eq!(key_group("sys_dict:sys_yes_no"), "sys_dict:");
        assert_eq!(key_group("login_tokens:abc:def"), "login_tokens:");
        assert_eq!(key_group("standing_key"), "");
    }

    #[test]
    fn a_rename_edits_the_bare_name_of_a_schema_qualified_object() {
        // The in-place editor and the list must agree: no internal `public.` prefix leaks in.
        assert_eq!(
            object_display("public.qrtz_cron_triggers"),
            "qrtz_cron_triggers"
        );
        assert_eq!(object_display("dbo.users"), "users");
        assert_eq!(object_display("users"), "users");
    }

    #[test]
    fn detail_list_moves_by_row_and_page_and_ignores_left_right() {
        assert_eq!(
            object_nav_target(None, 10, ObjectStep::Down, DETAIL, 4),
            Some(0)
        );
        assert_eq!(
            object_nav_target(Some(3), 10, ObjectStep::Down, DETAIL, 4),
            Some(4)
        );
        assert_eq!(
            object_nav_target(Some(9), 10, ObjectStep::Down, DETAIL, 4),
            None
        );
        assert_eq!(
            object_nav_target(Some(0), 10, ObjectStep::Up, DETAIL, 4),
            None
        );
        assert_eq!(
            object_nav_target(Some(3), 10, ObjectStep::PageDown, DETAIL, 4),
            Some(7)
        );
        assert_eq!(
            object_nav_target(Some(8), 10, ObjectStep::PageDown, DETAIL, 4),
            Some(9)
        );
        assert_eq!(
            object_nav_target(Some(2), 10, ObjectStep::PageUp, DETAIL, 4),
            Some(0)
        );
        assert_eq!(
            object_nav_target(Some(5), 10, ObjectStep::Left, DETAIL, 4),
            None
        );
        assert_eq!(
            object_nav_target(Some(5), 10, ObjectStep::Home, DETAIL, 4),
            Some(0)
        );
        assert_eq!(
            object_nav_target(Some(5), 10, ObjectStep::End, DETAIL, 4),
            Some(9)
        );
    }

    #[test]
    fn grid_left_right_move_one_column() {
        // 10 items, 4 per column: columns [0..4) [4..8) [8..10).
        assert_eq!(
            object_nav_target(Some(1), 10, ObjectStep::Right, 4, 8),
            Some(5)
        );
        assert_eq!(
            object_nav_target(Some(5), 10, ObjectStep::Right, 4, 8),
            Some(9)
        );
        assert_eq!(
            object_nav_target(Some(7), 10, ObjectStep::Right, 4, 8),
            Some(9)
        );
        assert_eq!(
            object_nav_target(Some(9), 10, ObjectStep::Right, 4, 8),
            None
        );
        assert_eq!(
            object_nav_target(Some(5), 10, ObjectStep::Left, 4, 8),
            Some(1)
        );
        assert_eq!(object_nav_target(Some(2), 10, ObjectStep::Left, 4, 8), None);
        // Up / Down run through the columns in order.
        assert_eq!(
            object_nav_target(Some(3), 10, ObjectStep::Down, 4, 8),
            Some(4)
        );
    }

    #[test]
    fn an_empty_list_goes_nowhere() {
        assert_eq!(
            object_nav_target(None, 0, ObjectStep::Down, DETAIL, 4),
            None
        );
    }
}
