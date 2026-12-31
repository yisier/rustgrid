use super::*;

use std::collections::BTreeSet;

use gpui_kit::component::Size;
use rustgrid_core::{
    CheckDef, ColumnDef, DesignerColumnOption, DesignerFieldColumn, DesignerIndexColumn,
    DesignerOptionField, DesignerTab, ForeignKeyDef, IndexColumnDef, IndexDef, TableDesignerSpec,
    TableSchema, TriggerDef, UniqueKeyDef, format_member_list, is_member_list_type,
    parse_member_list,
};

/// A row of the field grid, shared by the header and every row.
pub(super) const DESIGN_ROW_HEIGHT: f32 = 24.0;
pub(super) const DESIGN_HEADER_HEIGHT: f32 = 24.0;
/// How many design steps 撤销 keeps before the oldest one is dropped.
const DESIGN_UNDO_LIMIT: usize = 100;
/// The row-header strip of every designer grid: the row marker's column, as narrow as the marker
/// needs (the same 16px the table grid's gutter uses, `GRID_GUTTER_WIDTH`).
pub(super) const DESIGN_GUTTER_WIDTH: f32 = 16.0;
/// The x a designer grid's labels start on: a column's header (列名), its values and the in-place
/// editor a cell swaps in.
///
/// The grid reaches it through the row-header gutter plus [`DESIGN_CELL_INSET`]. The sub-tab strip
/// above the toolbar is a segmented control left-aligned with the content pane, so it has no label
/// on this x.
pub(super) const DESIGN_LABEL_INSET: f32 = 25.0;
/// The left inset of a designer grid's cells *and* their header labels: the room
/// [`DESIGN_LABEL_INSET`] leaves after the row-header gutter. A column's header, its value and the
/// in-place editor that replaces the value all start on this inset — one constant, so a cell's
/// text cannot drift away from its header.
pub(super) const DESIGN_CELL_INSET: f32 = DESIGN_LABEL_INSET - DESIGN_GUTTER_WIDTH;
/// The fields grid's leading columns, whose width overrides are keyed by these stable ids.
pub(super) const FIELD_NAME_COLUMN: &str = "name";
pub(super) const FIELD_TYPE_COLUMN: &str = "type";
pub(super) const FIELD_NAME_WIDTH: f32 = 246.0;
pub(super) const FIELD_TYPE_WIDTH: f32 = 178.0;
pub(super) const FIELD_LENGTH_WIDTH: f32 = 90.0;
pub(super) const FIELD_DECIMALS_WIDTH: f32 = 90.0;
pub(super) const FIELD_NOTNULL_WIDTH: f32 = 70.0;
/// The 默认 cell's width: wide enough for the common `CURRENT_TIMESTAMP` / `now()` expressions.
pub(super) const FIELD_DEFAULT_WIDTH: f32 = 160.0;
pub(super) const FIELD_AUTO_INCREMENT_WIDTH: f32 = 100.0;
pub(super) const FIELD_VIRTUAL_WIDTH: f32 = 65.0;
pub(super) const FIELD_KEY_WIDTH: f32 = 100.0;
pub(super) const FIELD_COMMENT_WIDTH: f32 = 200.0;
pub(super) const FIELD_COLLATION_WIDTH: f32 = 150.0;
pub(super) const FIELD_SPARSE_WIDTH: f32 = 60.0;
pub(super) const DESIGN_DETAIL_HEIGHT: f32 = 152.0;

// The unique-key grid's columns.
pub(super) const UQ_NAME_WIDTH: f32 = 240.0;
pub(super) const UQ_FIELDS_WIDTH: f32 = 420.0;

// The check-constraint grid's columns.
pub(super) const CHECK_NAME_WIDTH: f32 = 240.0;
pub(super) const CHECK_EXPRESSION_WIDTH: f32 = 520.0;

// The trigger grid's columns.
pub(super) const TRIGGER_NAME_WIDTH: f32 = 240.0;
pub(super) const TRIGGER_TIMING_WIDTH: f32 = 110.0;
pub(super) const TRIGGER_EVENT_WIDTH: f32 = 110.0;

// The index grid's columns.
pub(super) const INDEX_NAME_WIDTH: f32 = 200.0;
pub(super) const INDEX_FIELDS_WIDTH: f32 = 340.0;
pub(super) const INDEX_KIND_WIDTH: f32 = 130.0;
pub(super) const INDEX_METHOD_WIDTH: f32 = 120.0;
pub(super) const INDEX_COMMENT_WIDTH: f32 = 240.0;

// The index field editor's per-row controls.
pub(super) const INDEX_FIELD_NAME_WIDTH: f32 = 200.0;
pub(super) const INDEX_FIELD_OPTION_WIDTH: f32 = 80.0;
/// What a row leads its name with, after the panel's own padding: the drag handle (14), the check
/// box (14) and the `gap_2` spacing around them. The heading row offsets its 排序 / 子部分 labels by the
/// same amount, so they line up with the rows' cells.
pub(super) const INDEX_FIELD_LEAD_WIDTH: f32 = 44.0;
/// The room the heading row's `2/8` count needs at the panel's right edge.
pub(super) const INDEX_FIELDS_COUNT_WIDTH: f32 = 44.0;

// The index field editor's panel metrics. Its list is as tall as the window allows (up to
// `INDEX_FIELDS_LIST_HEIGHT`) instead of a fixed 240px that cut the footer off on a short window;
// `INDEX_FIELDS_CHROME_HEIGHT` is everything around the list — the heading row, the search box and
// the footer.
pub(super) const INDEX_FIELDS_LIST_HEIGHT: f32 = 420.0;
pub(super) const INDEX_FIELDS_LIST_MIN_HEIGHT: f32 = 120.0;
pub(super) const INDEX_FIELDS_CHROME_HEIGHT: f32 = 100.0;

// The foreign-key grid's columns.
pub(super) const FK_NAME_WIDTH: f32 = 180.0;
pub(super) const FK_COLUMNS_WIDTH: f32 = 200.0;
pub(super) const FK_SCHEMA_WIDTH: f32 = 130.0;
pub(super) const FK_REF_TABLE_WIDTH: f32 = 180.0;
pub(super) const FK_REF_COLUMNS_WIDTH: f32 = 200.0;
pub(super) const FK_DELETE_WIDTH: f32 = 120.0;
pub(super) const FK_UPDATE_WIDTH: f32 = 120.0;

// The sub-tabs of the table designer are [`rustgrid_core::DesignerTab`]: which of them an engine
// shows comes from its [`TableDesignerSpec`], so nothing here matches on an engine id.

/// The editable text columns of the field grid.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum FieldColumn {
    Name,
    Length,
    Decimals,
    Default,
    Comment,
}

/// A cell of the field grid the caret can rest in, in the order Tab walks them: 列名, 类型, then the
/// engine's own cells in the order the grid shows them. Every cell is reachable from the keyboard,
/// like the data grid: the check boxes (不是 null / 键 / 稀疏) toggle with Space or Enter.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum FieldCell {
    Name,
    Type,
    Text(FieldColumn),
    /// A check box or a value set in the detail panel (虚拟, 排序规则).
    Flag(DesignerFieldColumn),
}

/// The height of one row of the type drop-down, so its highlight can be scrolled into view.
pub(super) const TYPE_OPTION_HEIGHT: f32 = 20.0;
/// The gap between two rows of the type drop-down.
pub(super) const TYPE_OPTION_GAP: f32 = 2.0;
/// The type drop-down's own padding (one `p_1` around the rows).
pub(super) const TYPE_LIST_PADDING: f32 = 4.0;
/// The tallest the type drop-down grows before its list scrolls.
pub(super) const TYPE_LIST_MAX_HEIGHT: f32 = 300.0;

/// How many rows Page Up / Page Down move in a designer grid.
const DESIGN_PAGE_ROWS: isize = 10;

/// More cells than any engine's field grid has, so Home / End clamp to the row's first / last.
const FIELD_CELLS_MAX: isize = 64;

/// The chain entry a text cell occupies: 列名 is its own entry, the engine's other text cells wrap
/// their [`FieldColumn`].
pub(super) fn field_cell_of(column: FieldColumn) -> FieldCell {
    match column {
        FieldColumn::Name => FieldCell::Name,
        other => FieldCell::Text(other),
    }
}

/// The cell Tab (or Shift+Tab) moves to from `cell` of `row` in a grid of `rows` rows: the next cell
/// of `chain`, wrapped onto the neighbouring row at either end. `None` means the keystroke leaves the
/// grid (the window's own focus chain takes over).
pub(super) fn field_cell_neighbor(
    chain: &[FieldCell],
    row: usize,
    rows: usize,
    cell: FieldCell,
    shift: bool,
) -> Option<(usize, FieldCell)> {
    let position = chain.iter().position(|entry| *entry == cell)?;
    if rows == 0 || row >= rows || chain.is_empty() {
        return None;
    }
    if shift {
        match position.checked_sub(1) {
            Some(previous) => Some((row, chain[previous])),
            None if row > 0 => Some((row - 1, chain[chain.len() - 1])),
            None => None,
        }
    } else {
        match chain.get(position + 1) {
            Some(next) => Some((row, *next)),
            None if row + 1 < rows => Some((row + 1, chain[0])),
            None => None,
        }
    }
}

/// The type list's next highlight row: one step down (`down`) or up, wrapping at both ends. `None`
/// when the list is empty; `current` is clamped so a search that narrowed the list cannot strand it.
pub(super) fn next_type_highlight(
    count: usize,
    current: Option<usize>,
    down: bool,
) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let current = current.unwrap_or(0).min(count - 1);
    Some(if down {
        if current + 1 >= count { 0 } else { current + 1 }
    } else if current == 0 {
        count - 1
    } else {
        current - 1
    })
}

/// The type names matching `query`, best matches first: substring matches, then fuzzy subsequence
/// matches. An empty query keeps the engine's own order.
pub(super) fn filter_type_list(types: &[&'static str], query: &str) -> Vec<&'static str> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return types.to_vec();
    }
    let mut substring = Vec::new();
    let mut fuzzy = Vec::new();
    for &data_type in types {
        let lower = data_type.to_lowercase();
        if lower.contains(&query) {
            substring.push(data_type);
        } else if is_fuzzy_subsequence(&query, &lower) {
            fuzzy.push(data_type);
        }
    }
    substring.extend(fuzzy);
    substring
}

/// The type Enter takes from the type cell: the highlighted entry of the filtered list, or — when
/// the text matches no listed type — the text itself, so `varchar(50)`, `int unsigned` and an
/// engine's unlisted types can be typed freely.
pub(super) fn chosen_type(
    types: &[&'static str],
    query: &str,
    highlight: Option<usize>,
) -> Option<String> {
    let query = query.trim();
    let matches = filter_type_list(types, query);
    if !query.is_empty() && matches.is_empty() {
        return Some(query.to_string());
    }
    let index = highlight.unwrap_or(0).min(matches.len().saturating_sub(1));
    matches.get(index).copied().map(str::to_string)
}

/// The filter query Enter commits with. The field is pre-filled with the current type when the
/// editor opens, but that is not a search: until the user changes the text (or a change is still
/// waiting for its render), the whole list is current and the highlighted row is what Enter takes.
pub(super) fn type_commit_query<'a>(typed: &'a str, query: &str, original: &str) -> &'a str {
    let typed = typed.trim();
    if query.trim().is_empty() && typed == original.trim() {
        ""
    } else {
        typed
    }
}

/// A freely typed type declaration split into the parts the designer stores in their own cells.
struct TypedTypeParts {
    base: String,
    length: String,
    decimals: String,
    unsigned: bool,
    zerofill: bool,
}

/// Split `varchar(50)`, `decimal(10,2) unsigned` or `int zerofill` into a base type, length,
/// decimals and the MySQL modifiers, so typing a whole declaration lands in the same cells a
/// list pick fills.
///
/// Only a plain `base(params)` (plus trailing `unsigned`/`zerofill`) is split. Anything else — a
/// suffix such as PostgreSQL's `timestamp(6) with time zone`, a non-numeric parameter such as
/// `geometry(point,4326)` — returns `None`; the caller then keeps the text whole and clears the
/// length cells, so the DDL never appends a second parameter list.
fn typed_type_parts(text: &str) -> Option<TypedTypeParts> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut words: Vec<&str> = trimmed.split_whitespace().collect();
    let mut unsigned = false;
    let mut zerofill = false;
    while let Some(last) = words.last() {
        match last.to_ascii_lowercase().as_str() {
            "unsigned" => {
                unsigned = true;
                words.pop();
            }
            "zerofill" => {
                zerofill = true;
                words.pop();
            }
            _ => break,
        }
    }
    let main = words.join(" ");
    if main.is_empty() {
        return None;
    }
    let Some(open) = main.find('(') else {
        // A bare type is not split; only the modifiers are taken off (`int unsigned`).
        return (unsigned || zerofill).then(|| TypedTypeParts {
            base: main,
            length: String::new(),
            decimals: String::new(),
            unsigned,
            zerofill,
        });
    };
    let close = main.rfind(')')?;
    if close < open || !main[close + 1..].trim().is_empty() {
        return None;
    }
    let base = main[..open].trim();
    if base.is_empty() {
        return None;
    }
    let params = main[open + 1..close].trim();
    if params.is_empty() {
        return None;
    }
    let (length, decimals) = if is_member_list_type(base) {
        (params.to_string(), String::new())
    } else if let Some((length, decimals)) = params.split_once(',') {
        (length.trim().to_string(), decimals.trim().to_string())
    } else {
        (params.to_string(), String::new())
    };
    let numeric = |value: &str| value.chars().all(|c| c.is_ascii_digit());
    if !is_member_list_type(base)
        && (!(numeric(&length) || length.eq_ignore_ascii_case("max"))
            || (!decimals.is_empty() && !numeric(&decimals)))
    {
        return None;
    }
    Some(TypedTypeParts {
        base: base.to_string(),
        length,
        decimals,
        unsigned,
        zerofill,
    })
}

/// The width of one engine-declared field-list column. The variants that describe the same cell
/// under different engines share their width.
pub(super) fn field_column_width(kind: DesignerFieldColumn) -> f32 {
    match kind {
        DesignerFieldColumn::Length | DesignerFieldColumn::Size => FIELD_LENGTH_WIDTH,
        DesignerFieldColumn::Decimals | DesignerFieldColumn::Scale => FIELD_DECIMALS_WIDTH,
        DesignerFieldColumn::NotNull => FIELD_NOTNULL_WIDTH,
        DesignerFieldColumn::Default => FIELD_DEFAULT_WIDTH,
        DesignerFieldColumn::AutoIncrement => FIELD_AUTO_INCREMENT_WIDTH,
        DesignerFieldColumn::Generated | DesignerFieldColumn::Computed => FIELD_VIRTUAL_WIDTH,
        DesignerFieldColumn::Key => FIELD_KEY_WIDTH,
        DesignerFieldColumn::Comment => FIELD_COMMENT_WIDTH,
        DesignerFieldColumn::Collation => FIELD_COLLATION_WIDTH,
        DesignerFieldColumn::Sparse => FIELD_SPARSE_WIDTH,
    }
}

/// A stable id fragment for one field-list column, used to keep every cell's element id unique.
pub(super) fn field_column_id(kind: DesignerFieldColumn) -> &'static str {
    match kind {
        DesignerFieldColumn::Length | DesignerFieldColumn::Size => "size",
        DesignerFieldColumn::Decimals | DesignerFieldColumn::Scale => "scale",
        DesignerFieldColumn::NotNull => "notnull",
        DesignerFieldColumn::AutoIncrement => "auto-increment",
        DesignerFieldColumn::Generated | DesignerFieldColumn::Computed => "computed",
        DesignerFieldColumn::Key => "key",
        DesignerFieldColumn::Comment => "comment",
        DesignerFieldColumn::Default => "default",
        DesignerFieldColumn::Collation => "collation",
        DesignerFieldColumn::Sparse => "sparse",
    }
}

/// The text cell a [`DesignerFieldColumn`] edits, or `None` when the cell is a toggle or a
/// read-only display.
pub(super) fn field_column_text(kind: DesignerFieldColumn) -> Option<FieldColumn> {
    match kind {
        DesignerFieldColumn::Length | DesignerFieldColumn::Size => Some(FieldColumn::Length),
        DesignerFieldColumn::Decimals | DesignerFieldColumn::Scale => Some(FieldColumn::Decimals),
        DesignerFieldColumn::Default => Some(FieldColumn::Default),
        DesignerFieldColumn::Comment => Some(FieldColumn::Comment),
        _ => None,
    }
}

/// The field-list columns the designer draws: the engine's own list minus the optional 默认 cell
/// while Options → 表格 turns 展示默认值 off.
pub(super) fn visible_field_columns(
    columns: &[DesignerFieldColumn],
    show_defaults: bool,
) -> Vec<DesignerFieldColumn> {
    columns
        .iter()
        .copied()
        .filter(|kind| show_defaults || *kind != DesignerFieldColumn::Default)
        .collect()
}

/// Whether the detail panel draws its 默认 row: only while the field grid does not already show
/// the 默认 column (Options → 表格's 展示默认值 off). The grid cell owns the default editor and its
/// suggestions chevron, so drawing a second 默认 control beside it would just duplicate it.
pub(super) fn detail_shows_default_control(
    columns: &[DesignerFieldColumn],
    show_defaults: bool,
) -> bool {
    !visible_field_columns(columns, show_defaults).contains(&DesignerFieldColumn::Default)
}

/// The text one editable [`FieldColumn`] cell shows for a column definition.
pub(super) fn field_column_value(column: &ColumnDef, text: FieldColumn) -> String {
    match text {
        FieldColumn::Name => column.name.clone(),
        // An ENUM/SET column keeps its member list in `length` (MySQL's `enum('a','b')`), but the
        // grid cell would just repeat the quoted list the 枚举值 detail field owns; the server's
        // `0` scale is not a real number either. Both cells stay blank and read-only.
        FieldColumn::Length | FieldColumn::Decimals if is_member_list_type(&column.data_type) => {
            String::new()
        }
        FieldColumn::Length => column.length.clone(),
        FieldColumn::Decimals => column.decimals.clone(),
        FieldColumn::Default => column.default.clone(),
        FieldColumn::Comment => column.comment.clone(),
    }
}

/// The value a read-only [`DesignerFieldColumn`] shows for one column.
pub(super) fn field_column_display(kind: DesignerFieldColumn, column: &ColumnDef) -> String {
    match kind {
        DesignerFieldColumn::Collation => column.collation.clone(),
        _ => String::new(),
    }
}

/// Fill in the engine's default length when `data_type` needs one and the column's 长度 cell is
/// empty (or `0`). MySQL/MariaDB reject a length-less `varchar`; the designer shows the 255 their
/// drivers write, exactly as Navicat does, so the grid and the created table agree. A length the
/// user already gave is never replaced, and a type that carries a member list has no length.
pub(super) fn fill_default_length(designer: &TableDesignerSpec, column: &mut ColumnDef) {
    let length = column.length.trim();
    if !length.is_empty() && length != "0" {
        return;
    }
    if let Some(default) = designer.default_length(&column.data_type) {
        column.length = default.to_string();
    }
}

/// ENUM/SET columns whose value list the server would reject: the list must hold at least one
/// value, and a value cannot appear twice. Keyed by field row, like the field-name errors, so the
/// save can stop on the first one.
fn member_list_errors(columns: &[ColumnDef]) -> BTreeMap<usize, String> {
    let mut invalid = BTreeMap::new();
    for (row, column) in columns.iter().enumerate() {
        if !is_member_list_type(&column.data_type) || column.name.trim().is_empty() {
            continue;
        }
        let values = parse_member_list(&column.length);
        if values.is_empty() {
            invalid.insert(
                row,
                t!("design.enum_values_required", name = column.name.trim()).to_string(),
            );
            continue;
        }
        let mut seen = BTreeSet::new();
        if let Some(value) = values.iter().find(|value| !seen.insert(value.as_str())) {
            invalid.insert(
                row,
                t!(
                    "design.enum_values_duplicate",
                    name = column.name.trim(),
                    value = value.as_str()
                )
                .to_string(),
            );
        }
    }
    invalid
}

/// The auxiliary inputs owned by a designer, identified by their callback tag.
#[derive(Clone, PartialEq, Eq)]
enum InputTag {
    Default,
    EnumValues,
    Engine,
    Charset,
    Collation,
    /// The selected column's own collation (the detail panel's 排序规则 control).
    ColumnCollation,
    AutoIncrement,
    /// The selected identity column's generation mode (`ALWAYS` / `BY DEFAULT`).
    IdentityGeneration,
    IdentityStart,
    IdentityIncrement,
    Comment,
    /// The index field editor's search box.
    IndexFieldSearch,
    /// One field's 子部分 (index prefix length) in the index field editor, by field name — keyed by
    /// name rather than by row so a re-order neither drops the editor nor its text.
    IndexPrefix(String),
}

/// A live in-place editor over one cell of the field grid.
pub(super) struct FieldEdit {
    pub(super) row: usize,
    pub(super) column: FieldColumn,
    pub(super) input: Entity<TextInput>,
    /// Every cell this edit writes: the cell that opened the editor plus the cells of the same
    /// column the selection covers, so typing over a range changes the whole range like the table
    /// grid's multi-cell edit.
    pub(super) cells: Vec<(usize, FieldColumn)>,
    /// Each cell's text before this edit, aligned with `cells`, restored by Esc.
    pub(super) originals: Vec<String>,
    /// Whether this edit already pushed its undo step (the first change does).
    pub(super) undo_saved: bool,
}

/// The editable text columns of the unique-key grid. Its field list is picked through the same
/// "..." popup the index grid uses.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum UniqueKeyColumn {
    Name,
}

/// A live in-place editor over one text cell of the unique-key grid.
pub(super) struct UniqueKeyEdit {
    pub(super) row: usize,
    pub(super) column: UniqueKeyColumn,
    pub(super) input: Entity<TextInput>,
}

/// The editable text columns of the check-constraint grid.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CheckColumn {
    Name,
    Expression,
}

/// A live in-place editor over one text cell of the check-constraint grid.
pub(super) struct CheckEdit {
    pub(super) row: usize,
    pub(super) column: CheckColumn,
    pub(super) input: Entity<TextInput>,
}

/// The editable text columns of the trigger grid.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TriggerColumn {
    Name,
    Timing,
    Event,
}

/// A live in-place editor over one text cell of the trigger grid.
pub(super) struct TriggerEdit {
    pub(super) row: usize,
    pub(super) column: TriggerColumn,
    pub(super) input: Entity<TextInput>,
}

/// The rows selected via a designer grid's left gutter, plus the Shift-range anchor. Plain click
/// selects one row, Ctrl/Cmd toggles a row, Shift extends from the anchor — the same scheme the
/// table view uses.
#[derive(Clone, Default)]
pub(super) struct RowSelection {
    pub(super) rows: BTreeSet<usize>,
    pub(super) anchor: Option<usize>,
}

impl RowSelection {
    pub(super) fn contains(&self, row: usize) -> bool {
        self.rows.contains(&row)
    }
}

/// Apply a gutter click to a row selection, following the table view's plain/Ctrl/Shift scheme.
/// `active` is updated to the clicked row so the detail panel and editors follow it.
fn apply_row_selection(
    selection: &mut RowSelection,
    active: &mut Option<usize>,
    row: usize,
    modifiers: &Modifiers,
) {
    if modifiers.shift {
        let anchor = selection.anchor.unwrap_or(row);
        let (low, high) = if anchor <= row {
            (anchor, row)
        } else {
            (row, anchor)
        };
        selection.rows = (low..=high).collect();
        *active = Some(row);
    } else if modifiers.control || modifiers.platform {
        if !selection.rows.remove(&row) {
            selection.rows.insert(row);
        }
        selection.anchor = Some(row);
        *active = Some(row);
    } else {
        selection.rows.clear();
        selection.rows.insert(row);
        selection.anchor = Some(row);
        *active = Some(row);
    }
}

/// The destination indices of a whole-group field move: every selected row swaps with its
/// neighbour in `delta`'s direction, preserving the group's internal order. `None` when the group
/// is already against the edge in that direction (the move is refused as a whole, never partially).
fn moved_field_rows(rows: &[usize], total: usize, delta: isize) -> Option<Vec<usize>> {
    let delta = delta.signum();
    if rows.is_empty() || total == 0 || delta == 0 {
        return None;
    }
    if (delta < 0 && rows[0] == 0) || (delta > 0 && rows[rows.len() - 1] + 1 >= total) {
        return None;
    }
    Some(if delta < 0 {
        rows.iter().map(|row| row - 1).collect()
    } else {
        rows.iter().map(|row| row + 1).collect()
    })
}

/// Swap the selected field rows one slot in `delta`'s direction. Callers check `moved_field_rows`
/// first, so every selected row has a neighbour to swap with.
fn move_columns(columns: &mut [ColumnDef], rows: &[usize], delta: isize) {
    if delta < 0 {
        for row in rows {
            columns.swap(*row, *row - 1);
        }
    } else {
        for row in rows.iter().rev() {
            columns.swap(*row, *row + 1);
        }
    }
}

/// One row of the index field editor: a column of the table, whether it is a member of the index
/// being edited, and — for a member — its own per-column options.
#[derive(Clone)]
pub(super) struct IndexFieldRow {
    pub(super) name: String,
    /// Whether the column is one of the index's fields (the editor's check box).
    pub(super) member: bool,
    pub(super) descending: bool,
    pub(super) prefix_length: String,
}

/// The index field editor's open draft.
///
/// The editor is the grid's 字段筛选 popup applied to an index: one row per *column of the table*
/// with a check box, a search box above them, and drag handles to order them. The ticked rows, in
/// list order, are the index's fields.
///
/// Every edit (the ticks, 排序, 子部分, the order) lands here and only 确定 installs it; 取消 or a click
/// outside discards it.
#[derive(Clone)]
pub(super) struct IndexFieldsDraft {
    /// The index row being edited.
    pub(super) row: usize,
    /// Every column of the table, in the order the editor lists them (the index's own field order
    /// for its fields first, then the table's remaining columns, re-ordered by dragging a handle).
    pub(super) fields: Vec<IndexFieldRow>,
}

impl IndexFieldsDraft {
    /// The ticked fields, in list order: what 确定 installs.
    pub(super) fn members(&self) -> Vec<IndexColumnDef> {
        self.fields
            .iter()
            .filter(|field| field.member)
            .map(|field| IndexColumnDef {
                name: field.name.clone(),
                descending: field.descending,
                prefix_length: field.prefix_length.clone(),
            })
            .collect()
    }
}

/// The field row being dragged by its handle, as the grid's 字段筛选 popup tracks it: the row it
/// started on, where it is now, and where the press began — a re-order needs no more than the
/// pointer's travel over fixed-height rows.
#[derive(Clone, Copy)]
pub(super) struct IndexFieldDrag {
    pub(super) from: usize,
    pub(super) current: usize,
    pub(super) start_y: f32,
}

/// The text editor columns of the index grid.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum IndexColumn {
    Name,
    Comment,
}

/// Which dropdown of an index row a popup is open for.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum IndexComboField {
    Kind,
    Method,
}

/// Per-(row, dropdown) prepaint anchors for the index grid's dropdown cells.
pub(super) type IndexComboAnchors = Rc<RefCell<BTreeMap<(usize, IndexComboField), Point<Pixels>>>>;

/// The index grid's columns after the gutter: 名称 and 字段 always, then whatever the engine
/// declares — its own 索引类型, the 索引方法 cell only for an engine whose kinds carry more than one
/// type (MySQL/MariaDB's `BTREE`/`HASH`), and 注释 only for an engine whose indexes carry one.
pub(super) fn index_grid_columns(designer: &TableDesignerSpec) -> Vec<(&'static str, f32)> {
    let mut columns = vec![
        ("design.index.name", INDEX_NAME_WIDTH),
        ("design.index.fields", INDEX_FIELDS_WIDTH),
        ("design.index.type", index_kind_width(designer)),
    ];
    if designer.index_methods().is_some() {
        columns.push(("design.index.method", INDEX_METHOD_WIDTH));
    }
    if designer.index_comment {
        columns.push(("design.index.comment", INDEX_COMMENT_WIDTH));
    }
    columns
}

/// The 索引类型 column's width: wide enough for the engine's longest kind label — SQL Server's
/// `UNIQUE NONCLUSTERED` does not fit MySQL's 130px — and never narrower than the default. The cell
/// and its drop-down share the width, so a long label is clipped in neither.
pub(super) fn index_kind_width(designer: &TableDesignerSpec) -> f32 {
    let longest = designer
        .index_kinds
        .iter()
        .map(|kind| ui::approx_text_width(kind.label))
        .fold(0.0, f32::max);
    // The cell's own cell padding and trailing chevron, plus the drop-down row's check mark.
    INDEX_KIND_WIDTH.max(longest + 34.0)
}

/// The 索引类型 cell's text for one index row: the engine's declared kind (`NORMAL`, `UNIQUE`,
/// `FULLTEXT`, `SPATIAL`, `NONCLUSTERED`, ...), the primary key's own marker, or — for a type the
/// engine did not declare (Oracle's `FUNCTION-BASED NORMAL`, SQL Server's columnstore, ...) — the
/// engine's own `index_type` text, so nothing is ever mislabelled as another engine's.
pub(super) fn index_kind_label(designer: &TableDesignerSpec, index: &IndexDef) -> String {
    if index.primary {
        return "PRIMARY".to_string();
    }
    match designer.index_kind(index) {
        Some(kind) => kind.label.to_string(),
        None => index.index_type.trim().to_string(),
    }
}

/// The 索引方法 cell's text for one index row: the kind's own type list when it has more than one
/// entry, with the index's stored type as the current one. `None` for a row the cell does not
/// apply to (the primary key, the kinds with a single type).
pub(super) fn index_method_label(
    designer: &TableDesignerSpec,
    index: &IndexDef,
) -> Option<&'static str> {
    if index.primary {
        return None;
    }
    designer.index_method(index)
}

/// A brand-new index row starts as the engine's first kind, so its type is that kind's own value
/// (`BTREE` on MySQL/MariaDB, `NONCLUSTERED` on SQL Server, nothing where the engine has no type)
/// rather than a fixed MySQL value on every engine.
pub(super) fn default_index_kind(designer: &TableDesignerSpec) -> (bool, String) {
    designer
        .index_kinds
        .first()
        .map(|kind| (kind.unique, kind.value().to_string()))
        .unwrap_or((false, String::new()))
}

/// Move the primary key to the end of a schema's index list, where the designer keeps it.
///
/// The 索引 grid lists the table's *secondary* indexes: Navicat hides the primary key there, and its
/// name and kind are the key's own (not editable) while its columns are the 字段 tab's 主键 flags. The
/// model still carries the entry — the DDL diff needs its name — with the key pushed last, which is
/// what makes a row of the grid a row of the model (see `TableDesignView::index_row_count`).
pub(super) fn push_primary_index_last(schema: &mut TableSchema) {
    if let Some(position) = schema.indexes.iter().position(|index| index.primary) {
        let primary = schema.indexes.remove(position);
        schema.indexes.push(primary);
    }
}

/// The 字段 column's width in the index field editor: the table's longest column name plus a little
/// slack, so a long field (`CUSTOMER_GRP_SCH_DETAIL_ID`) is drawn in full instead of being wrapped
/// or clipped.
pub(super) fn index_fields_name_width(columns: &[ColumnDef]) -> f32 {
    let longest = columns
        .iter()
        .map(|column| ui::approx_text_width(&column.name))
        .fold(0.0, f32::max);
    INDEX_FIELD_NAME_WIDTH.max(longest + 8.0)
}

/// The width of the whole editor: the 字段 column, the drag handle and check box the rows lead with,
/// the engine's per-column option cells (MySQL's 排序 + 子部分), the heading row's count and the
/// panel's own padding.
pub(super) fn index_fields_panel_width(designer: &TableDesignerSpec, columns: &[ColumnDef]) -> f32 {
    let options = designer.index_columns.len() as f32;
    index_fields_name_width(columns)
        + INDEX_FIELD_LEAD_WIDTH
        + options * (INDEX_FIELD_OPTION_WIDTH + 8.0)
        + INDEX_FIELDS_COUNT_WIDTH
        + 24.0
}

/// Add `value` to `list`, or remove it if it is already present.
fn toggle_list(list: &mut Vec<String>, value: &str) {
    if let Some(position) = list.iter().position(|existing| existing == value) {
        list.remove(position);
    } else {
        list.push(value.to_string());
    }
}

/// A live in-place editor over one text cell of the index grid.
pub(super) struct IndexEdit {
    pub(super) row: usize,
    pub(super) column: IndexColumn,
    pub(super) input: Entity<TextInput>,
}

/// The editable text columns of the foreign-key grid.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FkColumn {
    Name,
    ReferencedSchema,
    ReferencedTable,
}

/// Which dropdown of a foreign-key row a popup is open for.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum FkComboField {
    OnDelete,
    OnUpdate,
}

/// Per-(row, dropdown) prepaint anchors for the foreign-key grid's dropdown cells.
pub(super) type FkComboAnchors = Rc<RefCell<BTreeMap<(usize, FkComboField), Point<Pixels>>>>;

/// Each row's field drop-down anchor (the bottom-left of its field cell) in window coordinates,
/// keyed by row. A single shared anchor cannot work here: every visible row prepaints and would
/// overwrite it, so the list would open under whichever row happened to paint last.
pub(super) type DesignPickerAnchors = Rc<RefCell<BTreeMap<usize, Point<Pixels>>>>;

/// Referential actions offered by the foreign-key dropdowns; the empty string means the engine
/// default (`RESTRICT`).
pub(super) const FK_RULES: [&str; 5] = ["", "CASCADE", "SET NULL", "RESTRICT", "NO ACTION"];

/// A live in-place editor over one text cell of the foreign-key grid.
pub(super) struct FkEdit {
    pub(super) row: usize,
    pub(super) column: FkColumn,
    pub(super) input: Entity<TextInput>,
}

/// Which designer grid a resizable column belongs to. Width overrides are keyed by grid plus the
/// column's stable id, so toggling 展示默认值 or switching tabs never moves another column's width.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum DesignGrid {
    Fields,
    Indexes,
    ForeignKeys,
    UniqueKeys,
    Checks,
    Triggers,
}

impl DesignGrid {
    /// The fragment that keeps this grid's header and drag-handle element ids unique.
    pub(super) fn id(self) -> &'static str {
        match self {
            DesignGrid::Fields => "fields",
            DesignGrid::Indexes => "indexes",
            DesignGrid::ForeignKeys => "fks",
            DesignGrid::UniqueKeys => "unique-keys",
            DesignGrid::Checks => "checks",
            DesignGrid::Triggers => "triggers",
        }
    }
}

/// An in-progress drag of a designer column's right edge, the same gesture as the table grid's
/// `ColumnResize` and `DetailColumns` drag.
#[derive(Clone, Copy)]
pub(super) struct DesignColumnResize {
    grid: DesignGrid,
    column: &'static str,
    /// Pointer x and column width when the drag started.
    start_x: f32,
    start_width: f32,
}

/// The table designer page: owns a working copy of a table's schema, the field grid state and
/// every editor. App-level overlays stay on `AppView`; this view reaches it through a weak handle.
pub(super) struct TableDesignView {
    pub(super) app: WeakEntity<AppView>,
    runtime: Arc<Runtime>,
    pub(super) theme: Theme,
    pub(super) id: u64,
    pub(super) connection: Arc<dyn Connection>,
    pub(super) connection_name: String,
    pub(super) dialect: rustgrid_core::DriverDialect,
    pub(super) database: String,
    pub(super) table: String,
    pub(super) is_view: bool,
    /// True while designing a brand-new table that has not been created yet; the table name is
    /// requested on the first save.
    pub(super) is_new: bool,
    /// How this engine's designer is shaped: which sub-tabs, per-column controls, field-list
    /// columns and table options it shows. Read from the connection's driver descriptor, so no
    /// view code matches on an engine id.
    pub(super) designer: TableDesignerSpec,
    /// Whether the field list draws the engine's 默认 cell. Synced from Options → 表格's 展示默认值
    /// on every render, so turning the switch off hides the column in every open designer.
    pub(super) show_defaults: bool,

    pub(super) schema: TableSchema,
    pub(super) original: Option<TableSchema>,
    pub(super) tab: DesignerTab,
    pub(super) selected_field: Option<usize>,
    /// The fields grid's active cell (the caret's cell), used for the detail panel and keyboard
    /// navigation. Painting comes from `field_selection`, exactly like the table grid.
    pub(super) selected_cell: Option<(usize, FieldCell)>,
    /// The fields grid's Excel-like selection: rectangular ranges of `(row, column)` cells, the
    /// same model the table grid uses (click selects, drag/shift extend, Ctrl toggles, Ctrl+A all).
    pub(super) field_selection: Option<CellSelection>,
    /// A press is driving a fields-grid range extension.
    pub(super) field_selecting: bool,
    /// The cell the current press landed on (a click opens its editor on mouse-up when it was a
    /// re-click or a double-click, like the table grid).
    field_cell_press: Option<(usize, usize)>,
    /// The press moved to another cell, so mouse-up must not open an editor.
    field_cell_dragged: bool,
    /// The pressed cell was already selected: a second click edits it.
    field_cell_reselect: bool,
    pub(super) selected_index: Option<usize>,
    /// Multi-row selections from the designer's other grids' left gutters (index, foreign keys,
    /// ...). The fields grid keeps its cell selection in `field_selection`.
    pub(super) index_rows: RowSelection,
    pub(super) fk_rows: RowSelection,
    pub(super) index_edit: Option<IndexEdit>,
    index_edit_blur: Option<Subscription>,
    /// Which index row's kind/method dropdown is open.
    pub(super) index_combo: Option<(usize, IndexComboField)>,
    pub(super) index_combo_anchor: IndexComboAnchors,
    /// The 字段 editor of the selected index, as a draft (see [`IndexFieldsDraft`]).
    pub(super) index_fields_draft: Option<IndexFieldsDraft>,
    pub(super) index_fields_anchor: DesignPickerAnchors,
    /// The editor's search text, which narrows the field list.
    pub(super) index_field_query: String,
    /// The 子部分 inputs of the index field editor, keyed by field name.
    pub(super) index_field_prefix_inputs: BTreeMap<String, Entity<TextInput>>,
    pub(super) index_field_drag: Option<IndexFieldDrag>,
    /// The editor's search field, kept across opens so its inner state survives.
    pub(super) index_field_search_input: Entity<TextInput>,
    /// The unique-key grid: its own selection, in-place name editor and field picker. An engine
    /// only shows the tab when its [`TableDesignerSpec`] declares it.
    pub(super) selected_unique_key: Option<usize>,
    pub(super) unique_key_rows: RowSelection,
    pub(super) unique_key_edit: Option<UniqueKeyEdit>,
    unique_key_edit_blur: Option<Subscription>,
    /// The unique-key row whose "choose fields" popup is open.
    pub(super) unique_key_fields_row: Option<usize>,
    pub(super) unique_key_fields_anchor: DesignPickerAnchors,
    /// The check-constraint grid: selection and in-place name/expression editor.
    pub(super) selected_check: Option<usize>,
    pub(super) check_rows: RowSelection,
    pub(super) check_edit: Option<CheckEdit>,
    check_edit_blur: Option<Subscription>,
    /// The trigger grid and its body editor. The body editor is one shared SQL editor that shows
    /// the selected trigger; `trigger_editor_row` remembers which trigger it currently holds, so a
    /// render does not reset the caret while the user types.
    pub(super) selected_trigger: Option<usize>,
    pub(super) trigger_rows: RowSelection,
    pub(super) trigger_edit: Option<TriggerEdit>,
    trigger_edit_blur: Option<Subscription>,
    pub(super) trigger_editor: Option<Entity<ui::SqlEditor>>,
    pub(super) trigger_editor_row: Option<usize>,
    pub(super) selected_fk: Option<usize>,
    pub(super) fk_edit: Option<FkEdit>,
    fk_edit_blur: Option<Subscription>,
    /// Which foreign-key row's on-delete/on-update dropdown is open.
    pub(super) fk_combo: Option<(usize, FkComboField)>,
    pub(super) fk_combo_anchor: FkComboAnchors,
    /// The child-columns and referenced-columns pickers for the selected foreign key.
    pub(super) fk_fields_open: bool,
    pub(super) fk_fields_anchor: DesignPickerAnchors,
    pub(super) fk_ref_open: bool,
    pub(super) fk_ref_anchor: DesignPickerAnchors,
    /// Columns of the referenced table, loaded when its picker opens.
    pub(super) fk_ref_columns: Vec<String>,

    pub(super) loading: bool,
    pub(super) saving: bool,
    pub(super) dirty: bool,
    /// Design snapshots for undo, oldest first — one per user step.
    pub(super) undo_stack: Vec<TableSchema>,
    /// The detail-panel input whose typing run already owns the top undo snapshot, so typing in
    /// one field is one undo step instead of one per keystroke.
    detail_undo_tag: Option<InputTag>,
    /// The field row an insert just added: its first cell edit joins that insert's undo step, so
    /// 添加字段 + typing the name undoes in one go.
    undo_join_row: Option<usize>,

    pub(super) column_types: Vec<&'static str>,
    pub(super) edit: Option<FieldEdit>,
    edit_blur: Option<Subscription>,
    /// The field Down added past the last row; Up from it removes it again while it has no name.
    pub(super) appended_field: Option<usize>,
    /// The Ctrl+F field search over the fields grid, while it is open.
    pub(super) field_find: Option<Entity<TextInput>>,
    pub(super) field_find_query: String,
    pub(super) type_combo: Option<usize>,
    /// The editable text field the type cell swaps in while its list is open. Typing filters the
    /// list and, when nothing matches, Enter takes the typed text as the type (`varchar(50)`).
    pub(super) type_search: Option<Entity<TextInput>>,
    pub(super) type_query: String,
    /// The column's type when the editor opened. The field shows it before anything is typed, so
    /// Enter must read it as "no filter" and take the highlighted row, not filter by it.
    type_original: String,
    /// Which row of the filtered type list the keyboard highlight sits on (Up/Down, Enter picks it).
    /// Reset when the drop-down opens or its search text changes.
    pub(super) type_highlight: Option<usize>,
    /// The type list's own scroll offset, so the highlight can be kept in view.
    pub(super) type_scroll: ScrollHandle,
    /// Each row's type-cell bottom-left in window coordinates, keyed by field index. A shared
    /// single anchor cannot work here because every visible row prepaints and would overwrite it.
    pub(super) combo_anchor: Rc<RefCell<BTreeMap<usize, Point<Pixels>>>>,
    /// The design view's own window-space bounds, so the type dropdown can convert the
    /// (window-absolute) prepaint anchor into view-local coordinates — and so the index field
    /// editor can size itself to the room the view actually has.
    pub(super) root_bounds: Rc<RefCell<Bounds<Pixels>>>,
    pub(super) default_input: Entity<TextInput>,
    pub(super) enum_values_input: Entity<TextInput>,
    pub(super) enum_dialog_open: bool,
    pub(super) enum_draft_values: Vec<String>,
    pub(super) enum_draft_inputs: Vec<Entity<TextInput>>,
    /// The enum editor's value list, so a value added at the end can be scrolled into view.
    pub(super) enum_scroll: ScrollHandle,
    pub(super) enum_anchor: Rc<RefCell<Option<Point<Pixels>>>>,
    /// The list of common default expressions, opened from the chevron beside 默认.
    pub(super) default_menu_open: bool,
    /// The 默认 field's top-left in window coordinates, so its suggestions can open above it when
    /// the detail panel sits at the bottom of the designer.
    pub(super) default_anchor: Rc<RefCell<Option<Point<Pixels>>>>,
    /// The identity controls shown under 自动递增 (PostgreSQL).
    pub(super) identity_generation_combo: Entity<ComboBox>,
    pub(super) identity_start_input: Entity<TextInput>,
    pub(super) identity_increment_input: Entity<TextInput>,
    /// Pick-lists for the Options tab, fed by `engines`/`charsets`/`collations`.
    pub(super) engine_combo: Entity<ComboBox>,
    pub(super) charset_combo: Entity<ComboBox>,
    pub(super) collation_combo: Entity<ComboBox>,
    pub(super) engines: Vec<&'static str>,
    pub(super) charsets: Vec<String>,
    pub(super) collations: Vec<String>,
    pub(super) auto_increment_input: Entity<TextInput>,
    pub(super) comment_input: Entity<TextInput>,
    /// The detail panel's per-column 排序规则 picker (only shown by engines that declare it).
    pub(super) column_collation_combo: Entity<ComboBox>,

    pub(super) hscroll: ScrollHandle,
    pub(super) hscroll_grab: Option<f32>,
    /// Axis lock for the designer grids' trackpad/wheel gesture: one gesture scrolls either rows
    /// or columns, never both.
    pub(super) wheel_axis: scroll_axis::ScrollAxisLock,
    pub(super) list_scroll: UniformListScrollHandle,
    pub(super) vscroll_grab: Option<f32>,
    /// Widths the user dragged in this designer window, keyed by grid and stable column id.
    /// Session-only: a column without an entry keeps its engine default.
    pub(super) design_column_widths: BTreeMap<(DesignGrid, &'static str), f32>,
    /// The column edge being dragged right now, if any.
    pub(super) design_column_resize: Option<DesignColumnResize>,
    /// The designer's own focus handle: it carries the `TableDesigner` key context (Ctrl+S), so
    /// something inside the designer must hold focus for those keys to fire.
    pub(super) focus: FocusHandle,
    /// Set when the designer is opened or brought to the front; the next render focuses `focus`.
    pub(super) focus_pending: bool,
    /// The 预览 tab's read-only, syntax-highlighted editor. Kept across renders so its scroll
    /// position and selection survive.
    pub(super) preview_editor: Option<Entity<ui::SqlEditor>>,
    /// The DDL tab's read-only, syntax-highlighted editor, kept across renders like
    /// [`Self::preview_editor`].
    pub(super) ddl_editor: Option<Entity<ui::SqlEditor>>,
    /// Editor font/size last synced from Options → 编辑器 (DDL, 预览 and trigger SQL editors
    /// follow the global SQL editor font settings).
    pub(super) editor_font: String,
    pub(super) editor_font_size: f32,
    /// Whether the lazy charset/collation option catalogs were already requested.
    pub(super) option_catalogs_requested: bool,
    /// The table's current definition loaded for the DDL tab, lazily when the tab opens. The
    /// server script is stored already formatted for display.
    pub(super) ddl: Loadable<Option<String>>,
    /// Guards an in-flight `object_ddl` response against a save/reload that started after it.
    ddl_request_id: u64,
    /// Whether the DDL tab's copy button is showing its transient confirmation.
    pub(super) ddl_copied: bool,
    pub(super) self_weak: WeakEntity<TableDesignView>,
}

/// A case-insensitive subsequence test used by the type drop-down's search field.
fn is_fuzzy_subsequence(needle: &str, haystack: &str) -> bool {
    let mut chars = haystack.chars();
    needle
        .chars()
        .all(|needle| chars.any(|haystack| haystack == needle))
}

fn text_input(
    theme: Theme,
    value: String,
    weak: WeakEntity<TableDesignView>,
    tag: InputTag,
    cx: &mut Context<'_, TableDesignView>,
) -> Entity<TextInput> {
    let change = weak.clone();
    let cancel = weak.clone();
    let blur = weak;
    let cancel_tag = tag.clone();
    let blur_tag = tag.clone();
    cx.new(move |cx| {
        TextInput::new(theme, value, TextInputOptions::default(), cx)
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = change.update(cx, |view, cx| view.input_changed(tag.clone(), text, cx));
            }))
            // Esc undoes this field's typing run; the guard keeps a bare Esc from undoing some
            // earlier, unrelated design step.
            .on_cancel(Rc::new(move |_window, cx| {
                let _ = cancel.update(cx, |view, cx| {
                    view.cancel_detail_edit(&cancel_tag, cx);
                });
            }))
            // Leaving the field ends its run, so a later Esc there does not undo an old edit.
            .on_blur(Rc::new(move |_window, cx| {
                let _ = blur.update(cx, |view, cx| view.end_detail_undo_run(&blur_tag, cx));
            }))
    })
}

/// The index field editor's search box: the grid's 字段筛选 field, with the magnifier icon, the
/// placeholder and a clear button.
fn make_index_field_search_input(
    theme: Theme,
    weak: WeakEntity<TableDesignView>,
    cx: &mut Context<'_, TableDesignView>,
) -> Entity<TextInput> {
    let options = TextInputOptions {
        placeholder: t!("design.index.fields_search").to_string().into(),
        icon: Some("icons/search.svg"),
        clearable: true,
        text_size: Some(12.0),
        size: Some(Size::XSmall),
        ..Default::default()
    };
    let change = weak.clone();
    let cancel = weak;
    cx.new(move |cx| {
        TextInput::new(theme, "", options, cx)
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = change.update(cx, |view, cx| {
                    view.input_changed(InputTag::IndexFieldSearch, text, cx);
                });
            }))
            .on_cancel(Rc::new(move |_window, cx| {
                // Escape clears the search and closes the editor.
                let _ = cancel.update(cx, |view, cx| view.close_index_fields(cx));
            }))
    })
}

/// The width shared by the Options tab's dropdowns (and the database dialog's).
pub(super) const OPTION_COMBO_WIDTH: f32 = 300.0;

/// A pick-list for the Options tab. The chosen value flows through the same
/// [`TableDesignView::input_changed`] path as the old text inputs.
fn option_combo(
    theme: Theme,
    weak: WeakEntity<TableDesignView>,
    tag: InputTag,
    cx: &mut Context<'_, TableDesignView>,
) -> Entity<ComboBox> {
    cx.new(move |cx| {
        ComboBox::new(theme, Vec::new(), String::new(), OPTION_COMBO_WIDTH, cx)
            .field_width(OPTION_COMBO_WIDTH)
            .on_select(Rc::new(move |value, _window, cx| {
                let _ = weak.update(cx, |view, cx| view.input_changed(tag.clone(), value, cx));
            }))
    })
}

/// A column name not already in `existing`, appending `_copy` / `_copy2` / … and recording the
/// chosen name so a later paste in the same batch does not repeat it.
fn unique_column_name(base: &str, existing: &mut Vec<String>) -> String {
    let taken = |candidate: &str| {
        existing
            .iter()
            .any(|name| name.eq_ignore_ascii_case(candidate))
    };
    if !taken(base) {
        existing.push(base.to_string());
        return base.to_string();
    }
    let mut candidate = format!("{base}_copy");
    let mut n = 2;
    while taken(&candidate) {
        candidate = format!("{base}_copy{n}");
        n += 1;
    }
    existing.push(candidate.clone());
    candidate
}

/// The columns 复制字段 appends: each copied definition with its primary-key, auto-increment and
/// identity flags cleared, so it cannot collide with the table's own key, and a name that avoids
/// every column already in the table and every earlier field in this same duplication.
fn pasted_columns(copied: Vec<ColumnDef>, existing: &mut Vec<String>) -> Vec<ColumnDef> {
    copied
        .into_iter()
        .map(|mut column| {
            column.primary_key = false;
            column.auto_increment = false;
            column.identity.clear();
            column.identity_start.clear();
            column.identity_increment.clear();
            if !column.name.is_empty() {
                column.name = unique_column_name(&column.name, existing);
            }
            column
        })
        .collect()
}

/// Parse pasted text into rows of cells: newline-separated rows, tab-separated columns. Unlike the
/// data grid's parser a cell is always text — a field's name may legitimately be `NULL`.
fn parse_field_clipboard(text: &str) -> Vec<Vec<String>> {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim_end_matches('\n')
        .split('\n')
        .filter(|line| !line.is_empty())
        .map(|line| line.split('\t').map(str::to_string).collect())
        .collect()
}

/// The current field rows that differ from the saved schema: a changed definition or a field the
/// saved table did not have. The designer paints these rows with the table grid's edit background
/// until the design is saved.
fn changed_field_rows(original: &TableSchema, current: &TableSchema) -> BTreeSet<usize> {
    current
        .columns
        .iter()
        .enumerate()
        .filter(|(_, column)| {
            original
                .columns
                .iter()
                .find(|candidate| candidate.name == column.name)
                .is_none_or(|existing| existing != *column)
        })
        .map(|(row, _)| row)
        .collect()
}

impl TableDesignView {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        id: u64,
        connection: Arc<dyn Connection>,
        connection_name: String,
        dialect: rustgrid_core::DriverDialect,
        database: String,
        table: String,
        is_view: bool,
        is_new: bool,
        designer: TableDesignerSpec,
        app: WeakEntity<AppView>,
        runtime: Arc<Runtime>,
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let weak = cx.weak_entity();
        let column_types = connection.column_types();
        let engines = connection.storage_engines();
        let default_input = text_input(theme, String::new(), weak.clone(), InputTag::Default, cx);
        let enum_values_input =
            text_input(theme, String::new(), weak.clone(), InputTag::EnumValues, cx);
        let identity_generation_combo =
            option_combo(theme, weak.clone(), InputTag::IdentityGeneration, cx);
        let identity_start_input = text_input(
            theme,
            String::new(),
            weak.clone(),
            InputTag::IdentityStart,
            cx,
        );
        let identity_increment_input = text_input(
            theme,
            String::new(),
            weak.clone(),
            InputTag::IdentityIncrement,
            cx,
        );
        let engine_combo = option_combo(theme, weak.clone(), InputTag::Engine, cx);
        let charset_combo = option_combo(theme, weak.clone(), InputTag::Charset, cx);
        let collation_combo = option_combo(theme, weak.clone(), InputTag::Collation, cx);
        let column_collation_combo =
            option_combo(theme, weak.clone(), InputTag::ColumnCollation, cx);
        let auto_increment_input = text_input(
            theme,
            String::new(),
            weak.clone(),
            InputTag::AutoIncrement,
            cx,
        );
        let comment_input = text_input(theme, String::new(), weak.clone(), InputTag::Comment, cx);
        let index_field_search_input = make_index_field_search_input(theme, weak.clone(), cx);

        Self {
            app,
            runtime,
            theme,
            id,
            connection,
            connection_name,
            dialect,
            database,
            table,
            is_view,
            is_new,
            designer,
            show_defaults: true,
            schema: TableSchema::default(),
            original: None,
            tab: DesignerTab::Fields,
            selected_field: None,
            selected_cell: None,
            field_selection: None,
            field_selecting: false,
            field_cell_press: None,
            field_cell_dragged: false,
            field_cell_reselect: false,
            selected_index: None,
            index_rows: RowSelection::default(),
            fk_rows: RowSelection::default(),
            index_edit: None,
            index_edit_blur: None,
            index_combo: None,
            index_combo_anchor: Rc::new(RefCell::new(BTreeMap::new())),
            index_fields_draft: None,
            index_fields_anchor: Rc::new(RefCell::new(BTreeMap::new())),
            index_field_query: String::new(),
            index_field_prefix_inputs: BTreeMap::new(),
            index_field_drag: None,
            index_field_search_input,
            selected_unique_key: None,
            unique_key_rows: RowSelection::default(),
            unique_key_edit: None,
            unique_key_edit_blur: None,
            unique_key_fields_row: None,
            unique_key_fields_anchor: Rc::new(RefCell::new(BTreeMap::new())),
            selected_check: None,
            check_rows: RowSelection::default(),
            check_edit: None,
            check_edit_blur: None,
            selected_trigger: None,
            trigger_rows: RowSelection::default(),
            trigger_edit: None,
            trigger_edit_blur: None,
            trigger_editor: None,
            trigger_editor_row: None,
            selected_fk: None,
            fk_edit: None,
            fk_edit_blur: None,
            fk_combo: None,
            fk_combo_anchor: Rc::new(RefCell::new(BTreeMap::new())),
            fk_fields_open: false,
            fk_fields_anchor: Rc::new(RefCell::new(BTreeMap::new())),
            fk_ref_open: false,
            fk_ref_anchor: Rc::new(RefCell::new(BTreeMap::new())),
            fk_ref_columns: Vec::new(),
            loading: false,
            saving: false,
            dirty: false,
            undo_stack: Vec::new(),
            detail_undo_tag: None,
            undo_join_row: None,
            column_types,
            edit: None,
            edit_blur: None,
            type_combo: None,
            type_search: None,
            type_query: String::new(),
            type_original: String::new(),
            type_highlight: None,
            type_scroll: ScrollHandle::new(),
            combo_anchor: Rc::new(RefCell::new(BTreeMap::new())),
            root_bounds: Rc::new(RefCell::new(Bounds::default())),
            default_input,
            default_menu_open: false,
            default_anchor: Rc::new(RefCell::new(None)),
            enum_values_input,
            enum_dialog_open: false,
            enum_draft_values: Vec::new(),
            enum_draft_inputs: Vec::new(),
            enum_scroll: ScrollHandle::new(),
            enum_anchor: Rc::new(RefCell::new(None)),
            identity_generation_combo,
            identity_start_input,
            identity_increment_input,
            engine_combo,
            charset_combo,
            collation_combo,
            column_collation_combo,
            engines,
            charsets: Vec::new(),
            collations: Vec::new(),
            auto_increment_input,
            comment_input,
            hscroll: ScrollHandle::new(),
            hscroll_grab: None,
            wheel_axis: Default::default(),
            list_scroll: UniformListScrollHandle::new(),
            vscroll_grab: None,
            design_column_widths: BTreeMap::new(),
            design_column_resize: None,
            focus: cx.focus_handle(),
            // The designer opens as the active tab, so it takes focus on its first render.
            focus_pending: true,
            appended_field: None,
            field_find: None,
            field_find_query: String::new(),
            preview_editor: None,
            ddl_editor: None,
            editor_font: "Consolas".to_string(),
            editor_font_size: 12.0,
            option_catalogs_requested: false,
            ddl: Loadable::Idle,
            ddl_request_id: 0,
            ddl_copied: false,
            self_weak: cx.weak_entity(),
        }
    }

    pub(super) fn load_schema(&mut self, cx: &mut Context<'_, Self>) {
        self.loading = true;
        let connection = self.connection.clone();
        let database = self.database.clone();
        let table = self.table.clone();
        let runtime = self.runtime.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = match runtime
                .spawn(async move { connection.table_schema(&database, &table).await })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };

            let _ = this.update(cx, |view, cx| {
                view.loading = false;
                let ddl_stale = view.original.is_some();
                match result {
                    Ok(mut schema) => {
                        // The 索引 grid does not list the primary key (see `push_primary_index_last`).
                        push_primary_index_last(&mut schema);
                        view.schema = schema.clone();
                        view.original = Some(schema);
                        view.is_new = false;
                        view.dirty = false;
                        view.undo_stack.clear();
                        view.detail_undo_tag = None;
                        view.undo_join_row = None;
                        view.trigger_editor_row = None;
                        view.selected_field = if view.schema.columns.is_empty() {
                            None
                        } else {
                            Some(0)
                        };
                        view.selected_cell = view.selected_field.map(|row| (row, FieldCell::Name));
                        view.field_selection =
                            view.selected_field.map(|row| CellSelection::new(row, 0));
                        view.field_selecting = false;
                        view.field_cell_press = None;
                        view.sync_selected_input(cx);
                        view.sync_option_inputs(cx);
                        // Only a reload (after Save) makes an already loaded DDL stale; the
                        // initial open may have loaded DDL in parallel while this schema request
                        // was in flight, and invalidating it would fetch SHOW CREATE twice.
                        if ddl_stale {
                            view.invalidate_ddl(cx);
                        }
                    }
                    Err(error) => view.report_error(error.to_string(), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Surface a designer error through the app's modal error dialog. Reporting errors inline used
    /// to replace the whole editor body, leaving the user unable to get back to it.
    fn report_error(&self, message: String, cx: &mut Context<'_, Self>) {
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, cx| {
                app.error_dialog = Some(message);
                cx.notify();
            });
        }
    }

    fn input_changed(&mut self, tag: InputTag, text: &str, cx: &mut Context<'_, Self>) {
        // The detail panel's fields each own one undo step; the index field editor's search and
        // prefix cells edit a draft, not the design, so they are not undoable on their own.
        if !matches!(&tag, InputTag::IndexFieldSearch | InputTag::IndexPrefix(_)) {
            self.remember_detail_undo(&tag);
        }
        match tag {
            InputTag::Default => {
                if let Some(index) = self.selected_field
                    && let Some(column) = self.schema.columns.get_mut(index)
                {
                    column.default = text.to_string();
                }
            }
            InputTag::EnumValues => {
                if let Some(index) = self.selected_field
                    && let Some(column) = self.schema.columns.get_mut(index)
                {
                    column.length = text.to_string();
                }
            }
            InputTag::Engine => self.schema.options.engine = text.to_string(),
            InputTag::Charset => {
                self.schema.options.charset = text.to_string();
                // Keep the collation consistent with the chosen character set.
                let prefix = format!("{text}_");
                if let Some(first) = self
                    .collations
                    .iter()
                    .find(|candidate| candidate.starts_with(&prefix))
                    .cloned()
                {
                    self.schema.options.collation = first;
                } else {
                    self.schema.options.collation.clear();
                }
            }
            InputTag::Collation => self.schema.options.collation = text.to_string(),
            InputTag::ColumnCollation => {
                if let Some(index) = self.selected_field
                    && let Some(column) = self.schema.columns.get_mut(index)
                {
                    column.collation = text.to_string();
                }
            }
            InputTag::AutoIncrement => self.schema.options.auto_increment = text.to_string(),
            InputTag::IdentityGeneration => {
                if let Some(index) = self.selected_field
                    && let Some(column) = self.schema.columns.get_mut(index)
                {
                    column.identity = text.to_string();
                }
            }
            InputTag::IdentityStart => {
                if let Some(index) = self.selected_field
                    && let Some(column) = self.schema.columns.get_mut(index)
                {
                    column.identity_start = text.to_string();
                }
            }
            InputTag::IdentityIncrement => {
                if let Some(index) = self.selected_field
                    && let Some(column) = self.schema.columns.get_mut(index)
                {
                    column.identity_increment = text.to_string();
                }
            }
            InputTag::Comment => self.schema.options.comment = text.to_string(),
            InputTag::IndexFieldSearch => {
                // The search only narrows the editor's list; it changes nothing in the draft.
                self.index_field_query = text.to_string();
                cx.notify();
                return;
            }
            InputTag::IndexPrefix(field) => {
                // The draft owns the value, so it does not go through `mark_dirty`: only 确定 does.
                self.set_index_draft_prefix(&field, text, cx);
                return;
            }
        }
        self.dirty = true;
        cx.notify();
    }

    /// The engine's common default expressions that apply to `column`'s type. The list is filtered
    /// per column, so a `varchar` column is not offered timestamp functions and a numeric column is
    /// not offered an empty string. For `enum`/`set`, it suggests the member values.
    pub(super) fn default_suggestions_for(&self, column: Option<&ColumnDef>) -> Vec<String> {
        let mut result = Vec::new();
        if let Some(column) = column {
            if is_member_list_type(&column.data_type) {
                for member in parse_member_list(&column.length) {
                    result.push(format_member_list(&[member]));
                }
                result.push("NULL".to_string());
                result.push("''".to_string());
                return result;
            }
            let data_type = column.data_type.as_str();
            for suggestion in self.designer.default_suggestions.iter() {
                if suggestion.applies(data_type) {
                    result.push(suggestion.value.to_string());
                }
            }
        }
        result
    }

    /// One editable member value of the enum editor, wired to its row in the draft.
    fn enum_draft_input(
        &self,
        index: usize,
        value: String,
        cx: &mut Context<'_, Self>,
    ) -> Entity<TextInput> {
        let theme = self.theme;
        let change = self.self_weak.clone();
        let cancel = self.self_weak.clone();
        cx.new(move |cx| {
            TextInput::new(
                theme,
                value,
                TextInputOptions {
                    placeholder: t!("design.enum_value_placeholder").to_string().into(),
                    size: Some(Size::Small),
                    ..Default::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = change.update(cx, |view, cx| {
                    view.enum_draft_value_changed(index, text, cx);
                });
            }))
            .on_cancel(Rc::new(move |_window, cx| {
                let _ = cancel.update(cx, |view, cx| view.close_enum_editor(cx));
            }))
        })
    }

    /// Open the enum/set member values list editor popup. The first value takes the keyboard, so a
    /// value can be edited straight away instead of the keystrokes reaching the designer's grid.
    pub(super) fn open_enum_editor(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let raw = self
            .selected_field
            .and_then(|index| self.schema.columns.get(index))
            .map(|column| column.length.as_str())
            .unwrap_or_default();
        self.enum_draft_values = parse_member_list(raw);
        self.enum_draft_inputs = {
            let mut inputs = Vec::with_capacity(self.enum_draft_values.len());
            for (index, value) in self.enum_draft_values.iter().enumerate() {
                inputs.push(self.enum_draft_input(index, value.clone(), cx));
            }
            inputs
        };
        self.enum_dialog_open = true;
        // A reopened list starts at its first value, never at the scroll position of a past edit.
        self.enum_scroll.set_offset(Point::default());
        if let Some(first) = self.enum_draft_inputs.first().cloned() {
            first.update(cx, |input, cx| input.focus_state(window, cx));
        }
        cx.notify();
    }

    /// Close the enum editor popup and hand the keyboard back to the designer.
    pub(super) fn close_enum_editor(&mut self, cx: &mut Context<'_, Self>) {
        self.enum_dialog_open = false;
        self.focus_pending = true;
        cx.notify();
    }

    /// Add an empty member value row in the enum editor draft and put the caret in it.
    pub(super) fn add_enum_draft_value(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let index = self.enum_draft_values.len();
        self.enum_draft_values.push(String::new());
        let input = self.enum_draft_input(index, String::new(), cx);
        self.enum_draft_inputs.push(input.clone());
        self.apply_enum_draft(cx);
        // The new value is appended below the fold when the list is long; prepaint scrolls it into
        // view once the row has been laid out.
        self.enum_scroll.scroll_to_item(index);
        input.update(cx, |input, cx| input.focus_state(window, cx));
    }

    /// Remove the member value at `index` and keep the keyboard in the list.
    pub(super) fn remove_enum_draft_value(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if index >= self.enum_draft_values.len() {
            return;
        }
        self.enum_draft_values.remove(index);
        self.enum_draft_inputs = {
            let mut inputs = Vec::with_capacity(self.enum_draft_values.len());
            for (idx, value) in self.enum_draft_values.iter().enumerate() {
                inputs.push(self.enum_draft_input(idx, value.clone(), cx));
            }
            inputs
        };
        self.apply_enum_draft(cx);
        if !self.enum_draft_values.is_empty() {
            self.enum_scroll
                .scroll_to_item(index.min(self.enum_draft_values.len() - 1));
        }
        // The removed row's successor (or the last row) takes the caret; with no row left the
        // designer gets the keys back so the `+` hint can be reached from the keyboard.
        match self
            .enum_draft_inputs
            .get(index)
            .or_else(|| self.enum_draft_inputs.last())
            .cloned()
        {
            Some(input) => input.update(cx, |input, cx| input.focus_state(window, cx)),
            None => self.focus_pending = true,
        }
    }

    /// Update one member value in the enum editor draft.
    pub(super) fn enum_draft_value_changed(
        &mut self,
        index: usize,
        text: &str,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(val) = self.enum_draft_values.get_mut(index) {
            *val = text.to_string();
        }
        self.apply_enum_draft(cx);
    }

    fn apply_enum_draft(&mut self, cx: &mut Context<'_, Self>) {
        self.remember_undo();
        let formatted = format_member_list(&self.enum_draft_values);
        if let Some(index) = self.selected_field
            && let Some(column) = self.schema.columns.get_mut(index)
        {
            column.length = formatted.clone();
        }
        self.enum_values_input
            .update(cx, |input, cx| input.set_text(formatted, cx));
        self.dirty = true;
        cx.notify();
    }

    /// Take one of the engine's common default expressions from the 默认 suggestions.
    pub(super) fn select_default_suggestion(&mut self, value: &str, cx: &mut Context<'_, Self>) {
        let Some(index) = self.selected_field else {
            self.default_menu_open = false;
            cx.notify();
            return;
        };
        let editing_default = self
            .edit
            .as_ref()
            .is_some_and(|edit| edit.row == index && edit.column == FieldColumn::Default);
        if editing_default {
            // A suggestion picked from the grid cell's chevron is the same edit as typing its text:
            // one undo step, written to every selected cell of the column, and the open editor
            // shows the chosen value.
            self.set_field_edit_value(value, cx);
            if let Some(edit) = self.edit.as_ref() {
                let input = edit.input.clone();
                input.update(cx, |input, cx| input.set_text(value.to_string(), cx));
            }
        } else if let Some(column) = self.schema.columns.get_mut(index) {
            column.default = value.to_string();
        }
        self.default_input
            .update(cx, |input, cx| input.set_text(value.to_string(), cx));
        self.default_menu_open = false;
        self.dirty = true;
        cx.notify();
    }

    /// Toggle the 默认 suggestions popup for the 默认 cell of `row` (the chevron the field grid draws
    /// while the detail panel's own 默认 row is hidden).
    pub(super) fn toggle_default_suggestions(&mut self, row: usize, cx: &mut Context<'_, Self>) {
        let same_row = self.selected_field == Some(row);
        let was_open = same_row && self.default_menu_open;
        self.select_field_cell(row, FieldCell::Text(FieldColumn::Default), cx);
        self.default_menu_open = !was_open;
        cx.notify();
    }

    /// Push the selected field's default and identity controls into the detail panel.
    fn sync_selected_input(&mut self, cx: &mut Context<'_, Self>) {
        self.default_menu_open = false;
        if self.enum_dialog_open {
            self.enum_dialog_open = false;
            self.focus_pending = true;
        }
        let column = self
            .selected_field
            .and_then(|index| self.schema.columns.get(index));
        let default = column
            .map(|column| column.default.clone())
            .unwrap_or_default();
        self.default_input
            .update(cx, |input, cx| input.set_text(default, cx));
        let enum_values = if column.is_some_and(|c| is_member_list_type(&c.data_type)) {
            column.map(|c| c.length.clone()).unwrap_or_default()
        } else {
            String::new()
        };
        self.enum_values_input
            .update(cx, |input, cx| input.set_text(enum_values, cx));
        let generation_controls = self
            .designer
            .column_options
            .contains(&DesignerColumnOption::IdentityGeneration);
        let bounds_controls = self.designer.column_options.iter().any(|option| {
            matches!(
                option,
                DesignerColumnOption::IdentityStart
                    | DesignerColumnOption::IdentitySeed
                    | DesignerColumnOption::IdentityIncrement
                    | DesignerColumnOption::IdentityCurrent
            )
        });
        // PostgreSQL's serial columns have no identity of their own (empty `identity`) and keep
        // their sequence controls hidden; SQL Server's identity always carries seed/increment.
        let identity = column.filter(|column| {
            column.auto_increment
                && if generation_controls {
                    !column.identity.trim().is_empty()
                } else {
                    bounds_controls
                }
        });
        let generation = identity
            .map(|column| column.identity.clone())
            .filter(|identity| !identity.trim().is_empty())
            .unwrap_or_else(|| "BY DEFAULT".to_string());
        let start = identity
            .map(|column| column.identity_start.clone())
            .unwrap_or_default();
        let increment = identity
            .map(|column| column.identity_increment.clone())
            .unwrap_or_default();
        let enabled = identity.is_some();
        self.identity_start_input
            .update(cx, |input, cx| input.set_text(start, cx));
        self.identity_increment_input
            .update(cx, |input, cx| input.set_text(increment, cx));
        self.identity_generation_combo.update(cx, |combo, cx| {
            combo.set_options(
                vec![
                    ComboOption::plain("BY DEFAULT"),
                    ComboOption::plain("ALWAYS"),
                ],
                cx,
            );
            combo.set_selected(generation, cx);
            combo.set_enabled(enabled, cx);
        });
        // SQL Server's 当前标识值 lives in the detail panel too (the table's identity counter,
        // edited once the selected column is the identity column).
        if self
            .designer
            .column_options
            .contains(&DesignerColumnOption::IdentityCurrent)
        {
            let current = self.schema.options.auto_increment.clone();
            self.auto_increment_input
                .update(cx, |input, cx| input.set_text(current, cx));
        }
        // The detail panel's per-column collation picker follows the selected field.
        if self
            .designer
            .column_options
            .contains(&DesignerColumnOption::Collation)
        {
            let collation = self
                .selected_field
                .and_then(|index| self.schema.columns.get(index))
                .map(|column| column.collation.clone())
                .unwrap_or_default();
            let enabled = self.selected_field.is_some();
            let options: Vec<ComboOption> = self
                .collations
                .iter()
                .cloned()
                .map(ComboOption::plain)
                .collect();
            self.column_collation_combo.update(cx, |combo, cx| {
                combo.set_options(options, cx);
                combo.set_selected(collation, cx);
                combo.set_enabled(enabled, cx);
            });
        }
    }

    fn sync_option_inputs(&mut self, cx: &mut Context<'_, Self>) {
        let options = self.schema.options.clone();
        self.auto_increment_input
            .update(cx, |input, cx| input.set_text(options.auto_increment, cx));
        self.comment_input
            .update(cx, |input, cx| input.set_text(options.comment, cx));
    }

    pub(super) fn load_option_catalogs(&mut self, cx: &mut Context<'_, Self>) {
        if self.option_catalogs_requested || !self.needs_option_catalogs() {
            return;
        }
        self.option_catalogs_requested = true;
        let connection = self.connection.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let charsets = match runtime
                .spawn({
                    let connection = connection.clone();
                    async move { connection.character_sets().await }
                })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };
            let collations = match runtime
                .spawn(async move { connection.collations().await })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };

            let _ = this.update(cx, |view, cx| {
                match charsets {
                    Ok(values) => view.charsets = values,
                    Err(error) => view.report_error(error.to_string(), cx),
                }
                match collations {
                    Ok(values) => view.collations = values,
                    Err(error) => view.report_error(error.to_string(), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Push the Options tab's option lists and current values into the three dropdowns. Idempotent,
    /// so it can run every render.
    pub(super) fn sync_option_combos(&self, cx: &mut Context<'_, Self>) {
        let options = &self.schema.options;
        let engine = options.engine.clone();
        let charset = options.charset.clone();
        let collation = options.collation.clone();

        let engine_options: Vec<ComboOption> = self
            .engines
            .iter()
            .cloned()
            .map(ComboOption::plain)
            .collect();
        let charset_options: Vec<ComboOption> = self
            .charsets
            .iter()
            .cloned()
            .map(ComboOption::plain)
            .collect();
        let prefix = format!("{charset}_");
        let collation_options: Vec<ComboOption> = if charset.is_empty() {
            self.collations
                .iter()
                .cloned()
                .map(ComboOption::plain)
                .collect()
        } else {
            self.collations
                .iter()
                .filter(|candidate| candidate.starts_with(&prefix))
                .cloned()
                .map(ComboOption::plain)
                .collect()
        };

        self.engine_combo.update(cx, |combo, cx| {
            combo.set_options(engine_options, cx);
            combo.set_selected(engine, cx);
        });
        self.charset_combo.update(cx, |combo, cx| {
            combo.set_options(charset_options, cx);
            combo.set_selected(charset, cx);
        });
        self.collation_combo.update(cx, |combo, cx| {
            combo.set_options(collation_options, cx);
            combo.set_selected(collation, cx);
        });
    }

    fn mark_dirty(&mut self, cx: &mut Context<'_, Self>) {
        self.dirty = true;
        cx.notify();
    }

    /// Remember the design before one change. Every mutating action calls this first, so 撤销 and
    /// Esc step back through the changes in reverse order. A snapshot identical to the top of the
    /// stack is a no-op step and is skipped.
    fn remember_undo(&mut self) {
        if self.loading || self.saving {
            return;
        }
        // A new action ends a run of typing in one detail-panel field.
        self.detail_undo_tag = None;
        // …and any insert whose first cell edit was still waiting to join it.
        self.undo_join_row = None;
        if self
            .undo_stack
            .last()
            .is_some_and(|last| *last == self.schema)
        {
            return;
        }
        self.undo_stack.push(self.schema.clone());
        if self.undo_stack.len() > DESIGN_UNDO_LIMIT {
            self.undo_stack.remove(0);
        }
    }

    /// A detail-panel input's first change starts one undo step; later keystrokes in the same field
    /// join it, so typing a default value is one step, not one per character.
    fn remember_detail_undo(&mut self, tag: &InputTag) {
        if self.detail_undo_tag.as_ref() != Some(tag) {
            self.remember_undo();
            self.detail_undo_tag = Some(tag.clone());
        }
    }

    /// Esc in one detail-panel field: undo the typing run in that field. With no run of its own the
    /// keystroke does nothing, so Esc never undoes an earlier, unrelated design step.
    fn cancel_detail_edit(&mut self, tag: &InputTag, cx: &mut Context<'_, Self>) {
        if self.detail_undo_tag.as_ref() == Some(tag) {
            self.undo(cx);
        }
    }

    /// The detail-panel field lost focus: its typing run is over, so a later Esc there must not
    /// undo the old edit.
    fn end_detail_undo_run(&mut self, tag: &InputTag, _cx: &mut Context<'_, Self>) {
        if self.detail_undo_tag.as_ref() == Some(tag) {
            self.detail_undo_tag = None;
        }
    }

    /// Whether 撤销 has a step to take.
    pub(super) fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty() && !self.loading && !self.saving
    }

    /// 撤销 (and Esc over the grid): put the design back the way it was before the last step. An
    /// open cell editor or type list belongs to that step and is dropped without committing.
    pub(super) fn undo(&mut self, cx: &mut Context<'_, Self>) {
        if self.loading || self.saving {
            return;
        }
        let Some(previous) = self.undo_stack.pop() else {
            return;
        };
        // Drop the pending editor/type list *before* `clear_editors`, whose `finish_type_edit`
        // would otherwise write the pending type into the design just restored.
        self.type_combo = None;
        self.edit = None;
        self.clear_editors(cx);
        self.detail_undo_tag = None;
        self.undo_join_row = None;
        self.schema = previous;
        self.dirty = self
            .original
            .as_ref()
            .is_none_or(|original| *original != self.schema);
        let rows = self.schema.columns.len();
        if rows == 0 {
            self.selected_field = None;
            self.selected_cell = None;
            self.field_selection = None;
            self.appended_field = None;
            self.sync_selected_input(cx);
        } else {
            let row = self.selected_field.unwrap_or(0).min(rows - 1);
            let cell = self
                .selected_cell
                .map(|(_, cell)| cell)
                .filter(|cell| self.field_cell_chain().contains(cell))
                .unwrap_or(FieldCell::Name);
            self.select_field_cell(row, cell, cx);
            self.reveal_design_row(row);
        }
        if matches!(self.tab, DesignerTab::Options | DesignerTab::Comment) {
            self.sync_option_inputs(cx);
        }
        cx.notify();
    }

    fn field_value(&self, row: usize, column: FieldColumn) -> String {
        let Some(column_def) = self.schema.columns.get(row) else {
            return String::new();
        };
        field_column_value(column_def, column)
    }

    /// Write one field cell's model value without any panel bookkeeping, so a multi-cell edit or a
    /// paste can change several cells in one gesture.
    fn write_field_value(&mut self, row: usize, column: FieldColumn, text: &str) {
        if let Some(column_def) = self.schema.columns.get_mut(row) {
            match column {
                FieldColumn::Name => column_def.name = text.to_string(),
                FieldColumn::Length => column_def.length = text.to_string(),
                FieldColumn::Decimals => column_def.decimals = text.to_string(),
                FieldColumn::Default => column_def.default = text.to_string(),
                FieldColumn::Comment => column_def.comment = text.to_string(),
            }
            self.dirty = true;
        }
    }

    fn set_field_value(
        &mut self,
        row: usize,
        column: FieldColumn,
        text: &str,
        cx: &mut Context<'_, Self>,
    ) {
        self.write_field_value(row, column, text);
        if column == FieldColumn::Length
            && Some(row) == self.selected_field
            && self
                .schema
                .columns
                .get(row)
                .is_some_and(|column| is_member_list_type(&column.data_type))
        {
            self.enum_values_input
                .update(cx, |input, cx| input.set_text(text.to_string(), cx));
        }
        if column == FieldColumn::Default && Some(row) == self.selected_field {
            self.default_input
                .update(cx, |input, cx| input.set_text(text.to_string(), cx));
        }
        cx.notify();
    }

    /// Keep the detail panel's 默认 field in step when the fields grid stages a default value.
    fn sync_default_input(&mut self, cx: &mut Context<'_, Self>) {
        let Some(row) = self.selected_field else {
            return;
        };
        let value = self
            .schema
            .columns
            .get(row)
            .map(|column| column.default.clone())
            .unwrap_or_default();
        self.default_input
            .update(cx, |input, cx| input.set_text(value, cx));
    }

    /// Apply one edit's text to every cell it covers — the active cell plus the selected cells of
    /// the same column — mirroring the table grid's multi-cell edit.
    fn set_field_edit_value(&mut self, text: &str, cx: &mut Context<'_, Self>) {
        let Some((row, cells)) = self
            .edit
            .as_ref()
            .map(|edit| (edit.row, edit.cells.clone()))
        else {
            return;
        };
        // One undo step per editor session: the first change saves the design as it was, and later
        // keystrokes join that step. A field the toolbar just inserted joins the insert's step.
        if !self.edit.as_ref().is_some_and(|edit| edit.undo_saved) {
            if self.undo_join_row == Some(row) {
                self.undo_join_row = None;
            } else {
                self.remember_undo();
            }
            if let Some(edit) = self.edit.as_mut() {
                edit.undo_saved = true;
            }
        }
        let edits_default = cells.iter().any(|(row, column)| {
            *column == FieldColumn::Default && Some(*row) == self.selected_field
        });
        for (row, column) in cells {
            self.write_field_value(row, column, text);
        }
        if edits_default {
            self.sync_default_input(cx);
        }
        cx.notify();
    }

    /// The width a designer grid column draws at: the user's dragged width when this designer has
    /// one, else the engine's default.
    pub(super) fn design_column_width(
        &self,
        grid: DesignGrid,
        column: &'static str,
        default: f32,
    ) -> f32 {
        self.design_column_widths
            .get(&(grid, column))
            .copied()
            .unwrap_or(default)
    }

    /// Resolve every column of one designer grid against the user's dragged widths.
    pub(super) fn design_widths(
        &self,
        grid: DesignGrid,
        columns: &[(&'static str, f32)],
    ) -> Vec<f32> {
        columns
            .iter()
            .map(|(column, default)| self.design_column_width(grid, column, *default))
            .collect()
    }

    /// Whether the given grid column's header edge is the one being dragged right now.
    pub(super) fn design_column_resizing(&self, grid: DesignGrid, column: &'static str) -> bool {
        self.design_column_resize
            .is_some_and(|resize| resize.grid == grid && resize.column == column)
    }

    /// Start dragging the right edge of a designer column; the width follows the pointer until
    /// mouse-up, exactly like the table grid's column resize.
    pub(super) fn begin_design_column_resize(
        &mut self,
        grid: DesignGrid,
        column: &'static str,
        start_width: f32,
        mouse_x: Pixels,
        cx: &mut Context<'_, Self>,
    ) {
        self.design_column_resize = Some(DesignColumnResize {
            grid,
            column,
            start_x: f32::from(mouse_x),
            start_width,
        });
        cx.notify();
    }

    /// Drag the grasped designer column edge, updating the width override live and clamping it to
    /// the same bounds the table grid's columns use.
    pub(super) fn design_column_drag(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(resize) = self.design_column_resize else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.design_column_resize = None;
            cx.notify();
            return;
        }
        let delta = f32::from(event.position.x) - resize.start_x;
        let width = (resize.start_width + delta).clamp(MIN_COLUMN_WIDTH, MAX_COLUMN_WIDTH);
        if self
            .design_column_widths
            .get(&(resize.grid, resize.column))
            .copied()
            != Some(width)
        {
            self.design_column_widths
                .insert((resize.grid, resize.column), width);
            cx.notify();
        }
    }

    /// The engine's field-list columns the grid currently draws: the 默认 cell is left out while
    /// Options → 表格 turns 展示默认值 off.
    pub(super) fn shown_field_columns(&self) -> Vec<DesignerFieldColumn> {
        visible_field_columns(&self.designer.field_columns, self.show_defaults)
    }

    /// Apply the 展示默认值 switch to this open designer. Hiding the 默认 cell shifts every column
    /// after it and may leave the selection or an open editor on a cell that is no longer drawn, so
    /// the active row keeps one selected cell on the same still-visible cell instead.
    pub(super) fn sync_show_defaults(&mut self, show: bool) {
        if self.show_defaults == show {
            return;
        }
        self.show_defaults = show;
        self.default_menu_open = false;
        if self
            .edit
            .as_ref()
            .is_some_and(|edit| edit.column == FieldColumn::Default)
        {
            self.edit = None;
            self.edit_blur = None;
        }
        let Some((row, cell)) = self
            .selected_cell
            .or_else(|| self.selected_field.map(|row| (row, FieldCell::Name)))
        else {
            return;
        };
        let cell = match cell {
            FieldCell::Text(FieldColumn::Default) if !show => FieldCell::Name,
            other => other,
        };
        let column = self.field_cell_column(cell);
        self.selected_field = Some(row);
        self.selected_cell = Some((row, cell));
        self.field_selection = Some(CellSelection::new(row, column));
    }

    /// The fields grid's column count: 列名, 类型 and the engine's own shown field columns.
    pub(super) fn field_column_count(&self) -> usize {
        2 + self.shown_field_columns().len()
    }

    /// The display column of an editable field cell.
    fn field_cell_column(&self, cell: FieldCell) -> usize {
        match cell {
            FieldCell::Name => 0,
            FieldCell::Type => 1,
            FieldCell::Text(column) => {
                2 + self
                    .shown_field_columns()
                    .iter()
                    .position(|kind| field_column_text(*kind) == Some(column))
                    .unwrap_or(0)
            }
            FieldCell::Flag(kind) => {
                2 + self
                    .shown_field_columns()
                    .iter()
                    .position(|candidate| *candidate == kind)
                    .unwrap_or(0)
            }
        }
    }

    /// The cell at a display column: a text cell, the type, or a check-box cell.
    fn field_cell_at(&self, column: usize) -> Option<FieldCell> {
        match column {
            0 => Some(FieldCell::Name),
            1 => Some(FieldCell::Type),
            _ => self.shown_field_columns().get(column - 2).map(|kind| {
                field_column_text(*kind)
                    .map(FieldCell::Text)
                    .unwrap_or(FieldCell::Flag(*kind))
            }),
        }
    }

    /// The field rows the current cells cover — the rows 删除字段 / 上移 / 下移 act on. Falls back to
    /// the active row when nothing is selected (a freshly loaded table starts that way).
    pub(super) fn selected_field_rows(&self) -> Vec<usize> {
        let rows = match &self.field_selection {
            Some(selection) => selection.row_indices(),
            None => self.selected_field.into_iter().collect(),
        };
        rows.into_iter()
            .filter(|row| *row < self.schema.columns.len())
            .collect()
    }

    /// Point `selected_field` / `selected_cell` at the selection's active cell and load the detail
    /// panel for its row, exactly like the table grid's active cell.
    fn sync_field_active(&mut self, cx: &mut Context<'_, Self>) {
        let cursor = self
            .field_selection
            .as_ref()
            .map(|selection| selection.active_cursor());
        match cursor {
            Some((row, column)) => {
                self.selected_field = Some(row);
                self.selected_cell = self.field_cell_at(column).map(|cell| (row, cell));
            }
            None => {
                self.selected_field = None;
                self.selected_cell = None;
            }
        }
        self.sync_selected_input(cx);
    }

    /// Make one field row active from row-level navigation (the wheel, a gutter action) without
    /// opening an editor; the cell selection lands on its 列名 cell.
    pub(super) fn select_field(&mut self, row: usize, cx: &mut Context<'_, Self>) {
        self.selected_field = Some(row);
        self.selected_cell = Some((row, FieldCell::Name));
        self.field_selection = Some(CellSelection::new(
            row,
            self.field_cell_column(FieldCell::Name),
        ));
        self.default_menu_open = false;
        self.sync_selected_input(cx);
        cx.notify();
    }

    /// Make one cell active (an editor opened or a keyboard move landed there). A cell inside the
    /// current selection keeps the rest of the range; a cell outside it becomes the new selection.
    pub(super) fn select_field_cell(
        &mut self,
        row: usize,
        cell: FieldCell,
        cx: &mut Context<'_, Self>,
    ) {
        self.selected_field = Some(row);
        self.selected_cell = Some((row, cell));
        let column = self.field_cell_column(cell);
        if !self
            .field_selection
            .as_ref()
            .is_some_and(|selection| selection.contains(row, column))
        {
            self.field_selection = Some(CellSelection::new(row, column));
        }
        self.default_menu_open = false;
        self.sync_selected_input(cx);
        cx.notify();
    }

    /// Copy the selected cells as TSV, like the table grid: the selection's bounding rectangle,
    /// with cells outside every range left empty. The text of one cell is what its editor shows
    /// (a toggle contributes `1` when checked). Copying cells does not touch the field list;
    /// duplicating fields is the toolbar's 复制字段.
    pub(super) fn copy_field_selection(&mut self, cx: &mut Context<'_, Self>) {
        if self.tab != DesignerTab::Fields {
            return;
        }
        let Some(selection) = self.field_selection.clone() else {
            return;
        };
        if selection.ranges.is_empty() || self.schema.columns.is_empty() {
            return;
        }
        let (start_row, end_row) = selection.rows();
        let (start_col, end_col) = selection.cols();
        let mut lines = Vec::new();
        for row in start_row..=end_row {
            let Some(column) = self.schema.columns.get(row) else {
                continue;
            };
            let mut values = Vec::new();
            for col in start_col..=end_col {
                values.push(if selection.contains(row, col) {
                    self.field_cell_copy_text(column, col)
                } else {
                    String::new()
                });
            }
            lines.push(values.join("\t"));
        }
        cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n")));
        cx.notify();
    }

    /// Ctrl/Cmd+V in the 字段 grid: paste the clipboard text into the selection, exactly like the
    /// table grid (one value fills every selected cell, a block maps from the top-left cell).
    pub(super) fn paste_selection(&mut self, cx: &mut Context<'_, Self>) {
        // The schema load replaces `columns` wholesale, so a paste while it runs would vanish.
        if self.tab != DesignerTab::Fields || self.loading {
            return;
        }
        let Some(text) = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|text| !text.is_empty())
        else {
            return;
        };
        self.paste_field_text(&text, cx);
    }

    /// 复制字段: append a copy of every selected field row to the end of the list, keeping the
    /// definition but dropping the primary-key, auto-increment and identity flags (so it never
    /// collides with the table's own key) and taking a unique name when the table already has that
    /// column.
    pub(super) fn duplicate_fields(&mut self, cx: &mut Context<'_, Self>) {
        if self.tab != DesignerTab::Fields || self.loading {
            return;
        }
        let copied: Vec<ColumnDef> = self
            .selected_field_rows()
            .into_iter()
            .filter_map(|row| self.schema.columns.get(row).cloned())
            .collect();
        if copied.is_empty() {
            return;
        }
        self.remember_undo();
        self.append_copied_fields(copied, cx);
    }

    /// Append the whole field definitions given to the end of the field list.
    fn append_copied_fields(&mut self, copied: Vec<ColumnDef>, cx: &mut Context<'_, Self>) {
        let at = self.schema.columns.len();
        let mut existing: Vec<String> = self
            .schema
            .columns
            .iter()
            .map(|column| column.name.clone())
            .collect();
        let pasted = pasted_columns(copied, &mut existing);
        let last = at + pasted.len() - 1;
        self.schema.columns.extend(pasted);
        self.selected_field = Some(last);
        self.selected_cell = Some((last, FieldCell::Name));
        let last_column = self.field_column_count().saturating_sub(1);
        self.field_selection = Some(CellSelection::single((at, 0), (last, last_column)));
        self.reveal_design_row(last);
        self.sync_selected_input(cx);
        self.mark_dirty(cx);
    }

    /// Paste clipboard text into the fields grid: one value fills every selected cell of the
    /// active column, a block maps from the selection's top-left cell. Cells of another kind
    /// (check boxes) are left alone, and the text a cell cannot hold is skipped.
    fn paste_field_text(&mut self, text: &str, cx: &mut Context<'_, Self>) {
        let block = parse_field_clipboard(text);
        let Some(first) = block.first() else {
            return;
        };
        self.remember_undo();
        if block.len() == 1 && first.len() == 1 {
            let value = first[0].clone();
            let cells = self
                .field_selection
                .as_ref()
                .map(CellSelection::cells)
                .filter(|cells| !cells.is_empty())
                .unwrap_or_else(|| {
                    self.selected_cell
                        .map(|(row, cell)| vec![(row, self.field_cell_column(cell))])
                        .unwrap_or_default()
                });
            let Some(anchor) = cells.first().copied() else {
                return;
            };
            // A single value fills the selection, but only where the source cell's kind can take
            // a text value: a name must not overwrite a check box.
            for (row, column) in cells.into_iter().filter(|(_, column)| *column == anchor.1) {
                self.set_field_cell_text(row, column, &value);
            }
        } else {
            let (start_row, start_col) = self
                .field_selection
                .as_ref()
                .map(|selection| (selection.active().rows().0, selection.active().cols().0))
                .or_else(|| {
                    self.selected_cell
                        .map(|(row, cell)| (row, self.field_cell_column(cell)))
                })
                .unwrap_or((0, 0));
            for (row_offset, values) in block.iter().enumerate() {
                for (col_offset, value) in values.iter().enumerate() {
                    self.set_field_cell_text(start_row + row_offset, start_col + col_offset, value);
                }
            }
        }
        self.sync_selected_input(cx);
        self.mark_dirty(cx);
    }

    /// Write one pasted value into a fields-grid cell, when that cell holds editable text. A
    /// check-box cell keeps its value: a pasted word is not a flag.
    fn set_field_cell_text(&mut self, row: usize, display_column: usize, text: &str) {
        let Some(cell) = self.field_cell_at(display_column) else {
            return;
        };
        if row >= self.schema.columns.len() {
            return;
        }
        match cell {
            FieldCell::Name => self.write_field_value(row, FieldColumn::Name, text),
            FieldCell::Type => self.apply_type_text(row, text),
            FieldCell::Text(column) => self.write_field_value(row, column, text),
            FieldCell::Flag(_) => {}
        }
    }

    /// The text a fields-grid cell contributes to a copy: the edited value for text cells, `1`
    /// for a checked toggle (a generated column copies its expression instead).
    fn field_cell_copy_text(&self, column: &ColumnDef, display_column: usize) -> String {
        let Some(kind) = self
            .shown_field_columns()
            .get(display_column.wrapping_sub(2))
            .copied()
        else {
            return match display_column {
                0 => column.name.clone(),
                1 => column.data_type.clone(),
                _ => String::new(),
            };
        };
        if let Some(text_column) = field_column_text(kind) {
            return field_column_value(column, text_column);
        }
        match kind {
            DesignerFieldColumn::NotNull => (if column.nullable { 0 } else { 1 }).to_string(),
            DesignerFieldColumn::AutoIncrement => {
                (if column.auto_increment { 1 } else { 0 }).to_string()
            }
            DesignerFieldColumn::Generated | DesignerFieldColumn::Computed => {
                column.generated.clone()
            }
            DesignerFieldColumn::Sparse => (if column.sparse { 1 } else { 0 }).to_string(),
            DesignerFieldColumn::Key => (if column.primary_key { 1 } else { 0 }).to_string(),
            _ => field_column_display(kind, column),
        }
    }

    /// Ctrl+A over the fields grid: select every field cell, like the table grid.
    pub(super) fn select_all_fields(&mut self, cx: &mut Context<'_, Self>) {
        if self.tab != DesignerTab::Fields || self.schema.columns.is_empty() {
            return;
        }
        self.edit = None;
        self.edit_blur = None;
        self.finish_type_edit(cx);
        self.default_menu_open = false;
        let rows = self.schema.columns.len();
        let last_column = self.field_column_count().saturating_sub(1);
        let active = self.selected_field.filter(|row| *row < rows).unwrap_or(0);
        self.field_selection = Some(CellSelection::single((0, 0), (rows - 1, last_column)));
        self.selected_field = Some(active);
        self.selected_cell = Some((active, FieldCell::Name));
        self.field_selecting = false;
        self.field_cell_press = None;
        self.field_cell_dragged = false;
        self.sync_selected_input(cx);
        cx.notify();
    }

    /// Press on one cell of the fields grid: click selects, Shift extends the active range, Ctrl
    /// toggles a cell in/out — the table grid's mouse-down logic. A press that is a re-click or a
    /// double-click opens the editor on mouse-up.
    pub(super) fn field_cell_mouse_down(
        &mut self,
        row: usize,
        column: usize,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.tab != DesignerTab::Fields || row >= self.schema.columns.len() {
            return;
        }
        // The in-place editor owns mouse input inside its own cell (caret and text drag).
        if self.edit.as_ref().is_some_and(|edit| {
            edit.row == row && self.field_cell_column(field_cell_of(edit.column)) == column
        }) {
            self.field_selecting = false;
            self.field_cell_press = None;
            return;
        }
        self.edit = None;
        self.edit_blur = None;
        if self
            .type_combo
            .is_some_and(|open| open != row || column != 1)
        {
            self.finish_type_edit(cx);
        }
        self.default_menu_open = false;
        self.field_cell_dragged = false;
        let ctrl = modifiers.control || modifiers.platform;
        self.field_selecting = true;
        if modifiers.shift {
            self.field_cell_press = None;
            if let Some(selection) = self.field_selection.as_mut() {
                let active = selection.active.min(selection.ranges.len() - 1);
                selection.ranges[active].cursor = (row, column);
            } else {
                self.field_selection = Some(CellSelection::new(row, column));
            }
        } else if ctrl {
            self.field_cell_press = None;
            self.add_or_remove_field_range(row, column, row, column);
        } else {
            self.field_cell_reselect = self.field_selection.as_ref().is_some_and(|selection| {
                selection.ranges.len() == 1
                    && selection.active().anchor == (row, column)
                    && selection.active().cursor == (row, column)
            });
            self.field_selection = Some(CellSelection::new(row, column));
            self.field_cell_press = Some((row, column));
        }
        self.sync_field_active(cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Press on a row of the fields grid's left gutter: the whole row (all columns) is selected,
    /// and dragging down the gutter extends whole rows — the same gesture as the table grid.
    pub(super) fn field_gutter_mouse_down(
        &mut self,
        row: usize,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.tab != DesignerTab::Fields || row >= self.schema.columns.len() {
            return;
        }
        self.edit = None;
        self.edit_blur = None;
        self.finish_type_edit(cx);
        self.default_menu_open = false;
        self.field_cell_dragged = false;
        self.field_cell_press = None;
        let last = self.field_column_count().saturating_sub(1);
        let ctrl = modifiers.control || modifiers.platform;
        self.field_selecting = true;
        if modifiers.shift {
            if let Some(selection) = self.field_selection.as_mut() {
                let active = selection.active.min(selection.ranges.len() - 1);
                selection.ranges[active].cursor = (row, last);
            } else {
                self.field_selection = Some(CellSelection::single((row, 0), (row, last)));
            }
        } else if ctrl {
            self.add_or_remove_field_range(row, 0, row, last);
        } else {
            self.field_selection = Some(CellSelection::single((row, 0), (row, last)));
        }
        self.sync_field_active(cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Extend the active range to the cell under the pointer while the button is down.
    pub(super) fn field_cell_mouse_move(
        &mut self,
        row: usize,
        column: usize,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        if !self.field_selecting
            || event.pressed_button != Some(MouseButton::Left)
            || row >= self.schema.columns.len()
        {
            return;
        }
        let mut changed = false;
        if let Some(selection) = self.field_selection.as_mut()
            && let Some(range) = selection.ranges.get_mut(selection.active)
            && range.cursor != (row, column)
        {
            range.cursor = (row, column);
            changed = true;
        }
        if self
            .field_cell_press
            .is_some_and(|press| press != (row, column))
            && !self.field_cell_dragged
        {
            self.field_cell_dragged = true;
            changed = true;
        }
        if changed {
            self.sync_field_active(cx);
            cx.notify();
        }
    }

    /// Finish a fields-grid press: a re-click / double-click on the pressed cell opens its editor,
    /// a drag leaves the range selected.
    pub(super) fn field_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if !self.field_selecting && self.field_cell_press.is_none() {
            return;
        }
        self.field_selecting = false;
        let press = self.field_cell_press.take();
        let dragged = self.field_cell_dragged;
        let reselect = std::mem::replace(&mut self.field_cell_reselect, false);
        if let Some((row, column)) = press
            && !dragged
            && (event.click_count >= 2 || reselect)
        {
            self.begin_field_cell_edit(row, column, window, cx);
        }
        cx.notify();
    }

    /// Whether a drag is in progress, so a checkbox's click must not toggle under the range.
    pub(super) fn field_drag_in_progress(&self) -> bool {
        self.field_cell_dragged
    }

    /// Open the editor of one display column, if that column is editable.
    fn begin_field_cell_edit(
        &mut self,
        row: usize,
        column: usize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        match column {
            0 => self.begin_edit(row, FieldColumn::Name, window, cx),
            1 => self.open_type_combo(row, window, cx),
            _ => {
                if let Some(FieldCell::Text(column)) = self.field_cell_at(column) {
                    self.begin_edit(row, column, window, cx);
                }
            }
        }
    }

    /// Add a range to the selection, or remove the range that already contains its anchor
    /// (Ctrl-click toggle), exactly like the table grid.
    fn add_or_remove_field_range(
        &mut self,
        anchor_row: usize,
        anchor_col: usize,
        cursor_row: usize,
        cursor_col: usize,
    ) {
        if self.field_selection.is_none() {
            self.field_selection = Some(CellSelection::single(
                (anchor_row, anchor_col),
                (cursor_row, cursor_col),
            ));
            return;
        }
        let empty = {
            let Some(selection) = self.field_selection.as_mut() else {
                return;
            };
            if let Some(position) = selection
                .ranges
                .iter()
                .position(|range| range.contains(anchor_row, anchor_col))
            {
                selection.ranges.remove(position);
            } else {
                selection.ranges.push(CellRange {
                    anchor: (anchor_row, anchor_col),
                    cursor: (cursor_row, cursor_col),
                });
                selection.active = selection.ranges.len() - 1;
            }
            if !selection.ranges.is_empty() {
                selection.active = selection.active.min(selection.ranges.len() - 1);
            }
            selection.ranges.is_empty()
        };
        if empty {
            self.field_selection = None;
        }
    }

    /// Whether a designer popup is open besides the type list (whose own field has focus, so Esc
    /// reaches it there). Esc dismisses one before it starts undoing the design.
    fn designer_popup_open(&self) -> bool {
        self.default_menu_open
            || self.index_combo.is_some()
            || self.fk_combo.is_some()
            || self.fk_fields_open
            || self.fk_ref_open
            || self.index_fields_draft.is_some()
            || self.unique_key_fields_row.is_some()
            || self.enum_dialog_open
    }

    /// Drop every in-place editor and transient popup state of the designer. Scrolling and switching
    /// tabs both end an edit this way (the text is already in the working copy). A type still being
    /// typed in the 类型 drop-down is committed first, exactly as leaving its cell would.
    pub(super) fn clear_editors(&mut self, cx: &mut Context<'_, Self>) {
        self.finish_type_edit(cx);
        self.edit = None;
        self.edit_blur = None;
        self.type_combo = None;
        self.type_query.clear();
        self.default_menu_open = false;
        self.enum_dialog_open = false;
        self.index_edit = None;
        self.index_edit_blur = None;
        self.index_combo = None;
        self.index_fields_draft = None;
        self.discard_index_field_inputs();
        self.unique_key_edit = None;
        self.unique_key_edit_blur = None;
        self.unique_key_fields_row = None;
        self.check_edit = None;
        self.check_edit_blur = None;
        self.trigger_edit = None;
        self.trigger_edit_blur = None;
        self.trigger_editor_row = None;
        self.fk_edit = None;
        self.fk_edit_blur = None;
        self.fk_combo = None;
        self.fk_fields_open = false;
        self.fk_ref_open = false;
    }

    /// Take focus on the next render: called when the designer opens or becomes the active tab, so
    /// its key context (Ctrl+S) is in the focused element's path straight away.
    pub(super) fn request_focus(&mut self, cx: &mut Context<'_, Self>) {
        self.focus_pending = true;
        cx.notify();
    }

    /// Apply the global SQL editor font to the designer's SQL editors (预览, DDL, 触发器).
    pub(super) fn set_editor_font(&mut self, font: String, size: f32, cx: &mut Context<'_, Self>) {
        let changed = self.editor_font != font || self.editor_font_size != size;
        self.editor_font = font;
        self.editor_font_size = size;
        if !changed {
            return;
        }
        let font: SharedString = self.editor_font.clone().into();
        for editor in [
            self.preview_editor.as_ref(),
            self.ddl_editor.as_ref(),
            self.trigger_editor.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            editor.update(cx, |editor, cx| editor.set_font(font.clone(), size, cx));
        }
    }

    pub(super) fn select_tab(&mut self, tab: DesignerTab, cx: &mut Context<'_, Self>) {
        self.finish_type_edit(cx);
        self.tab = tab;
        self.field_selecting = false;
        self.field_cell_press = None;
        self.field_cell_dragged = false;
        self.clear_editors(cx);
        if matches!(tab, DesignerTab::Options | DesignerTab::Comment) {
            self.sync_option_inputs(cx);
        }
        if tab == DesignerTab::Fields {
            self.sync_selected_input(cx);
        }
        if tab == DesignerTab::Ddl
            && !self.is_new
            && matches!(self.ddl, Loadable::Idle | Loadable::Failed(_))
        {
            self.load_ddl(cx);
        }
        // A designer opened straight on DDL does not fetch the full table schema until a
        // structure tab is actually opened.
        if tab != DesignerTab::Ddl && !self.is_new && self.original.is_none() && !self.loading {
            self.load_schema(cx);
        }
        cx.notify();
    }

    pub(super) fn begin_edit(
        &mut self,
        row: usize,
        column: FieldColumn,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if row >= self.schema.columns.len() {
            return;
        }
        if matches!(column, FieldColumn::Length | FieldColumn::Decimals)
            && self
                .schema
                .columns
                .get(row)
                .is_some_and(|c| is_member_list_type(&c.data_type))
        {
            return;
        }
        let value = self.field_value(row, column);
        let (cells, originals) = self.field_edit_cells(row, column);
        let weak = self.self_weak.clone();
        let submit = weak.clone();
        let cancel = weak.clone();
        let theme = self.theme;
        let input = cx.new(move |cx| {
            TextInput::new(
                theme,
                value,
                TextInputOptions {
                    bare: true,
                    text_size: Some(12.0),
                    ..Default::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = weak.update(cx, |view, cx| view.set_field_edit_value(text, cx));
            }))
            // Enter only leaves editing and keeps the cell, as it does in the table grid.
            .on_submit(Rc::new(move |window, cx| {
                let _ = submit.update(cx, |view, cx| view.leave_field_edit(window, cx));
            }))
            // Esc puts the text back the way it was before this edit.
            .on_cancel(Rc::new(move |window, cx| {
                let _ = cancel.update(cx, |view, cx| view.cancel_field_edit(window, cx));
            }))
        });
        let focus = input.read(cx).focus_handle();
        input.update(cx, |input, cx| input.set_padding_left(0.0, cx));
        self.type_combo = None;
        self.edit = None;
        self.edit_blur = None;
        self.select_field_cell(row, field_cell_of(column), cx);
        self.edit_blur = Some(cx.on_blur(&focus, window, |this, _window, cx| this.finish_edit(cx)));
        self.edit = Some(FieldEdit {
            row,
            column,
            input,
            cells,
            originals,
            undo_saved: false,
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    /// The cells one text edit writes: the cell it opened on plus the selected cells of the same
    /// column, with each cell's text before the edit (Esc restores them). The table grid stages a
    /// typed value into every selected cell; the designer does the same for its text columns, so a
    /// vertical range of 长度 cells changes in one go.
    fn field_edit_cells(
        &self,
        row: usize,
        column: FieldColumn,
    ) -> (Vec<(usize, FieldColumn)>, Vec<String>) {
        let display_column = self.field_cell_column(field_cell_of(column));
        let mut rows = self
            .field_selection
            .as_ref()
            .filter(|selection| selection.contains(row, display_column))
            .map(|selection| {
                selection
                    .cells()
                    .into_iter()
                    .filter(|(_, column)| *column == display_column)
                    .map(|(row, _)| row)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if !rows.contains(&row) {
            rows.push(row);
        }
        rows.sort_unstable();
        rows.dedup();
        let originals = rows
            .iter()
            .map(|row| self.field_value(*row, column))
            .collect();
        (
            rows.into_iter().map(|row| (row, column)).collect(),
            originals,
        )
    }

    fn finish_edit(&mut self, cx: &mut Context<'_, Self>) {
        if self.edit.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn open_type_combo(
        &mut self,
        row: usize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.open_type_combo_prefilled(row, None, window, cx);
    }

    /// Opens the type cell's editor together with its list.
    ///
    /// With `typed` the user started typing on the cell (spreadsheet style): the field opens with
    /// that text, the list is already filtered by it and nothing is selected, so the next keystroke
    /// appends. With `None` the field opens on the column's current type, selected, so typing
    /// replaces it — and clicking the cell again closes the editor.
    fn open_type_combo_prefilled(
        &mut self,
        row: usize,
        typed: Option<&str>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.edit = None;
        self.edit_blur = None;
        // The list may be open on another row (its chevron was clicked): keep what was typed there
        // before the selection moves to this cell.
        if self
            .type_combo
            .is_some_and(|open| open != row || typed.is_some())
        {
            self.finish_type_edit(cx);
        }
        self.select_field_cell(row, FieldCell::Type, cx);
        if typed.is_none() && self.type_combo == Some(row) {
            self.finish_type_edit(cx);
            return;
        }
        self.type_combo = Some(row);
        let current = self
            .schema
            .columns
            .get(row)
            .map(|column| column.data_type.clone())
            .unwrap_or_default();
        self.type_original = current.clone();
        let (text, query) = match typed {
            Some(text) => (text.to_string(), text.to_string()),
            None => (current.clone(), String::new()),
        };
        self.type_query = query;
        let types = self.filtered_types();
        // Start the highlight on the type the column already has, so Up/Down walk the list from
        // where the user is rather than from the top. A typed prefix starts at its first match.
        self.type_highlight = if typed.is_some() {
            Some(0)
        } else {
            types
                .iter()
                .position(|data_type| *data_type == current)
                .or(Some(0))
        };
        self.scroll_type_list_to_highlight(types.len());
        let theme = self.theme;
        let weak = self.self_weak.clone();
        let input = self
            .type_search
            .get_or_insert_with(|| {
                let change = weak.clone();
                let submit = weak.clone();
                let cancel = weak.clone();
                let arrows = weak;
                cx.new(move |cx| {
                    TextInput::new(
                        theme,
                        "",
                        TextInputOptions {
                            size: Some(Size::XSmall),
                            text_size: Some(12.0),
                            placeholder: t!("design.type_search").to_string().into(),
                            bare: true,
                            ..Default::default()
                        },
                        cx,
                    )
                    .on_change(Rc::new(move |text, _window, cx| {
                        let _ = change.update(cx, |view, cx| view.type_query_changed(text, cx));
                    }))
                    .on_submit(Rc::new(move |_window, cx| {
                        let _ = submit.update(cx, |view, cx| view.select_highlighted_type(cx));
                    }))
                    .on_cancel(Rc::new(move |_window, cx| {
                        let _ = cancel.update(cx, |view, cx| {
                            view.type_combo = None;
                            view.type_query.clear();
                            view.focus_pending = true;
                            cx.notify();
                        });
                    }))
                    // Up/Down move the list's highlight. Tab is claimed by the designer's own key
                    // binding (see `tab_designer_cell`), so it needs no callback here.
                    .on_arrow(Rc::new(move |down, _window, cx| {
                        let _ = arrows.update(cx, |view, cx| view.move_type_highlight(down, cx));
                    }))
                })
            })
            .clone();
        input.update(cx, |input, cx| input.set_text(text, cx));
        if typed.is_none() {
            // The field shows the current type; a keystroke replaces it.
            input.update(cx, |input, cx| input.select_all(cx));
        }
        let focus = input.read(cx).focus_handle();
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Whether a window-space press lands in the type cell whose list is open. The list is a
    /// separate overlay, so its click-away handler would otherwise also fire for a press in the
    /// editable field itself (positioning the caret) and dismiss it.
    pub(super) fn type_cell_contains(&self, position: Point<Pixels>) -> bool {
        let Some(row) = self.type_combo else {
            return false;
        };
        let Some(anchor) = self.combo_anchor.borrow().get(&row).copied() else {
            return false;
        };
        let left = anchor.x - px(DESIGN_CELL_INSET);
        let top = anchor.y - px(DESIGN_ROW_HEIGHT);
        let type_width =
            self.design_column_width(DesignGrid::Fields, FIELD_TYPE_COLUMN, FIELD_TYPE_WIDTH);
        position.x >= left
            && position.x <= left + px(type_width)
            && position.y >= top
            && position.y <= anchor.y
    }

    /// Tab / Shift+Tab inside the designer, from its `NextDesignerCell` / `PrevDesignerCell` bindings.
    ///
    /// A `tab` keystroke is claimed by a key binding — the `Root` context binds it to `focus_next`,
    /// and gpui dispatches a keystroke a binding matches as an action instead of running an element's
    /// own `on_key_down` — so the fields grid takes it here: the caret walks the row's cells
    /// (列名 → 类型 → the engine's text cells) and rolls onto the neighbouring row, instead of dropping
    /// straight to the detail panel below the grid. Anywhere else in the designer — the detail panel's
    /// own fields, the other tabs — the keystroke is left to the window's focus chain.
    pub(super) fn tab_designer_cell(
        &mut self,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        // With no editor open, Tab walks on from the selected cell when the grid has the keys.
        let selected = (self.tab == DesignerTab::Fields && self.focus.is_focused(window))
            .then_some(self.selected_cell)
            .flatten();
        let Some((row, cell)) = self.editing_field_cell().or(selected) else {
            if shift {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            return;
        };
        self.tab_field_cell(row, cell, shift, window, cx);
    }

    /// The designer grids' keys while the grid itself holds focus — the same rules as the data
    /// grid: arrows / Home / End / Page Up / Page Down move, Ctrl+Home / Ctrl+End jump to the first /
    /// last row, Enter or F2 edit, typing replaces the cell's text, Space toggles a check box,
    /// Alt+Down or F4 open the type list, and Down on the last field adds a new one. Editing
    /// keystrokes stay with the cell editor (see `move_designer_row` and the input binding).
    pub(super) fn designer_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.edit.is_some() || self.type_combo.is_some() || !self.focus.is_focused(window) {
            return;
        }
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        let ctrl = modifiers.control || modifiers.platform;
        let key = keystroke.key.as_str();
        // Esc over the grid undoes the last design step, like the toolbar's 撤销. An open cell
        // editor / type list (which has focus) handles its own Esc first, above; an open popup is
        // dismissed first, so clearing a dropdown never costs a step of the design.
        if key == "escape" && !ctrl && !modifiers.alt {
            if self.designer_popup_open() {
                self.clear_editors(cx);
            } else if self.tab != DesignerTab::Ddl {
                self.undo(cx);
            }
            cx.stop_propagation();
            return;
        }
        if self.tab != DesignerTab::Fields {
            if !ctrl && !modifiers.alt && self.designer_list_key(key, window, cx) {
                cx.stop_propagation();
            }
            return;
        }
        let rows = self.schema.columns.len() as isize;
        let Some((row, cell)) = self
            .selected_cell
            .or_else(|| self.selected_field.map(|row| (row, FieldCell::Name)))
        else {
            // A table with no fields yet: Down or Enter starts the first one.
            if rows == 0 && !ctrl && matches!(key, "down" | "enter") {
                self.begin_empty_field(window, cx);
                cx.stop_propagation();
            }
            return;
        };
        match (key, ctrl, modifiers.alt) {
            ("home", true, _) => self.move_designer_cell(row, cell, -rows, 0, cx),
            ("end", true, _) => self.move_designer_cell(row, cell, rows, 0, cx),
            (_, true, _) => return,
            ("down" | "up", _, true) | ("f4", _, _) if cell == FieldCell::Type => {
                self.open_type_combo(row, window, cx)
            }
            (_, _, true) => return,
            ("up", ..) => self.move_designer_cell(row, cell, -1, 0, cx),
            ("down", ..) => self.move_designer_cell(row, cell, 1, 0, cx),
            ("left", ..) => self.move_designer_cell(row, cell, 0, -1, cx),
            ("right", ..) => self.move_designer_cell(row, cell, 0, 1, cx),
            ("pageup", ..) => self.move_designer_cell(row, cell, -DESIGN_PAGE_ROWS, 0, cx),
            ("pagedown", ..) => self.move_designer_cell(row, cell, DESIGN_PAGE_ROWS, 0, cx),
            ("home", ..) => self.move_designer_cell(row, cell, 0, -(FIELD_CELLS_MAX), cx),
            ("end", ..) => self.move_designer_cell(row, cell, 0, FIELD_CELLS_MAX, cx),
            ("enter" | "f2", ..) => self.activate_field_cell(row, cell, window, cx),
            ("space", ..) if matches!(cell, FieldCell::Flag(_)) => {
                self.activate_field_cell(row, cell, window, cx)
            }
            _ => match keystroke.key_char.as_deref() {
                Some(text) if !text.is_empty() && !text.chars().any(char::is_control) => {
                    self.type_into_field_cell(row, cell, text, window, cx)
                }
                _ => return,
            },
        }
        cx.stop_propagation();
    }

    /// Enter / F2 / Space on a fields-grid cell: edit a text cell, open the type list, toggle a check
    /// box, or — for a value set in the detail panel (虚拟, 排序规则) — move the keys there.
    fn activate_field_cell(
        &mut self,
        row: usize,
        cell: FieldCell,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let FieldCell::Flag(kind) = cell else {
            self.open_field_cell(row, cell, window, cx);
            return;
        };
        match kind {
            DesignerFieldColumn::NotNull => self.toggle_not_null(row, cx),
            DesignerFieldColumn::AutoIncrement => self.toggle_auto_increment_row(row, cx),
            DesignerFieldColumn::Key => self.toggle_field_primary_key(row, cx),
            DesignerFieldColumn::Sparse => {
                self.selected_field = Some(row);
                self.toggle_sparse(cx);
            }
            _ => self.focus_design_details(window, cx),
        }
    }

    /// Typing on a selected cell starts editing it with what was typed, like a spreadsheet: a text
    /// cell's value is replaced, and on 类型 the type list opens already searching for it.
    fn type_into_field_cell(
        &mut self,
        row: usize,
        cell: FieldCell,
        text: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        match cell {
            FieldCell::Name => self.begin_typed_edit(row, FieldColumn::Name, text, window, cx),
            FieldCell::Text(column) => self.begin_typed_edit(row, column, text, window, cx),
            FieldCell::Type => {
                self.open_type_combo_prefilled(row, Some(text), window, cx);
            }
            FieldCell::Flag(_) => {}
        }
    }

    /// Open a text cell's editor with `text` in place of its value.
    fn begin_typed_edit(
        &mut self,
        row: usize,
        column: FieldColumn,
        text: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.begin_edit(row, column, window, cx);
        self.set_field_edit_value(text, cx);
        if let Some(edit) = self.edit.as_ref() {
            let input = edit.input.clone();
            let text = text.to_string();
            input.update(cx, |input, cx| input.set_text(text, cx));
        }
    }

    /// Enter in a fields-grid cell editor: keep the text, leave editing, stay on the cell.
    pub(super) fn leave_field_edit(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.edit_blur = None;
        if self.edit.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// Esc in a fields-grid cell editor: put every cell this edit changed back as it was and leave
    /// editing.
    pub(super) fn cancel_field_edit(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.edit_blur = None;
        if let Some(edit) = self.edit.take() {
            for ((row, column), original) in edit.cells.iter().zip(edit.originals.iter()) {
                self.set_field_value(*row, *column, original, cx);
            }
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// The keys of the designer's other grids (indexes, foreign keys, unique keys, checks,
    /// triggers): Up / Down / Home / End / Page Up / Page Down select a row, Enter or F2
    /// edit its name. Returns whether the key was used.
    fn designer_list_key(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let (selected, count) = match self.tab {
            DesignerTab::Indexes => (self.selected_index, self.index_row_count()),
            DesignerTab::ForeignKeys => (self.selected_fk, self.schema.foreign_keys.len()),
            DesignerTab::UniqueKeys => (self.selected_unique_key, self.schema.unique_keys.len()),
            DesignerTab::Checks => (self.selected_check, self.schema.checks.len()),
            DesignerTab::Triggers => (self.selected_trigger, self.schema.triggers.len()),
            _ => return false,
        };
        if count == 0 {
            // An empty list: Down or Enter starts its first row, like the fields grid.
            if matches!(key, "down" | "enter") {
                self.insert_design_row(window, cx);
                return true;
            }
            return false;
        }
        let current = selected.unwrap_or(0).min(count - 1) as isize;
        let last = count as isize - 1;
        let target = match key {
            "up" => current - 1,
            "down" => current + 1,
            "pageup" => current - DESIGN_PAGE_ROWS,
            "pagedown" => current + DESIGN_PAGE_ROWS,
            "home" => 0,
            "end" => last,
            "enter" | "f2" => {
                let row = current as usize;
                match self.tab {
                    DesignerTab::Indexes => {
                        self.begin_index_edit(row, IndexColumn::Name, window, cx)
                    }
                    DesignerTab::ForeignKeys => self.begin_fk_edit(row, FkColumn::Name, window, cx),
                    DesignerTab::UniqueKeys => {
                        self.begin_unique_key_edit(row, UniqueKeyColumn::Name, window, cx)
                    }
                    DesignerTab::Checks => {
                        self.begin_check_edit(row, CheckColumn::Name, window, cx)
                    }
                    DesignerTab::Triggers => {
                        self.begin_trigger_edit(row, TriggerColumn::Name, window, cx)
                    }
                    _ => {}
                }
                return true;
            }
            _ => return false,
        };
        let row = target.clamp(0, last) as usize;
        let modifiers = Modifiers::default();
        match self.tab {
            DesignerTab::Indexes => self.select_index_row(row, &modifiers, cx),
            DesignerTab::ForeignKeys => self.select_fk_row(row, &modifiers, cx),
            DesignerTab::UniqueKeys => self.select_unique_key_row(row, &modifiers, cx),
            DesignerTab::Checks => self.select_check_row(row, &modifiers, cx),
            DesignerTab::Triggers => self.select_trigger_row(row, &modifiers, cx),
            _ => {}
        }
        self.reveal_design_row(row);
        window.focus(&self.focus, cx);
        true
    }

    /// Insert (the keymap's 插入): a new row in the open grid — a field just below the selected
    /// one, or a new index / key / check / trigger — with the caret in its name.
    pub(super) fn insert_design_row(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.is_view {
            return;
        }
        match self.tab {
            DesignerTab::Fields => self.begin_inserted_field(window, cx),
            DesignerTab::Indexes => self.begin_empty_index(window, cx),
            DesignerTab::ForeignKeys => self.begin_empty_foreign_key(window, cx),
            DesignerTab::UniqueKeys => self.begin_empty_unique_key(window, cx),
            DesignerTab::Checks => self.begin_empty_check(window, cx),
            DesignerTab::Triggers => self.begin_empty_trigger(window, cx),
            _ => {}
        }
    }

    /// Ctrl+Delete: delete the selected rows of the open grid, after the usual confirmation.
    pub(super) fn delete_design_rows(&mut self, cx: &mut Context<'_, Self>) {
        if self.is_view {
            return;
        }
        let kind = match self.tab {
            DesignerTab::Fields => DesignDeleteKind::Fields,
            DesignerTab::Indexes => DesignDeleteKind::Indexes,
            DesignerTab::ForeignKeys => DesignDeleteKind::ForeignKeys,
            DesignerTab::UniqueKeys => DesignDeleteKind::UniqueKeys,
            DesignerTab::Checks => DesignDeleteKind::Checks,
            DesignerTab::Triggers => DesignDeleteKind::Triggers,
            _ => return,
        };
        self.request_delete(kind, cx);
    }

    /// Ctrl+Up / Ctrl+Down: move the selected fields one row up / down.
    pub(super) fn move_design_rows(&mut self, delta: isize, cx: &mut Context<'_, Self>) {
        if self.tab == DesignerTab::Fields && !self.is_view {
            self.move_field(delta, cx);
            if let Some(row) = self.selected_field {
                self.reveal_design_row(row);
            }
        }
    }

    /// F6: move the keys between the fields grid and the detail panel under it (默认, 自动递增...).
    pub(super) fn focus_design_details(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.focus.is_focused(window) || self.edit.is_some() || self.type_combo.is_some() {
            self.edit = None;
            self.edit_blur = None;
            self.type_combo = None;
            window.focus(&self.focus, cx);
            window.focus_next(cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// Ctrl+F: put the caret in the fields grid's search box (creating it on first use, though the
    /// 列名 header normally renders it first).
    pub(super) fn open_field_find(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.tab != DesignerTab::Fields {
            self.select_tab(DesignerTab::Fields, cx);
        }
        self.edit = None;
        self.edit_blur = None;
        self.finish_type_edit(cx);
        let input = self.ensure_field_find_input(cx);
        let focus = input.read(cx).focus_handle();
        window.focus(&focus, cx);
        cx.notify();
    }

    /// The field search box that sits in the 列名 header. It keeps itself across renders; the
    /// callbacks drive the same find-and-reveal the Ctrl+F bar used.
    pub(super) fn ensure_field_find_input(
        &mut self,
        cx: &mut Context<'_, Self>,
    ) -> Entity<TextInput> {
        let theme = self.theme;
        let weak = self.self_weak.clone();
        self.field_find
            .get_or_insert_with(|| {
                let change = weak.clone();
                let submit = weak.clone();
                let cancel = weak.clone();
                let arrows = weak;
                cx.new(move |cx| {
                    TextInput::new(
                        theme,
                        "",
                        TextInputOptions {
                            size: Some(Size::XSmall),
                            text_size: Some(12.0),
                            placeholder: t!("design.find_field").to_string().into(),
                            icon: Some("icons/search.svg"),
                            icon_color: Some(theme.text_muted),
                            clearable: true,
                            ..Default::default()
                        },
                        cx,
                    )
                    .on_change(Rc::new(move |text, _window, cx| {
                        let _ = change.update(cx, |view, cx| {
                            view.field_find_query = text.to_string();
                            view.find_field(0, cx);
                        });
                    }))
                    // Enter: the next match (wrapping). Up / Down walk the matches too.
                    .on_submit(Rc::new(move |_window, cx| {
                        let _ = submit.update(cx, |view, cx| view.find_field(1, cx));
                    }))
                    .on_arrow(Rc::new(move |down, _window, cx| {
                        let _ = arrows.update(cx, |view, cx| {
                            view.find_field(if down { 1 } else { -1 }, cx)
                        });
                    }))
                    // Esc clears the search and leaves the caret on the field it found.
                    .on_cancel(Rc::new(move |window, cx| {
                        let _ = cancel.update(cx, |view, cx| view.close_field_find(window, cx));
                    }))
                })
            })
            .clone()
    }

    /// Re-translate the 列名 search box after a language change: `ui::TextInput` bakes its
    /// placeholder in when the box is created, and an open designer survives the locale switch.
    pub(super) fn sync_search_placeholder(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(input) = self.field_find.clone() {
            input.update(cx, |input, cx| {
                input.set_placeholder(t!("design.find_field").to_string(), cx);
            });
        }
    }

    /// Clear the field search and give the keys back to the grid.
    pub(super) fn close_field_find(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if let Some(input) = self.field_find.clone() {
            input.update(cx, |input, cx| input.set_text(String::new(), cx));
        }
        self.field_find_query.clear();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The fields whose name contains the search text (case-insensitive), in grid order.
    pub(super) fn field_find_matches(&self) -> Vec<usize> {
        let query = self.field_find_query.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        self.schema
            .columns
            .iter()
            .enumerate()
            .filter(|(_, column)| column.name.to_lowercase().contains(&query))
            .map(|(row, _)| row)
            .collect()
    }

    /// Select a field the search matches: `step` 0 keeps the current field when it still matches
    /// (typing narrows the search), 1 / -1 go to the next / previous match, wrapping.
    fn find_field(&mut self, step: isize, cx: &mut Context<'_, Self>) {
        let matches = self.field_find_matches();
        if matches.is_empty() {
            cx.notify();
            return;
        }
        let current = self.selected_field.unwrap_or(0);
        let target = match step {
            0 => matches
                .iter()
                .copied()
                .find(|row| *row >= current)
                .unwrap_or(matches[0]),
            step if step > 0 => matches
                .iter()
                .copied()
                .find(|row| *row > current)
                .unwrap_or(matches[0]),
            _ => matches
                .iter()
                .rev()
                .copied()
                .find(|row| *row < current)
                .unwrap_or(matches[matches.len() - 1]),
        };
        self.select_field_cell(target, FieldCell::Name, cx);
        self.reveal_design_row(target);
    }

    /// Field names that would make the save fail: empty ones and repeated ones (case-insensitive,
    /// like MySQL). The grid marks them and the save stops on the first.
    pub(super) fn invalid_field_names(&self) -> BTreeMap<usize, String> {
        let mut invalid = BTreeMap::new();
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        for (row, column) in self.schema.columns.iter().enumerate() {
            let name = column.name.trim();
            if name.is_empty() {
                invalid.insert(row, t!("design.name_required").to_string());
                continue;
            }
            if let Some(first) = seen.insert(name.to_lowercase(), row) {
                let message = t!("design.name_duplicate", name = name).to_string();
                invalid.entry(first).or_insert_with(|| message.clone());
                invalid.insert(row, message);
            }
        }
        invalid
    }

    /// ENUM/SET columns whose value list the server would reject: the list must hold at least one
    /// value, and a value cannot appear twice. The save stops on the first one, exactly like
    /// [`Self::invalid_field_names`], instead of waiting for the server's error.
    pub(super) fn invalid_member_lists(&self) -> BTreeMap<usize, String> {
        member_list_errors(&self.schema.columns)
    }

    /// The field rows that differ from the table the designer opened on (or last saved): a changed
    /// definition or a field the table did not have. The grid paints them with the table grid's
    /// edit background until 保存, so an edit is visibly pending rather than looking saved.
    pub(super) fn modified_field_rows(&self) -> BTreeSet<usize> {
        // A brand-new table has no saved state to compare against; its whole design is new.
        self.original
            .as_ref()
            .map_or_else(BTreeSet::new, |original| {
                changed_field_rows(original, &self.schema)
            })
    }

    /// Bring an invalid field into view and say why its save cannot run.
    fn report_invalid_field(&mut self, row: usize, message: String, cx: &mut Context<'_, Self>) {
        self.select_tab(DesignerTab::Fields, cx);
        self.select_field_cell(row, FieldCell::Name, cx);
        self.reveal_design_row(row);
        self.report_error(message, cx);
    }

    /// Move the selected fields-grid cell one step, clamping at the grid edges. Vertical movement
    /// keeps the cell kind, so a 长度 stays a 长度 when moving up/down.
    fn move_designer_cell(
        &mut self,
        row: usize,
        cell: FieldCell,
        d_row: isize,
        d_col: isize,
        cx: &mut Context<'_, Self>,
    ) {
        let rows = self.schema.columns.len();
        if rows == 0 {
            return;
        }
        // Down on the last field adds a new one (Navicat), unless that last field is itself a new,
        // still empty one. Up from such an untouched new field takes it away again.
        if d_row == 1 && row + 1 == rows && !self.is_view {
            let untouched =
                self.appended_field == Some(row) && self.schema.columns[row].name.trim().is_empty();
            if !untouched {
                self.insert_field_at(rows, cx);
                self.appended_field = Some(rows);
                self.move_designer_cell(rows, cell, 0, 0, cx);
                return;
            }
        }
        if d_row < 0
            && self.appended_field == Some(row)
            && row + 1 == rows
            && self.schema.columns[row].name.trim().is_empty()
        {
            self.schema.columns.remove(row);
            self.appended_field = None;
            self.move_designer_cell(row.saturating_sub(1), cell, 0, 0, cx);
            return;
        }
        let mut target_row = row;
        let mut target_cell = cell;
        if d_row != 0 {
            target_row = (row as isize + d_row).clamp(0, rows as isize - 1) as usize;
        }
        if d_col != 0 {
            let chain = self.field_cell_chain();
            if let Some(position) = chain.iter().position(|candidate| *candidate == cell) {
                let position =
                    (position as isize + d_col).clamp(0, chain.len() as isize - 1) as usize;
                target_cell = chain[position];
            }
        }
        self.selected_field = Some(target_row);
        self.selected_cell = Some((target_row, target_cell));
        self.field_selection = Some(CellSelection::new(
            target_row,
            self.field_cell_column(target_cell),
        ));
        self.field_selecting = false;
        self.field_cell_press = None;
        self.default_menu_open = false;
        self.reveal_design_row(target_row);
        self.sync_selected_input(cx);
        cx.notify();
    }

    /// Up/Down from a designer cell editor: commit its text (already in the working copy through
    /// `on_change`), close the editor, move the selection and hand focus back to the designer so
    /// the next arrow key keeps navigating, exactly like the table grid.
    pub(super) fn move_designer_row(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(edit) = self.edit.take() else {
            return;
        };
        let (row, cell) = (edit.row, field_cell_of(edit.column));
        self.edit_blur = None;
        self.type_combo = None;
        self.move_designer_cell(row, cell, delta, 0, cx);
        window.focus(&self.focus, cx);
    }

    /// The fields-grid cell the caret is in, if any: the open type drop-down counts as 类型, and the
    /// in-place text editor reports its own row and column.
    fn editing_field_cell(&self) -> Option<(usize, FieldCell)> {
        if let Some(row) = self.type_combo {
            return Some((row, FieldCell::Type));
        }
        self.edit
            .as_ref()
            .map(|edit| (edit.row, field_cell_of(edit.column)))
    }

    /// The type names that match the current search text, best matches first.
    pub(super) fn filtered_types(&self) -> Vec<&'static str> {
        filter_type_list(&self.column_types, &self.type_query)
    }

    /// Scroll the type list so the highlighted row is visible right after it opens, before its
    /// scroll handle has measured a viewport.
    fn scroll_type_list_to_highlight(&self, rows: usize) {
        let Some(index) = self.type_highlight else {
            return;
        };
        let content = rows as f32 * TYPE_OPTION_HEIGHT
            + rows.saturating_sub(1) as f32 * TYPE_OPTION_GAP
            + 2.0 * TYPE_LIST_PADDING;
        let viewport = content.min(TYPE_LIST_MAX_HEIGHT);
        let top = TYPE_LIST_PADDING + index as f32 * (TYPE_OPTION_HEIGHT + TYPE_OPTION_GAP);
        let offset =
            (top + TYPE_OPTION_HEIGHT - viewport).clamp(0.0, (content - viewport).max(0.0));
        self.type_scroll
            .set_offset(Point::new(px(0.0), px(-offset)));
    }

    /// The cells Tab walks through, in the order the fields grid shows them: 列名, 类型, then the
    /// engine's own text cells (长度/小数位/备注 for MySQL, 大小/比例/排序规则 for SQL Server).
    pub(super) fn field_cell_chain(&self) -> Vec<FieldCell> {
        let mut chain = vec![FieldCell::Name, FieldCell::Type];
        for kind in self.shown_field_columns() {
            // Two engines' columns can name the same cell (`size`/`length`), so the chain keeps one.
            let cell = field_column_text(kind)
                .map(FieldCell::Text)
                .unwrap_or(FieldCell::Flag(kind));
            if !chain.contains(&cell) {
                chain.push(cell);
            }
        }
        chain
    }

    /// Tab (or Shift+Tab) from one cell of the fields grid: hand the caret to the neighbouring cell
    /// of that row, wrap to the previous/next row at either end, and let the window's own focus
    /// chain take over beyond the grid's first and last cell.
    pub(super) fn tab_field_cell(
        &mut self,
        row: usize,
        cell: FieldCell,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let rows = self.schema.columns.len();
        let chain = self.field_cell_chain();
        if !chain.contains(&cell) {
            return;
        }
        match field_cell_neighbor(&chain, row, rows, cell, shift) {
            Some((row, cell)) => self.open_field_cell(row, cell, window, cx),
            // Beyond the grid's first (Shift+Tab) or last (Tab) cell the window's own focus chain
            // takes over — the detail panel below the grid is where the caret goes next.
            None if shift => window.focus_prev(cx),
            None => window.focus_next(cx),
        }
    }

    /// Put the caret in one cell of the fields grid, opening whichever editor that cell uses.
    fn open_field_cell(
        &mut self,
        row: usize,
        cell: FieldCell,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        // Moving on ends the editor we came from: its text already reached the working copy through
        // `on_change`, and the drop-down we came from must not stay open over the next cell. A type
        // typed into that drop-down is kept before it closes.
        self.edit = None;
        self.edit_blur = None;
        self.finish_type_edit(cx);
        match cell {
            FieldCell::Name => self.begin_edit(row, FieldColumn::Name, window, cx),
            FieldCell::Type => self.open_type_combo(row, window, cx),
            FieldCell::Text(column) => self.begin_edit(row, column, window, cx),
            // A check box has no editor: the caret rests on it and Space toggles it.
            FieldCell::Flag(_) => {
                self.select_field_cell(row, cell, cx);
                self.reveal_design_row(row);
                window.focus(&self.focus, cx);
            }
        }
    }

    /// Move the type drop-down's highlight by one row (Up/Down), wrapping at both ends.
    pub(super) fn move_type_highlight(&mut self, down: bool, cx: &mut Context<'_, Self>) {
        let count = self.filtered_types().len();
        self.type_highlight = next_type_highlight(count, self.type_highlight, down);
        self.keep_type_highlight_visible();
        cx.notify();
    }

    /// Scroll the type list so the highlighted row is inside the visible part of the drop-down.
    pub(super) fn keep_type_highlight_visible(&self) {
        let Some(index) = self.type_highlight else {
            return;
        };
        let viewport = f32::from(self.type_scroll.bounds().size.height);
        if viewport <= 0.0 {
            return;
        }
        let max = f32::from(self.type_scroll.max_offset().y);
        let top = TYPE_LIST_PADDING + index as f32 * (TYPE_OPTION_HEIGHT + TYPE_OPTION_GAP);
        let current = -f32::from(self.type_scroll.offset().y);
        let next = if top < current {
            top
        } else if top + TYPE_OPTION_HEIGHT > current + viewport {
            top + TYPE_OPTION_HEIGHT - viewport
        } else {
            current
        };
        let next = next.clamp(0.0, max);
        if (next - current).abs() >= 0.5 {
            self.type_scroll.set_offset(Point::new(px(0.0), px(-next)));
        }
    }

    /// Typing in the type cell: filter the list and highlight the entry the text names exactly, so
    /// Enter or leaving the field takes the type that was typed instead of the column's previous
    /// one. A partial or custom text waits for Enter or the field's blur.
    pub(super) fn type_query_changed(&mut self, text: &str, cx: &mut Context<'_, Self>) {
        self.type_query = text.to_string();
        self.type_highlight = self.exact_type_highlight();
        self.type_scroll.set_offset(Point::default());
        cx.notify();
    }

    /// The filtered list's row the typed text names exactly, or its first row otherwise.
    fn exact_type_highlight(&self) -> Option<usize> {
        let query = self.type_query.trim();
        if query.is_empty() {
            return Some(0);
        }
        self.filtered_types()
            .iter()
            .position(|data_type| data_type.eq_ignore_ascii_case(query))
            .or(Some(0))
    }

    /// Leaving the type cell without Enter — a click elsewhere, Tab to the next cell — keeps the
    /// type the typed text names (the matching entry or the text itself) instead of dropping back
    /// to the column's previous type. Opening the list and clicking away without typing changes
    /// nothing.
    pub(super) fn finish_type_edit(&mut self, cx: &mut Context<'_, Self>) {
        let Some(row) = self.type_combo else {
            return;
        };
        let typed = self
            .type_search
            .as_ref()
            .and_then(|input| input.read(cx).current_text(cx))
            .unwrap_or_else(|| self.type_query.clone());
        let query = type_commit_query(&typed, &self.type_query, &self.type_original)
            .trim()
            .to_string();
        self.type_combo = None;
        self.type_query.clear();
        if query.is_empty() {
            cx.notify();
            return;
        }
        self.remember_undo();
        self.apply_type_query(row, &query);
        self.selected_cell = Some((row, FieldCell::Type));
        self.sync_selected_input(cx);
        self.mark_dirty(cx);
    }

    /// The field rows a type change covers: the edited row plus the selected rows of the 类型
    /// column, so typing a type over a range changes the whole range like the table grid.
    fn type_target_rows(&self, row: usize) -> Vec<usize> {
        let mut rows = self
            .field_selection
            .as_ref()
            .filter(|selection| selection.contains(row, 1))
            .map(|selection| {
                selection
                    .cells()
                    .into_iter()
                    .filter(|(_, column)| *column == 1)
                    .map(|(row, _)| row)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if !rows.contains(&row) {
            rows.push(row);
        }
        rows.sort_unstable();
        rows.dedup();
        rows
    }

    /// Apply a type cell's text to every row the cell covers.
    fn apply_type_query(&mut self, row: usize, text: &str) {
        for target in self.type_target_rows(row) {
            self.apply_type_text(target, text);
        }
    }

    /// Enter in the type cell: take the highlighted type — or the text the user typed when the
    /// list has no match for it, so an unlisted or parameterised type (`varchar(50)`) still works.
    fn select_highlighted_type(&mut self, cx: &mut Context<'_, Self>) {
        let Some(row) = self.type_combo else {
            return;
        };
        let typed = self
            .type_search
            .as_ref()
            .and_then(|input| input.read(cx).current_text(cx))
            .unwrap_or_else(|| self.type_query.clone());
        // On open the field is pre-filled with the current type so it can be edited; that text is
        // not a search unless the user changed it (or a change is still waiting for its render).
        let query = type_commit_query(&typed, &self.type_query, &self.type_original);
        if let Some(data_type) = chosen_type(&self.column_types, query, self.type_highlight) {
            self.commit_type_text(row, &data_type, cx);
        }
    }

    /// Commit a type from the editable type cell. A listed name takes the engine's spelling; a
    /// typed declaration (`varchar(50)`, `decimal(10,2) unsigned`) is split into the type and the
    /// length/decimals cells; anything else stays whole in the type text with those cells cleared,
    /// so the DDL does not append a second parameter list.
    pub(super) fn commit_type_text(&mut self, row: usize, text: &str, cx: &mut Context<'_, Self>) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.remember_undo();
        self.apply_type_query(row, text);
        self.type_combo = None;
        self.selected_cell = Some((row, FieldCell::Type));
        self.sync_selected_input(cx);
        // The popup's search field goes away with the list; hand the keys back to the designer so
        // the arrow keys keep moving the selected cell.
        self.focus_pending = true;
        self.mark_dirty(cx);
    }

    /// Write one type (or a typed declaration) into one field.
    fn apply_type_text(&mut self, row: usize, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if let Some(data_type) = self
            .column_types
            .iter()
            .find(|data_type| data_type.eq_ignore_ascii_case(text))
            .copied()
        {
            self.apply_type(row, data_type);
            return;
        }
        if let Some(parts) = typed_type_parts(text) {
            let base = self
                .column_types
                .iter()
                .find(|data_type| data_type.eq_ignore_ascii_case(&parts.base))
                .copied()
                .unwrap_or(parts.base.as_str())
                .to_string();
            self.apply_type(row, &base);
            if let Some(column) = self.schema.columns.get_mut(row) {
                column.length = parts.length;
                column.decimals = parts.decimals;
                if parts.unsigned {
                    column.unsigned = true;
                }
                if parts.zerofill {
                    column.zerofill = true;
                }
            }
        } else {
            self.apply_type(row, text);
            if let Some(column) = self.schema.columns.get_mut(row) {
                column.length.clear();
                column.decimals.clear();
            }
        }
    }

    /// Write one chosen type into one field (no UI bookkeeping).
    fn apply_type(&mut self, row: usize, data_type: &str) {
        let mut dropped_identity = false;
        if let Some(column) = self.schema.columns.get_mut(row) {
            let was_member_list = is_member_list_type(&column.data_type);
            column.data_type = data_type.to_string();
            // A type that cannot carry the engine's auto-increment (SQL Server's `IDENTITY` is
            // numeric-only) drops it, so the preview never emits an invalid column. Its identity
            // seed/increment go with it, or a later type change would bring a stale sequence back.
            if column.auto_increment && !self.designer.auto_increment.allows(data_type) {
                column.auto_increment = false;
                column.identity.clear();
                column.identity_start.clear();
                column.identity_increment.clear();
                dropped_identity = true;
            }
            // The same goes for a server-maintained clause: MySQL's `ON UPDATE CURRENT_TIMESTAMP`
            // only exists on `timestamp`/`datetime`, so changing the type away from them drops it
            // instead of leaving DDL the server would reject.
            if self
                .designer
                .on_update
                .is_some_and(|rule| !rule.applies(data_type))
            {
                column.extra.clear();
            }
            let is_member_list = is_member_list_type(data_type);
            if is_member_list {
                column.decimals.clear();
                column.unsigned = false;
                column.zerofill = false;
                // The "length" of an ENUM/SET is its member list, not a number: a `varchar(255)`
                // that just became `enum` must not keep `255` as its only value.
                if !was_member_list {
                    column.length.clear();
                }
            } else {
                if was_member_list {
                    // Leaving ENUM/SET drops the quoted member list, which would read as a length.
                    column.length.clear();
                }
                // MySQL's string types need a size: picking `varchar` with an empty (or `0`)
                // 长度 cell shows the 255 the driver will write, exactly as Navicat does.
                fill_default_length(&self.designer, column);
            }
        }
        if dropped_identity
            && self
                .designer
                .column_options
                .contains(&DesignerColumnOption::IdentityCurrent)
        {
            self.schema.options.auto_increment.clear();
        }
    }

    pub(super) fn select_type(&mut self, row: usize, data_type: &str, cx: &mut Context<'_, Self>) {
        self.remember_undo();
        for target in self.type_target_rows(row) {
            self.apply_type(target, data_type);
        }
        self.type_combo = None;
        self.selected_cell = Some((row, FieldCell::Type));
        self.sync_selected_input(cx);
        // The popup's search field goes away with the list; hand the keys back to the designer so
        // the arrow keys keep moving the selected cell.
        self.focus_pending = true;
        self.mark_dirty(cx);
    }

    pub(super) fn toggle_not_null(&mut self, row: usize, cx: &mut Context<'_, Self>) {
        if self.schema.columns.get(row).is_none() {
            return;
        }
        self.remember_undo();
        if let Some(column) = self.schema.columns.get_mut(row) {
            column.nullable = !column.nullable;
        }
        self.mark_dirty(cx);
    }

    /// Whether the selected/`row` column's auto-increment (identity) flag may be changed here.
    /// The engine restricts the type, at most one column per table, and — for SQL Server — the
    /// `IDENTITY` can only be introduced on a newly added column or a brand-new table.
    pub(super) fn auto_increment_editable(&self, row: usize) -> bool {
        let Some(column) = self.schema.columns.get(row) else {
            return false;
        };
        // A generated/computed column's value is its expression, never an identity counter.
        if !column.generated.trim().is_empty() {
            return false;
        }
        let rule = &self.designer.auto_increment;
        let column_is_new = self.original.as_ref().is_none_or(|original| {
            !original
                .columns
                .iter()
                .any(|existing| existing.name == column.name)
        });
        // An engine that cannot change an existing column's identity (not SQL Server, which
        // rebuilds; engines with `change_existing: false`) also cannot move identity to a new
        // column while the table already has an identity column: it stays where it is.
        if rule.one_per_table
            && !rule.change_existing
            && !self.is_new
            && column_is_new
            && self.original.as_ref().is_some_and(|original| {
                original
                    .columns
                    .iter()
                    .any(|existing| existing.auto_increment)
            })
        {
            return false;
        }
        (rule.change_existing || self.is_new || column_is_new)
            && (column.auto_increment || rule.allows(&column.data_type))
    }

    /// Toggle the selected column's auto-increment (identity). Engines allow one such column per
    /// table at most, so turning it on moves it here — the flags are a `bool` per column and only
    /// one engine-level rule decides which of them may be set.
    pub(super) fn toggle_auto_increment(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(index) = self.selected_field {
            self.toggle_auto_increment_row(index, cx);
        }
    }

    /// Toggle one field row's auto-increment (identity), keeping the detail panel in step when
    /// that row is selected. Refuses when the engine cannot change that column's flag.
    pub(super) fn toggle_auto_increment_row(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if !self.auto_increment_editable(index) {
            return;
        }
        let turning_on = !self.schema.columns[index].auto_increment;
        let shows_identity = self
            .designer
            .column_options
            .contains(&DesignerColumnOption::IdentityCurrent);
        let previous_identity = self
            .schema
            .columns
            .iter()
            .find(|column| column.auto_increment)
            .map(|column| column.name.clone())
            .unwrap_or_default();
        self.remember_undo();
        if turning_on && self.designer.auto_increment.one_per_table {
            // One identity column per table: moving it here takes it off whichever column had it.
            for (position, other) in self.schema.columns.iter_mut().enumerate() {
                if position != index {
                    other.auto_increment = false;
                    other.identity.clear();
                    other.identity_start.clear();
                    other.identity_increment.clear();
                }
            }
        }
        let generation_controls = self
            .designer
            .column_options
            .contains(&DesignerColumnOption::IdentityGeneration);
        let bounds_controls = self.designer.column_options.iter().any(|option| {
            matches!(
                option,
                DesignerColumnOption::IdentityStart
                    | DesignerColumnOption::IdentitySeed
                    | DesignerColumnOption::IdentityIncrement
                    | DesignerColumnOption::IdentityCurrent
            )
        });
        if let Some(column) = self.schema.columns.get_mut(index) {
            column.auto_increment = !column.auto_increment;
            if column.auto_increment {
                column.nullable = false;
                if generation_controls || bounds_controls {
                    // An identity column cannot also carry a `DEFAULT`.
                    column.default.clear();
                }
                if generation_controls {
                    // PostgreSQL's `BY DEFAULT` mode with the sequence's usual 1/1 options.
                    column.identity = "BY DEFAULT".to_string();
                }
                if bounds_controls {
                    // SQL Server's `IDENTITY(seed, increment)` defaults to (1,1), as Navicat shows.
                    column.identity_start = "1".to_string();
                    column.identity_increment = "1".to_string();
                }
            } else {
                column.identity.clear();
                column.identity_start.clear();
                column.identity_increment.clear();
            }
        }
        if shows_identity {
            let current_identity = self
                .schema
                .columns
                .iter()
                .find(|column| column.auto_increment)
                .map(|column| column.name.clone())
                .unwrap_or_default();
            if current_identity != previous_identity {
                // The SQL Server current identity value belonged to the column that just lost the
                // identity flag; the new column's counter starts from its copied/seed values.
                self.schema.options.auto_increment.clear();
            }
        }
        if self.selected_field == Some(index) {
            self.sync_selected_input(cx);
        }
        self.mark_dirty(cx);
    }

    /// Enter/Space or a click on a fields-grid check-box cell toggles its flag.
    pub(super) fn toggle_design_check(
        &mut self,
        row: usize,
        kind: DesignerFieldColumn,
        cx: &mut Context<'_, Self>,
    ) {
        match kind {
            DesignerFieldColumn::NotNull => self.toggle_not_null(row, cx),
            DesignerFieldColumn::AutoIncrement => self.toggle_auto_increment_row(row, cx),
            _ => {}
        }
    }

    pub(super) fn toggle_unsigned(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(index) = self.selected_field
            && self.schema.columns.get(index).is_some()
        {
            self.remember_undo();
            if let Some(column) = self.schema.columns.get_mut(index) {
                column.unsigned = !column.unsigned;
            }
        }
        self.mark_dirty(cx);
    }

    pub(super) fn toggle_zerofill(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(index) = self.selected_field
            && self.schema.columns.get(index).is_some()
        {
            self.remember_undo();
            if let Some(column) = self.schema.columns.get_mut(index) {
                column.zerofill = !column.zerofill;
            }
        }
        self.mark_dirty(cx);
    }

    /// Toggle the selected column's server-maintained `ON UPDATE` clause (MySQL/MariaDB's
    /// `ON UPDATE CURRENT_TIMESTAMP`). The clause is the engine's own, from the designer spec, and
    /// it lives in `ColumnDef::extra`, which the driver reads back and writes verbatim.
    pub(super) fn toggle_on_update(&mut self, cx: &mut Context<'_, Self>) {
        let Some(index) = self.selected_field else {
            return;
        };
        let Some(rule) = self.designer.on_update else {
            return;
        };
        let Some(column) = self.schema.columns.get(index) else {
            return;
        };
        // Only a type the engine accepts may carry it, and a generated column's value is its
        // expression — never refreshed by the server.
        if !column.generated.trim().is_empty() || !rule.applies(&column.data_type) {
            return;
        }
        self.remember_undo();
        if let Some(column) = self.schema.columns.get_mut(index) {
            if rule.is_set(&column.extra) {
                column.extra.clear();
            } else {
                column.extra = rule.clause_for(column);
            }
        }
        self.mark_dirty(cx);
    }

    /// Toggle the selected column's `SPARSE` flag (SQL Server).
    pub(super) fn toggle_sparse(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(index) = self.selected_field
            && self.schema.columns.get(index).is_some()
        {
            self.remember_undo();
            if let Some(column) = self.schema.columns.get_mut(index) {
                column.sparse = !column.sparse;
            }
        }
        self.mark_dirty(cx);
    }

    /// Whether the engine's designer shows a control fed by the character-set/collation catalogues,
    /// so the (otherwise pointless) catalogue queries are skipped for engines without one.
    pub(super) fn needs_option_catalogs(&self) -> bool {
        self.designer.option_fields.iter().any(|field| {
            matches!(
                field,
                DesignerOptionField::Charset | DesignerOptionField::Collation
            )
        }) || self
            .designer
            .column_options
            .contains(&DesignerColumnOption::Collation)
    }

    // -- Unique keys (SQL Server's 唯一键; MySQL reports a unique index as an 索引) ----------------

    pub(super) fn add_unique_key(&mut self, cx: &mut Context<'_, Self>) {
        self.remember_undo();
        // A new row carries no invented name (`new_unique_key`): the name is the user's, and the
        // row that 添加唯一键 creates opens straight into its name cell for typing.
        let key = UniqueKeyDef {
            name: String::new(),
            columns: Vec::new(),
        };
        self.schema.unique_keys.push(key);
        self.selected_unique_key = Some(self.schema.unique_keys.len() - 1);
        self.unique_key_rows.rows.clear();
        self.unique_key_rows
            .rows
            .insert(self.schema.unique_keys.len() - 1);
        self.unique_key_rows.anchor = self.selected_unique_key;
        self.reveal_design_row(self.schema.unique_keys.len() - 1);
        self.mark_dirty(cx);
    }

    pub(super) fn delete_unique_key(&mut self, cx: &mut Context<'_, Self>) {
        self.remember_undo();
        // Delete every gutter-selected row, falling back to the active one.
        let mut targets: BTreeSet<usize> = self.unique_key_rows.rows.clone();
        if let Some(active) = self.selected_unique_key {
            targets.insert(active);
        }
        targets.retain(|row| *row < self.schema.unique_keys.len());
        if targets.is_empty() {
            return;
        }
        let first = *targets.iter().next().unwrap();
        for row in targets.iter().rev() {
            self.schema.unique_keys.remove(*row);
        }
        self.selected_unique_key = if self.schema.unique_keys.is_empty() {
            None
        } else {
            Some(first.min(self.schema.unique_keys.len() - 1))
        };
        self.unique_key_rows.rows.clear();
        if let Some(active) = self.selected_unique_key {
            self.unique_key_rows.rows.insert(active);
            self.unique_key_rows.anchor = Some(active);
        }
        self.unique_key_edit = None;
        self.unique_key_edit_blur = None;
        self.unique_key_fields_row = None;
        self.mark_dirty(cx);
    }

    pub(super) fn select_unique_key(&mut self, row: usize, cx: &mut Context<'_, Self>) {
        self.selected_unique_key = Some(row);
        self.unique_key_rows.rows.clear();
        self.unique_key_rows.rows.insert(row);
        self.unique_key_rows.anchor = Some(row);
        cx.notify();
    }

    /// Select one row (or extend/toggle the selection) from the unique-key grid's left gutter.
    pub(super) fn select_unique_key_row(
        &mut self,
        row: usize,
        modifiers: &Modifiers,
        cx: &mut Context<'_, Self>,
    ) {
        self.unique_key_edit = None;
        self.unique_key_edit_blur = None;
        self.unique_key_fields_row = None;
        apply_row_selection(
            &mut self.unique_key_rows,
            &mut self.selected_unique_key,
            row,
            modifiers,
        );
        cx.notify();
    }

    fn set_unique_key_value(
        &mut self,
        row: usize,
        column: UniqueKeyColumn,
        text: &str,
        cx: &mut Context<'_, Self>,
    ) {
        self.remember_undo();
        if let Some(key) = self.schema.unique_keys.get_mut(row) {
            match column {
                UniqueKeyColumn::Name => key.name = text.to_string(),
            }
            self.dirty = true;
        }
        cx.notify();
    }

    pub(super) fn begin_unique_key_edit(
        &mut self,
        row: usize,
        column: UniqueKeyColumn,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(key) = self.schema.unique_keys.get(row) else {
            return;
        };
        let value = match column {
            UniqueKeyColumn::Name => key.name.clone(),
        };
        let weak = self.self_weak.clone();
        let theme = self.theme;
        let input = cx.new(move |cx| {
            TextInput::new(
                theme,
                value,
                TextInputOptions {
                    bare: true,
                    text_size: Some(12.0),
                    ..Default::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = weak.update(cx, |view, cx| {
                    view.set_unique_key_value(row, column, text, cx)
                });
            }))
        });
        let focus = input.read(cx).focus_handle();
        input.update(cx, |input, cx| input.set_padding_left(0.0, cx));
        self.unique_key_edit = None;
        self.unique_key_edit_blur = None;
        self.unique_key_fields_row = None;
        self.select_unique_key(row, cx);
        self.unique_key_edit_blur = Some(cx.on_blur(&focus, window, |this, _window, cx| {
            this.finish_unique_key_edit(cx)
        }));
        self.unique_key_edit = Some(UniqueKeyEdit { row, column, input });
        window.focus(&focus, cx);
        cx.notify();
    }

    fn finish_unique_key_edit(&mut self, cx: &mut Context<'_, Self>) {
        if self.unique_key_edit.take().is_some() {
            cx.notify();
        }
    }

    /// Open the "choose fields" popup for one unique key.
    pub(super) fn open_unique_key_fields(
        &mut self,
        row: usize,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.schema.unique_keys.get(row).is_none() {
            return;
        }
        self.unique_key_edit = None;
        self.unique_key_edit_blur = None;
        self.select_unique_key(row, cx);
        self.unique_key_fields_row = Some(row);
        cx.notify();
    }

    /// Add or remove `column` from a unique key's column list.
    pub(super) fn toggle_unique_key_column(
        &mut self,
        row: usize,
        column: &str,
        cx: &mut Context<'_, Self>,
    ) {
        self.remember_undo();
        if let Some(key) = self.schema.unique_keys.get_mut(row) {
            toggle_list(&mut key.columns, column);
        }
        self.mark_dirty(cx);
    }

    /// Append a unique key (toolbar's 添加唯一键 or the grid's blank placeholder row), then edit its
    /// name.
    pub(super) fn begin_empty_unique_key(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let row = self.schema.unique_keys.len();
        self.add_unique_key(cx);
        self.begin_unique_key_edit(row, UniqueKeyColumn::Name, window, cx);
    }

    // -- Check constraints (SQL Server's 检查) ---------------------------------------------------

    pub(super) fn add_check(&mut self, cx: &mut Context<'_, Self>) {
        self.remember_undo();
        // Like 添加字段, a new check starts unnamed and opens its name cell for editing.
        let check = CheckDef {
            name: String::new(),
            expression: String::new(),
        };
        self.schema.checks.push(check);
        self.selected_check = Some(self.schema.checks.len() - 1);
        self.check_rows.rows.clear();
        self.check_rows.rows.insert(self.schema.checks.len() - 1);
        self.check_rows.anchor = self.selected_check;
        self.reveal_design_row(self.schema.checks.len() - 1);
        self.mark_dirty(cx);
    }

    pub(super) fn delete_check(&mut self, cx: &mut Context<'_, Self>) {
        self.remember_undo();
        let mut targets: BTreeSet<usize> = self.check_rows.rows.clone();
        if let Some(active) = self.selected_check {
            targets.insert(active);
        }
        targets.retain(|row| *row < self.schema.checks.len());
        if targets.is_empty() {
            return;
        }
        let first = *targets.iter().next().unwrap();
        for row in targets.iter().rev() {
            self.schema.checks.remove(*row);
        }
        self.selected_check = if self.schema.checks.is_empty() {
            None
        } else {
            Some(first.min(self.schema.checks.len() - 1))
        };
        self.check_rows.rows.clear();
        if let Some(active) = self.selected_check {
            self.check_rows.rows.insert(active);
            self.check_rows.anchor = Some(active);
        }
        self.check_edit = None;
        self.check_edit_blur = None;
        self.mark_dirty(cx);
    }

    pub(super) fn select_check(&mut self, row: usize, cx: &mut Context<'_, Self>) {
        self.selected_check = Some(row);
        self.check_rows.rows.clear();
        self.check_rows.rows.insert(row);
        self.check_rows.anchor = Some(row);
        cx.notify();
    }

    /// Select one row (or extend/toggle the selection) from the check grid's left gutter.
    pub(super) fn select_check_row(
        &mut self,
        row: usize,
        modifiers: &Modifiers,
        cx: &mut Context<'_, Self>,
    ) {
        self.check_edit = None;
        self.check_edit_blur = None;
        apply_row_selection(
            &mut self.check_rows,
            &mut self.selected_check,
            row,
            modifiers,
        );
        cx.notify();
    }

    fn set_check_value(
        &mut self,
        row: usize,
        column: CheckColumn,
        text: &str,
        cx: &mut Context<'_, Self>,
    ) {
        self.remember_undo();
        if let Some(check) = self.schema.checks.get_mut(row) {
            match column {
                CheckColumn::Name => check.name = text.to_string(),
                CheckColumn::Expression => check.expression = text.to_string(),
            }
            self.dirty = true;
        }
        cx.notify();
    }

    pub(super) fn begin_check_edit(
        &mut self,
        row: usize,
        column: CheckColumn,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(check) = self.schema.checks.get(row) else {
            return;
        };
        let value = match column {
            CheckColumn::Name => check.name.clone(),
            CheckColumn::Expression => check.expression.clone(),
        };
        let weak = self.self_weak.clone();
        let theme = self.theme;
        let input = cx.new(move |cx| {
            TextInput::new(
                theme,
                value,
                TextInputOptions {
                    bare: true,
                    text_size: Some(12.0),
                    ..Default::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = weak.update(cx, |view, cx| view.set_check_value(row, column, text, cx));
            }))
        });
        let focus = input.read(cx).focus_handle();
        input.update(cx, |input, cx| input.set_padding_left(0.0, cx));
        self.check_edit = None;
        self.check_edit_blur = None;
        self.select_check(row, cx);
        self.check_edit_blur = Some(cx.on_blur(&focus, window, |this, _window, cx| {
            this.finish_check_edit(cx)
        }));
        self.check_edit = Some(CheckEdit { row, column, input });
        window.focus(&focus, cx);
        cx.notify();
    }

    fn finish_check_edit(&mut self, cx: &mut Context<'_, Self>) {
        if self.check_edit.take().is_some() {
            cx.notify();
        }
    }

    /// Append a check constraint (toolbar's 添加检查 or the grid's blank placeholder row), then edit
    /// its name.
    pub(super) fn begin_empty_check(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let row = self.schema.checks.len();
        self.add_check(cx);
        self.begin_check_edit(row, CheckColumn::Name, window, cx);
    }

    pub(super) fn add_trigger(&mut self, cx: &mut Context<'_, Self>) {
        self.remember_undo();
        self.schema.triggers.push(TriggerDef {
            timing: "BEFORE".to_string(),
            event: "INSERT".to_string(),
            ..TriggerDef::default()
        });
        let row = self.schema.triggers.len() - 1;
        self.selected_trigger = Some(row);
        self.trigger_rows.rows.clear();
        self.trigger_rows.rows.insert(row);
        self.trigger_rows.anchor = Some(row);
        self.trigger_editor_row = None;
        self.reveal_design_row(row);
        self.mark_dirty(cx);
    }

    pub(super) fn delete_trigger(&mut self, cx: &mut Context<'_, Self>) {
        self.remember_undo();
        let mut targets: BTreeSet<usize> = self.trigger_rows.rows.clone();
        if let Some(active) = self.selected_trigger {
            targets.insert(active);
        }
        targets.retain(|row| *row < self.schema.triggers.len());
        if targets.is_empty() {
            return;
        }
        let first = *targets.iter().next().unwrap();
        for row in targets.iter().rev() {
            self.schema.triggers.remove(*row);
        }
        self.selected_trigger = if self.schema.triggers.is_empty() {
            None
        } else {
            Some(first.min(self.schema.triggers.len() - 1))
        };
        self.trigger_rows.rows.clear();
        if let Some(active) = self.selected_trigger {
            self.trigger_rows.rows.insert(active);
            self.trigger_rows.anchor = Some(active);
        }
        self.trigger_edit = None;
        self.trigger_edit_blur = None;
        self.trigger_editor_row = None;
        self.mark_dirty(cx);
    }

    pub(super) fn select_trigger(&mut self, row: usize, cx: &mut Context<'_, Self>) {
        self.selected_trigger = Some(row);
        self.trigger_rows.rows.clear();
        self.trigger_rows.rows.insert(row);
        self.trigger_rows.anchor = Some(row);
        self.trigger_edit = None;
        self.trigger_edit_blur = None;
        cx.notify();
    }

    pub(super) fn select_trigger_row(
        &mut self,
        row: usize,
        modifiers: &Modifiers,
        cx: &mut Context<'_, Self>,
    ) {
        self.trigger_edit = None;
        self.trigger_edit_blur = None;
        apply_row_selection(
            &mut self.trigger_rows,
            &mut self.selected_trigger,
            row,
            modifiers,
        );
        self.trigger_editor_row = None;
        cx.notify();
    }

    fn set_trigger_value(
        &mut self,
        row: usize,
        column: TriggerColumn,
        text: &str,
        cx: &mut Context<'_, Self>,
    ) {
        self.remember_undo();
        if let Some(trigger) = self.schema.triggers.get_mut(row) {
            match column {
                TriggerColumn::Name => trigger.name = text.to_string(),
                TriggerColumn::Timing => trigger.timing = text.to_string(),
                TriggerColumn::Event => trigger.event = text.to_string(),
            }
            self.dirty = true;
        }
        cx.notify();
    }

    pub(super) fn begin_trigger_edit(
        &mut self,
        row: usize,
        column: TriggerColumn,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(trigger) = self.schema.triggers.get(row) else {
            return;
        };
        let value = match column {
            TriggerColumn::Name => trigger.name.clone(),
            TriggerColumn::Timing => trigger.timing.clone(),
            TriggerColumn::Event => trigger.event.clone(),
        };
        let weak = self.self_weak.clone();
        let theme = self.theme;
        let input = cx.new(move |cx| {
            TextInput::new(
                theme,
                value,
                TextInputOptions {
                    bare: true,
                    text_size: Some(12.0),
                    ..Default::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = weak.update(cx, |view, cx| view.set_trigger_value(row, column, text, cx));
            }))
        });
        let focus = input.read(cx).focus_handle();
        input.update(cx, |input, cx| input.set_padding_left(0.0, cx));
        self.trigger_edit = None;
        self.trigger_edit_blur = None;
        self.select_trigger(row, cx);
        self.trigger_edit_blur = Some(cx.on_blur(&focus, window, |this, _window, cx| {
            this.finish_trigger_edit(cx)
        }));
        self.trigger_edit = Some(TriggerEdit { row, column, input });
        window.focus(&focus, cx);
        cx.notify();
    }

    fn finish_trigger_edit(&mut self, cx: &mut Context<'_, Self>) {
        if self.trigger_edit.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn begin_empty_trigger(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let row = self.schema.triggers.len();
        self.add_trigger(cx);
        self.begin_trigger_edit(row, TriggerColumn::Name, window, cx);
    }

    pub(super) fn set_trigger_body(&mut self, text: &str, cx: &mut Context<'_, Self>) {
        let Some(row) = self.selected_trigger else {
            return;
        };
        if self
            .schema
            .triggers
            .get(row)
            .is_none_or(|trigger| trigger.statement == text)
        {
            return;
        }
        self.remember_undo();
        if let Some(trigger) = self.schema.triggers.get_mut(row) {
            trigger.statement = text.to_string();
            self.dirty = true;
        }
        cx.notify();
    }

    fn insert_field_at(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        self.remember_undo();
        // Default to `int` when the engine offers it (MySQL); otherwise use the engine's first
        // type, so SQLite defaults to `INTEGER`. The name stays empty — the row is either opened
        // for editing straight away (添加字段 / 插入字段) or typed into by hand — and
        // length/decimals stay empty (unset) too, matching a column loaded from an existing table.
        let data_type = self
            .column_types
            .iter()
            .find(|data_type| data_type.eq_ignore_ascii_case("int"))
            .or_else(|| self.column_types.first())
            .copied()
            .unwrap_or("int")
            .to_string();
        let column = ColumnDef {
            name: String::new(),
            data_type,
            nullable: true,
            ..ColumnDef::default()
        };
        let index = index.min(self.schema.columns.len());
        self.schema.columns.insert(index, column);
        // The field's name is usually typed next: that edit joins this insert's undo step.
        self.undo_join_row = Some(index);
        self.selected_field = Some(index);
        self.selected_cell = Some((index, FieldCell::Name));
        self.field_selection = Some(CellSelection::new(index, 0));
        self.reveal_design_row(index);
        self.sync_selected_input(cx);
        self.mark_dirty(cx);
    }

    /// Append a blank field — the first row of a brand-new table (there is no window to open an
    /// editor with). The toolbar's 添加字段 goes through [`Self::begin_empty_field`], which also
    /// puts the caret in the new row's 列名 cell.
    pub(super) fn add_field(&mut self, cx: &mut Context<'_, Self>) {
        let index = self.schema.columns.len();
        self.insert_field_at(index, cx);
    }

    /// Create a field just below the selected one (插入字段), then edit its name.
    pub(super) fn begin_inserted_field(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let index = self.selected_field.map(|index| index + 1).unwrap_or(0);
        self.insert_field_at(index, cx);
        self.begin_edit(index, FieldColumn::Name, window, cx);
    }

    pub(super) fn delete_field(&mut self, cx: &mut Context<'_, Self>) {
        // Delete every field row the cell selection touches (the active row is the fallback when
        // nothing is selected).
        let mut targets: BTreeSet<usize> = self.selected_field_rows().into_iter().collect();
        targets.retain(|row| *row < self.schema.columns.len());
        if targets.is_empty() {
            return;
        }
        self.remember_undo();
        let first = *targets.iter().next().unwrap();
        let removed: Vec<String> = targets
            .iter()
            .filter_map(|row| self.schema.columns.get(*row))
            .map(|column| column.name.clone())
            .collect();
        for row in targets.iter().rev() {
            self.schema.columns.remove(*row);
        }

        // A deleted field must not leave an index, unique key or foreign key pointing at a column
        // that no longer exists: the DDL diff would otherwise emit a broken `ADD CONSTRAINT` (or
        // fail on the column drop). Remove the field from each object and drop an object left with
        // no columns. Check expressions are free-form SQL and are left to the user.
        for index in &mut self.schema.indexes {
            index
                .columns
                .retain(|column| !removed.iter().any(|name| name == &column.name));
        }
        self.schema
            .indexes
            .retain(|index| index.primary || !index.columns.is_empty());
        for key in &mut self.schema.unique_keys {
            key.columns.retain(|column| !removed.contains(column));
        }
        self.schema
            .unique_keys
            .retain(|key| !key.columns.is_empty());
        for foreign_key in &mut self.schema.foreign_keys {
            foreign_key
                .columns
                .retain(|column| !removed.contains(column));
        }
        self.schema
            .foreign_keys
            .retain(|foreign_key| !foreign_key.columns.is_empty());

        // The objects above may have lost rows; clear the selections/editors that pointed at them.
        self.selected_index = None;
        self.index_rows.rows.clear();
        self.index_edit = None;
        self.index_edit_blur = None;
        self.index_fields_draft = None;
        self.index_combo = None;
        self.selected_unique_key = None;
        self.unique_key_rows.rows.clear();
        self.unique_key_edit = None;
        self.unique_key_edit_blur = None;
        self.unique_key_fields_row = None;
        self.selected_fk = None;
        self.fk_rows.rows.clear();
        self.fk_edit = None;
        self.fk_edit_blur = None;
        self.fk_combo = None;
        self.fk_fields_open = false;
        self.fk_ref_open = false;

        self.selected_field = if self.schema.columns.is_empty() {
            None
        } else {
            Some(first.min(self.schema.columns.len() - 1))
        };
        self.selected_cell = self.selected_field.map(|row| (row, FieldCell::Name));
        self.field_selection = self
            .selected_field
            .map(|row| CellSelection::new(row, self.field_cell_column(FieldCell::Name)));
        self.field_selecting = false;
        self.field_cell_press = None;
        self.sync_selected_input(cx);
        self.mark_dirty(cx);
    }

    pub(super) fn toggle_primary_key(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(index) = self.selected_field {
            self.toggle_field_primary_key(index, cx);
        }
    }

    /// Toggle the primary-key flag of one row (the grid's "Key" checkbox).
    pub(super) fn toggle_field_primary_key(&mut self, row: usize, cx: &mut Context<'_, Self>) {
        if self.schema.columns.get(row).is_none() {
            return;
        }
        self.remember_undo();
        if let Some(column) = self.schema.columns.get_mut(row) {
            column.primary_key = !column.primary_key;
            if column.primary_key {
                column.nullable = false;
            }
        }
        self.mark_dirty(cx);
    }

    /// Move the selected field(s) one row up/down. A multi-row selection moves as one group:
    /// every selected row swaps with its neighbour in that direction (so the group keeps its
    /// internal order and steps over unselected rows), and the move is refused when the group is
    /// already against that edge.
    pub(super) fn move_field(&mut self, delta: isize, cx: &mut Context<'_, Self>) {
        let total = self.schema.columns.len();
        let delta = delta.signum();
        let rows = self.selected_field_rows();
        if rows.is_empty() || delta == 0 {
            return;
        }
        let Some(targets) = moved_field_rows(&rows, total, delta) else {
            return;
        };
        self.remember_undo();
        move_columns(&mut self.schema.columns, &rows, delta);
        let moved: BTreeSet<usize> = targets.into_iter().collect();

        // Keep the active row on the same column it was on, and the cell selection with it.
        let active = self
            .selected_field
            .map(|row| {
                if delta < 0 {
                    row.saturating_sub(1)
                } else {
                    row + 1
                }
            })
            .filter(|row| moved.contains(row))
            .or_else(|| moved.iter().next().copied());
        self.selected_field = active;
        if let Some((row, cell)) = self.selected_cell {
            let target = if delta < 0 {
                row.saturating_sub(1)
            } else {
                row + 1
            };
            self.selected_cell = (total > 0 && target < total).then_some((target, cell));
        }
        // The selected cells moved with their rows, so shift every range instead of collapsing the
        // selection: the user keeps the same block on the moved fields.
        if let Some(selection) = self.field_selection.as_mut() {
            for range in &mut selection.ranges {
                if delta < 0 {
                    range.anchor.0 -= 1;
                    range.cursor.0 -= 1;
                } else {
                    range.anchor.0 += 1;
                    range.cursor.0 += 1;
                }
            }
        }
        if let Some(row) = active {
            self.reveal_design_row(row);
        }
        self.mark_dirty(cx);
    }

    /// The rows the 索引 grid shows: the model's index list without its trailing primary key, which
    /// the grid never draws (see [`push_primary_index_last`]). A grid row is therefore a model row.
    pub(super) fn index_row_count(&self) -> usize {
        self.schema.indexes.len()
            - usize::from(
                self.schema
                    .indexes
                    .last()
                    .is_some_and(|index| index.primary),
            )
    }

    pub(super) fn add_index(&mut self, cx: &mut Context<'_, Self>) {
        self.remember_undo();
        let (unique, index_type) = default_index_kind(&self.designer);
        let index = IndexDef {
            name: String::new(),
            columns: Vec::new(),
            unique,
            primary: false,
            index_type,
            comment: String::new(),
        };
        // A new index goes before the primary key, which stays last so the grid keeps its rows and
        // the model's rows in step; the new row is also the last one the grid shows, so it can be
        // revealed by its own index.
        let row = self.index_row_count();
        self.schema.indexes.insert(row, index);
        self.selected_index = Some(row);
        self.index_rows.rows.clear();
        self.index_rows.rows.insert(row);
        self.index_rows.anchor = Some(row);
        self.reveal_design_row(row);
        self.mark_dirty(cx);
    }

    pub(super) fn delete_index(&mut self, cx: &mut Context<'_, Self>) {
        self.remember_undo();
        // Delete every gutter-selected non-primary index, falling back to the active one.
        let mut targets: BTreeSet<usize> = self.index_rows.rows.clone();
        if let Some(active) = self.selected_index {
            targets.insert(active);
        }
        let targets: Vec<usize> = targets
            .into_iter()
            .filter(|row| {
                self.schema
                    .indexes
                    .get(*row)
                    .is_some_and(|index| !index.primary)
            })
            .collect();
        if targets.is_empty() {
            return;
        }
        let first = targets[0];
        for row in targets.iter().rev() {
            self.schema.indexes.remove(*row);
        }
        self.selected_index = if self.index_row_count() == 0 {
            None
        } else {
            Some(first.min(self.index_row_count() - 1))
        };
        self.index_rows.rows.clear();
        if let Some(active) = self.selected_index {
            self.index_rows.rows.insert(active);
            self.index_rows.anchor = Some(active);
        }
        self.index_edit = None;
        self.index_edit_blur = None;
        self.index_combo = None;
        self.index_fields_draft = None;
        self.discard_index_field_inputs();
        self.mark_dirty(cx);
    }

    pub(super) fn select_index(&mut self, row: usize, cx: &mut Context<'_, Self>) {
        self.selected_index = Some(row);
        self.index_rows.rows.clear();
        self.index_rows.rows.insert(row);
        self.index_rows.anchor = Some(row);
        cx.notify();
    }

    /// Select one row (or extend/toggle the selection) from the index grid's left gutter.
    pub(super) fn select_index_row(
        &mut self,
        row: usize,
        modifiers: &Modifiers,
        cx: &mut Context<'_, Self>,
    ) {
        self.index_edit = None;
        self.index_edit_blur = None;
        self.index_combo = None;
        self.index_fields_draft = None;
        self.discard_index_field_inputs();
        apply_row_selection(
            &mut self.index_rows,
            &mut self.selected_index,
            row,
            modifiers,
        );
        cx.notify();
    }

    fn set_index_value(
        &mut self,
        row: usize,
        column: IndexColumn,
        text: &str,
        cx: &mut Context<'_, Self>,
    ) {
        self.remember_undo();
        if let Some(index) = self.schema.indexes.get_mut(row) {
            match column {
                IndexColumn::Name => index.name = text.to_string(),
                IndexColumn::Comment => index.comment = text.to_string(),
            }
            self.dirty = true;
        }
        cx.notify();
    }

    pub(super) fn begin_index_edit(
        &mut self,
        row: usize,
        column: IndexColumn,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(index) = self.schema.indexes.get(row) else {
            return;
        };
        if index.primary {
            return;
        }
        let value = match column {
            IndexColumn::Name => index.name.clone(),
            IndexColumn::Comment => index.comment.clone(),
        };
        let weak = self.self_weak.clone();
        let theme = self.theme;
        let input = cx.new(move |cx| {
            TextInput::new(
                theme,
                value,
                TextInputOptions {
                    bare: true,
                    text_size: Some(12.0),
                    ..Default::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = weak.update(cx, |view, cx| view.set_index_value(row, column, text, cx));
            }))
        });
        let focus = input.read(cx).focus_handle();
        input.update(cx, |input, cx| input.set_padding_left(0.0, cx));
        self.index_edit = None;
        self.index_edit_blur = None;
        self.index_combo = None;
        self.index_fields_draft = None;
        self.discard_index_field_inputs();
        self.select_index(row, cx);
        self.index_edit_blur = Some(cx.on_blur(&focus, window, |this, _window, cx| {
            this.finish_index_edit(cx)
        }));
        self.index_edit = Some(IndexEdit { row, column, input });
        window.focus(&focus, cx);
        cx.notify();
    }

    fn finish_index_edit(&mut self, cx: &mut Context<'_, Self>) {
        if self.index_edit.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn open_index_combo(
        &mut self,
        row: usize,
        field: IndexComboField,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(index) = self.schema.indexes.get(row) else {
            return;
        };
        if index.primary
            || (field == IndexComboField::Method
                && index_method_label(&self.designer, index).is_none())
        {
            return;
        }
        self.index_edit = None;
        self.index_edit_blur = None;
        self.index_fields_draft = None;
        self.discard_index_field_inputs();
        self.select_index(row, cx);
        self.index_combo = if self.index_combo == Some((row, field)) {
            None
        } else {
            Some((row, field))
        };
        cx.notify();
    }

    pub(super) fn select_index_combo(
        &mut self,
        row: usize,
        field: IndexComboField,
        value: &str,
        cx: &mut Context<'_, Self>,
    ) {
        self.remember_undo();
        let kind = match field {
            IndexComboField::Kind => self
                .designer
                .index_kinds
                .iter()
                .find(|kind| kind.label == value)
                .copied(),
            IndexComboField::Method => None,
        };
        if let Some(index) = self.schema.indexes.get_mut(row) {
            match field {
                // The kind carries both halves of the model: uniqueness and the type it stores.
                IndexComboField::Kind => {
                    if let Some(kind) = kind {
                        index.unique = kind.unique;
                        index.index_type = kind.value().to_string();
                    }
                }
                IndexComboField::Method => index.index_type = value.to_string(),
            }
        }
        self.index_combo = None;
        self.mark_dirty(cx);
    }

    /// Open the 字段 editor for one index row as a draft. The primary key row is editable too: the
    /// model keeps its columns as the 主键 flags on the columns, so its draft edits those flags.
    ///
    /// The list is every column of the table in its own order, with the index's fields ticked — the
    /// shape Navicat uses, which also means a long column name is shown in full instead of being
    /// typed.
    pub(super) fn open_index_fields(
        &mut self,
        row: usize,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.schema.indexes.get(row).is_none() {
            return;
        }
        let fields = self.index_field_rows(row);
        self.index_edit = None;
        self.index_edit_blur = None;
        self.index_combo = None;
        self.index_field_query.clear();
        self.index_field_search_input
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        self.select_index(row, cx);
        self.index_fields_draft = Some(IndexFieldsDraft { row, fields });
        self.rebuild_index_field_inputs(cx);
        cx.notify();
    }

    /// The editor's rows for one index: the index's own fields first, in the order the index holds
    /// them, then every other column of the table in its own order. Ticking is what makes a column
    /// a field; the list's order is what the index stores.
    fn index_field_rows(&self, row: usize) -> Vec<IndexFieldRow> {
        let Some(index) = self.schema.indexes.get(row) else {
            return Vec::new();
        };
        let members: Vec<IndexColumnDef> = index.columns.clone();
        let mut fields: Vec<IndexFieldRow> = members
            .iter()
            .map(|member| IndexFieldRow {
                name: member.name.clone(),
                member: true,
                descending: member.descending,
                prefix_length: member.prefix_length.clone(),
            })
            .collect();
        fields.extend(
            self.schema
                .columns
                .iter()
                .filter(|column| !members.iter().any(|member| member.name == column.name))
                .map(|column| IndexFieldRow {
                    name: column.name.clone(),
                    member: false,
                    descending: false,
                    prefix_length: String::new(),
                }),
        );
        fields
    }

    /// 重置: put the draft back to the index's own fields (and its own order).
    pub(super) fn index_fields_reset(&mut self, cx: &mut Context<'_, Self>) {
        let Some(row) = self.index_fields_draft.as_ref().map(|draft| draft.row) else {
            return;
        };
        let fields = self.index_field_rows(row);
        if let Some(draft) = self.index_fields_draft.as_mut() {
            draft.fields = fields;
        }
        self.rebuild_index_field_inputs(cx);
        cx.notify();
    }

    /// Close the field draft without applying it.
    pub(super) fn close_index_fields(&mut self, cx: &mut Context<'_, Self>) {
        if self.index_fields_draft.take().is_some() {
            self.discard_index_field_inputs();
            cx.notify();
        }
    }

    /// Apply the draft: the index takes the draft's field list.
    pub(super) fn confirm_index_fields(&mut self, cx: &mut Context<'_, Self>) {
        self.remember_undo();
        let Some(draft) = self.index_fields_draft.take() else {
            return;
        };
        let fields = draft.members();
        if let Some(index) = self.schema.indexes.get_mut(draft.row) {
            index.columns = fields;
        }
        self.discard_index_field_inputs();
        self.mark_dirty(cx);
    }

    /// Drop the draft's per-field controls (`None` draft, or fields changed under them).
    fn discard_index_field_inputs(&mut self) {
        self.index_field_prefix_inputs.clear();
        self.index_field_drag = None;
    }

    /// Bring the per-field controls in line with the draft: one 子部分 editor per field that is part
    /// of the index. The editors are keyed by field name, so a re-order keeps them (and the text the
    /// user may be typing) as they are.
    fn rebuild_index_field_inputs(&mut self, cx: &mut Context<'_, Self>) {
        let Some(draft) = self.index_fields_draft.clone() else {
            self.discard_index_field_inputs();
            return;
        };
        // 子部分 only applies to a field that is part of the index — an unticked row shows an empty
        // cell, so no editor is built for it.
        let has_prefix = self
            .designer
            .index_columns
            .contains(&DesignerIndexColumn::PrefixLength);
        let members: Vec<&IndexFieldRow> = if has_prefix {
            draft.fields.iter().filter(|field| field.member).collect()
        } else {
            Vec::new()
        };
        self.index_field_prefix_inputs
            .retain(|name, _| members.iter().any(|field| &field.name == name));
        let theme = self.theme;
        for field in members {
            if self.index_field_prefix_inputs.contains_key(&field.name) {
                continue;
            }
            let weak = self.self_weak.clone();
            let input = text_input(
                theme,
                field.prefix_length.clone(),
                weak,
                InputTag::IndexPrefix(field.name.clone()),
                cx,
            );
            self.index_field_prefix_inputs
                .insert(field.name.clone(), input);
        }
    }

    /// Tick (or untick) one row's check box, which is what adds or removes the field.
    pub(super) fn toggle_index_draft_member(&mut self, row: usize, cx: &mut Context<'_, Self>) {
        if let Some(draft) = self.index_fields_draft.as_mut()
            && let Some(field) = draft.fields.get_mut(row)
        {
            field.member = !field.member;
        }
        self.rebuild_index_field_inputs(cx);
        cx.notify();
    }

    /// Flip one draft field between `ASC` and `DESC`.
    pub(super) fn toggle_index_draft_sort(&mut self, draft_row: usize, cx: &mut Context<'_, Self>) {
        if let Some(draft) = self.index_fields_draft.as_mut()
            && let Some(field) = draft.fields.get_mut(draft_row)
        {
            field.descending = !field.descending;
        }
        cx.notify();
    }

    fn set_index_draft_prefix(&mut self, field: &str, text: &str, cx: &mut Context<'_, Self>) {
        if let Some(draft) = self.index_fields_draft.as_mut()
            && let Some(row) = draft.fields.iter_mut().find(|row| row.name == field)
        {
            row.prefix_length = text.to_string();
        }
        cx.notify();
    }

    /// Start dragging one field row by its handle. Only the handle starts a drag, so clicking the
    /// row (or its check box) still ticks the field.
    pub(super) fn index_field_drag_start(
        &mut self,
        row: usize,
        start_y: f32,
        cx: &mut Context<'_, Self>,
    ) {
        self.index_field_drag = Some(IndexFieldDrag {
            from: row,
            current: row,
            start_y,
        });
        cx.notify();
    }

    /// Re-order the dragged field as the pointer crosses row boundaries — in the draft only, so 取消
    /// still throws the whole order away.
    pub(super) fn index_field_drag_move(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(drag) = self.index_field_drag else {
            return;
        };
        let Some(draft) = self.index_fields_draft.as_mut() else {
            self.index_field_drag = None;
            return;
        };
        let len = draft.fields.len();
        if len == 0 {
            self.index_field_drag = None;
            return;
        }
        let steps = ((f32::from(event.position.y) - drag.start_y) / DESIGN_ROW_HEIGHT).round();
        let target = (drag.from as isize + steps as isize).clamp(0, len as isize - 1) as usize;
        if target == drag.current {
            return;
        }
        let field = draft.fields.remove(drag.current);
        draft.fields.insert(target, field);
        self.index_field_drag = Some(IndexFieldDrag {
            current: target,
            ..drag
        });
        cx.notify();
    }

    /// Finish a drag.
    pub(super) fn index_field_drag_end(&mut self, cx: &mut Context<'_, Self>) {
        if self.index_field_drag.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn add_foreign_key(&mut self, cx: &mut Context<'_, Self>) {
        self.remember_undo();
        let foreign_key = ForeignKeyDef::default();
        self.schema.foreign_keys.push(foreign_key);
        self.selected_fk = Some(self.schema.foreign_keys.len() - 1);
        self.fk_rows.rows.clear();
        self.fk_rows.rows.insert(self.schema.foreign_keys.len() - 1);
        self.fk_rows.anchor = self.selected_fk;
        self.reveal_design_row(self.schema.foreign_keys.len() - 1);
        self.mark_dirty(cx);
    }

    pub(super) fn delete_foreign_key(&mut self, cx: &mut Context<'_, Self>) {
        self.remember_undo();
        // Delete every gutter-selected foreign key, falling back to the active one.
        let mut targets: BTreeSet<usize> = self.fk_rows.rows.clone();
        if let Some(active) = self.selected_fk {
            targets.insert(active);
        }
        targets.retain(|row| *row < self.schema.foreign_keys.len());
        if targets.is_empty() {
            return;
        }
        let first = *targets.iter().next().unwrap();
        for row in targets.iter().rev() {
            self.schema.foreign_keys.remove(*row);
        }
        self.selected_fk = if self.schema.foreign_keys.is_empty() {
            None
        } else {
            Some(first.min(self.schema.foreign_keys.len() - 1))
        };
        self.fk_rows.rows.clear();
        if let Some(active) = self.selected_fk {
            self.fk_rows.rows.insert(active);
            self.fk_rows.anchor = Some(active);
        }
        self.fk_edit = None;
        self.fk_edit_blur = None;
        self.fk_combo = None;
        self.fk_fields_open = false;
        self.fk_ref_open = false;
        self.mark_dirty(cx);
    }

    pub(super) fn select_fk(&mut self, row: usize, cx: &mut Context<'_, Self>) {
        self.selected_fk = Some(row);
        self.fk_rows.rows.clear();
        self.fk_rows.rows.insert(row);
        self.fk_rows.anchor = Some(row);
        cx.notify();
    }

    /// Select one row (or extend/toggle the selection) from the foreign-key grid's left gutter.
    pub(super) fn select_fk_row(
        &mut self,
        row: usize,
        modifiers: &Modifiers,
        cx: &mut Context<'_, Self>,
    ) {
        self.fk_edit = None;
        self.fk_edit_blur = None;
        self.fk_combo = None;
        self.fk_fields_open = false;
        self.fk_ref_open = false;
        apply_row_selection(&mut self.fk_rows, &mut self.selected_fk, row, modifiers);
        cx.notify();
    }

    fn set_fk_value(
        &mut self,
        row: usize,
        column: FkColumn,
        text: &str,
        cx: &mut Context<'_, Self>,
    ) {
        self.remember_undo();
        if let Some(foreign_key) = self.schema.foreign_keys.get_mut(row) {
            match column {
                FkColumn::Name => foreign_key.name = text.to_string(),
                FkColumn::ReferencedSchema => {
                    if foreign_key.referenced_schema != text {
                        // A table in another schema is a different table; its column list no
                        // longer applies.
                        foreign_key.referenced_columns.clear();
                    }
                    foreign_key.referenced_schema = text.to_string();
                }
                FkColumn::ReferencedTable => {
                    if foreign_key.referenced_table != text {
                        // The old column list no longer applies to the new table.
                        foreign_key.referenced_columns.clear();
                    }
                    foreign_key.referenced_table = text.to_string();
                }
            }
            self.dirty = true;
        }
        cx.notify();
    }

    pub(super) fn begin_fk_edit(
        &mut self,
        row: usize,
        column: FkColumn,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(foreign_key) = self.schema.foreign_keys.get(row) else {
            return;
        };
        let value = match column {
            FkColumn::Name => foreign_key.name.clone(),
            FkColumn::ReferencedSchema => foreign_key.referenced_schema.clone(),
            FkColumn::ReferencedTable => foreign_key.referenced_table.clone(),
        };
        let weak = self.self_weak.clone();
        let theme = self.theme;
        let input = cx.new(move |cx| {
            TextInput::new(
                theme,
                value,
                TextInputOptions {
                    bare: true,
                    text_size: Some(12.0),
                    ..Default::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = weak.update(cx, |view, cx| view.set_fk_value(row, column, text, cx));
            }))
        });
        let focus = input.read(cx).focus_handle();
        input.update(cx, |input, cx| input.set_padding_left(0.0, cx));
        self.fk_edit = None;
        self.fk_edit_blur = None;
        self.fk_combo = None;
        self.fk_fields_open = false;
        self.fk_ref_open = false;
        self.select_fk(row, cx);
        self.fk_edit_blur =
            Some(cx.on_blur(&focus, window, |this, _window, cx| this.finish_fk_edit(cx)));
        self.fk_edit = Some(FkEdit { row, column, input });
        window.focus(&focus, cx);
        cx.notify();
    }

    fn finish_fk_edit(&mut self, cx: &mut Context<'_, Self>) {
        if self.fk_edit.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn open_fk_combo(
        &mut self,
        row: usize,
        field: FkComboField,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.schema.foreign_keys.get(row).is_none() {
            return;
        }
        self.fk_edit = None;
        self.fk_edit_blur = None;
        self.fk_fields_open = false;
        self.fk_ref_open = false;
        self.select_fk(row, cx);
        self.fk_combo = if self.fk_combo == Some((row, field)) {
            None
        } else {
            Some((row, field))
        };
        cx.notify();
    }

    pub(super) fn select_fk_combo(
        &mut self,
        row: usize,
        field: FkComboField,
        value: &str,
        cx: &mut Context<'_, Self>,
    ) {
        self.remember_undo();
        if let Some(foreign_key) = self.schema.foreign_keys.get_mut(row) {
            match field {
                FkComboField::OnDelete => foreign_key.on_delete = value.to_string(),
                FkComboField::OnUpdate => foreign_key.on_update = value.to_string(),
            }
        }
        self.fk_combo = None;
        self.mark_dirty(cx);
    }

    /// Open the child-columns picker for one foreign key.
    pub(super) fn open_fk_fields(
        &mut self,
        row: usize,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.schema.foreign_keys.get(row).is_none() {
            return;
        }
        self.fk_edit = None;
        self.fk_edit_blur = None;
        self.fk_combo = None;
        self.fk_ref_open = false;
        self.select_fk(row, cx);
        self.fk_fields_open = true;
        cx.notify();
    }

    /// Open the referenced-columns picker, loading the referenced table's columns first.
    pub(super) fn open_fk_ref(
        &mut self,
        row: usize,
        _window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(foreign_key) = self.schema.foreign_keys.get(row) else {
            return;
        };
        let table = foreign_key.referenced_table.clone();
        let schema = foreign_key.referenced_schema.trim().to_string();
        let reference = if table.is_empty() {
            String::new()
        } else if schema.is_empty() {
            table
        } else {
            // SQL Server/PostgreSQL/Oracle resolve a schema-qualified object name; a same-database
            // MySQL reference stays bare (its database is the schema), while a cross-database one
            // is qualified as well.
            format!("{schema}.{table}")
        };
        self.fk_edit = None;
        self.fk_edit_blur = None;
        self.fk_combo = None;
        self.fk_fields_open = false;
        self.select_fk(row, cx);
        self.fk_ref_open = true;
        self.fk_ref_columns.clear();
        if reference.is_empty() {
            cx.notify();
            return;
        }

        let connection = self.connection.clone();
        let database = self.database.clone();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = match runtime
                .spawn(async move { connection.columns(&database, &reference).await })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(columns) => {
                        view.fk_ref_columns =
                            columns.into_iter().map(|column| column.name).collect();
                    }
                    Err(error) => view.report_error(error.to_string(), cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn toggle_fk_column(
        &mut self,
        row: usize,
        column: &str,
        cx: &mut Context<'_, Self>,
    ) {
        self.remember_undo();
        if let Some(foreign_key) = self.schema.foreign_keys.get_mut(row) {
            toggle_list(&mut foreign_key.columns, column);
        }
        self.mark_dirty(cx);
    }

    pub(super) fn toggle_fk_ref_column(
        &mut self,
        row: usize,
        column: &str,
        cx: &mut Context<'_, Self>,
    ) {
        self.remember_undo();
        if let Some(foreign_key) = self.schema.foreign_keys.get_mut(row) {
            toggle_list(&mut foreign_key.referenced_columns, column);
        }
        self.mark_dirty(cx);
    }

    /// Ask the app to confirm deleting the current selection in one designer grid before it runs.
    pub(super) fn request_delete(&mut self, kind: DesignDeleteKind, cx: &mut Context<'_, Self>) {
        let deletable = match kind {
            DesignDeleteKind::Fields => !self.selected_field_rows().is_empty(),
            DesignDeleteKind::Indexes => {
                let mut targets: BTreeSet<usize> = self.index_rows.rows.clone();
                if let Some(active) = self.selected_index {
                    targets.insert(active);
                }
                targets.iter().any(|row| {
                    self.schema
                        .indexes
                        .get(*row)
                        .is_some_and(|index| !index.primary)
                })
            }
            DesignDeleteKind::ForeignKeys => {
                !self.fk_rows.rows.is_empty() || self.selected_fk.is_some()
            }
            DesignDeleteKind::UniqueKeys => {
                !self.unique_key_rows.rows.is_empty() || self.selected_unique_key.is_some()
            }
            DesignDeleteKind::Checks => {
                !self.check_rows.rows.is_empty() || self.selected_check.is_some()
            }
            DesignDeleteKind::Triggers => {
                !self.trigger_rows.rows.is_empty() || self.selected_trigger.is_some()
            }
        };
        if !deletable {
            return;
        }
        let design_id = self.id;
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |app, cx| {
                app.delete_confirm = Some(DeleteConfirm::DesignRows { design_id, kind });
                cx.notify();
            });
        }
    }

    /// Run the confirmed delete for one of the designer grids.
    pub(super) fn delete_selected(&mut self, kind: DesignDeleteKind, cx: &mut Context<'_, Self>) {
        match kind {
            DesignDeleteKind::Fields => self.delete_field(cx),
            DesignDeleteKind::Indexes => self.delete_index(cx),
            DesignDeleteKind::ForeignKeys => self.delete_foreign_key(cx),
            DesignDeleteKind::UniqueKeys => self.delete_unique_key(cx),
            DesignDeleteKind::Checks => self.delete_check(cx),
            DesignDeleteKind::Triggers => self.delete_trigger(cx),
        }
    }

    /// Append a field — from the toolbar's 添加字段 or the grid's blank placeholder row — and edit
    /// its name straight away, so the blank row the user just created is ready to type into.
    pub(super) fn begin_empty_field(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let row = self.schema.columns.len();
        self.insert_field_at(row, cx);
        self.begin_edit(row, FieldColumn::Name, window, cx);
    }

    /// Append an index — from the toolbar's 添加索引 or the index grid's blank placeholder row —
    /// then edit its name.
    pub(super) fn begin_empty_index(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let row = self.index_row_count();
        self.add_index(cx);
        self.begin_index_edit(row, IndexColumn::Name, window, cx);
    }

    /// Append a foreign key (toolbar's 添加外键 or the grid's blank placeholder row), then edit its
    /// name.
    pub(super) fn begin_empty_foreign_key(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let row = self.schema.foreign_keys.len();
        self.add_foreign_key(cx);
        self.begin_fk_edit(row, FkColumn::Name, window, cx);
    }

    /// The DDL tab's formatted text, when the definition is loaded and usable.
    pub(super) fn ddl_display_text(&self) -> Option<&str> {
        ddl_display_text(&self.ddl)
    }

    /// Drop the cached DDL after a save/reload; if the DDL tab is showing, load the new script.
    pub(super) fn invalidate_ddl(&mut self, cx: &mut Context<'_, Self>) {
        self.ddl = Loadable::Idle;
        self.ddl_request_id = self.ddl_request_id.wrapping_add(1);
        self.ddl_copied = false;
        if self.tab == DesignerTab::Ddl {
            self.load_ddl(cx);
        }
    }

    /// Load the table's current DDL for the DDL tab (lazily on first open or after a save). A
    /// brand-new table has no definition until Save requests its name and creates it.
    pub(super) fn load_ddl(&mut self, cx: &mut Context<'_, Self>) {
        if self.is_new || !matches!(self.ddl, Loadable::Idle | Loadable::Failed(_)) {
            return;
        }
        self.ddl_request_id = self.ddl_request_id.wrapping_add(1);
        let request_id = self.ddl_request_id;
        self.ddl = Loadable::Loading;
        self.ddl_copied = false;
        cx.notify();

        let connection = self.connection.clone();
        let database = self.database.clone();
        let table = self.table.clone();
        let is_view = self.is_view;
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = match runtime
                .spawn(async move { connection.object_ddl(&database, &table, is_view).await })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };
            let _ = this.update(cx, |view, cx| {
                if view.ddl_request_id != request_id {
                    return;
                }
                match result {
                    Ok(ddl) => {
                        view.ddl = Loadable::Loaded(ddl.map(|raw| {
                            if raw.trim().is_empty() {
                                raw
                            } else {
                                pretty_ddl(&raw)
                            }
                        }));
                    }
                    Err(error) => view.ddl = Loadable::Failed(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Copy the DDL currently displayed and briefly confirm it on the toolbar button.
    pub(super) fn copy_ddl(&mut self, cx: &mut Context<'_, Self>) {
        let Some(text) = self.ddl_display_text().map(str::to_string) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.ddl_copied = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.ddl_copied {
                    view.ddl_copied = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn preview_sql(&self) -> String {
        // A brand-new table has no name until the app asks for one on save, but the columns and
        // indexes the user is already defining are worth previewing, so the statement is built
        // against a placeholder name (`new_table`) — it is not stored anywhere and the preview
        // switches to the real name as soon as the create has run.
        let placeholder = t!("design.unnamed_table").to_string();
        let table = if self.table.is_empty() {
            placeholder.as_str()
        } else {
            self.table.as_str()
        };
        self.connection.table_schema_script(
            &self.database,
            table,
            self.original.as_ref(),
            &self.schema,
        )
    }

    /// Save. For an existing table this builds an `ALTER`; for a brand-new table it first asks the
    /// app for a name (the actual create runs in [`TableDesignView::save_new`]).
    pub(super) fn save(&mut self, cx: &mut Context<'_, Self>) {
        if self.saving {
            return;
        }
        // A field without a name, or two with the same name, would only fail on the server: say
        // which one before anything is sent, and put the caret on it.
        if let Some((row, message)) = self.invalid_field_names().into_iter().next() {
            self.report_invalid_field(row, message, cx);
            return;
        }
        // An ENUM/SET with no value (or a repeated one) is rejected by the server just as late.
        if let Some((row, message)) = self.invalid_member_lists().into_iter().next() {
            self.report_invalid_field(row, message, cx);
            return;
        }
        if self.is_new {
            if let Some(app) = self.app.upgrade() {
                let design_id = self.id;
                let initial = self.table.clone();
                app.update(cx, |app, cx| {
                    app.open_create_table_dialog(design_id, initial, cx)
                });
            }
            return;
        }

        let Some(original) = self.original.clone() else {
            return;
        };
        let sql = self.connection.table_schema_script(
            &self.database,
            &self.table,
            Some(&original),
            &self.schema,
        );
        if sql.trim().is_empty() {
            // Nothing to apply. 保存 stays enabled even with a clean working copy, so pressing it a
            // second time must not look like a dropped click: close the edit that asked for the save
            // and say there was nothing to do.
            self.dirty = false;
            self.clear_editors(cx);
            self.request_focus(cx);
            if let Some(app) = self.app.upgrade() {
                app.update(cx, |app, cx| {
                    app.toast(ToastKind::Info, t!("design.no_changes").to_string(), cx)
                });
            }
            cx.notify();
            return;
        }

        self.saving = true;
        let connection = self.connection.clone();
        let database = self.database.clone();
        let table = self.table.clone();
        let schema = self.schema.clone();
        let app = self.app.clone();
        let runtime = self.runtime.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = match runtime
                .spawn({
                    let connection = connection.clone();
                    let database = database.clone();
                    let table = table.clone();
                    let schema = schema.clone();
                    let original = original.clone();
                    async move {
                        connection
                            .save_table_schema(&database, &table, Some(&original), &schema)
                            .await
                    }
                })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };

            let succeeded = result.is_ok();
            let _ = this.update(cx, |view, cx| {
                view.saving = false;
                match result {
                    Ok(()) => {
                        view.dirty = false;
                        // The in-place editor that started the save is still open — pressing the
                        // toolbar's 保存 does not move focus off it — and the reload below replaces
                        // the working copy under it, so close the editor first (the text is already
                        // in the working copy; every editor writes on change).
                        view.clear_editors(cx);
                        view.request_focus(cx);
                        view.load_schema(cx);
                    }
                    Err(error) => view.report_error(error.to_string(), cx),
                }
                cx.notify();
            });

            if succeeded && let Some(app) = app.upgrade() {
                app.update(cx, |app, cx| {
                    app.refresh_table_grids(&connection, &database, &table, cx);
                    app.toast(ToastKind::Success, t!("design.saved").to_string(), cx);
                });
            }
        })
        .detach();
    }

    /// Create a brand-new table under `name` (chosen in the app's name prompt), then reload the
    /// designer as an ordinary existing table.
    pub(super) fn save_new(&mut self, name: String, cx: &mut Context<'_, Self>) {
        if self.saving {
            return;
        }
        self.table = name;
        self.saving = true;
        let connection = self.connection.clone();
        let database = self.database.clone();
        let table = self.table.clone();
        let schema = self.schema.clone();
        let app = self.app.clone();
        let runtime = self.runtime.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = match runtime
                .spawn({
                    let connection = connection.clone();
                    let database = database.clone();
                    let table = table.clone();
                    async move {
                        connection
                            .save_table_schema(&database, &table, None, &schema)
                            .await
                    }
                })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };

            let succeeded = result.is_ok();
            let _ = this.update(cx, |view, cx| {
                view.saving = false;
                match result {
                    Ok(()) => {
                        view.dirty = false;
                        // Same as an existing table's save: close the in-place editor before the
                        // reload replaces the working copy, and keep Ctrl+S working afterwards.
                        view.clear_editors(cx);
                        view.request_focus(cx);
                        view.load_schema(cx);
                    }
                    Err(error) => view.report_error(error.to_string(), cx),
                }
                cx.notify();
            });

            if succeeded && let Some(app) = app.upgrade() {
                app.update(cx, |app, cx| {
                    app.reload_database_tables(&connection, &database, cx);
                    app.toast(ToastKind::Success, t!("design.saved").to_string(), cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn set_theme(&mut self, theme: Theme, cx: &mut Context<'_, Self>) {
        if self.theme == theme {
            return;
        }
        self.theme = theme;
        if let Some(input) = self.type_search.clone() {
            input.update(cx, |input, cx| input.set_theme(theme, cx));
        }
        for input in [
            &self.default_input,
            &self.auto_increment_input,
            &self.comment_input,
        ] {
            input.update(cx, |input, cx| input.set_theme(theme, cx));
        }
        for combo in [
            &self.engine_combo,
            &self.charset_combo,
            &self.collation_combo,
            &self.column_collation_combo,
        ] {
            combo.update(cx, |combo, cx| combo.set_theme(theme, cx));
        }
        cx.notify();
    }
}

impl AppView {
    /// The shape this connection's engine gives the table designer. The driver maps the profile
    /// (the generic ODBC driver selects its spec from the engine the profile reaches) through the
    /// registry, so the designer never matches on an engine id (and an unknown driver falls back to
    /// the default shape).
    pub(super) fn table_designer(&self, connection_index: usize) -> TableDesignerSpec {
        self.connections
            .get(connection_index)
            .and_then(|node| {
                self.registry
                    .get(&node.profile.driver)
                    .map(|driver| driver.table_designer_for(&node.profile))
            })
            .unwrap_or_default()
    }

    /// While the active designer is showing its DDL tab, clicking another table in the tree or
    /// object list switches directly to that table's designer DDL tab. Returns whether the
    /// selection was handled this way (so callers must not open the table data grid instead).
    pub(super) fn follow_ddl_selection(
        &mut self,
        connection_index: usize,
        database_index: usize,
        name: &str,
        is_view: bool,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        if is_view || !self.driver_supports_table_designer(connection_index) {
            return false;
        }
        let showing_ddl = self
            .active_design
            .and_then(|index| self.designs.get(index))
            .is_some_and(|design| design.read(cx).tab == DesignerTab::Ddl);
        if !showing_ddl {
            return false;
        }
        let Some(database) = self.database_name(connection_index, database_index) else {
            return false;
        };
        self.open_design_table_on(
            connection_index,
            database,
            name.to_string(),
            false,
            true,
            cx,
        );
        if let Some(design) = self
            .active_design
            .and_then(|index| self.designs.get(index))
            .cloned()
        {
            if design.read(cx).tab != DesignerTab::Ddl {
                design.update(cx, |design, cx| design.select_tab(DesignerTab::Ddl, cx));
            }
            design.update(cx, |design, cx| design.request_focus(cx));
        }
        true
    }

    /// Open the design surface for a table/view/collection picked in the tree or object list
    /// (Ctrl/Cmd+D): the view designer for a view, the collection dialog for a document store, or
    /// the table designer otherwise.
    pub(super) fn open_object_design(
        &mut self,
        connection_index: usize,
        database_index: usize,
        name: String,
        is_view: bool,
        cx: &mut Context<'_, Self>,
    ) {
        if is_view {
            let Some(database) = self.database_name(connection_index, database_index) else {
                return;
            };
            self.open_view(connection_index, database, name, cx);
            return;
        }
        if self.driver_supports(connection_index, DriverCapability::Documents) {
            self.open_design_collection(connection_index, database_index, name, cx);
            return;
        }
        let Some(database) = self.database_name(connection_index, database_index) else {
            return;
        };
        self.open_design_table(connection_index, database, name, false, cx);
    }

    /// Open the design surface for the object a table/view/collection data grid is showing
    /// (Ctrl/Cmd+D in the grid). The grid carries the connection and database name rather than
    /// their tree indexes, so resolve the indexes first.
    pub(super) fn open_page_design(
        &mut self,
        connection: &Arc<dyn Connection>,
        database: &str,
        table: &str,
        is_view: bool,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(connection_index) = self.connection_index_of(connection) else {
            return;
        };
        if is_view {
            self.open_view(
                connection_index,
                database.to_string(),
                table.to_string(),
                cx,
            );
            return;
        }
        if self.driver_supports(connection_index, DriverCapability::Documents) {
            if let Some(database_index) = self.database_index_by_name(connection_index, database) {
                self.open_design_collection(
                    connection_index,
                    database_index,
                    table.to_string(),
                    cx,
                );
            }
            return;
        }
        self.open_design_table(
            connection_index,
            database.to_string(),
            table.to_string(),
            false,
            cx,
        );
    }

    /// Open (or focus) the designer page for a table.
    pub(super) fn open_design_table(
        &mut self,
        connection_index: usize,
        database: String,
        table: String,
        is_view: bool,
        cx: &mut Context<'_, Self>,
    ) {
        self.open_design_table_on(connection_index, database, table, is_view, false, cx);
    }

    fn open_design_table_on(
        &mut self,
        connection_index: usize,
        database: String,
        table: String,
        is_view: bool,
        ddl_only: bool,
        cx: &mut Context<'_, Self>,
    ) {
        if !self.driver_supports_table_designer(connection_index) {
            return;
        }
        let Some(connection) = self.connection_arc(connection_index) else {
            return;
        };

        if let Some(index) = self.designs.iter().position(|design| {
            let design = design.read(cx);
            design.database == database
                && design.table == table
                && Arc::ptr_eq(&design.connection, &connection)
        }) {
            self.activate_design(Some(index), cx);
            if ddl_only
                && let Some(design) = self.designs.get(index).cloned()
                && design.read(cx).tab != DesignerTab::Ddl
            {
                design.update(cx, |design, cx| design.select_tab(DesignerTab::Ddl, cx));
            }
            return;
        }

        let connection_name = self
            .connections
            .get(connection_index)
            .map(|node| node.profile.name.clone())
            .unwrap_or_default();
        let id = self.next_design_id;
        self.next_design_id += 1;
        let app = cx.weak_entity();
        let runtime = self.runtime.clone();
        let theme = self.theme;
        let designer = self.table_designer(connection_index);
        let dialect = self.driver_dialect(connection_index);
        let entity = cx.new(|cx| {
            TableDesignView::new(
                id,
                connection,
                connection_name,
                dialect,
                database,
                table,
                is_view,
                false,
                designer,
                app,
                runtime,
                theme,
                cx,
            )
        });
        self.designs.push(entity.clone());
        self.active_design = Some(self.designs.len() - 1);
        self.active_grid = None;
        self.active_query = None;
        entity.update(cx, |design, cx| {
            if ddl_only {
                // DDL-only switch: SHOW CREATE TABLE is all the DDL tab needs; the full schema and
                // option catalogs load lazily only if the user opens a structure/options tab.
                design.tab = DesignerTab::Ddl;
                design.load_ddl(cx);
            } else {
                design.load_schema(cx);
            }
        });
        cx.notify();
    }

    /// Open a blank designer for a brand-new table in `database`. The table is not created until
    /// the user saves and supplies a name.
    pub(super) fn open_new_table(
        &mut self,
        connection_index: usize,
        database: String,
        cx: &mut Context<'_, Self>,
    ) {
        if !self.driver_supports_table_designer(connection_index) {
            return;
        }
        let Some(connection) = self.connection_arc(connection_index) else {
            return;
        };
        let connection_name = self
            .connections
            .get(connection_index)
            .map(|node| node.profile.name.clone())
            .unwrap_or_default();
        let id = self.next_design_id;
        self.next_design_id += 1;
        let app = cx.weak_entity();
        let runtime = self.runtime.clone();
        let theme = self.theme;
        let dialect = self.driver_dialect(connection_index);
        let designer = self.table_designer(connection_index);
        let entity = cx.new(|cx| {
            TableDesignView::new(
                id,
                connection,
                connection_name,
                dialect,
                database,
                String::new(),
                false,
                true,
                designer,
                app,
                runtime,
                theme,
                cx,
            )
        });
        self.designs.push(entity.clone());
        self.active_design = Some(self.designs.len() - 1);
        self.active_grid = None;
        self.active_query = None;
        // Start with one field so the grid is not empty.
        entity.update(cx, |design, cx| {
            design.add_field(cx);
        });
        cx.notify();
    }

    /// Re-fetch a database's table list after an object was created there, locating it by the live
    /// connection rather than an index the designer does not carry.
    pub(super) fn reload_database_tables(
        &mut self,
        connection: &Arc<dyn Connection>,
        database: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(connection_index) = self.connections.iter().position(|node| {
            matches!(
                &node.status,
                ConnectionStatus::Connected(active) if Arc::ptr_eq(active, connection)
            )
        }) else {
            return;
        };
        let database_index =
            self.connections
                .get(connection_index)
                .and_then(|node| match &node.databases {
                    Loadable::Loaded(databases) => databases
                        .iter()
                        .position(|existing| existing.name == database),
                    _ => None,
                });
        if let Some(database_index) = database_index {
            self.reload_tables(connection_index, database_index, cx);
        }
    }

    pub(super) fn activate_design(&mut self, index: Option<usize>, cx: &mut Context<'_, Self>) {
        self.active_design = index;
        self.active_query = None;
        self.active_grid = None;
        // The designer's key context only applies while it (or a cell editor inside it) holds focus,
        // so bringing it to the front takes focus for it.
        if let Some(design) = index.and_then(|index| self.designs.get(index)).cloned() {
            design.update(cx, |design, cx| design.request_focus(cx));
        }
        cx.notify();
    }

    /// Close a table designer, asking first when it has unsaved structure changes.
    pub(super) fn close_design(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if index >= self.designs.len() {
            return;
        }
        if self.designs[index].read(cx).dirty {
            self.unsaved_confirm = Some(PendingAction::CloseDesign { index });
            cx.notify();
            return;
        }
        self.close_design_now(index, cx);
    }

    pub(super) fn close_design_now(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        if index >= self.designs.len() {
            return;
        }
        let was_active = self.active_design == Some(index);
        self.designs.remove(index);
        if was_active {
            // Closing the front tab returns to the Objects page instead of activating another tab.
            self.active_design = None;
            self.active_query = None;
            self.active_grid = None;
        } else if let Some(active) = self.active_design
            && active > index
        {
            self.active_design = Some(active - 1);
        }
        cx.notify();
    }

    pub(super) fn close_connection_designs(&mut self, connection: &Arc<dyn Connection>, cx: &App) {
        let active_id = self
            .active_design
            .and_then(|index| self.designs.get(index))
            .map(|design| design.read(cx).id);
        self.designs
            .retain(|design| !Arc::ptr_eq(&design.read(cx).connection, connection));
        self.active_design = active_id.and_then(|id| {
            self.designs
                .iter()
                .position(|design| design.read(cx).id == id)
        });
    }

    /// Close the table/routine/view designers opened from one database.
    pub(super) fn close_database_designs(
        &mut self,
        connection: &Arc<dyn Connection>,
        database: &str,
        cx: &App,
    ) {
        let active_id = self
            .active_design
            .and_then(|index| self.designs.get(index))
            .map(|design| design.read(cx).id);
        self.designs.retain(|design| {
            let design = design.read(cx);
            !(design.database == database && Arc::ptr_eq(&design.connection, connection))
        });
        self.active_design = active_id.and_then(|id| {
            self.designs
                .iter()
                .position(|design| design.read(cx).id == id)
        });
    }

    /// Re-fetch the open data grids for a table after its structure changed in the designer.
    pub(super) fn refresh_table_grids(
        &mut self,
        connection: &Arc<dyn Connection>,
        database: &str,
        table: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let targets: Vec<Entity<GridView>> = self
            .grids
            .iter()
            .filter(|grid| {
                let grid = grid.read(cx);
                grid.state.sql.is_none()
                    && grid.state.database == database
                    && grid.state.table == table
                    && Arc::ptr_eq(&grid.state.connection, connection)
            })
            .cloned()
            .collect();
        for grid in targets {
            grid.update(cx, |grid, cx| grid.load_page(cx));
        }
    }
}

/// The DDL text the DDL tab shows: the formatted definition when loaded, `None` when there is no
/// usable DDL.
fn ddl_display_text(ddl: &Loadable<Option<String>>) -> Option<&str> {
    match ddl {
        Loadable::Loaded(Some(text)) if !text.trim().is_empty() => Some(text.as_str()),
        _ => None,
    }
}

/// Format a table's DDL for read-only display. Falls back to the raw script when the formatter
/// returns nothing, so a valid script is never blanked by a dialect it cannot parse.
fn pretty_ddl(raw: &str) -> String {
    let formatted = sql::format(raw);
    if formatted.trim().is_empty() {
        raw.to_string()
    } else {
        formatted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ddl_display_uses_formatted_text_and_hides_unusable_states() {
        let raw = "CREATE TABLE `t` (`id` int NOT NULL, `name` varchar(32) DEFAULT NULL, PRIMARY KEY (`id`)) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4";
        let formatted = pretty_ddl(raw);
        assert_ne!(
            formatted, raw,
            "the formatter breaks the one-line MySQL DDL"
        );
        assert!(formatted.contains("CREATE TABLE"), "{formatted}");
        assert!(formatted.contains("`name`"), "{formatted}");
        assert!(formatted.contains("PRIMARY KEY"), "{formatted}");
        assert!(formatted.contains("InnoDB"), "{formatted}");

        let loaded = Loadable::Loaded(Some(formatted.clone()));
        assert_eq!(ddl_display_text(&loaded), Some(formatted.as_str()));
        // An unavailable or blank definition has nothing to show or copy.
        assert_eq!(ddl_display_text(&Loadable::Loaded(None)), None);
        let blank = Loadable::Loaded(Some("  \n".to_string()));
        assert_eq!(ddl_display_text(&blank), None);
        assert_eq!(ddl_display_text(&Loadable::Idle), None);
        assert_eq!(ddl_display_text(&Loadable::Loading), None);
        let failed = Loadable::Failed("boom".to_string());
        assert_eq!(ddl_display_text(&failed), None);
    }

    #[test]
    fn ddl_formatting_keeps_postgres_scripts_whole() {
        let raw = "CREATE TABLE \"public\".\"t\" (\n    \"id\" integer NOT NULL,\n    \"name\" text DEFAULT 'a;b',\n    PRIMARY KEY (\"id\")\n);\nCOMMENT ON TABLE \"public\".\"t\" IS 'hello';";
        let pretty = pretty_ddl(raw);
        assert!(pretty.contains("CREATE TABLE"), "{pretty}");
        assert!(pretty.contains("PRIMARY KEY"), "{pretty}");
        assert!(pretty.contains("'a;b'"), "{pretty}");
        assert!(pretty.contains("COMMENT ON TABLE"), "{pretty}");
        assert!(pretty.contains("'hello'"), "{pretty}");
        // Blank input falls back to the original instead of an empty display.
        assert_eq!(pretty_ddl("   "), "   ");
    }

    #[test]
    fn ddl_formatting_keeps_sqlserver_bracketed_names_whole() {
        let raw = "CREATE TABLE [dbo].[WMS_ITEM] (\n  [ID] int NOT NULL,\n  [ALLOCATION_GROUP] nvarchar(50) NULL\n)\nGO";
        let pretty = pretty_ddl(raw);
        assert!(pretty.contains("[dbo].[WMS_ITEM]"), "{pretty}");
        assert!(pretty.contains("[ALLOCATION_GROUP]"), "{pretty}");
        assert!(pretty.contains("[ID]"), "{pretty}");
        assert!(!pretty.contains("[ ID ]"), "{pretty}");
    }

    #[gpui_kit::test]
    fn the_ddl_tab_loads_the_formatted_ddl_lazily(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        use gpui_kit::test::TestWindowExt as _;
        use rustgrid_core::{ConnectionConfig, Driver, DriverId};
        use std::sync::Arc;

        // The DDL load crosses the app's tokio runtime like every database call; allow the test
        // scheduler to park while the worker thread wakes the foreground task.
        cx.executor().allow_parking();
        let db_path = std::env::temp_dir().join(format!(
            "rustgrid-designer-ddl-{}-{}.db",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let _ = std::fs::remove_file(&db_path);
        std::fs::File::create(&db_path).expect("create test database file");
        let config_path = std::env::temp_dir().join(format!(
            "rustgrid-designer-ddl-config-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = ConnectionConfig {
            driver: DriverId::new("sqlite"),
            host: String::new(),
            port: 0,
            username: String::new(),
            password: None,
            database: Some(db_path.to_string_lossy().into_owned()),
            options: Default::default(),
            settings: Default::default(),
        };
        // Keep the tokio runtime that built the SQLite pool alive for the duration of the test.
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let connection: Arc<dyn Connection> = Arc::from(
            tokio
                .block_on(async {
                    let connection = rustgrid_sqlite::SqliteDriver::new()
                        .connect(&config)
                        .await
                        .expect("connect sqlite");
                    connection
                        .execute_query(
                            None,
                            "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)",
                        )
                        .await
                        .expect("create table");
                    Ok::<_, rustgrid_core::Error>(connection)
                })
                .expect("sqlite connection"),
        );
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            let config = Arc::new(ConfigStore::with_root(&config_path));
            let registry = Arc::new(DriverRegistry::new());
            cx.new(|cx| AppView::new(registry, config, Arc::new(Runtime::new()), cx))
        });
        let view = cx.update(|cx| {
            cx.new(|cx| {
                TableDesignView::new(
                    1,
                    connection.clone(),
                    "sqlite".to_string(),
                    rustgrid_core::DriverDialect::Sqlite,
                    "main".to_string(),
                    "users".to_string(),
                    false,
                    false,
                    TableDesignerSpec::default(),
                    app.downgrade(),
                    Arc::new(Runtime::new()),
                    Theme::light(),
                    cx,
                )
            })
        });
        let wait_loaded = |cx: &mut gpui::TestAppContext| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                cx.run_until_parked();
                let loaded = view.update(cx, |view, _| {
                    matches!(view.ddl, Loadable::Loaded(_) | Loadable::Failed(_))
                });
                if loaded {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "timed out waiting for the DDL load"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };

        // Opening the designer on Fields leaves DDL unrequested until its tab is opened.
        view.update(cx, |view, _| {
            assert!(matches!(view.ddl, Loadable::Idle));
        });
        view.update(cx, |view, cx| view.select_tab(DesignerTab::Ddl, cx));
        wait_loaded(cx);
        let (displayed, shown) = view.update(cx, |view, _| {
            let Loadable::Loaded(Some(displayed)) = &view.ddl else {
                panic!(
                    "expected the table DDL, got {:?}",
                    std::mem::discriminant(&view.ddl)
                );
            };
            (
                displayed.clone(),
                view.ddl_display_text().map(str::to_string),
            )
        });
        let expected = pretty_ddl("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT)");
        assert_eq!(displayed, expected);
        assert!(displayed.contains("CREATE TABLE"), "{displayed}");
        assert!(displayed.contains("users"), "{displayed}");
        assert_eq!(shown.as_deref(), Some(displayed.as_str()));

        // Rendering the designer really paints the DDL tab (and its read-only SqlEditor).
        let (handle, _) =
            crate::app::open_test_window(cx, gpui::size(px(900.0), px(600.0)), view.clone());
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
        })
        .expect("render the DDL tab");

        // Leaving the tab and invalidating after a save drops the cache without refetching;
        // opening the tab again loads the fresh script.
        let request_before = view.update(cx, |view, _| view.ddl_request_id);
        view.update(cx, |view, cx| {
            view.select_tab(DesignerTab::Fields, cx);
            view.invalidate_ddl(cx);
        });
        view.update(cx, |view, _| {
            assert!(matches!(view.ddl, Loadable::Idle));
        });
        view.update(cx, |view, cx| view.select_tab(DesignerTab::Ddl, cx));
        wait_loaded(cx);
        view.update(cx, |view, _| {
            assert!(view.ddl_request_id > request_before);
            assert!(matches!(view.ddl, Loadable::Loaded(Some(_))));
        });

        // A brand-new table has no DDL until it has been saved and created.
        let new_view = cx.update(|cx| {
            cx.new(|cx| {
                TableDesignView::new(
                    2,
                    connection.clone(),
                    "sqlite".to_string(),
                    rustgrid_core::DriverDialect::Sqlite,
                    "main".to_string(),
                    String::new(),
                    false,
                    true,
                    TableDesignerSpec::default(),
                    app.downgrade(),
                    Arc::new(Runtime::new()),
                    Theme::light(),
                    cx,
                )
            })
        });
        new_view.update(cx, |view, cx| {
            view.select_tab(DesignerTab::Ddl, cx);
            assert!(matches!(view.ddl, Loadable::Idle));
            assert_eq!(view.ddl_display_text(), None);
        });

        drop(view);
        drop(new_view);
        drop(connection);
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_dir_all(&config_path);
    }

    /// The MySQL field grid's chain: 列名 → 类型 → 长度 → 小数位 → 备注.
    fn chain() -> Vec<FieldCell> {
        vec![
            FieldCell::Name,
            FieldCell::Type,
            FieldCell::Text(FieldColumn::Length),
            FieldCell::Text(FieldColumn::Decimals),
            FieldCell::Text(FieldColumn::Comment),
        ]
    }

    /// A designer grid's labels must share one left edge: a column's header (列名), its values and
    /// the in-place editor a cell swaps in.
    ///
    /// The elements hereby mirror the chain that builds them (the row-header gutter plus
    /// `DESIGN_CELL_INSET`), so a change that forgets `DESIGN_LABEL_INSET` fails here.
    #[gpui_kit::test]
    fn the_grid_header_and_values_share_one_left_edge(cx: &mut gpui::TestAppContext) {
        use gpui::prelude::*;
        use gpui::{IntoElement, Render, Window, size};
        use gpui_kit::TestSupportExt as _;
        use gpui_kit::test::TestWindowExt as _;

        struct Probe;
        impl Render for Probe {
            fn render(
                &mut self,
                _window: &mut Window,
                _cx: &mut gpui::Context<Self>,
            ) -> impl IntoElement {
                let theme = Theme::light();
                div()
                    .size_full()
                    .bg(rgb(theme.editor_bg))
                    .text_color(rgb(theme.text))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_none()
                            .h(px(DESIGN_HEADER_HEIGHT))
                            .w_full()
                            .child(
                                div()
                                    .w(px(DESIGN_GUTTER_WIDTH))
                                    .h(px(DESIGN_HEADER_HEIGHT))
                                    .flex_none()
                                    .border_r_1(),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .h(px(DESIGN_HEADER_HEIGHT))
                                    .w(px(200.0))
                                    .flex_none()
                                    .px(px(DESIGN_CELL_INSET))
                                    .child(div().id("head-label").test_support().child("列名")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_none()
                            .h(px(DESIGN_ROW_HEIGHT))
                            .child(
                                div()
                                    .w(px(DESIGN_GUTTER_WIDTH))
                                    .h(px(DESIGN_ROW_HEIGHT))
                                    .flex_none()
                                    .border_r_1(),
                            )
                            .child(
                                div()
                                    .id("value-cell")
                                    .flex()
                                    .items_center()
                                    .h(px(DESIGN_ROW_HEIGHT))
                                    .w(px(200.0))
                                    .flex_none()
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .border_r_1()
                                    .border_b_1()
                                    .pl(px(DESIGN_CELL_INSET))
                                    .pr(px(4.0))
                                    .child(div().id("value-label").test_support().child("id")),
                            ),
                    )
            }
        }

        cx.update(gpui_kit::init);
        let probe = cx.update(|cx| cx.new(|_| Probe));
        let (handle, _) = crate::app::open_test_window(cx, size(px(800.0), px(600.0)), probe);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
        })
        .unwrap();
        let (head_x, value_x) = cx
            .update_window(handle, |_, window, _cx| {
                (
                    f32::from(window.find("head-label").bounds().origin.x),
                    f32::from(window.find("value-label").bounds().origin.x),
                )
            })
            .unwrap();
        assert_eq!(head_x, DESIGN_LABEL_INSET, "a column's header label");
        assert_eq!(value_x, DESIGN_LABEL_INSET, "a column's value");
    }

    #[test]
    fn tab_walks_the_row_then_wraps_to_the_next_row() {
        let chain = chain();
        // 列名 → 类型: the detail panel must not take the caret before the row's own cells have.
        assert_eq!(
            field_cell_neighbor(&chain, 0, 3, FieldCell::Name, false),
            Some((0, FieldCell::Type))
        );
        assert_eq!(
            field_cell_neighbor(&chain, 0, 3, FieldCell::Text(FieldColumn::Length), false),
            Some((0, FieldCell::Text(FieldColumn::Decimals)))
        );
        // The row's last cell rolls onto the next row's 列名 …
        assert_eq!(
            field_cell_neighbor(&chain, 0, 3, FieldCell::Text(FieldColumn::Comment), false),
            Some((1, FieldCell::Name))
        );
        // … and the grid's very last cell hands the keystroke back to the window.
        assert_eq!(
            field_cell_neighbor(&chain, 2, 3, FieldCell::Text(FieldColumn::Comment), false),
            None
        );
    }

    #[test]
    fn shift_tab_walks_backwards_and_stops_at_the_first_cell() {
        let chain = chain();
        assert_eq!(
            field_cell_neighbor(&chain, 1, 3, FieldCell::Name, true),
            Some((0, FieldCell::Text(FieldColumn::Comment)))
        );
        assert_eq!(
            field_cell_neighbor(&chain, 0, 3, FieldCell::Text(FieldColumn::Comment), true),
            Some((0, FieldCell::Text(FieldColumn::Decimals)))
        );
        assert_eq!(
            field_cell_neighbor(&chain, 0, 3, FieldCell::Name, true),
            None
        );
    }

    #[test]
    fn tab_ignores_a_cell_that_is_not_in_the_chain() {
        let chain = chain();
        // A single-row grid has nothing to wrap onto.
        assert_eq!(
            field_cell_neighbor(&chain, 0, 1, FieldCell::Text(FieldColumn::Comment), false),
            None
        );
        // A cell the engine does not show (its field list has no 备注 column) is not a Tab stop.
        assert_eq!(
            field_cell_neighbor(
                &[FieldCell::Name, FieldCell::Type],
                0,
                2,
                FieldCell::Text(FieldColumn::Comment),
                false
            ),
            None
        );
    }

    #[test]
    fn the_type_highlight_wraps_and_clamps_to_a_narrowed_list() {
        assert_eq!(next_type_highlight(0, Some(0), true), None);
        assert_eq!(next_type_highlight(3, Some(2), true), Some(0));
        assert_eq!(next_type_highlight(3, Some(0), false), Some(2));
        assert_eq!(next_type_highlight(3, Some(1), true), Some(2));
        // The list shrank under the highlight (the user typed): the index is clamped to the list, so
        // Down wraps to its top and Up steps to the row before its last.
        assert_eq!(next_type_highlight(2, Some(7), true), Some(0));
        assert_eq!(next_type_highlight(2, Some(7), false), Some(0));
    }

    #[test]
    fn a_type_the_list_does_not_know_is_taken_from_the_text() {
        let types = ["int", "varchar", "nvarchar"];
        // A parameterised declaration is not in the list, so Enter keeps what was typed.
        assert_eq!(
            chosen_type(&types, "varchar(50)", Some(0)).as_deref(),
            Some("varchar(50)")
        );
        assert_eq!(
            chosen_type(&types, "int unsigned", Some(0)).as_deref(),
            Some("int unsigned")
        );
        // A prefix still takes the row the list narrowed to, and an exact name takes the engine's
        // spelling (lower case here).
        assert_eq!(
            chosen_type(&types, "varch", Some(0)).as_deref(),
            Some("varchar")
        );
        assert_eq!(chosen_type(&types, "INT", Some(0)).as_deref(), Some("int"));
        assert_eq!(
            chosen_type(&types, "  nvar  ", Some(0)).as_deref(),
            Some("nvarchar")
        );
        // An empty field takes the highlighted row, or the list's first row.
        assert_eq!(chosen_type(&types, "", Some(1)).as_deref(), Some("varchar"));
        assert_eq!(chosen_type(&types, "", None).as_deref(), Some("int"));
    }

    #[test]
    fn the_type_field_prefilled_with_the_current_type_is_not_a_filter() {
        // Nothing typed: the whole list is current, so Enter takes the highlighted row.
        assert_eq!(type_commit_query("nvarchar", "", "nvarchar"), "");
        assert_eq!(
            chosen_type(
                &["int", "varchar", "nvarchar"],
                type_commit_query("", "", ""),
                Some(1)
            )
            .as_deref(),
            Some("varchar")
        );
        // A prefix typed before the change event was flushed is still the query.
        assert_eq!(type_commit_query("varch", "", "nvarchar"), "varch");
        // A real edit, including one that lands on the same spelling, filters the list.
        assert_eq!(
            type_commit_query("nvarchar", "nvarchar", "nvarchar"),
            "nvarchar"
        );
    }

    #[test]
    fn a_typed_declaration_splits_into_the_designer_cells() {
        let nvarchar = typed_type_parts("nvarchar(100)").expect("nvarchar(100)");
        assert_eq!(nvarchar.base, "nvarchar");
        assert_eq!(nvarchar.length, "100");
        assert!(nvarchar.decimals.is_empty());

        let decimal = typed_type_parts("decimal(10,2) UNSIGNED").expect("decimal");
        assert_eq!(decimal.base, "decimal");
        assert_eq!(decimal.length, "10");
        assert_eq!(decimal.decimals, "2");
        assert!(decimal.unsigned);
        assert!(!decimal.zerofill);

        let int = typed_type_parts("int unsigned zerofill").expect("int modifiers");
        assert_eq!(int.base, "int");
        assert!(int.length.is_empty());
        assert!(int.unsigned && int.zerofill);

        let members = typed_type_parts("enum('a','b')").expect("enum members");
        assert_eq!(members.base, "enum");
        assert_eq!(members.length, "'a','b'");

        // A suffix or a non-numeric parameter is not a designer length: the text stays whole.
        assert!(typed_type_parts("timestamp(6) with time zone").is_none());
        assert!(typed_type_parts("geometry(point,4326)").is_none());
        assert!(typed_type_parts("varchar").is_none());
    }

    #[test]
    fn a_group_move_shifts_every_selected_field_one_slot() {
        assert_eq!(moved_field_rows(&[2, 3], 5, -1), Some(vec![1, 2]));
        assert_eq!(moved_field_rows(&[1, 3], 5, 1), Some(vec![2, 4]));
        // Against the edge the whole group stays put instead of moving part of itself.
        assert_eq!(moved_field_rows(&[0, 3], 5, -1), None);
        assert_eq!(moved_field_rows(&[1, 4], 5, 1), None);
        assert_eq!(moved_field_rows(&[], 5, 1), None);
    }

    #[test]
    fn a_group_move_swaps_the_selected_columns() {
        let mut columns: Vec<ColumnDef> = ["id", "password", "uid", "sex", "avatar"]
            .into_iter()
            .map(|name| ColumnDef {
                name: name.to_string(),
                ..ColumnDef::default()
            })
            .collect();
        // uid / sex / avatar move above password, keeping their own order.
        move_columns(&mut columns, &[2, 3, 4], -1);
        let names: Vec<&str> = columns.iter().map(|column| column.name.as_str()).collect();
        assert_eq!(names, ["id", "uid", "sex", "avatar", "password"]);

        move_columns(&mut columns, &[1, 2, 3], 1);
        let names: Vec<&str> = columns.iter().map(|column| column.name.as_str()).collect();
        assert_eq!(names, ["id", "password", "uid", "sex", "avatar"]);
    }

    #[test]
    fn a_cell_selection_reports_the_field_rows_it_touches() {
        let selection = CellSelection::single((2, 1), (4, 1));
        assert_eq!(selection.row_indices(), vec![2, 3, 4]);
        assert!(selection.contains(3, 1));
        assert!(!selection.contains(3, 0));
    }

    #[test]
    fn a_duplicate_clears_key_flags_and_avoids_taken_names() {
        let copied = vec![
            ColumnDef {
                name: "id".to_string(),
                data_type: "bigint".to_string(),
                primary_key: true,
                auto_increment: true,
                identity: "ALWAYS".to_string(),
                identity_start: "10".to_string(),
                identity_increment: "2".to_string(),
                ..ColumnDef::default()
            },
            ColumnDef {
                name: "id".to_string(),
                data_type: "bigint".to_string(),
                ..ColumnDef::default()
            },
        ];
        let mut existing = vec!["id".to_string(), "id_copy".to_string()];
        let pasted = pasted_columns(copied, &mut existing);
        assert_eq!(pasted[0].name, "id_copy2");
        assert_eq!(pasted[1].name, "id_copy3");
        assert!(!pasted[0].primary_key);
        assert!(!pasted[0].auto_increment);
        assert!(pasted[0].identity.is_empty());
        assert!(pasted[0].identity_start.is_empty());
        assert!(pasted[0].identity_increment.is_empty());
        assert_eq!(pasted[0].data_type, "bigint");
        assert_eq!(
            existing,
            vec![
                "id".to_string(),
                "id_copy".to_string(),
                "id_copy2".to_string(),
                "id_copy3".to_string()
            ]
        );
    }

    #[test]
    fn pasted_text_is_split_into_rows_and_cells() {
        assert_eq!(
            parse_field_clipboard("id\tbigint\r\nname\tvarchar\r\n"),
            vec![
                vec!["id".to_string(), "bigint".to_string()],
                vec!["name".to_string(), "varchar".to_string()],
            ]
        );
        // A lone value stays one cell, and blank rows are dropped.
        assert_eq!(
            parse_field_clipboard("created_at\n\n"),
            vec![vec!["created_at".to_string()]]
        );
        // A field name that happens to read like SQL NULL is still a name.
        assert_eq!(
            parse_field_clipboard("NULL"),
            vec![vec!["NULL".to_string()]]
        );
    }

    #[test]
    fn changed_fields_are_the_edited_and_added_rows() {
        let original = TableSchema {
            columns: vec![
                ColumnDef {
                    name: "id".to_string(),
                    data_type: "bigint".to_string(),
                    ..ColumnDef::default()
                },
                ColumnDef {
                    name: "name".to_string(),
                    data_type: "varchar".to_string(),
                    length: "50".to_string(),
                    ..ColumnDef::default()
                },
                ColumnDef {
                    name: "email".to_string(),
                    data_type: "varchar".to_string(),
                    ..ColumnDef::default()
                },
            ],
            ..TableSchema::default()
        };
        // Nothing changed.
        assert!(changed_field_rows(&original, &original).is_empty());
        // An edited definition marks only its row.
        let mut edited = original.clone();
        edited.columns[1].length = "80".to_string();
        assert_eq!(changed_field_rows(&original, &edited), BTreeSet::from([1]));
        // A field the saved table did not have is new (a rename reads the same way).
        let mut grown = original.clone();
        grown.columns.push(ColumnDef {
            name: "created_at".to_string(),
            data_type: "datetime".to_string(),
            ..ColumnDef::default()
        });
        assert_eq!(changed_field_rows(&original, &grown), BTreeSet::from([3]));
        // Moving a field changes its position, not its definition.
        let mut moved = original.clone();
        moved.columns.swap(0, 1);
        assert!(changed_field_rows(&original, &moved).is_empty());
    }

    #[test]
    fn the_default_cell_edits_the_columns_default_value() {
        let column = ColumnDef {
            name: "created_at".to_string(),
            data_type: "timestamp".to_string(),
            default: "CURRENT_TIMESTAMP".to_string(),
            ..ColumnDef::default()
        };
        // The 默认 cell is an ordinary editable text cell in the field grid.
        assert_eq!(
            field_column_text(DesignerFieldColumn::Default),
            Some(FieldColumn::Default)
        );
        assert_eq!(
            field_column_value(&column, FieldColumn::Default),
            "CURRENT_TIMESTAMP"
        );
        assert_eq!(field_column_id(DesignerFieldColumn::Default), "default");
        assert_eq!(
            field_column_width(DesignerFieldColumn::Default),
            FIELD_DEFAULT_WIDTH
        );
        // The default engine shape lists it (others declare it beside their own cells).
        assert!(
            TableDesignerSpec::default()
                .field_columns
                .contains(&DesignerFieldColumn::Default)
        );
        // Options → 表格's 展示默认值 hides just the 默认 cell; the detail panel's duplicate 默认
        // control is only shown while that column is hidden.
        let columns = vec![
            DesignerFieldColumn::Length,
            DesignerFieldColumn::Default,
            DesignerFieldColumn::NotNull,
        ];
        assert_eq!(visible_field_columns(&columns, true), columns);
        assert_eq!(
            visible_field_columns(&columns, false),
            vec![DesignerFieldColumn::Length, DesignerFieldColumn::NotNull]
        );
        assert!(!detail_shows_default_control(&columns, true));
        assert!(detail_shows_default_control(&columns, false));
    }

    #[test]
    fn enum_column_values_and_defaults() {
        let col = ColumnDef {
            name: "status".to_string(),
            data_type: "enum".to_string(),
            length: "'active','inactive'".to_string(),
            // MySQL reports a `0` scale for a non-numeric column; the grid must not show it.
            decimals: "0".to_string(),
            ..ColumnDef::default()
        };
        // The member list stays the column's `length` for the DDL, but the grid cells stay blank:
        // the 枚举值 detail field and its popup are the place that shows and edits the list.
        assert_eq!(col.length, "'active','inactive'");
        assert_eq!(field_column_value(&col, FieldColumn::Length), "");
        assert_eq!(field_column_value(&col, FieldColumn::Decimals), "");
        let numeric = ColumnDef {
            data_type: "decimal".to_string(),
            decimals: "6".to_string(),
            ..ColumnDef::default()
        };
        assert_eq!(field_column_value(&numeric, FieldColumn::Decimals), "6");

        // Default TableDesignerSpec includes EnumValues option
        let spec = TableDesignerSpec::default();
        assert!(
            spec.column_options
                .contains(&DesignerColumnOption::EnumValues)
        );

        // Member list parsing & formatting verification
        assert!(is_member_list_type(&col.data_type));
        assert!(is_member_list_type("SET"));
        assert!(!is_member_list_type("varchar"));

        let parsed = parse_member_list(&col.length);
        assert_eq!(parsed, vec!["active", "inactive"]);
        assert_eq!(format_member_list(&parsed), "'active','inactive'");

        // Unquoted input from user
        let user_raw = "first, second, third";
        let user_parsed = parse_member_list(user_raw);
        assert_eq!(user_parsed, vec!["first", "second", "third"]);
        assert_eq!(format_member_list(&user_parsed), "'first','second','third'");
    }

    #[test]
    fn a_picked_string_type_takes_the_engines_default_length() {
        let spec = TableDesignerSpec {
            length_default: Some(rustgrid_core::ColumnLengthDefault {
                types: &["char", "varchar"],
                length: "255",
            }),
            ..TableDesignerSpec::default()
        };
        let mut column = ColumnDef {
            data_type: "varchar".to_string(),
            ..ColumnDef::default()
        };
        fill_default_length(&spec, &mut column);
        assert_eq!(column.length, "255");
        // `0` is "unset" for the designer too, while a length the user gave is never replaced.
        column.length = "0".to_string();
        fill_default_length(&spec, &mut column);
        assert_eq!(column.length, "255");
        column.length = "80".to_string();
        fill_default_length(&spec, &mut column);
        assert_eq!(column.length, "80");
        // An engine that declares no default (or a type outside it) leaves the cell alone.
        let mut numeric = ColumnDef {
            data_type: "int".to_string(),
            ..ColumnDef::default()
        };
        fill_default_length(&spec, &mut numeric);
        assert!(numeric.length.is_empty());
        let mut plain = column.clone();
        plain.data_type = "varchar".to_string();
        plain.length.clear();
        fill_default_length(&TableDesignerSpec::default(), &mut plain);
        assert!(plain.length.is_empty());
    }

    #[test]
    fn a_member_list_must_hold_distinct_values() {
        let member_list = |data_type: &str, length: &str| ColumnDef {
            name: "status".to_string(),
            data_type: data_type.to_string(),
            length: length.to_string(),
            ..ColumnDef::default()
        };
        assert!(member_list_errors(&[member_list("enum", "'a','b'")]).is_empty());
        assert!(member_list_errors(&[member_list("set", "read, write")]).is_empty());
        assert!(member_list_errors(&[member_list("enum", "'a','b','a'")]).contains_key(&0));
        assert!(member_list_errors(&[member_list("set", "")]).contains_key(&0));
        // Only a member list type is checked; a numeric column's empty length is normal.
        assert!(member_list_errors(&[member_list("int", "")]).is_empty());
    }

    /// Closing the shown designer tab returns to the Objects page instead of activating the
    /// neighbouring designer tab.
    #[gpui_kit::test]
    fn closing_the_active_design_returns_to_the_objects_page(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;
        use rustgrid_core::{ConnectionConfig, Driver as _, DriverId};
        use std::sync::Arc;

        let db_path = std::env::temp_dir().join(format!(
            "rustgrid-design-close-tab-{}-{}.db",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let _ = std::fs::remove_file(&db_path);
        std::fs::File::create(&db_path).expect("create test database file");
        let config_path = std::env::temp_dir().join(format!(
            "rustgrid-design-close-tab-config-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = ConnectionConfig {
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
                    rustgrid_sqlite::SqliteDriver::new()
                        .connect(&config)
                        .await
                        .map_err(|error| error.to_string())
                })
                .expect("connect sqlite"),
        );
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| {
                AppView::new(
                    Arc::new(DriverRegistry::new()),
                    Arc::new(ConfigStore::with_root(&config_path)),
                    Arc::new(Runtime::new()),
                    cx,
                )
            })
        });
        let make_design = |cx: &mut gpui::TestAppContext, id: u64| {
            cx.update(|cx| {
                cx.new(|cx| {
                    TableDesignView::new(
                        id,
                        connection.clone(),
                        "test".to_string(),
                        rustgrid_core::DriverDialect::Sqlite,
                        "main".to_string(),
                        format!("t{id}"),
                        false,
                        false,
                        TableDesignerSpec::default(),
                        app.downgrade(),
                        Arc::new(Runtime::new()),
                        Theme::light(),
                        cx,
                    )
                })
            })
        };
        let first = make_design(cx, 1);
        let second = make_design(cx, 2);
        app.update(cx, |app, cx| {
            app.designs.push(first);
            app.designs.push(second);
            app.active_design = Some(1);
            assert!(matches!(app.current_tab(cx), Some(TabTarget::Design(1))));

            app.close_design_now(1, cx);
            assert_eq!(app.designs.len(), 1, "the other designer tab stays open");
            assert_eq!(app.active_design, None);
            assert_eq!(app.active_grid, None);
            assert_eq!(app.active_query, None);
            assert!(app.current_tab(cx).is_none(), "the Objects page is active");
        });
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_dir_all(&config_path);
    }

    #[gpui_kit::test]
    fn ddl_selection_follows_tables_and_designer_fonts_follow_editor(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext;
        use rustgrid_core::{
            Connection, ConnectionConfig, ConnectionProfile, Driver, DriverId, DriverRegistry,
        };
        use std::sync::Arc;

        cx.executor().allow_parking();
        let dir = std::env::temp_dir().join(format!(
            "rustgrid-designer-ddl-follow-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let db_path = dir.join("designer.db");
        std::fs::File::create(&db_path).expect("create db file");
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
                    let connection = rustgrid_sqlite::SqliteDriver::new()
                        .connect(&connection_config)
                        .await
                        .expect("connect sqlite");
                    for table in ["orders", "users"] {
                        connection
                            .execute_query(
                                None,
                                &format!("CREATE TABLE {table} (id INTEGER PRIMARY KEY)"),
                            )
                            .await
                            .expect("create table");
                    }
                    Ok::<_, rustgrid_core::Error>(connection)
                })
                .expect("sqlite connection"),
        );
        let config = Arc::new(ConfigStore::with_root(&dir));
        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(rustgrid_sqlite::SqliteDriver::new()));
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| AppView::new(Arc::new(registry), config, Arc::new(Runtime::new()), cx))
        });
        let editor = cx.update(|cx| {
            cx.new(|cx| {
                ui::SqlEditor::new(cx).options(ui::SqlEditorOptions {
                    language: "sql".into(),
                    font_family: "Consolas".into(),
                    font_size: 12.0,
                    line_number: false,
                    readonly: true,
                })
            })
        });
        let database = DatabaseNode {
            name: "main".into(),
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
            schemas: None,
            object_cursor: None,
            object_pattern: None,
            namespaces: Loadable::Idle,
        };
        app.update(cx, |app, cx| {
            app.connections.push(ConnectionNode {
                profile: ConnectionProfile {
                    id: "sqlite".into(),
                    name: "sqlite".into(),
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
                databases: Loadable::Loaded(vec![database]),
                expanded: true,
            });
            app.open_design_table(0, "main".into(), "orders".into(), false, cx);
            let first = app.active_design.expect("designer open");
            app.designs[first].update(cx, |design, cx| {
                design.ddl_editor = Some(editor.clone());
                design.select_tab(DesignerTab::Ddl, cx);
            });
            assert!(app.follow_ddl_selection(0, 0, "users", false, cx));
            let second = app.active_design.expect("second designer open");
            assert_eq!(app.designs[second].read(cx).table, "users");
            assert_eq!(app.designs[second].read(cx).tab, DesignerTab::Ddl);
            assert!(!app.designs[second].read(cx).loading);
            assert!(
                app.designs[second].read(cx).original.is_none(),
                "switching DDL tabs must not wait for the full table schema"
            );
            // Switching off the DDL tab stops following the selected table.
            app.designs[second].update(cx, |design, cx| {
                design.select_tab(DesignerTab::Fields, cx);
            });
            assert!(!app.follow_ddl_selection(0, 0, "orders", false, cx));

            // Options → 编辑器 font changes reach open designer SQL editors.
            app.editor_font_family = "Menlo".into();
            app.editor_font_size = 18.0;
            app.apply_editor_font(cx);
        });
        cx.update(|cx| {
            let (family, size) = editor.read(cx).font_for_test();
            assert_eq!(family.as_ref(), "Menlo");
            assert_eq!(size, 18.0);
        });
        drop(tokio);
        let _ = std::fs::remove_dir_all(dir);
    }
}
