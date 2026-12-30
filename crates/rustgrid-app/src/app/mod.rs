use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike};

use gpui::{
    Animation, AnimationExt, AnyElement, App, Bounds, ClickEvent, ClipboardItem, Context, Corners,
    CursorStyle, DismissEvent, DispatchPhase, Div, DragMoveEvent, Entity, ExternalPaths,
    FocusHandle, FontWeight, HighlightStyle, ImageSource, KeyBinding, KeyDownEvent, Keystroke,
    ListHorizontalSizingBehavior, Menu, MenuItem, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, OperatingSystem, Pixels, Point, Render, Resource, ScrollDelta,
    ScrollEvent, ScrollHandle, ScrollStrategy, SharedString, Stateful, StyledText, Subscription,
    Svg, TextLayout, TouchPhase, UniformListScrollHandle, WeakEntity, Window, WindowBounds,
    WindowHandle, WindowId, WindowOptions, canvas, deferred, div, img, prelude::*, px, relative,
    rgb, rgba, size, svg, uniform_list,
};
use rustgrid_config::{
    AppSettings, ConfigStore, ConnectionGroup, DEFAULT_EDITOR_FONT_SIZE, FieldLayout, GroupEntry,
    LanguageSetting, ListSortSetting, ThemeSetting, UpdateSource, WindowGeometry,
};
use rustgrid_core::{
    AccountKind, BackupObjectKind, CellValue, CollectionDefinition, ColumnDef, ColumnInfo,
    Connection, ConnectionConfig, ConnectionFieldChoice, ConnectionFieldKind, ConnectionFieldSpec,
    ConnectionHomePage, ConnectionPage, ConnectionStandardField, DatabaseEditorSpec,
    DatabaseOptions, DefaultObjectType, DefaultPrivilege, DriverCapability, DriverDialect,
    DriverIconStyle, DriverId, DriverRegistry, Error, FilterCondition, FilterConjunction,
    FilterGroup, FilterNode, FilterOperator, ObjectGrant, ObjectPrivilegeRow, PageRequest,
    PrivilegeCatalog, PrivilegeId, PrivilegePreset, PrivilegeScope, QueryResult, RoutineDetails,
    RoutineEdit, RoutineInfo, RoutineKind, RowInsert, RowUpdate, SavedBackup, SavedQuery,
    SavedTransfer, SequenceInfo, ServerSecurableGrant, TableScript, TableStatus, TlsMode,
    TunnelAuth, TunnelKind, TunnelLayer, UserAccount, UserDetails, UserEdit, UserEditSection,
    UserEditorSpec, UserMapping, ViewEdit,
};
use rustgrid_export::ExportFormat;

use self::user::UserScope;
use crate::form::{ConnectionForm, FORM_FIELDS, FormField};
use crate::list_select::{ListSelection, MarqueeDrag, SelectMode, rects_intersect, selection_mode};
use crate::runtime::Runtime;
use crate::session::{
    BatchQuery, BatchResult, BatchTarget, BatchTargetState, Category, CategoryExpansion, CellRange,
    CellSelection, ConnectionNode, ConnectionStatus, DatabaseNode, EditAction, GridFieldLayout,
    GridState, Loadable, QueryResultPlan, QueryResultSummary, QueryTab, RoutineTab,
    RoutineTabState, RunEntry, RunScope, SortRule, ViewExplainTab, ViewTab, ViewTabState,
    compute_column_widths, page_column_widths,
};
use crate::sql::{self, SqlToken};
use crate::theme::{ConnectionColor, Theme};

// The in-place date/time picker is built from gpui-kit: the calendar supplies the date half
// (day/month/year views, navigation, selection and localization) and the `TimeField` the time
// half (segmented hours/minutes/seconds with keyboard editing).
use gpui_kit::component::Sizable;
use gpui_kit::component::calendar::CalendarState;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::time_field::{TimeField, TimeFieldState, TimePrecision};
use gpui_kit::component::{ResizableState, h_resizable, resizable_panel};

use ui::{
    ButtonKind, ColumnGrid, ComboBox, ComboOption, DetailColumns, DetailScroll, DetailSort,
    SortKey, TextInput, TextInputOptions, ViewMode, checkbox_box, main_separator, picker_date,
    picker_time, scrollbar_fractions, scrollbar_thumb, toolbar_separator,
};

/// The application identifier every window reports to the platform.
///
/// Wayland's `xdg_toplevel.set_app_id` (and X11's `WM_CLASS`) is what GNOME matches a window
/// against a `.desktop` file, so without it the shell groups the window under a generic
/// "Unknown" app and paints the default gear icon. It matches the `StartupWMClass` that desktop
/// entries use for the app.
pub(crate) const WINDOW_APP_ID: &str = "RustGrid";

// Cell-navigation actions for the in-place grid editor. gpui-kit's `Root` binds `tab`/`shift-tab`
// to focus traversal in the `"Root"` context, and key bindings run before `on_key_down`; binding
// the same keys in a deeper context (the editing cell) takes precedence and moves the editor.
// Up/Down are additionally bound to `GridCell > Input` because the kit's own `MoveUp`/`MoveDown`
// handlers consume those keys for a single-line field without propagating.
gpui::actions!(grid, [NextCell, PrevCell, MoveCellUp, MoveCellDown]);

// The row form's own commands. Ctrl+S is bound in the form's `RowForm` context (an ancestor of
// the field inputs), so it saves through the grid while a form field holds focus — the grid's own
// `on_key_down` never sees that keystroke.
gpui::actions!(rowform, [SaveRowForm]);

// Backup-list actions. `Root` binds `ctrl-c` to a copy action in the `"Root"` context, which
// would swallow the keystroke before `on_key_down`; binding our own actions in a deeper context
// (the backup list) takes precedence, like the grid's Tab binding above. `SelectAllBackups` lets
// Ctrl+A select every row, matching Explorer's list behavior.
gpui::actions!(
    backup,
    [
        CopyBackupFile,
        PasteBackupFile,
        RenameBackupFile,
        SelectAllBackups,
        BackupFocusSearch
    ]
);

// Saved-query file-list actions, mirroring the backup list's F2 / Ctrl+C / Ctrl+V / Ctrl+A
// handling.
gpui::actions!(
    queryfile,
    [
        CopyQueryFile,
        PasteQueryFile,
        RenameQueryFile,
        SelectAllQueries,
        QueryFocusSearch
    ]
);

// Users-list actions. Ctrl+F focuses its search box, like the other list pages.
gpui::actions!(userlist, [UserFocusSearch]);

// Transfer-configuration list actions: Enter opens the selected configuration, Delete deletes it
// and Ctrl+A selects every visible row, matching the other main-tab lists.
gpui::actions!(
    transferlist,
    [OpenTransferConfig, DeleteTransferConfig, SelectAllTransfers]
);

// Query-editor actions. The editor's own undo/redo bindings handle Ctrl+Z; `RunQuery` and
// `RunSelectedQuery` are the 运行 / 运行已选 pair (their keystrokes come from the settings,
// Navicat's Ctrl+R / Ctrl+Shift+R by default), and `SaveQuery` from Ctrl+S. `AcceptCompletion` lets Tab
// confirm the completion popup exactly like Enter does (the kit only handles Enter).
// `SelectAllOccurrences` (Ctrl+Shift+L) puts a cursor on every occurrence of the current word or
// selection, using gpui-kit 0.7.3's `InputState::add_selection`; `ShowCompletions` (Ctrl+Space) is
// the kit's editor action for requesting the completion menu on demand.
gpui::actions!(
    queryeditor,
    [
        RunQuery,
        RunSelectedQuery,
        SaveQuery,
        SaveQueryAs,
        AcceptCompletion,
        SelectAllOccurrences,
        ToggleComment,
        DuplicateLines,
        SwapLineUp,
        MoveLinesUp,
        MoveLinesDown
    ]
);

// Workspace-wide commands, handled on the main window's root (`WORKSPACE_CONTEXT`), so they work
// from any pane.
gpui::actions!(
    workspace,
    [
        NewQueryTab,
        CloseActiveTab,
        CloseOtherTabs,
        CloseAllTabs,
        NextTab,
        PrevTab,
        RefreshPage,
        Quit
    ]
);

/// The keymap's marker for a workspace-wide command: bound with no key context, so it fires
/// whatever has focus (or nothing), and handled at app level (`AppView::new`).
const WORKSPACE_CONTEXT: &str = "Workspace";

// The native OS application menu's own actions (see `build_app_menus`). `OpenAboutMenu` and
// `OpenSettingsMenu` have no keystroke of their own — the menu is their only way to fire — while
// the menu's Quit item reuses the workspace's `Quit` action, so ⌘Q works from the menu too.
gpui::actions!(appmenu, [OpenAboutMenu, OpenSettingsMenu]);

/// The native OS application menu: without it macOS shows a bare "RustGrid" menu with nothing in
/// it (no About, no ⌘Q), since gpui never populates one on its own. One menu, named after the
/// app, holds the three items every desktop app is expected to offer.
fn build_app_menus() -> Vec<Menu> {
    let app_name = t!("app.title").to_string();
    vec![Menu::new(app_name.clone()).items(vec![
        MenuItem::action(
            t!("menu.about", app = app_name.clone()).to_string(),
            OpenAboutMenu,
        ),
        MenuItem::separator(),
        MenuItem::action(t!("menu.options").to_string(), OpenSettingsMenu),
        MenuItem::separator(),
        MenuItem::action(t!("menu.quit", app = app_name).to_string(), Quit),
    ])]
}

/// The main content pane's key context (below the workspace commands and above a page's own list
/// or grid contexts). F5 refreshes the current page from here; a focused grid's deeper
/// `GRID_CONTEXT` binding still wins.
const PAGE_CONTEXT: &str = "Page";

// Table-grid keyboard commands (the arrow keys stay on the grid's `on_key_down`). Shift variants
// extend the selection.
gpui::actions!(
    gridnav,
    [
        GridRefresh,
        GridInsertRow,
        GridDuplicateRow,
        GridEditValue,
        GridDesign,
        GridPageUp,
        GridPageDown,
        GridSelectPageUp,
        GridSelectPageDown,
        GridRowStart,
        GridRowEnd,
        GridFirstCell,
        GridLastCell,
        GridNextCell,
        GridPrevCell,
        GridFind,
        GridFindNext,
        GridFindPrev,
        GridFields
    ]
);

/// Key context on the table grid (the in-place cell editor sits deeper, in `GridCell`, so its
/// own Tab / Home / End keep working while a cell is being edited).
const GRID_CONTEXT: &str = "TableGrid";

/// Key context on the info pane's row form, so its commands (Ctrl+S saves) fire while one of its
/// text fields holds focus.
const ROW_FORM_CONTEXT: &str = "RowForm";

// The grid status bar's selectable SQL line. `Root` binds `ctrl-c` (copy) and `ctrl-a`
// (select-all), which would otherwise consume the keystroke before the line sees it; binding our
// own actions in a deeper context takes precedence, like the backup list above.
gpui::actions!(gridstatus, [CopyStatusSql, SelectAllStatusSql]);

// The table designer's own actions: 保存 from Ctrl+S, and Tab / Shift+Tab walking the fields grid's
// cells (`Root` binds `tab` to `focus_next`, and a bound keystroke never reaches an element's own
// `on_key_down`, so the grid claims it the same way the data grid does).
gpui::actions!(
    designer,
    [
        SaveDesign,
        UndoDesign,
        NextDesignerCell,
        PrevDesignerCell,
        DesignerRowUp,
        DesignerRowDown,
        DesignerSelectAll,
        DesignerCopy,
        DesignerPaste,
        DesignerFind,
        DesignerInsertRow,
        DesignerDeleteRows,
        DesignerMoveUp,
        DesignerMoveDown,
        DesignerDetails
    ]
);

// Connection-tree keyboard navigation (see `sidebar.rs`). They are keymap commands, so every key is
// rebindable; typing a name to jump to it stays on the tree's `on_key_down`.
gpui::actions!(
    tree,
    [
        TreeUp,
        TreeDown,
        TreePageUp,
        TreePageDown,
        TreeHome,
        TreeEnd,
        TreeExpand,
        TreeCollapse,
        TreeOpen,
        TreeDesign,
        TreeRename,
        TreeCopy,
        TreePaste,
        TreeDelete,
        TreeSelectAll,
        TreeFocusSearch
    ]
);

/// Key context applied to the connection tree's scroll area, for its navigation commands. The
/// in-place rename editor sits deeper (`ConnectionTree > Input`), so its own keys win while it is
/// open.
const TREE_CONTEXT: &str = "ConnectionTree";

// Object-list (Tables / Views / Functions pane) keyboard navigation (see `objects.rs`), in both
// the 详细列表 and the column-major 平铺网格 layouts. Keymap commands, like the tree's.
gpui::actions!(
    objectlist,
    [
        ObjectUp,
        ObjectDown,
        ObjectLeft,
        ObjectRight,
        ObjectPageUp,
        ObjectPageDown,
        ObjectHome,
        ObjectEnd,
        ObjectOpen,
        ObjectDesign,
        ObjectNew,
        ObjectRename,
        ObjectCopy,
        ObjectPaste,
        ObjectDelete,
        ObjectSelectAll,
        ObjectFocusSearch
    ]
);

/// Key context applied to the object list, for its navigation commands.
const OBJECT_LIST_CONTEXT: &str = "ObjectList";

/// How long keyboard navigation waits after the last move before it refreshes the rest of the app
/// (info pane, toolbar). Holding an arrow key then only redraws the list itself, like VS Code,
/// which fires its expensive selection events only once the focus settles.
const NAV_SETTLE: std::time::Duration = std::time::Duration::from_millis(150);

/// Key context applied to the table designer, so Ctrl+S saves it and Tab walks its cells while the
/// designer (or one of its cell editors) holds focus.
const DESIGNER_CONTEXT: &str = "TableDesigner";

/// Key context applied to a designer cell that owns the in-place editor.
const DESIGNER_CELL_CONTEXT: &str = "TableDesignerCell";

/// The designer cell editor's own `Input` context, for bindings that must outrank the kit's
/// text-input `MoveUp`/`MoveDown` (up/down move the selected row, like the table grid).
const DESIGNER_CELL_INPUT_CONTEXT: &str = "TableDesignerCell > Input";

/// Key context applied to the cell that owns the in-place editor.
const GRID_CELL_CONTEXT: &str = "GridCell";

/// The in-place editor's own `Input` context as seen from the editing cell, for key bindings that
/// must outrank the kit's text-input bindings (up/down cell movement).
const GRID_CELL_INPUT_CONTEXT: &str = "GridCell > Input";

/// Key context applied to the backup list, so F2 / Ctrl+C / Ctrl+V reach it.
const BACKUP_LIST_CONTEXT: &str = "BackupList";

/// Key context applied to the saved-query file list.
const QUERY_LIST_CONTEXT: &str = "QueryList";

/// Key context applied to the Users main tab's list, so Ctrl+F reaches its search box.
const USER_LIST_CONTEXT: &str = "UserList";

/// Key context applied to the Transfer main tab's saved-configuration list.
const TRANSFER_LIST_CONTEXT: &str = "TransferList";

/// Key context applied to the grid status bar's selectable SQL line, so Ctrl+C / Ctrl+A reach it
/// instead of the `Root` context's copy/select-all.
const GRID_STATUS_CONTEXT: &str = "GridStatus";

/// Key context applied to the SQL query editor, so Ctrl+Z / Ctrl+Y / Ctrl+S reach it.
const QUERY_EDITOR_CONTEXT: &str = "QueryEditor";

/// The editor's own `Input` context as seen from the query editor, for key bindings that must tie
/// with the kit's text-input bindings and outrank them (later bindings win at equal depth).
const QUERY_EDITOR_INPUT_CONTEXT: &str = "QueryEditor > Input";

/// The stable settings key for the Queries tab's remembered list layout.
pub(super) const VIEW_PAGE_QUERIES: &str = "queries";

/// The stable settings key for the Users tab's remembered list layout.
pub(super) const VIEW_PAGE_USERS: &str = "users";

/// The stable settings key for the Backup tab's remembered list layout.
pub(super) const VIEW_PAGE_BACKUPS: &str = "backups";
/// The 传输 page's own list layout key.
pub(super) const VIEW_PAGE_TRANSFERS: &str = "transfers";

/// The stable settings key for the Tables object list's remembered layout.
pub(super) const VIEW_PAGE_TABLES: &str = "tables";

/// The stable settings key for the Views object list's remembered layout.
pub(super) const VIEW_PAGE_VIEWS: &str = "views";

/// The stable settings key for the Functions object list's remembered layout.
pub(super) const VIEW_PAGE_FUNCTIONS: &str = "functions";

/// The stable settings key for the Sequences object list's remembered layout.
pub(super) const VIEW_PAGE_SEQUENCES: &str = "sequences";

/// The ten text inputs of the connection form, created when the form opens. Order follows
/// [`FORM_FIELDS`] so `FormField as usize` indexes the array.
struct FormInputs {
    fields: [Entity<TextInput>; 10],
}

impl FormInputs {
    fn get(&self, field: FormField) -> &Entity<TextInput> {
        &self.fields[field as usize]
    }
}

/// Build one connection-form field. Edits write straight into `ConnectionForm` so the dialog
/// title and the save/test paths always see the latest text without reading the entity back
/// (which would re-enter a borrowed entity during the change callback).
fn make_form_input(
    theme: Theme,
    value: String,
    masked: bool,
    field: FormField,
    app: &WeakEntity<AppView>,
    cx: &mut Context<'_, AppView>,
) -> Entity<TextInput> {
    let change = app.clone();
    let submit = app.clone();
    let tab = app.clone();
    cx.new(move |cx| {
        TextInput::new(
            theme,
            value,
            TextInputOptions {
                masked,
                placeholder: form_field_placeholder(field).into(),
                size: Some(gpui_kit::component::Size::Medium),
                text_size: Some(13.0),
                accepts: None,
                ..Default::default()
            },
            cx,
        )
        .on_change(Rc::new(move |text, _window, cx| {
            let _ = change.update(cx, |app, cx| app.set_form_field(field, text, cx));
        }))
        .on_submit(Rc::new(move |_window, cx| {
            let _ = submit.update(cx, |app, cx| app.save_form(cx));
        }))
        .on_tab(Rc::new(move |shift, window, cx| {
            let _ = tab.update(cx, |app, cx| {
                if let Some(handle) = app.form_neighbor(field, shift, cx) {
                    window.focus(&handle, cx);
                }
            });
        }))
    })
}

/// The placeholder of one connection-form field.
fn form_field_placeholder(field: FormField) -> String {
    match field {
        FormField::Name => t!("form.alias_placeholder").to_string(),
        FormField::Password => t!("form.password_placeholder").to_string(),
        FormField::Database => t!("form.database_placeholder").to_string(),
        FormField::Host
        | FormField::Port
        | FormField::Username
        | FormField::OdbcDriver
        | FormField::OdbcDsn
        | FormField::OdbcConnectionString
        | FormField::OdbcEngine => String::new(),
    }
}

struct PasswordPrompt {
    index: usize,
    input: Entity<TextInput>,
    password: String,
    save_password: bool,
}

/// State of the "save query" dialog: the tab being saved, its (editable) name, the chosen save
/// location, and an inline validation error.
struct SaveQueryDialog {
    /// Index into `AppView::queries` of the tab being saved.
    tab_index: usize,
    name: String,
    /// The selected connection, indexed into `AppView::connections`.
    connection_index: Option<usize>,
    /// The connection-tree group a group query is saved under. When set, the dialog shows the
    /// group instead of the connection/database pickers.
    group_id: Option<u64>,
    /// The active workspace folder, or `None` for the regular connection/database location.
    workspace_id: Option<String>,
    database: String,
    /// The schema to file the query under, when the query's run target has one selected.
    schema: Option<String>,
    overwrite_confirmed: bool,
    error: Option<String>,
}

/// State of the "new table" name prompt, shown when saving a brand-new table designer.
struct CreateTableDialog {
    /// `TableDesignView::id` of the designer that requested the name.
    design_id: u64,
    name: String,
    error: Option<String>,
}

/// State of the "copy table" name prompt: the source table, whether rows are copied, and the
/// editable destination name.
struct CopyTableDialog {
    connection_index: usize,
    database_index: usize,
    source: String,
    include_data: bool,
    name: String,
    error: Option<String>,
}

/// Pending confirmation for a multi-table Ctrl+V paste.
struct CopyTablesConfirm {
    connection_index: usize,
    database_index: usize,
    names: Vec<String>,
    include_data: bool,
}

/// The 新建/设计集合 dialog (document-store engines).
struct CollectionDialog {
    connection_index: usize,
    database_index: usize,
    /// `None` when creating a collection; the collection's current name when editing.
    original: Option<String>,
    name: String,
    validator: String,
    validation_level: String,
    validation_action: String,
    /// The existing definition is still loading (edit mode).
    loading: bool,
    /// The existing definition loaded successfully, so saving cannot overwrite it with blanks.
    loaded: bool,
    saving: bool,
    error: Option<String>,
}

/// The Redis "新建键" modal (the prototype's `modalNewKey`).
struct NewKeyDialog {
    connection_index: usize,
    database_index: usize,
    name: String,
    /// `string` / `hash` / `list` / `set` / `zset` / `stream`.
    kind: String,
    ttl: String,
    /// The key's content (`string`/`list`/`set`), or the value half of a `hash`/`stream` entry.
    value: String,
    /// The field name of a `hash`/`stream` entry, or a sorted set's member.
    field: String,
    /// A sorted set member's score.
    score: String,
    error: Option<String>,
    saving: bool,
}

/// The Redis "设置 TTL" modal (the prototype's `modalTtl`).
struct KeyTtlDialog {
    connection_index: usize,
    database_index: usize,
    key: String,
    ttl: String,
    error: Option<String>,
    saving: bool,
}

/// State of the "export connections" window: the checked connections, whether passwords are
/// included, and an inline validation/write error.
struct ConnectionExportDialog {
    /// Indices into `AppView::connections` that are checked for export.
    selected: BTreeSet<usize>,
    /// Whether each connection's stored password is written into the file.
    include_passwords: bool,
    /// The last validation/write error, shown inline.
    error: Option<String>,
}

/// Which tab of a backup dialog is showing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BackupDialogTab {
    Objects,
    Log,
}

/// One object row in a backup or restore dialog's object selection.
#[derive(Clone)]
struct BackupObjectEntry {
    kind: BackupObjectKind,
    name: String,
    selected: bool,
}

/// A backup file discovered under the config dir's `backups/` tree.
struct BackupFileInfo {
    path: std::path::PathBuf,
    /// The file stem, e.g. `20260919225552`.
    name: String,
    /// The `ConnectionProfile::id` whose folder holds the file.
    connection_id: String,
    /// The database folder holding the file.
    database: String,
    manifest: rustgrid_backup::BackupManifest,
    size: u64,
    modified: Option<std::time::SystemTime>,
}

/// Which entry of the backup list is selected.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BackupSelection {
    File(usize),
    Config(usize),
}

/// An in-app copy of a backup file, so Ctrl+C / Ctrl+V works like copying a file in Explorer.
/// Only the source path is held (the bytes are read on paste), keeping memory bounded.
#[derive(Clone)]
struct BackupClipboard {
    /// The file stem (without the extension) at copy time.
    name: String,
    /// The copied file's path.
    path: std::path::PathBuf,
}

/// An in-app copy of one or more tables, so Ctrl+C / Ctrl+V duplicates them in the same database
/// or pastes them into another database/connection/engine.
#[derive(Clone)]
struct TableClipboard {
    /// Source connection profile id (stable when connections are reordered).
    connection_id: String,
    database: String,
    /// Source schema for schema-aware engines; empty otherwise.
    schema: String,
    names: Vec<String>,
    /// Whether the copy includes rows; a pasted cross-database copy starts from this choice.
    include_data: bool,
}

/// A saved-query `.sql` file discovered under the config dir's `queries/` tree.
struct QueryFileInfo {
    path: std::path::PathBuf,
    /// The file stem, e.g. `清理库存`.
    name: String,
    /// The connection folder holding the file. Empty for a group query.
    connection_id: String,
    /// The connection-tree group a group query was saved under.
    group_id: Option<u64>,
    /// The workspace directory a query was saved under.
    workspace_id: Option<String>,
    /// The database folder holding the file. Empty for a group query.
    database: String,
    /// The schema folder holding the file, when the query was filed under one.
    schema: Option<String>,
    size: u64,
    created: Option<std::time::SystemTime>,
    modified: Option<std::time::SystemTime>,
}

/// A saved-query column the Queries 详细列表 can sort by.
#[derive(Clone, Copy, PartialEq, Eq)]
enum QuerySortColumn {
    Name,
    Connection,
    Database,
    Schema,
    Modified,
    Size,
}

/// The Queries list's sort: which column and whether descending.
#[derive(Clone, Copy)]
struct QuerySort {
    column: QuerySortColumn,
    descending: bool,
}

impl Default for QuerySort {
    fn default() -> Self {
        Self {
            column: QuerySortColumn::Name,
            descending: false,
        }
    }
}

/// An in-app copy of a query file, so Ctrl+C / Ctrl+V works like copying a file in Explorer.
#[derive(Clone)]
struct QueryClipboard {
    /// The file stem (without the extension) at copy time.
    name: String,
    /// The copied file's path.
    path: std::path::PathBuf,
}

/// The in-place "rename query" editor, drawn in the row it started from.
struct QueryRenameEdit {
    /// Index into `AppView::query_files`.
    index: usize,
    old_name: String,
    new_name: String,
    input: Entity<TextInput>,
}

/// The in-place "rename backup" editor, drawn in the row it started from. `new_name` mirrors the
/// input's text so `submit_backup_rename` never reads the entity back during its change callback.
struct BackupRenameEdit {
    /// Which list entry is being renamed (a backup file or a saved configuration).
    target: BackupSelection,
    old_name: String,
    new_name: String,
    input: Entity<TextInput>,
}

/// State of the "New Backup" dialog.
struct NewBackupDialog {
    connection_index: usize,
    database: String,
    /// The schema the object list is scoped to on schema-qualified engines; `None` covers the
    /// whole database (the schema-less engines always use `None`).
    schema: Option<String>,
    tab: BackupDialogTab,
    objects: Vec<BackupObjectEntry>,
    /// The object list's search text and its box in the picker's toolbar.
    object_search: String,
    object_search_input: Option<Entity<TextInput>>,
    /// Name the configuration is saved under by the *Save* button.
    config_name: String,
    /// A saved configuration to apply to the object selection once it has finished loading.
    apply: Option<SavedBackup>,
    /// Whether the dialog is editing an existing saved configuration (drives the window title).
    /// Kept after `apply` is consumed so the title stays "Edit Backup".
    editing: bool,
    loading: bool,
    running: bool,
    /// Set by 停止 to abort the run loop early (checked between objects/rows).
    cancel: Arc<std::sync::atomic::AtomicBool>,
    /// Set by 暂停 and cleared by 继续; the run loop parks between objects while it is set.
    pause: Arc<std::sync::atomic::AtomicBool>,
    /// UI mirror of `pause`, so the footer shows 暂停 vs 继续 without reading the atomic.
    paused: bool,
    log: Vec<String>,
    /// Keeps the info log scrolled to the newest line while the operation runs.
    log_scroll: ScrollHandle,
    /// Progress counters for the run's summary.
    total: usize,
    success: usize,
    failed: usize,
    /// Records: the planned total (0 when unknown, e.g. a backup) and processed so far.
    rows_total: usize,
    rows_done: usize,
    /// When the run started, and its final elapsed time.
    started: Option<std::time::Instant>,
    elapsed: Option<std::time::Duration>,
    error: Option<String>,
    /// Set after the Save button writes the configuration, so the footer can confirm it. Cleared
    /// when the name or the object selection changes, or a run starts.
    config_saved: bool,
    /// The name and per-object selection the dialog opened with (after a saved configuration was
    /// applied), aligned with `objects`. The footer's 保存 stays disabled while both still match,
    /// so it only lights up once there is something to save.
    baseline: Option<(String, Vec<bool>)>,
}

/// State of the "Restore Backup" dialog.
struct RestoreBackupDialog {
    /// Index into `AppView::backup_files`.
    file_index: usize,
    connection_index: Option<usize>,
    database: String,
    tab: BackupDialogTab,
    objects: Vec<BackupObjectEntry>,
    /// The object list's search text and its box in the picker's toolbar.
    object_search: String,
    object_search_input: Option<Entity<TextInput>>,
    running: bool,
    /// Set by 停止 to abort the run loop early (checked between objects/rows).
    cancel: Arc<std::sync::atomic::AtomicBool>,
    log: Vec<String>,
    /// Keeps the info log scrolled to the newest line while the operation runs.
    log_scroll: ScrollHandle,
    /// Progress counters for the run's summary.
    total: usize,
    success: usize,
    failed: usize,
    /// Records: the planned total (sum of the manifest's row counts) and processed so far.
    rows_total: usize,
    rows_done: usize,
    /// When the run started, and its final elapsed time.
    started: Option<std::time::Instant>,
    elapsed: Option<std::time::Duration>,
    error: Option<String>,
}

/// State of the "Extract SQL" dialog (mirrors the restore dialog, plus the chosen output file).
struct ExtractSqlDialog {
    /// Index into `AppView::backup_files`.
    file_index: usize,
    tab: BackupDialogTab,
    objects: Vec<BackupObjectEntry>,
    /// The object list's search text and its box in the picker's toolbar.
    object_search: String,
    object_search_input: Option<Entity<TextInput>>,
    /// The `.sql` file the extract writes to, chosen through the system save dialog.
    output_path: Option<std::path::PathBuf>,
    running: bool,
    /// Set by 停止 to abort the run loop early (checked between objects).
    cancel: Arc<std::sync::atomic::AtomicBool>,
    log: Vec<String>,
    /// Keeps the info log scrolled to the newest line while the operation runs.
    log_scroll: ScrollHandle,
    /// Progress counters for the run's summary.
    total: usize,
    success: usize,
    failed: usize,
    /// Records: the planned total (sum of the manifest's row counts) and processed so far.
    rows_total: usize,
    rows_done: usize,
    /// When the run started, and its final elapsed time.
    started: Option<std::time::Instant>,
    elapsed: Option<std::time::Duration>,
    error: Option<String>,
}

/// Which parts of a database a *Dump SQL File* writes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DumpMode {
    /// Both the object `CREATE` DDL and the table data.
    StructureAndData,
    /// Only the object `CREATE` DDL.
    Structure,
    /// Only the table data (`INSERT` statements).
    Data,
}

impl DumpMode {
    fn includes_structure(self) -> bool {
        matches!(self, DumpMode::StructureAndData | DumpMode::Structure)
    }

    fn includes_data(self) -> bool {
        matches!(self, DumpMode::StructureAndData | DumpMode::Data)
    }
}

/// State of the "Dump SQL File" dialog: an object-selection page (tables/views/routines/events of
/// the clicked database or schema, mirroring the backup's Extract SQL window) followed by the same
/// async log/progress view as the other backup dialogs.
struct DumpSqlDialog {
    connection_index: usize,
    database_index: usize,
    /// The schema a schema menu's dump writes. `None` dumps the whole database.
    schema: Option<String>,
    /// The objects a table/view menu's dump is scoped to. `None` dumps the whole database.
    preset_objects: Option<Vec<(BackupObjectKind, String)>>,
    mode: DumpMode,
    /// The objects listed on the dialog's 对象选择 page, all selected when it opens.
    objects: Vec<BackupObjectEntry>,
    /// The object list's search text and its box in the picker's toolbar.
    object_search: String,
    object_search_input: Option<Entity<TextInput>>,
    /// Whether the object list is still being read from the server.
    loading: bool,
    tab: BackupDialogTab,
    /// The `.sql` file the dump writes to, chosen when the dump starts.
    output_path: Option<std::path::PathBuf>,
    running: bool,
    /// Set by 停止 to abort the run loop early (checked between objects/rows).
    cancel: Arc<std::sync::atomic::AtomicBool>,
    log: Vec<String>,
    /// Keeps the info log scrolled to the newest line while the operation runs.
    log_scroll: ScrollHandle,
    /// Progress counters for the run's summary.
    total: usize,
    success: usize,
    failed: usize,
    rows_total: usize,
    rows_done: usize,
    started: Option<std::time::Instant>,
    elapsed: Option<std::time::Duration>,
    error: Option<String>,
}

/// The encodings offered by the Run SQL File dialog's 编码 dropdown, paired with the
/// `encoding_rs` codec used to decode the script.
struct RunSqlEncoding {
    /// The label shown in the dropdown, e.g. `65001 (UTF-8)`.
    label: &'static str,
    encoding: &'static encoding_rs::Encoding,
}

/// The script encodings the Run SQL File dialog offers, in display order. UTF-8 is the default.
const RUN_SQL_ENCODINGS: [RunSqlEncoding; 6] = [
    RunSqlEncoding {
        label: "65001 (UTF-8)",
        encoding: encoding_rs::UTF_8,
    },
    RunSqlEncoding {
        label: "936 (GBK)",
        encoding: encoding_rs::GBK,
    },
    RunSqlEncoding {
        label: "54936 (GB18030)",
        encoding: encoding_rs::GB18030,
    },
    RunSqlEncoding {
        label: "950 (Big5)",
        encoding: encoding_rs::BIG5,
    },
    RunSqlEncoding {
        label: "932 (Shift-JIS)",
        encoding: encoding_rs::SHIFT_JIS,
    },
    RunSqlEncoding {
        label: "1252 (Windows-1252)",
        encoding: encoding_rs::WINDOWS_1252,
    },
];

/// State of the "Run SQL File" dialog: run a `.sql` script against a connection/database one
/// statement at a time, with a log and per-statement progress.
struct RunSqlDialog {
    connection_index: usize,
    database_index: usize,
    /// The schema the script runs under, for schema-qualified engines; empty otherwise.
    schema: String,
    /// The chosen script file.
    file_path: Option<std::path::PathBuf>,
    /// The index into [`RUN_SQL_ENCODINGS`] of the chosen encoding.
    encoding: usize,
    /// Whether a failing statement is logged and skipped rather than aborting the run.
    continue_on_error: bool,
    tab: BackupDialogTab,
    running: bool,
    /// Set by 停止 to abort the run loop early (checked between statements).
    cancel: Arc<std::sync::atomic::AtomicBool>,
    log: Vec<String>,
    /// Keeps the info log scrolled to the newest line while the operation runs.
    log_scroll: ScrollHandle,
    /// The number of statements the script split into (查询).
    total: usize,
    success: usize,
    failed: usize,
    /// The total number of rows the statements affected (记录).
    records: usize,
    started: Option<std::time::Instant>,
    elapsed: Option<std::time::Duration>,
    error: Option<String>,
    /// The dialog's 文件 field, built when the dialog opens.
    file_input: Option<Entity<TextInput>>,
    /// The dialog's 编码 dropdown, built when the dialog opens.
    encoding_combo: Option<Entity<ComboBox>>,
}

/// Which page of the export wizard (P1..P4) is showing. P4 merges Navicat's options page with the
/// run/log page, so the wizard is four steps.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExportStep {
    Format,
    Tables,
    Fields,
    Options,
}

impl ExportStep {
    /// The 1-based page number and the total, for the page heading.
    fn index(self) -> (usize, usize) {
        match self {
            ExportStep::Format => (1, 4),
            ExportStep::Tables => (2, 4),
            ExportStep::Fields => (3, 4),
            ExportStep::Options => (4, 4),
        }
    }
}

/// One table row of the export wizard's P2 list.
struct ExportTablePlan {
    name: String,
    selected: bool,
    /// The full output path for this table.
    path: String,
}

/// One table's resolved export run: the output path, the selected columns (names and engine types),
/// the primary-key ordering used for paged reads, and — when the source was a grid page or a query
/// result — the rows already in memory instead of a server read.
struct ExportPlan {
    name: String,
    path: String,
    columns: Vec<String>,
    column_types: Vec<String>,
    order_by: Vec<rustgrid_core::SortColumn>,
    snapshot: Option<ExportSnapshot>,
}

/// The P3 field selection of one table.
struct ExportFields {
    /// Every column of the table, in catalog order.
    columns: Vec<String>,
    /// Column engine types, parallel to `columns`; the Oracle `.sql` writer wraps temporal values.
    data_types: Vec<String>,
    /// Whether each column is exported; parallel to `columns`.
    selected: Vec<bool>,
    /// The table's primary-key columns, used to order the export's paged reads.
    primary_key: Vec<String>,
    loading: bool,
    error: Option<String>,
}

impl ExportFields {
    /// A freshly loaded table: every column selected.
    fn all(columns: Vec<rustgrid_core::ColumnInfo>) -> Self {
        let primary_key = columns
            .iter()
            .filter(|column| column.primary_key)
            .map(|column| column.name.clone())
            .collect();
        let data_types = columns
            .iter()
            .map(|column| column.data_type.clone())
            .collect();
        Self {
            selected: vec![true; columns.len()],
            columns: columns.into_iter().map(|column| column.name).collect(),
            data_types,
            primary_key,
            loading: false,
            error: None,
        }
    }

    /// The exported column names, in catalog order.
    fn selected_columns(&self) -> Vec<String> {
        self.columns
            .iter()
            .zip(&self.selected)
            .filter(|(_, selected)| **selected)
            .map(|(name, _)| name.clone())
            .collect()
    }

    /// The exported column types, parallel to [`Self::selected_columns`].
    fn selected_column_types(&self) -> Vec<String> {
        self.data_types
            .iter()
            .zip(&self.selected)
            .filter(|(_, selected)| **selected)
            .map(|(data_type, _)| data_type.clone())
            .collect()
    }

    fn all_selected(&self) -> bool {
        !self.selected.is_empty() && self.selected.iter().all(|value| *value)
    }
}

/// Rows already in hand for an export source — a table grid's current page, or one query result.
/// The wizard writes these straight to the file instead of paging the server again, so the
/// exported rows are exactly the ones the user was looking at (filtered, sorted, current page).
#[derive(Clone)]
struct ExportSnapshot {
    /// The source name, used in P2/P3 and as the default file stem.
    name: String,
    columns: Vec<ColumnInfo>,
    rows: Arc<Vec<Vec<CellValue>>>,
}

/// The 导出 confirmation shown before the wizard opens: a table grid chooses between the whole
/// table and the rows currently on screen; a query tab chooses one or more result sets.
struct ExportChoice {
    message: String,
    /// The choice labels, in order.
    options: Vec<String>,
    /// One flag per option. Single-select choices keep exactly one true; the query-result choice
    /// is a multi-select and may have several.
    selected: Vec<bool>,
    /// Whether the options are a multi-select dropdown (query results) instead of a radio list.
    multiple: bool,
    target: ExportChoiceTarget,
}

enum ExportChoiceTarget {
    TablePage {
        connection_index: usize,
        database_index: usize,
        table: String,
        page: ExportSnapshot,
    },
    QueryResults {
        connection_index: Option<usize>,
        database: String,
        dialect: DriverDialect,
        results: Vec<ExportSnapshot>,
    },
}

/// State of the "Export Wizard" window.
struct ExportWizard {
    connection_index: Option<usize>,
    /// The engine dialect (for `.sql` identifier quoting); kept even when no live connection is
    /// needed because every source is an in-memory [`ExportSnapshot`].
    dialect: DriverDialect,
    database: String,
    step: ExportStep,
    format: ExportFormat,
    /// The directory new output paths default into; editable on P2.
    output_dir: String,
    tables: Vec<ExportTablePlan>,
    /// P3's available fields per selected table, keyed by table name.
    fields: BTreeMap<String, ExportFields>,
    /// In-memory sources, keyed by the same name as `tables`. A table without an entry is paged
    /// from the server while the export runs.
    snapshots: BTreeMap<String, ExportSnapshot>,
    /// Preferred field order per table (a grid's display order when the export started there).
    /// Applied to the server's column list before the field-selection page shows it.
    field_orders: BTreeMap<String, Vec<String>>,
    /// Several result sets opened from one query tab. When the format is `.xlsx` they are written
    /// into one workbook, one sheet per result, instead of one file each.
    combined: bool,
    /// The table whose fields P3 shows, as an index into `tables`.
    field_table: usize,
    /// The P3 source-table dropdown (drawn only when more than one table is selected).
    field_combo: Option<Entity<ComboBox>>,
    /// The P2 output-directory field.
    dir_input: Option<Entity<TextInput>>,
    include_header: bool,
    continue_on_error: bool,
    running: bool,
    /// Set by 停止 to abort the run loop early (checked between tables/pages).
    cancel: Arc<std::sync::atomic::AtomicBool>,
    log: Vec<String>,
    log_scroll: ScrollHandle,
    rows_total: usize,
    rows_done: usize,
    started: Option<std::time::Instant>,
    elapsed: Option<std::time::Duration>,
    error: Option<String>,
}

/// The source kinds offered by the import wizard's first page: Excel workbooks (one table per
/// worksheet), and comma/tab delimited text (one table named after the file).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportFormat {
    Excel,
    Csv,
    Text,
}

impl ImportFormat {
    /// Every kind, in the order the wizard presents them.
    const ALL: [ImportFormat; 3] = [ImportFormat::Excel, ImportFormat::Csv, ImportFormat::Text];

    /// The i18n key for the kind's label.
    fn label_key(self) -> &'static str {
        match self {
            ImportFormat::Excel => "import.format.xlsx",
            ImportFormat::Csv => "import.format.csv",
            ImportFormat::Text => "import.format.txt",
        }
    }

    /// The reader this kind uses.
    fn source_kind(self) -> rustgrid_import::SourceKind {
        match self {
            ImportFormat::Excel => rustgrid_import::SourceKind::Excel,
            ImportFormat::Csv => rustgrid_import::SourceKind::Csv,
            ImportFormat::Text => rustgrid_import::SourceKind::Text,
        }
    }
}

/// Which page of the import wizard is showing: choose a kind (P1), pick the file and its target
/// tables (P2, Navicat's P2+P3 merged), map fields (P3), then run (P4).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportStep {
    Format,
    Source,
    Mapping,
    Run,
}

impl ImportStep {
    /// The 1-based page number and the total, for the page heading.
    fn index(self) -> (usize, usize) {
        match self {
            ImportStep::Format => (1, 4),
            ImportStep::Source => (2, 4),
            ImportStep::Mapping => (3, 4),
            ImportStep::Run => (4, 4),
        }
    }
}

/// One worksheet row of the import wizard's P2 list.
struct ImportSheetPlan {
    /// The worksheet name.
    name: String,
    /// Whether this sheet is imported.
    selected: bool,
    /// The destination table name, editable on P2.
    target: String,
    /// Whether the destination table is created before inserting (auto-set when no table with the
    /// sheet's name exists).
    create: bool,
    /// The editable destination-table field.
    target_input: Option<Entity<TextInput>>,
}

/// The loaded source/destination columns and rows of one worksheet, shared by the mapping page and
/// the run.
struct ImportSheetFields {
    /// The worksheet's column names, in order.
    source: Vec<String>,
    /// The worksheet's data rows, read once when the sheet loads.
    rows: Vec<Vec<Option<String>>>,
    /// Every destination column: the existing table's columns, or the source names for a table the
    /// wizard creates.
    target_columns: Vec<String>,
    /// The destination column's type, parallel to `target_columns`, used to normalise date/time
    /// values before insert.
    target_types: Vec<String>,
    /// For a table the wizard creates, the editable column definitions (parallel to
    /// `target_columns`, in the target engine's types). Empty for an existing table.
    create_columns: Vec<ColumnDef>,
    /// Whether this sheet's fields were loaded for a table the wizard creates, so the mapping page
    /// offers type selection.
    create: bool,
    /// The destination column each source column maps to; parallel to `source`. Empty means the
    /// source column is not imported.
    mapped: Vec<String>,
    /// The destination table's primary-key columns.
    primary_key: Vec<String>,
    loading: bool,
    error: Option<String>,
}

impl ImportSheetFields {
    fn loading() -> Self {
        Self {
            source: Vec::new(),
            rows: Vec::new(),
            target_columns: Vec::new(),
            target_types: Vec::new(),
            create_columns: Vec::new(),
            create: false,
            mapped: Vec::new(),
            primary_key: Vec::new(),
            loading: true,
            error: None,
        }
    }

    /// The `(source column index, destination column, destination type)` triples to import.
    fn mapping_columns(&self) -> Vec<(usize, String, String)> {
        self.mapped
            .iter()
            .enumerate()
            .filter(|(_, target)| !target.is_empty())
            .map(|(index, target)| {
                let data_type = self
                    .target_columns
                    .iter()
                    .position(|column| column == target)
                    .and_then(|position| self.target_types.get(position))
                    .cloned()
                    .unwrap_or_default();
                (index, target.clone(), data_type)
            })
            .collect()
    }
}

/// One row of the mapping page: a source column, its destination-column dropdown and — for a new
/// table — the destination type dropdown.
#[derive(Clone)]
struct ImportMappingRow {
    source: String,
    combo: Entity<ComboBox>,
    type_combo: Option<Entity<ComboBox>>,
}

/// State of the "Import Wizard" window.
struct ImportWizard {
    connection_index: usize,
    database_index: usize,
    database: String,
    /// The schema selected in the tree / object pane when the wizard was opened (schema-qualified
    /// engines only), so new tables and target matching stay in that schema instead of defaulting
    /// to the engine's first schema (e.g. PostgreSQL's `public`).
    schema: Option<String>,
    /// The target connection's SQL dialect: new-table column types are inferred in it.
    dialect: DriverDialect,
    /// The target connection's type list, offered by the mapping page's type dropdowns.
    column_types: Vec<String>,
    /// The target connection's designer shape (defaults such as string length for new types).
    designer: rustgrid_core::TableDesignerSpec,
    step: ImportStep,
    format: ImportFormat,
    /// The chosen source file, empty until picked.
    file: String,
    /// The source-file field on P2.
    file_input: Option<Entity<TextInput>>,
    /// One row per worksheet in the file.
    sheets: Vec<ImportSheetPlan>,
    /// Whether the chosen source file is being read (worksheet list loading).
    loading_sheets: bool,
    /// When the wizard was opened from a table grid, the destination table a single source table
    /// should default to (instead of the source name).
    target_table: Option<String>,
    /// The database's table names at load time, so a typed target can auto-toggle "create".
    existing_tables: Vec<String>,
    /// Loaded source/destination data per sheet, keyed by sheet name.
    fields: BTreeMap<String, ImportSheetFields>,
    /// The sheet whose mapping P3 shows, as an index into `sheets`.
    mapping_sheet: usize,
    /// The P3 source-sheet dropdown (drawn when more than one sheet is selected).
    sheet_combo: Option<Entity<ComboBox>>,
    /// The P3 destination-column dropdowns, keyed by sheet name and built for every selected sheet
    /// up front, so switching sheets never creates entities during a combo callback.
    mapping_rows: BTreeMap<String, Vec<ImportMappingRow>>,
    running: bool,
    /// Set by 停止 to abort the run loop early (checked between sheets/batches).
    cancel: Arc<std::sync::atomic::AtomicBool>,
    log: Vec<String>,
    log_scroll: ScrollHandle,
    rows_total: usize,
    rows_done: usize,
    imported_tables: usize,
    added: usize,
    updated: usize,
    deleted: usize,
    errors: usize,
    started: Option<std::time::Instant>,
    elapsed: Option<std::time::Duration>,
    error: Option<String>,
}

/// Which pane's row owns the in-place rename editor. The object list and the connection tree can
/// both list the same table, so the editor is drawn in exactly one of them.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RowPane {
    Objects,
    Tree,
}

/// Which flat list a marquee drag (or its row rectangles) belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MarqueeTarget {
    Users,
    Backups,
    Transfers,
    Queries,
    Objects,
}

/// The "rename table" in-place editor. `new_name` mirrors the input's text so `submit_rename`
/// never reads the entity back during its own change callback. `AppView` owns the state (both
/// panes render `input` in the row named by [`RowPane`]) so the two lists share one commit path.
struct RenameEdit {
    pane: RowPane,
    connection_index: usize,
    database_index: usize,
    old_name: String,
    new_name: String,
    input: Entity<TextInput>,
}

/// What a pane needs to draw the editor in the right row; `None` while the editor belongs to the
/// other pane.
#[derive(Clone)]
struct RenameRow {
    connection_index: usize,
    database_index: usize,
    old_name: String,
    input: Entity<TextInput>,
}

/// The in-place "rename group" editor, drawn in the group's tree row. `name` mirrors the input's
/// text so `submit_group_rename` never reads the entity back during its own change callback.
struct GroupRenameEdit {
    id: u64,
    name: String,
    input: Entity<TextInput>,
}

/// What is being dragged over the connection tree.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum TreeDragPayload {
    /// A connection, by profile id.
    Connection(String),
    /// A group, by id.
    Group(u64),
}

/// An in-progress drag of a connection-tree row (one row, or the whole multi-selection).
#[derive(Clone)]
pub(super) struct TreeDrag {
    /// The entries being dragged: a single row, or every row of the tree's multi-selection.
    pub(super) payloads: Vec<TreeDragPayload>,
    /// The current pointer position, in window space.
    pub(super) position: Point<Pixels>,
}

/// Build the masked password field for the password prompt. The plaintext mirrors into
/// `PasswordPrompt::password` so `submit_password` never reads the entity back during its own
/// change callback.
fn make_password_input(
    theme: Theme,
    app: &WeakEntity<AppView>,
    cx: &mut Context<'_, AppView>,
) -> Entity<TextInput> {
    let change = app.clone();
    let submit = app.clone();
    cx.new(move |cx| {
        TextInput::new(
            theme,
            "",
            TextInputOptions {
                masked: true,
                placeholder: SharedString::default(),
                accepts: None,
                ..Default::default()
            },
            cx,
        )
        .on_change(Rc::new(move |text, _window, cx| {
            let _ = change.update(cx, |app, cx| {
                if let Some(prompt) = app.password_prompt.as_mut() {
                    prompt.password = text.to_string();
                }
                cx.notify();
            });
        }))
        .on_submit(Rc::new(move |_window, cx| {
            let _ = submit.update(cx, |app, cx| app.submit_password(cx));
        }))
    })
}

/// Build the database-name field of the "new database" dialog.
fn make_db_name_input(
    theme: Theme,
    app: &WeakEntity<AppView>,
    cx: &mut Context<'_, AppView>,
) -> Entity<TextInput> {
    let change = app.clone();
    let submit = app.clone();
    cx.new(move |cx| {
        TextInput::new(theme, "", TextInputOptions::default(), cx)
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = change.update(cx, |app, cx| {
                    if let Some(DbDialog::Edit(form)) = app.db_dialog.as_mut()
                        && form.database_index.is_none()
                    {
                        form.name = text.to_string();
                    }
                    cx.notify();
                });
            }))
            .on_submit(Rc::new(move |_window, cx| {
                let _ = submit.update(cx, |app, cx| app.db_submit(cx));
            }))
            .on_cancel(Rc::new({
                let cancel = app.clone();
                move |_window, cx| {
                    let _ = cancel.update(cx, |app, cx| app.db_cancel(cx));
                }
            }))
    })
}

/// Build the first-collection field of the "new database" dialog (document stores: MongoDB creates
/// the database together with its first collection).
fn make_db_collection_input(
    theme: Theme,
    app: &WeakEntity<AppView>,
    cx: &mut Context<'_, AppView>,
) -> Entity<TextInput> {
    let change = app.clone();
    let submit = app.clone();
    let options = TextInputOptions {
        placeholder: t!("database.first_collection_placeholder")
            .to_string()
            .into(),
        ..TextInputOptions::default()
    };
    cx.new(move |cx| {
        TextInput::new(theme, "", options, cx)
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = change.update(cx, |app, cx| {
                    if let Some(DbDialog::Edit(form)) = app.db_dialog.as_mut()
                        && form.database_index.is_none()
                    {
                        form.first_collection = text.to_string();
                    }
                    cx.notify();
                });
            }))
            .on_submit(Rc::new(move |_window, cx| {
                let _ = submit.update(cx, |app, cx| app.db_submit(cx));
            }))
            .on_cancel(Rc::new({
                let cancel = app.clone();
                move |_window, cx| {
                    let _ = cancel.update(cx, |app, cx| app.db_cancel(cx));
                }
            }))
    })
}

/// Build the name field of the "new schema" dialog.
fn make_schema_name_input(
    theme: Theme,
    app: &WeakEntity<AppView>,
    cx: &mut Context<'_, AppView>,
) -> Entity<TextInput> {
    let change = app.clone();
    let submit = app.clone();
    let options = TextInputOptions {
        placeholder: t!("database.schema_name_placeholder").to_string().into(),
        ..Default::default()
    };
    cx.new(move |cx| {
        TextInput::new(theme, "", options, cx)
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = change.update(cx, |app, cx| app.schema_name_changed(text, cx));
            }))
            .on_submit(Rc::new(move |_window, cx| {
                let _ = submit.update(cx, |app, cx| app.schema_submit(cx));
            }))
            .on_cancel(Rc::new({
                let cancel = app.clone();
                move |_window, cx| {
                    let _ = cancel.update(cx, |app, cx| app.schema_cancel(cx));
                }
            }))
    })
}

/// Build the name field of the "new table" prompt, pre-filled with `initial`.
fn make_create_table_input(
    theme: Theme,
    initial: String,
    app: &WeakEntity<AppView>,
    cx: &mut Context<'_, AppView>,
) -> Entity<TextInput> {
    let change = app.clone();
    let submit = app.clone();
    cx.new(move |cx| {
        TextInput::new(theme, initial, TextInputOptions::default(), cx)
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = change.update(cx, |app, cx| {
                    if let Some(dialog) = app.create_table_dialog.as_mut() {
                        dialog.name = text.to_string();
                    }
                    cx.notify();
                });
            }))
            .on_submit(Rc::new(move |_window, cx| {
                let _ = submit.update(cx, |app, cx| app.submit_create_table(cx));
            }))
            .on_cancel(Rc::new({
                let cancel = app.clone();
                move |_window, cx| {
                    let _ = cancel.update(cx, |app, cx| {
                        app.create_table_dialog = None;
                        app.create_table_input = None;
                        cx.notify();
                    });
                }
            }))
    })
}

/// Build the destination-name field of the "copy table" prompt, pre-filled with `initial`.
fn make_copy_table_input(
    theme: Theme,
    initial: String,
    app: &WeakEntity<AppView>,
    cx: &mut Context<'_, AppView>,
) -> Entity<TextInput> {
    let change = app.clone();
    let submit = app.clone();
    cx.new(move |cx| {
        TextInput::new(theme, initial, TextInputOptions::default(), cx)
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = change.update(cx, |app, cx| {
                    if let Some(dialog) = app.copy_table_dialog.as_mut() {
                        dialog.name = text.to_string();
                        dialog.error = None;
                    }
                    cx.notify();
                });
            }))
            .on_submit(Rc::new(move |_window, cx| {
                let _ = submit.update(cx, |app, cx| app.submit_copy_table(cx));
            }))
            .on_cancel(Rc::new({
                let cancel = app.clone();
                move |_window, cx| {
                    let _ = cancel.update(cx, |app, cx| app.cancel_copy_table(cx));
                }
            }))
    })
}

enum TestStatus {
    Idle,
    Testing,
    Success,
    Failed(String),
}

#[derive(Clone, PartialEq, Eq)]
enum ContextTarget {
    Connection(usize),
    /// A connection group in the tree (新建连接 / 删除分组 / 重命名 / 刷新).
    Group {
        id: u64,
    },
    /// A multi-selection of connection and/or group rows in the tree (打开连接 / 关闭连接 /
    /// 导入连接 / 删除连接 / 刷新). Only shown when more than one row is selected.
    TreeSelection,
    /// The blank area of the connection tree (新建分组 / 刷新).
    TreeBlank,
    Database {
        connection_index: usize,
        database_index: usize,
    },
    /// A Redis namespace folder under a database (新建键 / 刷新). The key dialog starts with
    /// the folder's prefix in its name field.
    KeyNamespace {
        connection_index: usize,
        database_index: usize,
        namespace: String,
    },
    Table {
        connection_index: usize,
        database_index: usize,
        name: String,
        is_view: bool,
        /// Which pane the row was right-clicked in, so Rename edits the name in place there.
        pane: RowPane,
    },
    /// The Tables category node in the connection tree (新建表 / 导入向导 / 导出向导 / 刷新).
    TableCategory {
        connection_index: usize,
        database_index: usize,
        schema: Option<String>,
    },
    /// A non-Tables category node in the connection tree (刷新).
    ObjectCategory {
        connection_index: usize,
        database_index: usize,
        category: Category,
    },
    /// A stored routine in the connection tree's Functions category.
    Routine {
        connection_index: usize,
        database_index: usize,
        name: String,
        kind: RoutineKind,
    },
    /// A sequence in the connection tree's Sequences category or object list.
    Sequence {
        connection_index: usize,
        database_index: usize,
        name: String,
    },
    /// The query toolbar's Snippets menu, for the query tab at this index.
    QuerySnippets(usize),
    /// The Functions toolbar's "New" menu: pick a function or a procedure.
    NewRoutine {
        connection_index: usize,
        database_index: usize,
    },
    /// A schema node under a database (SQL Server).
    Schema {
        connection_index: usize,
        database_index: usize,
        schema: String,
    },
    /// A backup file in the Backup main tab's list.
    BackupFile {
        index: usize,
    },
    /// A saved backup profile in the Backup main tab's list.
    BackupConfig {
        index: usize,
    },
    /// A saved-query `.sql` file in the Queries main tab's list.
    QueryFile {
        index: usize,
    },
    /// A saved transfer configuration in the Transfer main tab's list.
    TransferConfig {
        index: usize,
    },
    /// The blank area of the Transfer main tab's list.
    TransferList,
    /// The blank area of the Backup main tab's list.
    BackupList,
    /// The blank area of the Queries main tab's list.
    QueryList,
    /// The Sync main tab's comparison list (right-click → 刷新).
    SyncList,
    /// The Users main tab's list (right-click → 刷新).
    UserList,
    /// A data/result grid (right-click → 筛选 / 删除记录 / 复制 / 复制为 INSERT / 粘贴 / 刷新).
    Grid {
        grid_id: u64,
        /// The cell under the pointer, when the click landed on one (not the gutter/blank area).
        cell: Option<(usize, usize)>,
    },
    /// A grid column header (right-click → 冻结列 / 取消冻结 / 隐藏列 / 刷新).
    GridHeader {
        grid_id: u64,
        column: usize,
    },
}

#[derive(Clone)]
struct ContextMenu {
    target: ContextTarget,
    position: Point<Pixels>,
}

/// A stable identity for an open tab (its grid / query / design id), so the opening order survives
/// the index shifts of closing other tabs.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum TabKey {
    Grid(u64),
    Query(u64),
    Design(u64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TabTarget {
    Grid(usize),
    Query(usize),
    Design(usize),
}

struct TabMenu {
    target: TabTarget,
    position: Point<Pixels>,
}

/// The window-space rectangles that keep an open submenu flyout (颜色, 管理分组, 转储 SQL 文件,
/// 导入连接) alive: the row that opened it and the flyout drawn beside that row.
///
/// A `popup_panel` occludes what is behind it, so the moment the pointer crosses from the trigger
/// row onto the flyout the row reports `hovered = false` — the row alone therefore cannot tell
/// "the pointer is on my flyout" from "the pointer left the menu", and the flyout used to stay up
/// until the whole menu was dismissed. Both rectangles together answer that question:
/// [`SubmenuZone::stays_open`] keeps the flyout up while the pointer is inside either one — they
/// abut, so the pair is one contiguous zone — and it closes as soon as the pointer leaves both.
#[derive(Clone, Copy, Default)]
struct SubmenuZone {
    /// The trigger row, recorded by a wrapper around it (a row's own bounds are not observable).
    row: Option<Bounds<Pixels>>,
    /// The flyout, the trigger row's last child, so its bounds are the ones that overflow the menu.
    flyout: Option<Bounds<Pixels>>,
}

impl SubmenuZone {
    /// Whether `position` is inside the trigger row or the flyout.
    fn contains(&self, position: &Point<Pixels>) -> bool {
        self.row.is_some_and(|bounds| bounds.contains(position))
            || self.flyout.is_some_and(|bounds| bounds.contains(position))
    }

    /// Whether the submenu stays open after its trigger row or its flyout reported `hovered`.
    /// Either element reports `false` while the pointer is on the other one (the flyout occludes
    /// the row), so the zone is what decides.
    fn stays_open(&self, hovered: bool, window: &Window) -> bool {
        hovered || self.contains(&window.mouse_position())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DbTab {
    General,
    Sql,
}

/// The editable fields shared by the "New Database" and "Edit Database" dialogs. `database_index`
/// is `None` while creating (so the name field is editable) and `Some` while editing an existing
/// database (name read-only, SQL preview shows the `ALTER`). The `original_*` fields hold the
/// engine-loaded values, so the SQL preview and the apply path can diff.
struct DatabaseForm {
    connection_index: usize,
    database_index: Option<usize>,
    name: String,
    original_charset: String,
    original_collation: String,
    original_owner: String,
    original_recovery_model: String,
    original_compatibility_level: String,
    charset: String,
    collation: String,
    owner: String,
    recovery_model: String,
    compatibility_level: String,
    /// The first collection a document store creates with the database (MongoDB). Only used while
    /// creating; relational engines leave it empty.
    first_collection: String,
    charsets: Vec<String>,
    collations: Vec<String>,
    owners: Vec<String>,
    /// Which fields the engine's `DatabaseEditorSpec` enables for this dialog.
    spec: DatabaseEditorSpec,
    tab: DbTab,
    loading: bool,
    error: Option<String>,
}

impl DatabaseForm {
    /// The current editable options, as the engine-agnostic model.
    fn options(&self) -> DatabaseOptions {
        DatabaseOptions {
            charset: self.charset.clone(),
            collation: self.collation.clone(),
            owner: self.owner.clone(),
            recovery_model: self.recovery_model.clone(),
            compatibility_level: self.compatibility_level.clone(),
            first_collection: self.first_collection.clone(),
        }
    }

    /// The engine-loaded options, as the engine-agnostic model.
    fn original_options(&self) -> DatabaseOptions {
        DatabaseOptions {
            charset: self.original_charset.clone(),
            collation: self.original_collation.clone(),
            owner: self.original_owner.clone(),
            recovery_model: self.original_recovery_model.clone(),
            compatibility_level: self.original_compatibility_level.clone(),
            ..Default::default()
        }
    }
}

enum DbDialog {
    Edit(Box<DatabaseForm>),
}

/// The "New Schema" dialog (SQL Server): a name field over one (connection, database) scope.
struct SchemaDialog {
    connection_index: usize,
    database_index: usize,
    name: String,
    submitting: bool,
    error: Option<String>,
}

/// The "Set Remark" dialog for one database row in the connection tree.
struct DatabaseRemarkDialog {
    connection_id: String,
    database_name: String,
    remark: String,
}

/// The Tables/Views object browser for one database. Owns its own list state and renders the
/// list body independently of `AppView`; the surrounding toolbar/search stays on `AppView`.
struct ObjectPane {
    app: WeakEntity<AppView>,
    connection_index: usize,
    database_index: usize,
    /// The schema the list is scoped to (SQL Server), or `None` for the whole database.
    schema: Option<String>,
    category: Category,
    /// Whether the connection is a key-value engine (Redis): the Tables list is a key list with
    /// type/TTL/memory columns and its grid defaults to the detailed layout.
    key_value: bool,
    selected: Option<String>,
    /// The kind of the selected routine, when `category` is [`Category::Functions`].
    selected_routine: Option<RoutineKind>,
    /// The column-major 平铺网格's horizontal scroll state.
    grid: ColumnGrid,
    /// The 详细列表's scroll state: rows scroll vertically, the header and rows together scroll
    /// horizontally.
    detail_scroll: DetailScroll,
    /// The Tables 详细列表's content-fitted / user-resized column widths.
    table_columns: Rc<RefCell<DetailColumns>>,
    /// The visible Tables/Views columns the widths in `table_columns` were fitted for; a layout
    /// change resets the per-column overrides so widths follow their new columns.
    table_columns_key: Vec<object_columns::ObjectDetailColumn>,
    /// The Functions 详细列表's content-fitted / user-resized column widths.
    routine_columns: Rc<RefCell<DetailColumns>>,
    /// The Sequences 详细列表's content-fitted / user-resized column widths.
    sequence_columns: Rc<RefCell<DetailColumns>>,
    /// The Tables/Views 详细列表's active sort (点击表头 column).
    table_sort: DetailSort,
    /// The Functions 详细列表's active sort.
    routine_sort: DetailSort,
    /// The Sequences 详细列表's active sort.
    sequence_sort: DetailSort,
    /// The visible row keys of the last render, in display order (Shift-extend / marquee base).
    visible_keys: Rc<Vec<String>>,
    /// The filtered/sorted object list and fitted column widths, rebuilt only when its inputs
    /// change (see `objects.rs::PreparedKey`).
    prepared: Option<objects::PreparedObjects>,
    /// Focus target for the list, so F2 reaches [`AppView::begin_rename_table`].
    focus: FocusHandle,
    theme: Theme,
    /// The layout of the last render, which decides what the arrow keys do.
    mode: ViewMode,
    /// The name typed so far to jump to an object, and when its last key arrived.
    typeahead: String,
    typeahead_at: Option<std::time::Instant>,
    /// Bumped by every keyboard move; the deferred info-pane / toolbar sync runs only for the
    /// latest.
    nav_generation: u64,
}

/// The tab strip above the content pane (Object / tables / queries). Owns its own horizontal
/// scroll state and renders independently; tab actions are dispatched to `AppView`.
struct TabBar {
    app: WeakEntity<AppView>,
    scroll: ScrollHandle,
    /// Whether the strip currently scrolls (the tabs no longer fit at their minimum width). Written
    /// by the strip's measurement canvas after each layout and read on the next render, which is
    /// when the ◀ / ▶ pagers are drawn.
    overflow: Rc<Cell<bool>>,
    /// The active tab on the last frame, so switching tabs (or opening one at the far end) scrolls
    /// the strip to reveal it.
    last_active_tab: Option<TabTarget>,
}

/// The left connection tree (connections -> databases -> categories -> tables). Owns the tree
/// selection and vertical scroll; renders from a lightweight snapshot of `AppView`'s
/// connections and dispatches tree actions back to `AppView`.
struct TreePane {
    app: WeakEntity<AppView>,
    scroll: ScrollHandle,
    selected: Option<String>,
    /// The selected table row (`connection_index`, `database_index`, name, is_view), so F2 knows
    /// what to rename. `None` when the selection is a connection/database/category row.
    selected_table: Option<(usize, usize, String, bool)>,
    /// A row the locate action asked to scroll to. The row may not be drawn yet (its database can
    /// still be loading), so the reveal is retried on each render until the row exists.
    pending_reveal: Option<String>,
    /// Bumped by every new reveal request and every manual scroll. Delayed reveal corrections
    /// capture the value and are dropped once it changes, so they never pull the viewport back
    /// after the user scrolled or selected another row.
    reveal_epoch: u64,
    /// The in-place rename editor to draw in the matching row this frame, if it belongs here.
    rename_row: Option<RenameRow>,
    /// Whether a connection-group rename editor is open somewhere in this tree. Typing then
    /// belongs to that editor, not to the tree's type-ahead.
    group_renaming: bool,
    /// Focus target for the tree, so F2 reaches [`AppView::begin_rename_table`].
    focus: FocusHandle,
    theme: Theme,
    /// The ids of the currently visible nodes, in draw order, for keyboard navigation.
    visible_ids: Vec<String>,
    /// The multi-selected connection/group row keys this frame, mirrored from `AppView` for row
    /// highlighting.
    selection: BTreeSet<String>,
    /// Every drawn row of the last frame, in draw order: what keyboard navigation walks (see
    /// `sidebar::NavRow`). Rebuilt each render from `nav_build`, which the row renderers fill.
    nav_rows: Vec<sidebar::NavRow>,
    nav_build: std::cell::RefCell<Vec<sidebar::NavRow>>,
    /// The nesting depth of the rows being drawn, for `NavRow::depth`.
    nav_depth: std::cell::Cell<usize>,
    /// Each drawn row's window-space bounds from the last prepaint, keyed by row id, so a
    /// keyboard move can scroll the selection into view.
    row_bounds: Rc<std::cell::RefCell<std::collections::HashMap<String, Bounds<Pixels>>>>,
    /// The inclusive-exclusive range of flat row indices the tree renders this frame. The tree
    /// keeps the full navigation metadata in `nav_rows`, but a connection with thousands of
    /// databases only builds elements (and layout nodes) for the rows around the viewport; the
    /// skipped rows are represented by fixed-height spacers (issue #139).
    visible_row_range: std::cell::Cell<(usize, usize)>,
    /// The name typed so far to jump to a row, and when its last key arrived.
    typeahead: String,
    typeahead_at: Option<std::time::Instant>,
    /// Whether the tree is currently filtered by the search box, so groups open and empty
    /// categories are skipped instead of the saved expansion being replayed.
    searching: bool,
    /// Whether a workspace filters the rendered connection snapshot. Persisted layout is never
    /// pruned; this only affects rows currently built for the sidebar.
    workspace_filtering: bool,
    /// The active search query (already folded by [`tree_search_query`]), so group rows can tell
    /// whether their own path matches instead of only surviving as the branch to a match.
    search_query: Option<String>,
    /// Branch expansion overrides recorded while the search filters the tree, keyed by row id.
    /// A search keeps matching branches open by default; toggling one records the user's choice
    /// here until the query changes, without touching the persisted tree expansion.
    search_expansion: BTreeMap<String, bool>,
    /// Bumped by every keyboard move; the deferred app-wide refresh runs only for the latest.
    nav_generation: u64,
}

/// The app-wide cell clipboard: the last block copied from any grid, with the SQL `NULL`s the OS
/// clipboard text cannot represent, plus the exact text written with it so a paste can tell our
/// own copy from an external one. Shared by every grid (`Rc`), so copying a record in one table
/// and pasting it in another keeps its `NULL`s.
#[derive(Default)]
struct GridClipboard {
    block: Option<Vec<Vec<Option<String>>>>,
    text: Option<String>,
}

/// Which displayed grid row a position holds: one of the loaded page's rows, or one of the
/// pending insert rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GridRow {
    Data(usize),
    Insert(usize),
}

/// A pending insert row and where it sits in the display order.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct PendingInsert {
    /// Column index -> staged value. `None` is an explicit SQL `NULL`; an absent entry leaves the
    /// column to its default.
    values: BTreeMap<usize, Option<String>>,
    /// The data row this row was cloned under (`复制行`); `None` appends after the whole page,
    /// which is where the "+" button's blank row goes.
    after: Option<usize>,
}

impl PendingInsert {
    /// A blank row appended after the page (the "+" button).
    fn appended() -> Self {
        Self {
            values: BTreeMap::new(),
            after: None,
        }
    }
}

/// The window-space bounds of every temporal filter value field, keyed by `(node path, slot)`.
type FilterDateAnchors = Rc<RefCell<BTreeMap<(Vec<usize>, u8), Bounds<Pixels>>>>;

/// A single open grid (a table page or a SQL result) as an isolated child view. Owns the grid
/// data (`GridState`) and every piece of interaction state (scroll handles, cell editor, date
/// picker, sort popup, page inputs), so grid-local interactions re-render only this view.
///
/// App-level overlays that must cover the whole window (delete confirmation, error dialog) stay
/// on `AppView`; this view asks for them through `WeakEntity<AppView>`.
struct GridView {
    state: GridState,
    /// The table grid's 查找/替换 bar: the query, matching state and the cell ranges the current
    /// page matches. It lives on the view, not `GridState`, because it is presentation state.
    find: grid_find::GridFindState,
    /// The find bar's search and replacement fields. Built with the grid (like the 字段筛选
    /// popup's search field) because their callbacks need the view's `Context`.
    find_search_input: Entity<TextInput>,
    find_replace_input: Entity<TextInput>,
    app: WeakEntity<AppView>,
    runtime: Arc<Runtime>,
    theme: Theme,

    hscroll: ScrollHandle,
    hscroll_grab: Option<f32>,
    /// The horizontal pan of the columns after the frozen one. `hscroll` is not used for that
    /// translation while a field is frozen, because GPUI moves the whole tracked subtree and the
    /// frozen columns must stay put; this offset drives the clipped scrollable column group.
    column_scroll: f32,
    /// Axis lock for the table grid's trackpad/wheel gesture: one gesture scrolls either rows
    /// or columns, never both.
    wheel_axis: scroll_axis::ScrollAxisLock,
    list_scroll: UniformListScrollHandle,
    vscroll_grab: Option<f32>,
    focus: FocusHandle,
    selecting_cells: bool,
    /// The pointer position of the current selection drag. Kept while the button is held so the
    /// auto-scroll tick can extend the selection to the row at the viewport edge.
    select_pointer: Option<Point<Pixels>>,
    /// Whether the drag began on the row gutter, in which case it extends whole rows rather than
    /// a rectangle of cells.
    select_rows: bool,
    /// Timer-based edge auto-scroll for a selection drag held past the top/bottom of the rows.
    select_autoscroll: gpui_kit::base::AutoScroll,
    /// The cell pressed on mouse-down; if the button is released without dragging to another
    /// cell, a single click opens its editor.
    cell_press: Option<(usize, usize)>,
    /// Whether the pressed cell was already the single selected cell (a click then edits it).
    cell_press_reselect: bool,
    /// The selection's fill handle being dragged down/up (Excel's 自动填充). Holds the source
    /// cells' snapshot and the row the pointer currently targets; the fill is staged on mouse-up.
    fill_drag: Option<grid_fill::FillDrag>,
    /// F2's value editor panel, when open (see `grid_value.rs`).
    value_editor: Option<grid_value::ValueEditor>,
    /// The cell editor panel's height, in px; dragged by its top handle.
    value_editor_height: f32,
    /// `(pointer y, height)` captured when the cell editor height drag started.
    value_editor_resize: Option<(f32, f32)>,
    cell_dragged: bool,

    cell_editor: Option<CellEditor>,
    cell_editor_blur_subscription: Option<Subscription>,
    cell_editor_focus_pending: bool,
    /// The Options "save cell changes automatically" setting, copied from `AppView` every frame
    /// so the save path never has to read the app (which may be mid-update).
    auto_save: bool,
    /// `true` while a save is being written. The saved edits stay staged until the page reloads,
    /// so without this a second trigger (a click right after Enter) would write them again.
    saving: bool,
    /// The message of a long write that owns the grid's loading overlay (deleting selected
    /// records, saving a large change set). Kept apart from `state.loading` (a page fetch) so a
    /// late fetch completion cannot take the overlay down while the write still runs.
    busy: Option<String>,
    /// What a new row needs to know about each column (its default, whether it must be filled),
    /// from the table's schema, keyed by column name so a field layout change cannot attach one
    /// column's default or ENUM members to another. Loaded the first time a new row is opened.
    new_row_columns: Option<std::sync::Arc<std::collections::BTreeMap<String, grid::NewRowColumn>>>,
    new_row_columns_loading: bool,
    /// Down on the last row while its changes were being saved: open a new row in this column
    /// once the saved page has reloaded (the reload drops pending rows).
    open_row_after_save: Option<usize>,
    /// The open drop-down of an `ENUM` cell being edited: `(row, col, highlighted member)`.
    enum_menu: Option<(usize, usize, usize)>,
    date_picker: Option<DatePicker>,

    /// The dedicated key page's string editor (RAW), the pretty-printed JSON preview, and their
    /// state. Only used while this grid shows a `string` / `json` key.
    key_string_format: KeyStringFormat,
    key_string_editor: Option<Entity<ui::SqlEditor>>,
    key_json_editor: Option<Entity<ui::SqlEditor>>,
    key_string_text: String,
    key_string_loaded: Option<String>,
    key_string_dirty: bool,
    key_string_saving: bool,
    key_string_error: Option<String>,
    /// The row key whose whole document is being fetched (document stores), so a render does not
    /// start a second request for the same row and a late response can be dropped.
    document_request: Option<String>,

    /// Whether this grid's body shows the document-store whole-page JSON view instead of the
    /// table (MongoDB collection pages; see `grid_document_view.rs`).
    document_view: bool,
    /// The full documents of the page the JSON view shows, in page order (pretty Extended JSON).
    document_view_docs: Vec<String>,
    /// The `load_epoch` the cached documents belong to; `None` until they are loaded.
    document_view_page: Option<u64>,
    /// The `load_epoch` whose document request was issued (in flight, loaded or failed), so a
    /// render does not request the same page again.
    document_view_requested: Option<u64>,
    /// The last document fetch's error, shown in place of the JSON body.
    document_view_error: Option<String>,
    /// `true` = pretty-print each document (the 格式化 switch on); `false` = one line per document.
    document_view_formatted: bool,
    /// The text the virtualized line viewer shows (one JSON object per document): built once per
    /// page load / 格式化 toggle, shared with the row closures and copied whole by 复制全部.
    document_view_text: Arc<String>,
    /// Byte ranges of `document_view_text`'s lines (`start..end`, newline excluded).
    document_view_lines: Arc<Vec<(usize, usize)>>,
    /// Longest line in columns (wide characters count twice, tab four times), for horizontal
    /// scrolling.
    document_view_max_columns: usize,
    /// Vertical scroll of the virtualized line list.
    document_view_list_scroll: UniformListScrollHandle,
    /// Horizontal pan (px) of every line's text; the line-number gutter stays put.
    document_view_hscroll: f32,
    /// Axis lock for the JSON viewer's trackpad/wheel gesture.
    document_view_wheel_axis: scroll_axis::ScrollAxisLock,
    /// Vertical/horizontal scrollbar thumb being dragged, with the pointer grab offset.
    document_view_vscroll_grab: Option<f32>,
    document_view_hscroll_grab: Option<f32>,
    /// Window-space bounds of the horizontal scrollbar track, recorded while painting.
    document_view_hscroll_track: Rc<RefCell<Bounds<Pixels>>>,
    /// Keyboard focus of the JSON viewer (Ctrl+C / Ctrl+A / drag selection).
    document_view_focus: FocusHandle,
    /// Measured monospace advance of the JSON viewer's font, for selection hit-testing.
    document_view_char_width: f32,
    /// Mouse selection in the JSON viewer: anchor and moving cursor as `(line, char column)`,
    /// plus whether a drag is in progress.
    document_view_anchor: Option<(usize, usize)>,
    document_view_cursor: Option<(usize, usize)>,
    document_view_selecting: bool,
    /// Timer-driven edge auto-scroll while a mouse drag selects text.
    document_view_autoscroll: gpui_kit::base::AutoScroll,

    /// Pending rows that have not been written to the database yet. A row added with the "+"
    /// button appends after the page; 复制行 (duplicate) anchors its row under the record it was
    /// cloned from. They carry the gutter's `*` and are flushed by Save. Each row maps a column
    /// index to its staged value: `None` is an explicit SQL `NULL`, an absent entry leaves the
    /// column to its default (how an auto-increment column stays empty).
    inserts: Vec<PendingInsert>,

    /// The column edge being dragged, with the pointer x and width captured on mouse-down.
    column_resize: Option<ColumnResize>,

    sort_hover: Option<usize>,
    /// The shared column dropdowns of the sort panel, keyed by draft rule index.
    sort_field_combos: BTreeMap<usize, Entity<ComboBox>>,
    /// The shared 升序/降序 dropdowns of the sort panel, keyed by draft rule index. They are the
    /// same control as the filter builder's operator dropdown, so the rows read the same.
    sort_direction_combos: BTreeMap<usize, Entity<ComboBox>>,
    /// The sort rule row being dragged to a new position, if any.
    sort_drag: Option<SortRuleDrag>,
    /// Bumped every time a mouse click moves the cell selection, together with the clicked cell
    /// (display row, display column). The info pane observes this grid and focuses that field in
    /// the row form once per click; a plain selection change from a re-render never does.
    cell_click_serial: u64,
    cell_click_cell: Option<(usize, usize)>,
    /// Whether the current cell selection came from a user gesture (a click, keyboard navigation,
    /// Ctrl+A or the wheel's cursor walk) instead of the automatic first-record selection a fresh
    /// page installs. Ctrl+F carries the selected cell's value only in the former case, so opening
    /// find on a freshly loaded table does not seed the first cell's "1".
    selection_user_set: bool,
    /// Rows copied with Ctrl+C / the context menu's 复制, for 粘贴 to write into the selected
    /// records. Each cell is `None` for SQL `NULL`. Shared by every grid, so a copy survives a
    /// tab switch and keeps its `NULL`s when pasted into another table.
    clipboard: Rc<RefCell<GridClipboard>>,
    /// Set by an explicit 刷新 (toolbar / context menu / F5) so the fetch that follows confirms
    /// itself with a toast; page turns and post-write reloads leave it off.
    refresh_feedback: bool,
    /// The filter the status line's row total belongs to. A grid loads its rows without waiting
    /// for `COUNT(*)`; page turns under the same filter reuse the total instead of counting a
    /// huge table again.
    counted_filter: Option<Vec<FilterNode>>,
    /// The filter a background count is running for, so paging while it is in flight does not
    /// start a duplicate.
    counting_filter: Option<Vec<FilterNode>>,
    /// Bumped whenever the row count is invalidated (a filter change, a refresh, a write), so a
    /// late count from a previous state is dropped.
    count_epoch: u64,
    /// Bumped for every table fetch; a page that lands after a newer fetch (page turn, filter,
    /// refresh) is dropped instead of repainting stale rows.
    load_epoch: u64,

    /// The single-line editors of the filter builder's value fields, keyed by `(node path, slot)`.
    /// Rebuilt after any structural change so the paths stay valid. A real [`TextInput`] gives the
    /// value fields caret/mouse selection and clipboard support for free.
    filter_value_inputs: BTreeMap<(Vec<usize>, u8), Entity<TextInput>>,
    /// The shared dropdown entities for each condition row, keyed by the node path. Rebuilt after
    /// any structural change so the paths stay valid.
    filter_field_combos: BTreeMap<Vec<usize>, Entity<ComboBox>>,
    filter_operator_combos: BTreeMap<Vec<usize>, Entity<ComboBox>>,
    /// Width of the filter-condition block. `None` fills the pane (responsive); `Some` is a width
    /// pinned by dragging the divider on its right edge.
    filter_width: Option<f32>,
    /// The pane width available to the filter list, measured each frame; drives the responsive
    /// `None` width.
    filter_available_width: f32,
    /// The block's last rendered width, used as the anchor when a drag starts.
    filter_rendered_width: f32,
    /// `(pointer x, width)` captured when the filter-width drag started.
    filter_resize: Option<(f32, f32)>,
    /// The filter builder's date/time picker: at most one is open, from a temporal value field's
    /// "…" button.
    filter_date_picker: Option<FilterDatePicker>,
    /// The window-space bounds of every temporal value field, keyed by `(node path, slot)` and
    /// recorded each frame so the picker opens under its field (and follows the filter panel when
    /// it scrolls) instead of appearing at the pane's corner on its first frame.
    filter_date_anchors: FilterDateAnchors,

    /// The pager's fields: the model text each one commits on Enter, and the shared
    /// [`TextInput`]s that own caret, selection, clipboard and IME.
    page_input: String,
    page_input_view: Entity<TextInput>,
    page_size_menu_open: bool,
    /// The 限制记录 panel's page-size dropdown, created on its first render.
    page_size_combo: Option<Entity<ComboBox>>,

    /// Whether the 字段筛选 popup is open.
    field_filter_open: bool,
    /// Focus the popup's search field on the next frame, once it is on screen.
    field_filter_focus_pending: bool,
    /// The popup's search text and its shared field.
    field_filter_search: String,
    field_filter_search_input: Entity<TextInput>,
    /// The popup's working layout (display order — every field, hidden ones included — plus the
    /// hidden set) while it is open. Edits land here, never on the grid, until 确定 installs them.
    field_filter_draft: GridFieldLayout,
    /// The field being dragged to a new position, with the pointer y captured on mouse-down.
    field_filter_drag: Option<FieldFilterDrag>,
    /// Where the 字段筛选 trigger sits (window space), so its popup can be anchored under it.
    field_filter_anchor: Rc<RefCell<Point<Pixels>>>,
    /// The grid pane's own window-space bounds, so the popup can be clamped inside it.
    grid_pane_bounds: Rc<RefCell<Bounds<Pixels>>>,
    /// The highlighted jump target of the 字段筛选 popup (an index into the fields that can be
    /// jumped to), moved by Up/Down and jumped to on Enter. `None` until the user actually
    /// navigates with the keyboard, so opening the popup never paints a row as selected.
    field_filter_active: Option<usize>,
    /// Scroll position of the 字段筛选 popup's field list, so keyboard navigation keeps the
    /// highlighted field in view.
    field_filter_scroll: ScrollHandle,

    /// The status bar's SQL line is hand-selectable (drag, double-click to select all, Ctrl+C),
    /// mirroring the database dialog's SQL preview: the laid-out text is kept so a pointer
    /// position maps to a byte offset.
    status_sql_focus: FocusHandle,
    status_sql_layout: TextLayout,
    status_sql_text: String,
    status_sql_anchor: usize,
    status_sql_cursor: usize,
    status_sql_selecting: bool,
    /// Horizontal pan (px) of the status bar's SQL line. The statement is usually wider than the
    /// bar; the text strip is shifted by this, so the whole statement can be read, selected and
    /// copied instead of being clipped at the bar's edge.
    status_sql_scroll: f32,
    /// The SQL line's viewport bounds (window space, recorded on every paint), so the drag's edge
    /// auto-scroll knows where the visible strip starts and ends.
    status_sql_view: Rc<RefCell<Bounds<Pixels>>>,
    /// The pointer's last position during a drag, and whether the edge auto-scroll loop runs:
    /// holding the pointer past the edge keeps panning (and extending the selection) even though
    /// no new mouse-move events arrive.
    status_sql_pointer: Option<Point<Pixels>>,
    status_sql_autoscrolling: bool,

    /// A weak handle to this view, used for the pager's field callbacks and the toolbar's
    /// deferred work without forming an `Entity` reference cycle.
    self_weak: WeakEntity<GridView>,
    /// Cache of the status bar's numeric selection sum, keyed by a cheap state signature, so a
    /// huge selection is not re-summed on every render.
    sum_cache: RefCell<Option<(u64, Option<String>)>>,
}

/// The in-place editor over one grid cell. The text itself lives in a shared [`TextInput`] entity
/// (so caret rendering, selection, clipboard and IME are the same as every other field); `value`
/// mirrors its text because a multi-cell edit previews the same string in every selected cell.
struct CellEditor {
    row: usize,
    col: usize,
    cells: Vec<(usize, usize)>,
    value: String,
    /// A read-only grid (a query result that maps to no single table, a document viewer, ...)
    /// opens this as a *viewer*: the value can be focused, partly selected and copied, but nothing
    /// is staged or written back. This is what makes double-click select a substring of a cell
    /// instead of only letting the grid copy the whole cell.
    readonly: bool,
    input: Entity<TextInput>,
}

/// Which representation the string key page shows: the editable raw value, or a read-only
/// pretty-printed JSON view of it (the prototype's RAW / JSON switch).
#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyStringFormat {
    Raw,
    Json,
}

/// Column metadata for a referenced table, loaded on demand by the query editor's completion.
enum ColumnCacheEntry {
    Loading,
    Loaded(Vec<rustgrid_core::ColumnInfo>),
    Failed,
}

/// Where a pointer position lands inside the data grid.
#[derive(Clone, Copy)]
enum GridHit {
    Gutter(usize),
    Cell(usize, usize),
}

struct DatePicker {
    row: usize,
    col: usize,
    /// Whether the column carries a time of day (`datetime`/`timestamp`).
    has_time: bool,
    /// The date half, owned by gpui-kit's calendar: day/month/year views, navigation and the
    /// selected date all live here (the calendar is the source of truth for the date).
    calendar: Entity<CalendarState>,
    /// The time half, owned by gpui-kit's `TimeField`. `None` for a `date`-only column.
    time_field: Option<Entity<TimeFieldState>>,
}

/// The open date/time picker of one filter-builder value field. It mirrors the grid's cell
/// picker (gpui-kit's calendar + optional `TimeField`), but only fills the value text: 确定
/// writes the formatted date/time into the field and the WHERE still runs on 应用.
struct FilterDatePicker {
    /// The condition node path and value slot (`0` first value, `1` the `BETWEEN` upper bound)
    /// the picker writes to.
    path: Vec<usize>,
    slot: u8,
    /// Whether the column carries a time of day (`datetime`/`timestamp`).
    has_time: bool,
    calendar: Entity<CalendarState>,
    time_field: Option<Entity<TimeFieldState>>,
}

/// An in-progress drag of a grid column's right edge.
#[derive(Clone, Copy)]
struct ColumnResize {
    col: usize,
    /// Pointer x and column width when the drag started.
    start_x: f32,
    start_width: f32,
}

/// An in-progress drag of a 字段筛选 row, reordering the grid's fields. The list is a fixed row
/// height, so the target position comes from how many rows the pointer has travelled from where
/// the drag began — no row rectangles are needed.
#[derive(Clone, Copy)]
struct FieldFilterDrag {
    /// Where the dragged field started, in the working order.
    from: usize,
    /// Where it currently sits.
    current: usize,
    start_y: f32,
}

/// An in-progress drag of a sort rule row. The rules are a fixed pitch apart, so the target
/// position comes from how many rows the pointer has travelled from the press; the draft is
/// reordered live so the row follows the pointer.
#[derive(Clone, Copy)]
struct SortRuleDrag {
    /// The rule's index when the drag started.
    from: usize,
    /// Where it currently sits.
    current: usize,
    /// Pointer y at the press.
    start_y: f32,
}

/// Pending destructive action that needs confirmation before it runs.
enum DeleteConfirm {
    /// Delete the selected rows of a grid.
    Rows { grid_id: u64, rows: Vec<usize> },
    /// Delete a connection (and its open grids/query tabs).
    Connection { index: usize },
    /// Delete a connection-tree group (its connections are kept, only ungrouped).
    Group { id: u64 },
    /// Drop a database (its tabs, panes and tree row are cleaned up after it is gone).
    Database {
        connection_index: usize,
        name: String,
        /// The asynchronous drop is in flight: the confirmation dialog stays open showing
        /// progress and ignores confirm/cancel/close until the request finishes.
        deleting: bool,
    },
    /// Delete the connection tree's multi-selection: the named connections plus the named groups
    /// (each group is removed with everything left inside it).
    TreeSelection {
        connections: Vec<String>,
        groups: Vec<u64>,
    },
    /// A destructive table operation.
    Table {
        connection_index: usize,
        database_index: usize,
        name: String,
        operation: TableOperation,
    },
    /// Drop several selected tables at once.
    Tables {
        connection_index: usize,
        database_index: usize,
        names: Vec<String>,
    },
    /// Empty or truncate several selected tables at once.
    TablesOperation {
        connection_index: usize,
        database_index: usize,
        names: Vec<String>,
        operation: TableOperation,
    },
    /// Delete a saved query from the saved-query list.
    SavedQuery { index: usize },
    /// Delete several saved queries at once (the list's multi-selection).
    SavedQueries { indices: Vec<usize> },
    /// Delete a backup file from disk.
    BackupFile { index: usize },
    /// Delete a saved backup configuration.
    BackupConfig { index: usize },
    /// Delete one or more saved 传输 configurations.
    TransferConfigs { indices: Vec<usize> },
    /// Delete several backup files and/or saved configurations at once (the list's
    /// multi-selection).
    BackupEntries {
        files: Vec<usize>,
        configs: Vec<usize>,
    },
    /// Delete the selected row(s) of a table designer's fields/indexes/foreign-keys grid.
    DesignRows {
        design_id: u64,
        kind: DesignDeleteKind,
    },
    /// Drop a server account from the Users tab.
    User {
        connection_index: usize,
        user: String,
        host: String,
        label: String,
        /// Whether the account is a role, so the confirmation asks about a 角色 rather than a 用户.
        role: bool,
    },
    /// Drop a stored routine from the Functions tab or the connection tree.
    Routine {
        connection_index: usize,
        database_index: usize,
        name: String,
        kind: RoutineKind,
        label: String,
    },
    /// Drop a view from the Views tab or the connection tree.
    View {
        connection_index: usize,
        database_index: usize,
        name: String,
        label: String,
    },
    /// Drop a schema from a database (SQL Server).
    Schema {
        connection_index: usize,
        database_index: usize,
        schema: String,
    },
}

/// Which designer grid a [`DeleteConfirm::DesignRows`] confirmation applies to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DesignDeleteKind {
    Fields,
    Indexes,
    ForeignKeys,
    /// SQL Server's 唯一键 grid.
    UniqueKeys,
    /// The check-constraint grid.
    Checks,
    /// The trigger grid.
    Triggers,
}

#[derive(Clone, Copy)]
enum TableOperation {
    Empty,
    Truncate,
}

/// Which app dialog `Root` is currently hosting. AppView state stays the source of truth; this
/// only tracks the last kind handed to `window.open_dialog` so the transition fires once.
///
/// The Backup and Restore windows are deliberately **not** here: they are drawn as non-modal
/// floating panels by `AppView` so the rest of the app stays usable while they are open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DialogKind {
    DbDialog,
    DatabaseRemark,
    Schema,
    CreateTable,
    /// The "copy table" name prompt.
    CopyTable,
    /// The multi-table Ctrl+V paste confirmation.
    CopyTablesConfirm,
    /// The cross-database table paste confirmation.
    PasteTable,
    /// The progress dialog of a running cross-database paste.
    PasteProgress,
    /// The 新建/设计集合 dialog (document-store engines).
    Collection,
    Password,
    SaveQuery,
    Workspace,
    WorkspaceManager,
    WorkspaceDelete,
    Error,
    Confirm,
    /// "Discard unsaved changes?" confirmation guarding a close/navigate action.
    Unsaved,
    /// The 导出 scope choice (all records vs the grid's page, or which query result).
    ExportChoice,
    /// The Redis 新建键 modal.
    NewKey,
    /// The Redis 设置 TTL modal.
    KeyTtl,
    /// SQL an AI agent wants to run, by approval serial: the next one needs its own dialog.
    McpApproval(u64),
}

/// A transient notification queued by a path that has no `Window`, flushed through `Root` on the
/// next render.
#[derive(Clone, Copy)]
enum ToastKind {
    Success,
    Info,
    Error,
}

/// Notification id shared by every refresh message, so a new one replaces the previous toast
/// (clicking 刷新 repeatedly cannot pile "正在刷新..." / "已刷新" boxes on top of each other).
struct RefreshToast;

/// The action to run once the user confirms discarding unsaved changes.
#[derive(Clone)]
enum PendingAction {
    /// Quit the application.
    Quit,
    /// Disconnect `index` and close its grids/designers.
    Disconnect { index: usize },
    /// Disconnect several connections at once (the tree's multi-selection).
    DisconnectMany { indexes: Vec<usize> },
    /// Close the query tab at `index`.
    CloseQuery { index: usize },
    /// Close the table designer at `index`.
    CloseDesign { index: usize },
    /// Close every query/design tab (the tab menu's Close All).
    CloseAllTabs,
    /// Close every tab except `keep` (the tab menu's Close Others).
    CloseOtherTabs { keep: TabTarget },
    /// Close every tab to the right of `keep` (the tab menu's Close to the Right).
    CloseRightTabs { keep: TabTarget },
    /// Discard a grid's pending edits and run one navigation action.
    GridDiscard { grid_id: u64, nav: GridNav },
}

/// A grid navigation/refresh blocked by pending edits, deferred until the user confirms.
#[derive(Clone)]
enum GridNav {
    First,
    Prev,
    Next,
    Last,
    Page(u64),
    Sort,
    /// A header-column sort toggle (not expressed through the sort draft).
    HeaderSort {
        column: String,
        descending: bool,
    },
    Filter,
    Refresh,
    /// The page size to apply once the user confirms discarding pending edits.
    PageSize(u64),
    /// Discard the pending edits themselves (the Discard button or Esc).
    Discard,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum MainTab {
    Tables,
    Views,
    Functions,
    Sequences,
    Users,
    Queries,
    Backups,
    Sync,
}

const MAIN_TABS: [(MainTab, &str, &str); 8] = [
    (MainTab::Tables, "icons/tables.svg", "main.tables"),
    (MainTab::Views, "icons/views.svg", "main.views"),
    (MainTab::Functions, "icons/functions.svg", "main.functions"),
    (MainTab::Sequences, "icons/sequences.svg", "main.sequences"),
    (MainTab::Users, "icons/user.svg", "main.users"),
    (MainTab::Queries, "icons/queries.svg", "main.queries"),
    (MainTab::Backups, "icons/backups.svg", "main.backups"),
    (MainTab::Sync, "icons/sync.svg", "main.sync"),
];

/// Default and clamp widths of the drag-resizable side panes.
pub(super) const SIDEBAR_DEFAULT_WIDTH: f32 = 260.0;
pub(super) const SIDEBAR_MIN_WIDTH: f32 = 150.0;
pub(super) const SIDEBAR_MAX_WIDTH: f32 = 560.0;
pub(super) const INFO_DEFAULT_WIDTH: f32 = 230.0;
pub(super) const INFO_MIN_WIDTH: f32 = 180.0;
pub(super) const INFO_MAX_WIDTH: f32 = 640.0;
/// Width of a pane's drag-to-resize divider.
pub(super) const PANE_DIVIDER_WIDTH: f32 = 5.0;
/// Default and clamp heights of the query page's bottom result panel (the Navicat-style splitter
/// between the SQL editor and the 结果 tabs).
pub(super) const QUERY_RESULT_DEFAULT_HEIGHT: f32 = 280.0;
pub(super) const QUERY_RESULT_MIN_HEIGHT: f32 = 100.0;
pub(super) const QUERY_RESULT_MAX_HEIGHT: f32 = 1000.0;
/// Result tab strip above a query result grid.
pub(super) const QUERY_RESULT_TABS_HEIGHT: f32 = 26.0;
/// Query result grid toolbar + record controls + status bar (inside the grid's own height).
pub(super) const QUERY_GRID_CHROME_HEIGHT: f32 = 28.0 + 30.0 + 24.0;
/// Everything around the grid body and cell editor in the query result panel.
pub(super) const QUERY_RESULT_CHROME_HEIGHT: f32 =
    QUERY_RESULT_TABS_HEIGHT + QUERY_GRID_CHROME_HEIGHT;
/// Result rows kept visible above the cell editor so the editor can never cover the result grid.
pub(super) const QUERY_RESULT_VISIBLE_GRID_MIN_HEIGHT: f32 = 120.0;
/// Extra room the result pane opens above the cell editor, so its top grip can be dragged up
/// without first enlarging the result pane.
pub(super) const QUERY_VALUE_EDITOR_HEADROOM: f32 = 60.0;
/// The query editor keeps at least this height when the result splitter is dragged up.
pub(super) const QUERY_EDITOR_MIN_HEIGHT: f32 = 80.0;
const GRID_ROW_HEIGHT: f32 = 24.0;
/// The panel font sizes offered by the 常规 / 数据 pages, and the ladder Ctrl + wheel steps along.
pub(super) const UI_FONT_SIZES: &[f32] = &[10.0, 11.0, 12.0, 12.5, 13.0, 14.0, 15.0, 16.0];
const GRID_COLUMN_WIDTH: f32 = 120.0;
/// Filter-builder metrics, a compact take on the reference design: 24px controls, a 66px left
/// rail for the in-group conjunction control, 22px row actions, and a 24px between-groups bar
/// carrying the floating control with 18px actions in a balanced slot.
const FILTER_CONTROL_HEIGHT: f32 = 24.0;
const FILTER_CONTROL_TEXT_SIZE: f32 = 12.0;
const FILTER_CONTROL_RADIUS: f32 = 6.0;
const FILTER_RAIL_WIDTH: f32 = 66.0;
const FILTER_FIELD_WIDTH: f32 = 112.0;
const FILTER_OPERATOR_WIDTH: f32 = 84.0;
/// The operator dropdown's menu grows to fit the longest localized label ("Не заканчивается на"
/// is much wider than the English text and the symbols), capped so it never spans the pane.
const FILTER_OPERATOR_MAX_WIDTH: f32 = 240.0;
/// Minimum and maximum width of the value field. It grows with the row but stops at a compact
/// width, so a wide filter panel leaves the row actions beside the value instead of flinging them
/// to the far edge (a `datetime` string plus the "…" picker button still fits).
const FILTER_VALUE_WIDTH: f32 = 110.0;
const FILTER_VALUE_MAX_WIDTH: f32 = 200.0;
const FILTER_ROW_ACTION_SIZE: f32 = 22.0;
const FILTER_ROW_ACTION_RADIUS: f32 = 6.0;
/// One sort rule row's pitch: the 24px row plus the card's 4px gap. The drag reorder measures the
/// pointer's travel in these steps.
const SORT_RULE_ROW_PITCH: f32 = 28.0;
/// The sort row's field dropdown stretches over the free width up to this cap, so a wide panel
/// does not end the row in a large blank stretch.
const SORT_FIELD_MAX_WIDTH: f32 = 320.0;
const FILTER_BOUNDARY_BAR_HEIGHT: f32 = 24.0;
const FILTER_BOUNDARY_ACTION_SIZE: f32 = 18.0;
const FILTER_BOUNDARY_ACTION_RADIUS: f32 = 4.0;
/// One side of the boundary bar's balanced slot (two 18px actions + their 4px gap).
const FILTER_BOUNDARY_ACTION_SLOT: f32 = 40.0;
/// The filter content fills the pane (responsive) up to this cap so a very wide window does not
/// stretch the value field and fling the row actions to the far edge. The divider on the block's
/// right edge drags a manual width between the min and max; double-clicking it restores auto-fit.
const FILTER_CONTENT_WIDTH_DEFAULT: f32 = 700.0;
const FILTER_CONTENT_WIDTH_MIN: f32 = 520.0;
const FILTER_CONTENT_WIDTH_MAX: f32 = 700.0;
/// Clamp for a column dragged to its narrowest/widest.
const MIN_COLUMN_WIDTH: f32 = 32.0;
const MAX_COLUMN_WIDTH: f32 = 1200.0;
/// The row-header strip the table grid draws before its first column. It holds the current row's
/// marker and a full-row selection's tint and nothing else, so it stays as narrow as the marker
/// needs (the designer grids use the same 16px, `DESIGN_GUTTER_WIDTH`).
const GRID_GUTTER_WIDTH: f32 = 16.0;
/// Thickness of the app-drawn grid scrollbars (matches `ui::vscrollbar_track` / `hscrollbar_track`).
const GRID_SCROLLBAR_THICKNESS: f32 = 14.0;
/// Cap used when "Limit Records" is unchecked, standing in for an unlimited fetch.
/// The page size used when "Limit Records" is off. A finite cap rather than a truly unbounded
/// fetch, so a huge table cannot exhaust memory in one query; the status bar reports the loaded
/// count so the user can tell when the cap is hit.
const NO_LIMIT_PAGE_SIZE: u64 = 200_000;
/// The page sizes the 限制记录 dropdown offers, and the one it falls back to when the grid's
/// current size is not among them.
const PAGE_SIZE_OPTIONS: [u64; 6] = [100, 500, 1_000, 2_000, 5_000, 10_000];
const DEFAULT_PAGE_SIZE: u64 = 1_000;

/// The Options window's left-nav pages, in navigation order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OptionsSection {
    /// The 常规 page: interface language, start-up/workspace behaviour and the data directory.
    General,
    /// The 外观 page: theme, interface fonts and panel font zoom.
    Appearance,
    /// The 编辑器 page: the SQL editor's preview, font and display toggles.
    Editor,
    /// The 表格 page: data-grid display, save behaviour and table-designer options.
    Grid,
    /// The SQL 执行 page: statement limit and stop-on-error.
    Execution,
    /// The 快捷键 page: every keyboard command and its recorded shortcuts.
    Shortcuts,
    About,
}

impl OptionsSection {
    /// Every page, in left-navigation order. Used by the footer's reset-all action.
    const ALL: [Self; 7] = [
        Self::General,
        Self::Appearance,
        Self::Editor,
        Self::Grid,
        Self::Execution,
        Self::Shortcuts,
        Self::About,
    ];
}

/// The height of one extra grid-header line: a field's type or comment painted under its name.
const GRID_HEADER_LINE_HEIGHT: f32 = 14.0;
/// The height of the grid's toolbar row.
const GRID_TOOLBAR_HEIGHT: f32 = 28.0;
/// The deferred paint priority of the 字段筛选 popup and its click-away backdrop. Both are painted
/// above the grid body; the panel sits above its backdrop.
const FIELD_FILTER_BACKDROP_PRIORITY: usize = 98;
const FIELD_FILTER_POPUP_PRIORITY: usize = 99;
/// The deferred paint priority of the filter builder's date/time picker and its click-away
/// backdrop (below the 字段筛选 popup, which owns the topmost layer when open).
const FILTER_DATE_BACKDROP_PRIORITY: usize = 96;
const FILTER_DATE_POPUP_PRIORITY: usize = 97;
/// The width of the 字段筛选 popup panel.
const FIELD_FILTER_POPUP_WIDTH: f32 = 252.0;
/// The height of one row of the 字段筛选 popup's field list.
const FIELD_FILTER_ROW_HEIGHT: f32 = 24.0;
/// The tallest the 字段筛选 popup's field list grows before it scrolls.
const FIELD_FILTER_LIST_MAX_HEIGHT: f32 = 620.0;
/// The popup's fixed chrome (header, search box, footer and the borders between them), reserved
/// out of the pane height when sizing the field list. The footer may wrap onto several lines in a
/// long locale (Russian), so the reserve covers a two-line footer plus a separate 取消/确定 row.
const FIELD_FILTER_CHROME_HEIGHT: f32 = 156.0;

pub struct AppView {
    registry: Arc<DriverRegistry>,
    config: Arc<ConfigStore>,
    workspaces: rustgrid_config::WorkspacesFile,
    workspace_config_writable: bool,
    workspace_dialog: Option<workspaces_view::WorkspaceDialog>,
    workspace_manager_open: bool,
    workspace_delete_confirm: Option<workspaces_view::WorkspaceDeleteConfirm>,
    workspace_name_input: Option<Entity<TextInput>>,
    workspace_search_input: Option<Entity<TextInput>>,
    /// The workspace picker above the connection tree's search box.
    workspace_combo: Entity<ComboBox>,
    /// The last session's tables not yet reopened (their connection is not connected yet), and
    /// its active tab; see `workspace.rs`.
    pending_session_tables: Vec<rustgrid_config::SessionTable>,
    pending_session_active: Option<rustgrid_config::SessionActive>,
    /// The last session's open databases and current database, until their connection connects.
    pending_session_databases: Vec<rustgrid_config::SessionDatabase>,
    pending_session_current: Option<rustgrid_config::SessionDatabase>,
    /// Whether the last session was restored (before that, nothing is saved, so an early save
    /// cannot overwrite it), the fingerprint last written, and whether a save is scheduled.
    session_restored: bool,
    session_signature_saved: u64,
    session_save_pending: bool,
    runtime: Arc<Runtime>,
    mcp: mcp::AgentState,
    connections: Vec<ConnectionNode>,
    grids: Vec<Entity<GridView>>,
    designs: Vec<Entity<design::TableDesignView>>,
    /// The open tabs in the order they were opened, shared by the tab bar and Ctrl+Tab. Reconciled
    /// on read (`ordered_tabs`): closed tabs drop out, new ones join at the end.
    tab_sequence: RefCell<Vec<TabKey>>,
    queries: Vec<QueryTab>,
    active_design: Option<usize>,
    next_design_id: u64,
    active_query: Option<usize>,
    next_query_id: u64,
    /// Saved queries, as individual `.sql` files under the config dir's `queries/` tree.
    query_files: Vec<QueryFileInfo>,
    /// The saved query highlighted in the Queries list, indexed into `query_files`. This is the
    /// single-selection mirror of `query_selection`.
    saved_query_selected: Option<usize>,
    /// The Queries list's Explorer-style multi-selection (plain click / Ctrl / Shift / marquee).
    query_selection: ListSelection,
    /// The Queries list's row rectangles in window space, for the marquee.
    query_row_rects: std::collections::HashMap<String, Bounds<Pixels>>,
    /// The in-app copied query file, for Ctrl+C / Ctrl+V.
    query_clipboard: Option<QueryClipboard>,
    /// An in-app copy of a table for Ctrl+C / Ctrl+V.
    table_clipboard: Option<TableClipboard>,
    /// The in-place rename editor for a query file, if any.
    query_rename: Option<QueryRenameEdit>,
    query_rename_blur: Option<Subscription>,
    query_rename_focus_pending: bool,
    /// Focus target for the query file list, so F2 / Ctrl+C / Ctrl+V reach it.
    query_list_focus: FocusHandle,
    /// A repaint is scheduled for the running query's timer.
    query_timer_scheduled: bool,
    /// The Queries 详细列表's current sort column and direction.
    query_sort: QuerySort,
    /// The Queries 平铺网格's horizontal scroll state.
    query_grid: ColumnGrid,
    /// Saved backup configurations loaded from `backups.json`.
    backup_configs: Vec<SavedBackup>,
    /// Saved 传输 configurations loaded from `transfers.json`.
    transfer_configs: Vec<SavedTransfer>,
    /// Backup files found under the config dir's `backups/` tree.
    backup_files: Vec<BackupFileInfo>,
    /// The 数据传输/同步 page's state.
    sync: sync::SyncState,
    /// The backup-list entry highlighted in the Backup main tab.
    backup_selected: Option<BackupSelection>,
    /// The open "new backup" dialog, if any.
    new_backup_dialog: Option<NewBackupDialog>,
    /// The open "restore backup" dialog, if any.
    restore_dialog: Option<RestoreBackupDialog>,
    /// The open "extract SQL" dialog, if any.
    extract_dialog: Option<ExtractSqlDialog>,
    /// The open "Dump SQL File" dialog, if any.
    dump_dialog: Option<DumpSqlDialog>,
    /// The open "Run SQL File" dialog, if any.
    run_sql_dialog: Option<RunSqlDialog>,
    /// Whether the 导入连接 submenu (in the New Connection dropdown and the tree's blank menu) is
    /// open, and the zone of its flyout.
    import_submenu: bool,
    import_zone: Rc<RefCell<SubmenuZone>>,
    /// The configuration-name field of the "new backup" dialog.
    backup_name_input: Option<Entity<TextInput>>,
    backup_name_focus_pending: bool,
    /// The in-app copied backup file, for Ctrl+C / Ctrl+V.
    backup_clipboard: Option<BackupClipboard>,
    /// The in-place rename editor for a backup file, if any.
    backup_rename: Option<BackupRenameEdit>,
    backup_rename_blur: Option<Subscription>,
    backup_rename_focus_pending: bool,
    /// Focus target for the backup list, so F2 / Ctrl+C / Ctrl+V reach it.
    backup_focus: FocusHandle,
    /// Keeps the Backup list's scroll position across re-renders, plus the 详细列表's horizontal
    /// scroll (the header scrolls with the rows) and its scrollbar-thumb drags.
    backup_detail_scroll: DetailScroll,
    /// The Backup 详细列表's content-fitted / user-resized column widths.
    backup_columns: Rc<RefCell<DetailColumns>>,
    /// The Backup list's 平铺网格 scroll state.
    backup_grid: ColumnGrid,
    /// The Backup-list search text and its shared field.
    backup_search: String,
    backup_search_input: Entity<TextInput>,
    /// The open "save query" dialog, if any.
    save_query_dialog: Option<SaveQueryDialog>,
    query_name_input: Option<Entity<TextInput>>,
    /// The open "export connections" window, if any.
    export_connections_dialog: Option<ConnectionExportDialog>,
    /// The OS window hosting the "export connections" dialog, if open.
    export_connections_window: Option<WindowHandle<gpui_kit::component::Root>>,
    /// The open "new table" name prompt, if any, and its shared name input.
    create_table_dialog: Option<CreateTableDialog>,
    copy_table_dialog: Option<CopyTableDialog>,
    copy_table_input: Option<Entity<TextInput>>,
    copy_tables_confirm: Option<CopyTablesConfirm>,
    /// The cross-database paste confirmation dialog, if any.
    paste_table_dialog: Option<table_paste::PasteTableDialog>,
    /// Progress of a running cross-database paste, if any.
    paste_tables_progress: Option<table_paste::PasteTablesProgress>,
    create_table_input: Option<Entity<TextInput>>,
    /// The 新建/设计集合 dialog and its fields (document-store engines).
    collection_dialog: Option<CollectionDialog>,
    collection_name_input: Option<Entity<TextInput>>,
    collection_validator_input: Option<Entity<TextInput>>,
    collection_level_combo: Option<Entity<ComboBox>>,
    collection_action_combo: Option<Entity<ComboBox>>,
    /// The Redis 新建键 modal and its fields.
    new_key_dialog: Option<NewKeyDialog>,
    new_key_name_input: Option<Entity<TextInput>>,
    new_key_ttl_input: Option<Entity<TextInput>>,
    new_key_type_combo: Option<Entity<ComboBox>>,
    /// The modal's value / field / score fields; which of them shows depends on the key type.
    new_key_value_input: Option<Entity<TextInput>>,
    new_key_field_input: Option<Entity<TextInput>>,
    new_key_score_input: Option<Entity<TextInput>>,
    /// The Redis 设置 TTL modal and its TTL field.
    key_ttl_dialog: Option<KeyTtlDialog>,
    key_ttl_input: Option<Entity<TextInput>>,
    /// The save-query dialog's connection and database pickers.
    save_connection_combo: Option<Entity<ComboBox>>,
    save_database_combo: Option<Entity<ComboBox>>,
    save_schema_combo: Option<Entity<ComboBox>>,
    /// The last database names seen per connection profile id, so the save dialog can offer
    /// databases without opening the connection.
    database_cache: BTreeMap<String, Vec<String>>,
    save_query_focus_pending: bool,
    query_focus: FocusHandle,
    query_focus_pending: bool,
    /// Frames waited for a new query's editor to exist before focusing it.
    query_focus_attempts: u8,
    /// Give the active table grid the keyboard focus on the next frame (after a tab switch).
    grid_focus_pending: bool,
    /// One gpui-kit editor per query tab, index-aligned with `queries` and `None` until built.
    /// `ui::SqlEditor` owns the text, undo/redo, multi-cursor and search; `QueryTab::sql` mirrors
    /// it for the run/save/format paths.
    query_editors: Vec<Option<Entity<ui::SqlEditor>>>,
    query_diagnostic_tasks: Vec<Option<gpui::Task<()>>>,
    /// Read-only SQL preview editors (routine/view ?? tabs), keyed by tab fingerprint.
    preview_editors: std::collections::HashMap<String, Entity<ui::SqlEditor>>,
    /// The diff highlights last applied to each read-only preview (the transfer window's DDL
    /// panes), so they are pushed again only when the text or the marks change.
    preview_decorations:
        std::collections::HashMap<String, Vec<(std::ops::Range<usize>, gpui::HighlightStyle)>>,
    /// Shared completion catalog, refreshed as the connection tree loads tables and columns.
    completion_catalog: Arc<std::sync::RwLock<sql_completion::CompletionCatalog>>,
    /// The saved-query 详细列表's scroll state (vertical rows, horizontal header + rows) and its
    /// scrollbar-thumb drags.
    query_detail_scroll: DetailScroll,
    /// The saved-query 详细列表's content-fitted / user-resized column widths.
    query_detail_columns: Rc<RefCell<DetailColumns>>,
    query_connection_combo: Option<Entity<ComboBox>>,
    query_database_combo: Option<Entity<ComboBox>>,
    query_schema_combo: Option<Entity<ComboBox>>,
    /// The query page's bottom result-panel height, set by dragging the splitter between the
    /// editor and the 结果 tabs. The kit `v_resizable` group keeps the live size; this is the
    /// initial value (and the value the group reports back on mouse-up).
    query_result_height: f32,
    /// Column metadata keyed by `(connection index, database, table)`, loaded on demand for
    /// completion.
    query_column_cache:
        RefCell<std::collections::HashMap<(usize, String, String), ColumnCacheEntry>>,
    /// Bumped whenever the loaded table sets change, invalidating the completion cache.
    completion_generation: u64,
    active_grid: Option<usize>,
    next_grid_id: u64,
    form: Option<ConnectionForm>,
    editing: Option<usize>,
    test_status: TestStatus,
    /// Abort handle of the tokio task running the current 测试连接 / 保存并连接 attempt, so the
    /// footer's 停止 button can cancel a hanging connect immediately.
    test_abort: Option<tokio::task::AbortHandle>,
    /// Bumped whenever a connect attempt starts, stops or the form resets. A completion from an
    /// older attempt is ignored instead of overwriting the current status or adding a connection.
    test_generation: u64,
    context_menu: Option<ContextMenu>,
    /// The target the cached `context_menu_view` was built for, so opening another target rebuilds
    /// it even if the old entity was not dismissed yet.
    context_menu_key: Option<ContextTarget>,
    /// The kit menu entity an open context menu is drawn from, and its dismiss subscription. The
    /// entity is built when the menu opens (never per frame), so hover, keyboard navigation and
    /// submenus keep their state until the kit dismisses it.
    context_menu_view: Option<Entity<PopupMenu>>,
    context_menu_sub: Option<Subscription>,
    tab_menu: Option<TabMenu>,
    tab_menu_key: Option<TabTarget>,
    tab_menu_view: Option<Entity<PopupMenu>>,
    tab_menu_sub: Option<Subscription>,
    /// The main window's sidebar/content/info pane group. Its sizes drive the two side panes and
    /// the tab strip's width, so a live drag notifies the tab bar.
    main_panes: Option<Entity<ResizableState>>,
    main_panes_sub: Option<Subscription>,
    /// The query page's SQL editor / result panel split, so opening the result cell editor can
    /// grow the result pane instead of covering the grid.
    query_split: Option<Entity<ResizableState>>,
    /// Whether the titlebar theme dropdown is open, and where its button sits (so the popup can be
    /// anchored under it).
    theme_menu_open: bool,
    theme_menu_anchor: Rc<RefCell<Point<Pixels>>>,
    /// Whether the New Connection engine dropdown is open, and where its button sits.
    connect_menu_open: bool,
    connect_menu_anchor: Rc<RefCell<Point<Pixels>>>,
    object_pane: Option<Entity<ObjectPane>>,
    tab_bar: Entity<TabBar>,
    tree_pane: Entity<TreePane>,
    /// The connection tree's search text and its field. Typing filters the tree to matching
    /// connections, databases, schemas and tables (see `sidebar::snapshot_connections`).
    tree_search: String,
    /// Branch expansion choices the user made while the tree search box filters the tree, keyed
    /// by row id. Search matches open by default; toggling a branch records an override here and
    /// clearing/changing the query drops them, so the saved tree expansion is never mutated.
    tree_search_expansion: BTreeMap<String, bool>,
    tree_search_input: Entity<TextInput>,
    main_tab: MainTab,
    db_dialog: Option<DbDialog>,
    db_charset_combo: Option<Entity<ComboBox>>,
    db_collation_combo: Option<Entity<ComboBox>>,
    /// SQL Server owner dropdown (server logins) in the database dialog.
    db_owner_combo: Option<Entity<ComboBox>>,
    /// SQL Server recovery-model dropdown in the database dialog.
    db_recovery_combo: Option<Entity<ComboBox>>,
    /// SQL Server compatibility-level dropdown in the database dialog.
    db_compat_combo: Option<Entity<ComboBox>>,
    db_name_input: Option<Entity<TextInput>>,
    /// Focus of the read-only database name shown while editing (so its selection can be copied).
    db_name_focus: FocusHandle,
    /// The first-collection field of the New Database dialog (document stores).
    db_collection_input: Option<Entity<TextInput>>,
    /// The schema name typed in the "New Schema" dialog.
    schema_name_input: Option<Entity<TextInput>>,
    /// The pending "New Schema" dialog; `None` when it is closed.
    schema_dialog: Option<SchemaDialog>,
    /// Focus the schema name field on the next frame, once its inner state exists.
    schema_focus_pending: bool,
    /// The remark field inside the "Set Remark" dialog.
    db_remark_input: Option<Entity<TextInput>>,
    /// The pending "Set Remark" dialog; `None` when it is closed.
    db_remark_dialog: Option<DatabaseRemarkDialog>,
    /// Focus and select the remark field on the next frame, once its inner state exists.
    db_remark_focus_pending: bool,
    db_sql_focus: FocusHandle,
    db_sql_layout: RefCell<TextLayout>,
    db_sql_text: RefCell<String>,
    db_sql_anchor: usize,
    db_sql_cursor: usize,
    db_sql_selecting: bool,
    form_inputs: Option<FormInputs>,
    /// The ODBC driver dropdown, built when the form opens for an ODBC connection.
    form_odbc_driver: Option<Entity<ComboBox>>,
    /// The required general-page fields that were empty the last time 测试连接 / 保存并连接 ran, so
    /// the form can flag them inline. Cleared as soon as the user edits the offending field.
    form_errors: BTreeSet<FormField>,
    /// The tunnel-layer fields flagged as required by the same validation pass.
    form_tunnel_errors: BTreeSet<connection_form::TunnelField>,
    form_remote_errors: bool,
    /// The TLS / advanced text inputs of the connection window, keyed by field.
    form_extra_inputs: BTreeMap<connection_form::FormExtra, Entity<TextInput>>,
    /// The engine-specific connection inputs, keyed by their `ConnectionProfile::options` key.
    form_engine_inputs: BTreeMap<String, Entity<TextInput>>,
    /// The engine-specific `Select` field whose dropdown is open, keyed by its option key.
    form_engine_select_open: Option<String>,
    /// Where the open engine `Select`'s trigger sits, so its menu can be positioned.
    form_engine_select_anchor: Rc<RefCell<Point<Pixels>>>,
    /// The per-layer text inputs of the tunnel/proxy chain, parallel to `form.settings.tunnel`.
    form_tunnel_inputs: Vec<connection_form::TunnelInputs>,
    /// SSH options entered on the remote-driver page.
    form_remote_inputs: Option<connection_form::RemoteInputs>,
    /// The dialog that fills the form from a pasted connection string, while it is open.
    form_connection_string: Option<connection_string::ConnectionStringDialog>,
    /// What the last connection string filled in, shown under the form's tab bar.
    form_notice: Option<String>,
    /// The connection window's custom select (TLS mode): whether its menu is open and where its
    /// trigger sits.
    form_select_open: bool,
    form_select_anchor: Rc<RefCell<Point<Pixels>>>,
    /// The tunnel page's SSH auth-method select: whether its menu is open and where its trigger sits.
    form_tunnel_select_open: bool,
    form_tunnel_select_anchor: Rc<RefCell<Point<Pixels>>>,
    /// The form as it was when the window opened, so 重置 can restore it.
    form_initial: Option<ConnectionForm>,
    /// State for the connection form's 数据库 (visible-database filter) page.
    form_db_picker: connection_form::FormDatabasePicker,
    /// The OS window hosting the New/Edit Connection form, if open.
    connection_window: Option<WindowHandle<gpui_kit::component::Root>>,
    /// Focus target for the connection window, so ESC works before any field is focused.
    form_focus: FocusHandle,
    caret_visible: bool,
    password_prompt: Option<PasswordPrompt>,
    password_focus_pending: bool,
    rename_edit: Option<RenameEdit>,
    rename_blur: Option<Subscription>,
    rename_focus_pending: bool,
    page_size: u64,
    limit_records: bool,
    /// Whether the grid header shows each column's comment under its name. Set from the 数据 page
    /// of the Options window; off by default.
    grid_show_comments: bool,
    /// Whether the grid header shows each column's data type between its name and comment. Set from
    /// the 数据 page of the Options window; off by default.
    grid_show_types: bool,
    /// Whether the table designer's field list shows each column's default value. Set from the 表格
    /// page of the Options window; on by default.
    designer_show_defaults: bool,
    /// Whether the connection tree groups objects by schema (on, the default) or lists every
    /// schema's objects together under qualified names (Options → General; the sidebar button).
    tree_group_schemas: bool,
    /// Whether a single changed cell saves itself when its edit is left. Set from the 数据 page
    /// of the Options window; on by default.
    grid_auto_save: bool,
    /// The remembered field layout (字段筛选) per table grid, keyed by connection/database/table,
    /// persisted in settings.
    grid_field_layouts: BTreeMap<String, FieldLayout>,
    /// The remembered display-column layout per object detail list, keyed by page id, persisted in
    /// settings.
    object_list_layouts: BTreeMap<String, FieldLayout>,
    /// The remembered default sort per object detail list, keyed by page id, persisted in settings.
    object_list_sorts: BTreeMap<String, ListSortSetting>,
    /// Whether the Tables 详细列表's 配置显示列 popup is open.
    object_columns_open: bool,
    /// Window-space bottom-right anchor of the 配置显示列 button, so the popup hangs under it.
    object_columns_anchor: Rc<RefCell<Point<Pixels>>>,
    /// The in-progress display-column drag in the 配置显示列 popup.
    object_columns_drag: Option<object_columns::ObjectColumnsDrag>,
    /// The user's keymap overrides (command id -> keystrokes), edited on the Options window's
    /// 快捷键 page; see [`keymap`].
    shortcuts: BTreeMap<String, Vec<String>>,
    /// Keep the object search when switching tabs or databases (Options → General).
    preserve_object_search: bool,
    /// Restore the previous session at startup: connections, query tabs, open databases, table
    /// tabs and the main window's size, position and maximized state (Options → General, 启动时恢复).
    /// With it off the app starts clean with the default centered window.
    restore_session: bool,
    /// The main window's latest geometry, updated on resize/move/maximize and persisted on close
    /// while `restore_session` is on.
    window_geometry: Option<WindowGeometry>,
    /// Open connections, databases, tables and the other tree/list objects with a single click
    /// (Options → General, 单击模式; off means double-click, the default).
    single_click_open: bool,
    /// The most statements one query run may execute, 0 for no limit (Options → General).
    max_statements_per_run: u32,
    /// Stop a script at its first failing statement (Options → General).
    stop_on_error: bool,
    /// Each query tab's 信息 text, in a read-only editor (select, Shift+arrows, Ctrl+C), by tab id.
    query_info_editors: std::collections::HashMap<u64, Entity<ui::SqlEditor>>,
    /// A group query's current connection/statement error, in a read-only editor (select and
    /// Ctrl+C), by tab id. Only the page on screen is rendered, so one editor per tab is enough.
    batch_error_editors: std::collections::HashMap<u64, Entity<ui::SqlEditor>>,
    /// The numeric inputs of each open sequence page, by query tab id.
    sequence_inputs: std::collections::HashMap<u64, sequence::SequenceInputs>,
    /// The tab shown last frame, so a tab change (by click, Ctrl+Tab or a close) can move the
    /// keyboard focus to the newly shown pane and, unless the search is kept, clear it.
    last_shown_tab: Option<Option<TabTarget>>,
    /// The keystrokes (and contexts) the keymap was last bound with, so a change in the Options
    /// window can shadow the old ones (the keymap has no removal API).
    bound_keys: keymap::BoundKeys,
    /// The search text of each list that shares the object search box (表 / 视图 / 函数 / 查询),
    /// keyed by its page id. Every list keeps its own search, so 表's text never filters 视图 or
    /// 查询; 保留对象搜索 keeps them while the shown page, database or connection changes, and with
    /// it off a switch clears all of them.
    object_searches: BTreeMap<String, String>,
    /// The page whose text `object_search_input` currently shows, so switching pages swaps the
    /// field's content to that list's own search (see [`AppView::sync_object_search`]).
    search_box_page: Option<&'static str>,
    object_search_input: Entity<TextInput>,
    /// Scroll position of the backup/restore object picker, so it can show a vertical scrollbar.
    backup_objects_scroll: ScrollHandle,
    delete_confirm: Option<DeleteConfirm>,
    error_dialog: Option<String>,
    /// A long-running, confirm-free operation that blocks the content pane (dropping, emptying or
    /// truncating tables). The message is what the card says; `None` when nothing is running.
    busy: Option<String>,
    /// The cell clipboard every grid shares (see [`GridClipboard`]).
    grid_clipboard: Rc<RefCell<GridClipboard>>,
    /// Transient notifications queued for the next frame, which has the window needed to hand
    /// them to `Root`.
    pending_toasts: Vec<(ToastKind, String)>,
    /// Refresh feedback, kept apart so every refresh replaces the previous toast instead of
    /// stacking "refreshing" and "refreshed" messages on top of each other.
    refresh_toasts: Vec<(ToastKind, String)>,
    /// An explicit refresh of the object list: the connection/database whose load will confirm it
    /// with a "refreshed" toast once the data lands.
    refresh_object_feedback: Option<(usize, usize)>,
    /// Connections whose databases are being re-fetched by an explicit tree refresh; when the
    /// last one lands, a "refreshed" toast confirms the click.
    refresh_tree_feedback: Vec<usize>,
    /// Whether any connection of that tree refresh failed, so the closing toast reports it.
    refresh_tree_failed: bool,
    /// A close/navigate action waiting on the "discard unsaved changes?" confirmation.
    unsaved_confirm: Option<PendingAction>,
    /// Whether the currently-open modal dialog has already given its first field the focus.
    ///
    /// `Root` re-invokes a dialog's builder every frame, so a one-shot "focus the name field"
    /// guard must live outside the builder. Held here (one dialog is open at a time) so the
    /// guard survives across frames instead of re-stealing focus from the dialog's other
    /// controls — most visibly the search box of a combo box.
    dialog_focus_done: bool,
    /// The kind of dialog last opened through `Root`, if any.
    opened_dialog: Option<DialogKind>,
    /// Shared text-selection handle for every `[Msg]` log view (backup/restore/extract/dump/run
    /// SQL). One handle per window is enough — only one log is on screen at a time — and reusing it
    /// keeps a selection alive across the dialog's per-frame rebuilds while letting a drag select
    /// and copy across log lines.
    log_handle: gpui_kit::base::TextSelectionHandle,
    /// Where the log box's right-click menu (复制 / 全选) is open, in the backup window's space.
    /// Drawn by `backup_window_contents` so it survives that window's per-frame rebuilds.
    log_menu: Option<Point<Pixels>>,
    /// Whether the log's 全选 is active: every line is tinted as selected and 复制 takes the whole
    /// log. Cleared by a plain click in the log.
    log_select_all: bool,
    window_bounds_subscription: Option<Subscription>,
    theme_setting: ThemeSetting,
    theme: Theme,
    /// Theme last pushed into the managed inputs/combos, so `sync_input_themes` can skip when
    /// nothing changed instead of updating every input on every frame.
    synced_input_theme: Option<Theme>,
    language: LanguageSetting,
    options_language: LanguageSetting,
    language_combo: Option<Entity<ComboBox>>,
    /// The staged 常规 page theme, applied on 确定 like the titlebar's theme switch.
    options_theme: ThemeSetting,
    /// The 常规 page's theme dropdown, built on the first Options open.
    theme_combo: Option<Entity<ComboBox>>,
    /// Where the updater checks for and downloads a new release (选项 → 关于).
    update_source: UpdateSource,
    /// The staged 关于 page 更新源, applied on 确定 like every other Options setting.
    options_update_source: UpdateSource,
    /// The 关于 page's 更新源 dropdown, built on the first Options open.
    update_source_combo: Option<Entity<ComboBox>>,
    /// The SQL editor font family; empty means the built-in default.
    editor_font_family: String,
    editor_font_size: u32,
    /// The navigation panel's font family; empty means the system default.
    nav_font_family: String,
    /// The navigation panel's font size in px.
    nav_font_size: f32,
    /// The main panel's font family; empty means the system default.
    main_font_family: String,
    /// The main panel's font size in px.
    main_font_size: f32,
    /// The table grid's font family; empty means the system default.
    grid_font_family: String,
    /// The table grid's font size in px.
    grid_font_size: f32,
    /// Ctrl/⌘ + mouse wheel over a panel resizes its font.
    ui_ctrl_wheel_zoom: bool,
    editor_line_numbers: bool,
    editor_word_wrap: bool,
    /// Whether Ctrl + mouse wheel resizes the SQL editor's font (Options → 编辑器).
    editor_ctrl_wheel_zoom: bool,
    /// The Options window's selected left-nav page.
    options_section: OptionsSection,
    /// Staged editor settings, applied on OK so Cancel discards them.
    options_editor_font_family: String,
    options_editor_font_size: u32,
    /// The staged 常规 page navigation-panel font family and size, applied on OK.
    options_nav_font_family: String,
    options_nav_font_size: f32,
    /// The staged 常规 page main-panel font family and size, applied on OK.
    options_main_font_family: String,
    options_main_font_size: f32,
    /// The staged 数据 page table font family and size, applied on OK.
    options_grid_font_family: String,
    options_grid_font_size: f32,
    /// The staged 快捷键 page Ctrl + wheel zoom toggle, applied on OK.
    options_ui_ctrl_wheel_zoom: bool,
    options_editor_line_numbers: bool,
    options_editor_word_wrap: bool,
    /// The staged 编辑器 page toggle (Ctrl + wheel zooms the editor font), applied on OK.
    options_editor_ctrl_wheel_zoom: bool,
    /// The staged 数据 page toggle (grid field comments), applied on OK.
    options_grid_show_comments: bool,
    /// The staged 数据 page toggle (grid field types), applied on OK.
    options_grid_show_types: bool,
    /// The staged 表格 page toggle (show field defaults in the table designer), applied on OK.
    options_grid_show_defaults: bool,
    /// The staged 数据 page toggle (save a changed cell on leaving it), applied on OK.
    options_grid_auto_save: bool,
    /// The staged 常规 page toggle (keep the object search across tab switches), applied on OK.
    options_preserve_object_search: bool,
    /// The staged 常规 page toggle (restore the session at the next start), applied on OK.
    options_restore_session: bool,
    /// The staged 常规 page toggle (single-click opens objects), applied on OK.
    options_single_click_open: bool,
    /// The staged 常规 page toggle (group objects by schema), applied on OK.
    options_tree_group_schemas: bool,
    /// The staged 数据 page data directory, applied on OK. Empty means no valid value.
    options_data_dir: String,
    /// The 数据 page's editable data-directory field.
    options_data_dir_input: Option<Entity<TextInput>>,
    /// Why the last data-directory change failed, shown under the 数据 page's path.
    options_data_dir_error: Option<String>,
    /// A data-directory move is running on the blocking pool; the footer is disabled meanwhile.
    options_data_dir_moving: bool,
    /// Whether a successful move should close the Options window (确定) or keep it open (应用).
    options_data_dir_close: bool,
    /// The Users 详细列表's active sort (点击表头 column).
    users_sort: DetailSort,
    /// The Backup 详细列表's active sort (点击表头 column).
    backup_sort: DetailSort,
    /// The staged 常规 page statement limit (as typed) and stop-on-error toggle, applied on OK.
    options_max_statements: String,
    options_max_statements_input: Option<Entity<TextInput>>,
    options_stop_on_error: bool,
    /// The Options window's right-click menu on a setting: where, and the setting's label.
    options_copy_menu: Option<(Point<Pixels>, String)>,
    /// The setting the Options window points out (e.g. from the query's statement-limit notice).
    options_highlight: Option<&'static str>,
    /// The staged 快捷键 page overrides, applied on OK.
    options_shortcuts: BTreeMap<String, Vec<String>>,
    /// The id of the 快捷键 row that is waiting for a keystroke, if any.
    recording_shortcut: Option<&'static str>,
    /// One focus target per [`keymap::COMMANDS`] row, so clicking a capture field starts recording.
    options_shortcut_focus: Vec<FocusHandle>,
    /// The 快捷键 page's search box and its current text.
    options_shortcut_search: Option<Entity<TextInput>>,
    options_shortcut_filter: String,
    editor_font_combo: Option<Entity<ComboBox>>,
    editor_size_combo: Option<Entity<ComboBox>>,
    /// The 常规 / 数据 pages' panel font family and size dropdowns.
    nav_font_combo: Option<Entity<ComboBox>>,
    nav_size_combo: Option<Entity<ComboBox>>,
    main_font_combo: Option<Entity<ComboBox>>,
    main_size_combo: Option<Entity<ComboBox>>,
    grid_font_combo: Option<Entity<ComboBox>>,
    grid_size_combo: Option<Entity<ComboBox>>,
    /// The OS window hosting the Options dialog, if open.
    options_window: Option<WindowHandle<gpui_kit::component::Root>>,
    /// Installed font families captured when the Options window opens, feeding the font-family
    /// dropdowns (`TextSystem::all_font_names`).
    options_font_families: Vec<String>,
    /// Focus target for the Options window, so ESC works before any control is focused.
    options_focus: FocusHandle,
    /// Update-check state, driving the titlebar update button and the 关于 page.
    update_status: update::UpdateStatus,
    /// The newest release's version, once a check has found one.
    update_version: Option<String>,
    /// The newer release's notes (its GitHub release body), which the check reads along with the
    /// version. Only the release can carry them: the running build has no entry for a version newer
    /// than itself. Drives the changelog at the foot of 关于, which appears exactly while this is
    /// `Some` (see `update::changelog_panel`).
    update_notes: Option<String>,
    /// Live download progress for the in-flight install: `(bytes_downloaded, total_bytes)`.
    /// `total_bytes` is `None` until the server's `Content-Length` is known. Cleared when the
    /// install ends. Drives the titlebar percentage and the 关于 progress bar.
    update_progress: Option<(u64, Option<u64>)>,
    /// Whether the once-per-launch startup update check has been kicked off.
    update_checked: bool,
    /// Identifies the newest update check: a check that finishes after the 更新源 choice started
    /// another one is stale and must not overwrite the newer result.
    update_check_serial: u64,
    /// Last data revision handed to the cached `TreePane` / `TabBar`, so they re-render only when
    /// what they read from `AppView` actually changed (they are embedded with `.cached`, which
    /// otherwise freezes them until they are explicitly notified).
    tree_revision: u64,
    /// A cheap revision of everything [`TabBar`] reads, including the content width the panes
    /// leave it (a cached bar must be notified when that changes, e.g. a pane drag or toggle).
    tab_revision: u64,
    /// The connection tree's layout: nested groups holding connections (by profile id), in display
    /// order. Persisted in settings; the `connections` vector holds the live nodes themselves.
    tree_layout: Vec<GroupEntry>,
    /// The per-connection environment colour, keyed by profile id (see [`ConnectionColor`]).
    /// Persisted in settings; an absent entry means no colour.
    connection_colors: BTreeMap<String, String>,
    /// Per-database user remarks shown beside the database name in the connection tree, keyed by
    /// profile id and then database name.
    database_remarks: BTreeMap<String, BTreeMap<String, String>>,
    /// The group whose in-place rename editor is open, if any.
    group_rename: Option<GroupRenameEdit>,
    group_rename_focus_pending: bool,
    /// The group a to-be-created connection is filed under (set by the group menu's 新建连接).
    pending_group: Option<u64>,
    /// When the New Connection engine picker was opened from a group, the group the new connection
    /// should be filed under. `None` when opened from the toolbar.
    connect_menu_group: Option<u64>,
    /// A pending row press that may become a drag once the pointer moves far enough. The payloads
    /// are the pressed row alone, or the whole tree multi-selection when the pressed row is part
    /// of one.
    tree_press: Option<(Vec<TreeDragPayload>, Point<Pixels>)>,
    /// The in-progress drag over the connection tree, if any.
    tree_drag: Option<TreeDrag>,
    /// Window-space rectangles of the draggable tree rows (connections and groups), for the
    /// drag-and-drop hit test.
    tree_row_rects: std::collections::HashMap<String, Bounds<Pixels>>,
    /// The connection tree's multi-selection of connection/group rows (Explorer-style). Kept
    /// separate from the tree pane's active row (`TreePane::selected`), which still drives the
    /// content-pane scoping.
    tree_selection: ListSelection,
    /// The in-progress rubber-band drag over the connection tree, if any.
    tree_marquee: Option<MarqueeDrag>,
    /// The connection tree's window-space bounds (published by the tree pane), so the rubber band
    /// is clamped to it.
    tree_bounds: Option<Bounds<Pixels>>,
    /// Whether a SQLite database file is being dragged over the window, so the drop scrim is up.
    file_drop_active: bool,
    /// Whether the current drag's paths have already been inspected. A drag move fires constantly,
    /// and reading every dragged file's header on each move would be pointless disk I/O.
    file_drop_checked: bool,
    /// Raise the main window on the next frame. A second launch that forwards a SQLite file (the
    /// executable was the drop target) should bring the running app forward.
    pending_activate: bool,
    /// The profiles whose first database opens once their database list loads: a SQLite file
    /// dropped onto the window (or passed on the command line) opens its `main` database with it.
    pending_open_databases: BTreeSet<String>,
    /// The connection-tree host, which owns its own (drag-resizable) width so resizing only
    /// re-renders it, not the whole app.
    sidebar_host: Entity<SidebarHost>,
    /// The right-hand object-info pane, which likewise owns its width and its resize divider.
    info_pane: Entity<InfoPane>,
    /// Whether the connection-tree sidebar is shown (bottom-right toggle).
    sidebar_open: bool,
    /// Whether the right-hand object-info pane is shown (bottom-right toggle).
    info_open: bool,
    /// Whether the right-hand pane shows the selected row's edit form instead of the object
    /// details. Opened from the grid footer's 编辑表单 button (the two never show together).
    form_open: bool,
    /// The remembered list layout per page (详细列表 / 平铺网格), keyed by a stable page id and
    /// persisted in settings so each page keeps its own choice.
    view_modes: BTreeMap<String, String>,
    /// Optional saved-query root; None follows the active data directory.
    queries_dir: Option<std::path::PathBuf>,
    /// The configured query folder could not be read at the last scan.
    queries_dir_missing: bool,
    /// Remembered expanded databases per connection-profile id, restored when a connection's
    /// database list first loads.
    remembered_db_expansion: BTreeMap<String, Vec<String>>,
    /// The selection the info pane is currently loaded for, so async loads fire once per change.
    info_loaded_for: Option<String>,
    /// Whether the info pane must re-fetch its current selection on the next render even though
    /// the selected target did not change (an explicit refresh or a schema-changing write).
    info_refresh: bool,
    /// Monotonic token for the info pane's in-flight fetches; a response whose token no longer
    /// matches is dropped, so a refresh cannot be overwritten by an older load.
    info_request_id: u64,
    /// The connected server's `(version, sessions)` for the connection info pane.
    info_server: Loadable<(String, u64)>,
    /// The selected database's `(charset, collation)` for the database info pane.
    info_database: Loadable<DatabaseOptions>,
    /// The selected table `(connection, database, name)` driving the table info pane, set by the
    /// connection tree and the object list.
    info_table_selected: Option<(usize, usize, String)>,
    /// The selected table's status for the table info pane.
    info_table_status: Loadable<TableStatus>,
    /// The selected table's `CREATE` script for the table info pane's DDL view.
    info_table_ddl: Loadable<Option<String>>,
    /// Whether the table info pane shows the details or the DDL script.
    info_table_ddl_view: bool,
    /// Whether the DDL view's copy button is showing its "copied" confirmation.
    info_table_ddl_copied: bool,
    /// The selected stored routine `(connection, database, name, kind)` driving the routine info
    /// pane, set by the connection tree and the Functions object list.
    info_routine_selected: Option<(usize, usize, String, RoutineKind)>,
    /// The selected routine's details for the routine info pane.
    info_routine: Loadable<RoutineDetails>,
    /// The Users main tab's loaded accounts for `users_connection`.
    users: Loadable<Vec<UserAccount>>,
    /// The connection whose users the Users tab shows.
    users_connection: Option<usize>,
    /// The connected handle the Users list was loaded from, so reconnecting on the same index
    /// reloads instead of leaving a stale "not connected" message.
    users_connection_arc: Option<Arc<dyn Connection>>,
    /// The Users-list search text.
    user_search: String,
    user_search_input: Entity<TextInput>,
    /// The Users list's multi-selection (Explorer-style).
    users_selection: ListSelection,
    /// Which principals the Users tab lists: the engine's users/logins or its roles.
    users_scope: UserScope,
    /// Whether the **server** supports roles, as reported when the account list loaded. A server
    /// without them (MySQL ≤ 5.7) hides the 用户 / 角色 switch instead of offering an empty list.
    users_roles_supported: bool,
    /// An explicit 刷新 of the Users list, so its load confirms the click with a toast.
    users_refresh_feedback: bool,
    /// The Users list's row rectangles in window space, keyed by selection key, for the marquee.
    users_row_rects: std::collections::HashMap<String, Bounds<Pixels>>,
    /// The Users list's focus target.
    users_focus: FocusHandle,
    /// The Users list's 平铺网格 scroll state.
    users_grid: ColumnGrid,
    /// The Backup list's multi-selection (Explorer-style).
    backups_selection: ListSelection,
    /// The Backup list's row rectangles in window space, for the marquee.
    backups_row_rects: std::collections::HashMap<String, Bounds<Pixels>>,
    /// The 传输 configurations list's multi-selection (Explorer-style).
    transfers_selection: ListSelection,
    /// The 传输 configurations list's row rectangles in window space, for the marquee.
    transfers_row_rects: std::collections::HashMap<String, Bounds<Pixels>>,
    /// The OS window hosting the 传输 workbench, if open.
    sync_window: Option<WindowHandle<gpui_kit::component::Root>>,
    /// Focus target for the 传输 window, so ESC closes it before any control is focused.
    sync_window_focus: FocusHandle,
    /// The table/view object list's multi-selection (Explorer-style).
    objects_selection: ListSelection,
    /// The object list's row rectangles in window space, for the marquee.
    objects_row_rects: std::collections::HashMap<String, Bounds<Pixels>>,
    /// The in-progress rubber-band drag over one of the flat lists, if any.
    marquee: Option<(MarqueeTarget, MarqueeDrag)>,
    /// The routine editor's find bar field.
    routine_find_input: Entity<TextInput>,
    /// The account highlighted in the Users list, as an index into `users`.
    selected_user: Option<usize>,
    /// Keeps the Users list's scroll position across re-renders, plus the 详细列表's horizontal
    /// scroll (the header scrolls with the rows) and its scrollbar-thumb drags.
    users_detail_scroll: DetailScroll,
    /// The Users 详细列表's content-fitted / user-resized column widths.
    users_columns: Rc<RefCell<DetailColumns>>,
    /// The selected account's details, for the info pane.
    info_user: Loadable<UserDetails>,
    /// The open account window, if any: the create/edit flow launched from the Users toolbar.
    create_user_dialog: Option<user_create::UserCreateDialog>,
    /// The dialog's identity fields.
    create_user_user: Option<Entity<TextInput>>,
    create_user_host: Option<Entity<TextInput>>,
    create_user_password: Option<Entity<TextInput>>,
    create_user_confirm: Option<Entity<TextInput>>,
    /// The dialog's plugin and password-expiry dropdowns.
    create_user_plugin_combo: Option<Entity<ComboBox>>,
    /// The dialog's 类型 dropdown (用户 / 组 / 角色), for engines that separate them.
    create_user_kind_combo: Option<Entity<ComboBox>>,
    create_user_expiry_combo: Option<Entity<ComboBox>>,
    /// The dialog's password-expiry interval (days) field, shown for the INTERVAL policy.
    create_user_expiry_days: Option<Entity<TextInput>>,
    /// The dialog's password-valid-until field (PostgreSQL's `VALID UNTIL`).
    create_user_password_valid_until: Option<Entity<TextInput>>,
    /// The dialog's Oracle DEFAULT TABLESPACE field.
    create_user_default_tablespace: Option<Entity<TextInput>>,
    /// The dialog's Oracle PROFILE field.
    create_user_profile: Option<Entity<TextInput>>,
    /// The dialog's Oracle tablespace-quota field.
    create_user_tablespace_quota: Option<Entity<TextInput>>,
    /// The dialog's resource-limit fields.
    create_user_max_questions: Option<Entity<TextInput>>,
    create_user_max_updates: Option<Entity<TextInput>>,
    create_user_max_connections: Option<Entity<TextInput>>,
    create_user_max_user_connections: Option<Entity<TextInput>>,
    /// The 权限 database filter.
    create_user_database_search: Option<Entity<TextInput>>,
    /// The 用户映射 section's fields for the active database.
    create_user_mapping_user: Option<Entity<TextInput>>,
    create_user_mapping_schema: Option<Entity<TextInput>>,
    /// The SQL Server 常规 section's verification / default-database dropdowns.
    create_user_verification_combo: Option<Entity<ComboBox>>,
    create_user_default_database_combo: Option<Entity<ComboBox>>,
    /// The SQL Server 常规 section's remaining fields.
    create_user_old_password: Option<Entity<TextInput>>,
    create_user_default_language: Option<Entity<TextInput>>,
    create_user_certificate: Option<Entity<TextInput>>,
    create_user_asymmetric_key: Option<Entity<TextInput>>,
    create_user_credential: Option<Entity<TextInput>>,
    /// The MySQL 高级 section's SSL type dropdown and its cipher/issuer/subject fields.
    create_user_ssl_combo: Option<Entity<ComboBox>>,
    create_user_ssl_cipher: Option<Entity<TextInput>>,
    create_user_ssl_issuer: Option<Entity<TextInput>>,
    create_user_ssl_subject: Option<Entity<TextInput>>,
    /// The OS window hosting the "New User" dialog, if open.
    create_user_window: Option<WindowHandle<gpui_kit::component::Root>>,
    /// Focus target for the account window: focusing it at open keeps ESC (and any key handler on
    /// the window root) working even when no field has the focus.
    create_user_focus: FocusHandle,
    /// The open 对象权限 window's manager entity (kept so theme changes reach it).
    object_privileges: Option<Entity<privilege_manager::PrivilegeManager>>,
    /// The OS window hosting the 对象权限 manager, if open.
    object_privileges_window: Option<WindowHandle<gpui_kit::component::Root>>,
    /// The open extension-management window's entity, if any.
    extension_manager: Option<Entity<extension_manager::ExtensionManager>>,
    /// The OS window hosting the extension-management window, if open.
    extension_window: Option<WindowHandle<gpui_kit::component::Root>>,
    /// The OS window hosting the Backup/Restore UI, if open.
    backup_window: Option<WindowHandle<gpui_kit::component::Root>>,
    /// The open export wizard, if any.
    export_wizard: Option<ExportWizard>,
    /// The 导出 scope confirmation waiting for the user (table page vs all records, or which
    /// query results), shown before the wizard window opens.
    export_choice: Option<ExportChoice>,
    /// The multi-select dropdown of [`ExportChoice`] when the choice is over query results. It is
    /// an entity of its own so the popup keeps its state across the dialog's per-frame renders.
    export_choice_combo: Option<Entity<ComboBox>>,
    /// The OS window hosting the export wizard, if open.
    export_window: Option<WindowHandle<gpui_kit::component::Root>>,
    /// The open import wizard, if any.
    import_wizard: Option<ImportWizard>,
    /// The OS window hosting the import wizard, if open.
    import_window: Option<WindowHandle<gpui_kit::component::Root>>,
    /// Focus targets for the child windows, so ESC closes them before any control is focused.
    export_focus: FocusHandle,
    import_focus: FocusHandle,
    export_connections_focus: FocusHandle,
    backup_window_focus: FocusHandle,
    /// The main window's id, so closing it also closes the Backup/Restore window.
    main_window_id: Option<WindowId>,
    /// Keeps the window-closed listener alive, so closing the OS window clears the dialog state.
    _window_closed: Subscription,
}

mod backup;
mod changelog;
mod collection;
mod connection_form;
mod connection_string;
mod database;
mod db_dialog;
mod design;
mod design_view;
mod dialogs;
mod dump;
mod export;
mod extension_manager;
mod file_dialog;
mod file_drop;
mod form;
mod geometry_preview;
mod grid;
mod grid_cell;
mod grid_commit;
mod grid_document;
mod grid_document_view;
mod grid_fields;
mod grid_fill;
mod grid_find;
mod grid_input;
mod grid_key;
mod grid_menu;
mod grid_scroll;
mod grid_toolbar;
mod grid_value;
mod grid_view;
mod groups;
mod import;
mod info_pane;
mod keymap;
pub(crate) mod line_edit;
mod list_ops;
mod mcp;
mod object_columns;
mod objects;
mod options;
mod privilege_manager;
mod query;
mod query_editor;
mod query_view;
pub(crate) mod redis_lex;
mod routine;
mod routine_view;
mod runsql;
mod script;
mod scroll_axis;
mod sequence;
mod sidebar;
mod sql_completion;
mod sql_diagnostics;
pub(crate) mod sql_lex;
mod sql_snippets;
mod sync;
mod table_paste;
mod table_transfer;
#[cfg(test)]
mod table_transfer_live;
mod tabs;
mod toolbar;
mod transfer;
mod tree;
mod ui;
mod update;
mod user;
mod user_create;
mod view;
mod view_view;
mod widgets;
mod window_geometry;
mod workspace;
mod workspaces_view;

use info_pane::{InfoPane, SidebarHost};

/// A configured shortcut, formatted for display: `"secondary-r"` reads `Ctrl+R` on Windows/Linux
/// and `⌘R` on macOS. The `secondary` modifier is platform-dependent, so the keystroke is parsed
/// against `os` — `Keystroke::parse` only takes a `'static` string.
fn shortcut_label(shortcut: &str, os: OperatingSystem) -> String {
    Keystroke::parse_with_os(shortcut, os)
        .map_or_else(|_| shortcut.to_string(), |key| Kbd::format(&key))
}

/// Await an asynchronous `open_window` request, then record the window handle or report the error.
///
/// `App::open_window` returns a `Task`: dropping it cancels the request, so every opener hands it
/// here instead of dropping it. The store closure runs on the main thread once the window exists;
/// the error path fills the shared error dialog, exactly as the synchronous `match` did.
pub(super) fn store_opened_window<V: 'static>(
    app: WeakEntity<AppView>,
    opened: gpui::Task<anyhow::Result<WindowHandle<V>>>,
    cx: &mut App,
    store: impl FnOnce(&mut AppView, WindowHandle<V>) + 'static,
) {
    cx.spawn(async move |cx| {
        let opened = opened.await;
        let _ = cx.update(|cx| {
            app.update(cx, |app, cx| match opened {
                Ok(handle) => {
                    store(app, handle);
                    cx.notify();
                }
                Err(error) => {
                    app.error_dialog = Some(error.to_string());
                    cx.notify();
                }
            })
        });
    })
    .detach();
}

/// Opens a test window synchronously with gpui-kit's `Root` as the window view.
///
/// `gpui_kit::open_window` now returns a task; driving it through the test scheduler's `block_on`
/// parks while the window-open work still needs the dispatcher, which deadlocks. The test harness
/// has a synchronous opener, and the kit `Root` (which carries dialogs and the text-selection
/// layer) is what it is given.
#[cfg(test)]
pub(crate) fn open_test_window<V: Render>(
    cx: &mut gpui::TestAppContext,
    window_size: gpui::Size<gpui::Pixels>,
    view: Entity<V>,
) -> (gpui::AnyWindowHandle, Entity<V>) {
    use std::ops::Deref as _;

    let root_view = view.clone();
    let handle = cx.open_window(window_size, move |window, cx| {
        gpui_kit::component::Root::new(root_view, window, cx)
    });
    (*handle.deref(), view)
}

impl AppView {
    /// The first keystroke bound to keymap command `id`, formatted for display (a toolbar
    /// tooltip), or `None` when the command is unbound.
    fn command_shortcut_label(&self, id: &str, os: OperatingSystem) -> Option<String> {
        let command = keymap::command(id)?;
        keymap::keys_for(command, &self.shortcuts)
            .first()
            .map(|key| shortcut_label(key, os))
    }
}

/// The language to start in on a first launch: the system locale's language when the app ships
/// that language, English otherwise. Traditional Chinese locales (Taiwan, Hong Kong, Macau or an
/// explicit `Hant` script) map to Traditional Chinese; other Chinese locales are Simplified.
fn detect_system_language() -> LanguageSetting {
    language_from_system_locale(sys_locale::get_locale().as_deref())
}

/// The mapping behind [`detect_system_language`], split out so it can be tested without depending
/// on the machine's actual locale.
fn language_from_system_locale(locale: Option<&str>) -> LanguageSetting {
    let Some(locale) = locale else {
        return LanguageSetting::En;
    };
    let locale = locale.to_ascii_lowercase().replace('_', "-");
    if locale.starts_with("zh") {
        let traditional = locale.contains("hant")
            || (!locale.contains("hans")
                && (locale.contains("-tw") || locale.contains("-hk") || locale.contains("-mo")));
        return if traditional {
            LanguageSetting::ZhTw
        } else {
            LanguageSetting::ZhCn
        };
    }
    if locale.starts_with("ja") {
        return LanguageSetting::Ja;
    }
    if locale.starts_with("ko") {
        return LanguageSetting::Ko;
    }
    if locale.starts_with("ru") {
        return LanguageSetting::Ru;
    }
    LanguageSetting::En
}

/// Load the persisted settings, applying the OS language on a first launch (before `settings.json`
/// exists) and persisting it. Later launches keep whatever the user last chose.
pub(crate) fn load_startup_settings(config: &ConfigStore) -> AppSettings {
    let mut settings = config.load_settings().unwrap_or_default();
    if !config.settings_path().exists() {
        settings.language = detect_system_language();
        let _ = config.save_settings(&settings);
    }
    settings
}

/// The main window's opening bounds and target display: the remembered geometry when it is still
/// visible, else the default centered window. Called before the window opens.
pub(crate) fn startup_window_location(
    remember: bool,
    saved: Option<WindowGeometry>,
    cx: &App,
) -> (WindowBounds, Option<gpui::DisplayId>) {
    window_geometry::startup_window_location(remember, saved, cx)
}

impl AppView {
    #[cfg(test)]
    pub fn new(
        registry: Arc<DriverRegistry>,
        config: Arc<ConfigStore>,
        runtime: Arc<Runtime>,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let settings = load_startup_settings(&config);
        Self::new_with_settings(registry, config, runtime, settings, cx)
    }

    /// Build the view from settings `main` already loaded for the locale and window geometry,
    /// avoiding a second read/parse of `settings.json` on the startup path.
    pub(crate) fn new_with_settings(
        registry: Arc<DriverRegistry>,
        config: Arc<ConfigStore>,
        runtime: Arc<Runtime>,
        settings: AppSettings,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let (workspaces, workspace_config_writable, workspace_load_error) =
            match config.load_workspaces() {
                Ok(file) => (file, true, None),
                Err(error) => (
                    rustgrid_config::WorkspacesFile::default(),
                    false,
                    Some(error.to_string()),
                ),
            };
        let secrets = config.load_secrets().unwrap_or_default();
        let data_dir = config.root().display().to_string();
        // 启动时恢复 owns every bit of restored tree state — the open connections/databases as well
        // as the expansion of connections, databases and groups. With it off, the tree starts
        // collapsed rather than reopening the groups the previous launch left expanded.
        let restore_session = settings.restore_session;

        let connections: Vec<ConnectionNode> = config
            .load_profiles()
            .unwrap_or_default()
            .into_iter()
            .map(|mut profile| {
                let password = secrets.get(&profile.id).cloned();
                let remote_secret = secrets
                    .get(&crate::form::remote_secret_key(&profile.id))
                    .cloned();
                profile.settings.remote.secret = remote_secret.clone().unwrap_or_default();
                let password_saved = password.is_some() || remote_secret.is_some();
                let expanded =
                    restore_session && settings.expanded_connections.contains(&profile.id);
                ConnectionNode {
                    profile,
                    password,
                    password_saved,
                    status: ConnectionStatus::Disconnected,
                    databases: Loadable::Idle,
                    expanded,
                }
            })
            .collect();

        let remembered_db_expansion = if restore_session {
            settings.expanded_databases.clone()
        } else {
            BTreeMap::new()
        };
        let theme_setting = settings.theme;
        let language = settings.language;
        // Reconcile the persisted tree layout with the profiles that actually loaded: drop entries
        // for removed connections and append any connection the layout does not mention yet.
        let mut tree_layout = settings.groups.clone();
        groups::reconcile_tree(&mut tree_layout, &connections);
        if !restore_session {
            groups::collapse_all(&mut tree_layout);
        }
        let _ = config.migrate_legacy_queries();
        let query_files = query::scan_query_files(&config);
        let backup_configs = config.load_backups().unwrap_or_default();
        let transfer_configs = config.load_transfers().unwrap_or_default();
        let database_cache = config.load_database_cache().unwrap_or_default();
        // Fixed editing mechanics, not user commands (those are the keymap's, below). Claim Tab
        // inside the cell editor so it advances to the next cell rather than moving window focus
        // (which is what the `Root` context binds it to).
        cx.bind_keys([
            KeyBinding::new("tab", NextCell, Some(GRID_CELL_CONTEXT)),
            KeyBinding::new("shift-tab", PrevCell, Some(GRID_CELL_CONTEXT)),
            // Vertical cell movement while the in-place editor holds focus. The `GridCell > Input`
            // predicate ties with the kit's own `Input` binding at the same depth, and later
            // bindings win, so the grid's action takes over the keystroke.
            KeyBinding::new("up", MoveCellUp, Some(GRID_CELL_INPUT_CONTEXT)),
            KeyBinding::new("down", MoveCellDown, Some(GRID_CELL_INPUT_CONTEXT)),
            // Tab / Shift+Tab walking the table designer's fields grid.
            KeyBinding::new("tab", NextDesignerCell, Some(DESIGNER_CONTEXT)),
            KeyBinding::new("shift-tab", PrevDesignerCell, Some(DESIGNER_CONTEXT)),
            // Up/Down in a designer cell editor commit and move the selected row, like the grid's
            // cell editor. They are bound at the input context because the kit's own MoveUp/MoveDown
            // consumes those keys for a single-line field.
            KeyBinding::new("up", DesignerRowUp, Some(DESIGNER_CELL_INPUT_CONTEXT)),
            KeyBinding::new("down", DesignerRowDown, Some(DESIGNER_CELL_INPUT_CONTEXT)),
            // Tab confirms the highlighted completion item exactly like Enter does. gpui-kit only
            // handles Enter (its completion menu checks `input::Enter`), so this binding ties with
            // the kit's `Tab -> IndentInline` at the same context depth and, being registered
            // later, wins; the handler lets the keystroke fall through to the kit when no menu is
            // open (see `AppView::render_query_editor`).
            KeyBinding::new("tab", AcceptCompletion, Some(QUERY_EDITOR_INPUT_CONTEXT)),
        ]);
        // Every user command's keystrokes: built-in defaults, replaced by the settings' overrides,
        // and re-bound when the Options window applies a change.
        let bound_keys = keymap::bind_keymap(cx, &settings.shortcuts, &[]);
        // Restore the last session once the view exists — unless 启动时恢复 is off, in which case
        // nothing is restored *and* nothing is saved (a session file is only written once
        // `restore_session` has run), so the next start is a clean one.
        let restore_session = settings.restore_session;
        if restore_session {
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |view, cx| view.restore_session(cx));
            })
            .detach();
        }
        // A later launch that was handed a file (dragging it onto RustGrid.exe) cannot open a
        // window of its own — the single-instance guard stops it — so it drops the path into a
        // small temp file for this instance to pick up (see `single_instance`). The file usually
        // does not exist, so the poll costs one failed `exists` check every 300 ms.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let paths = crate::single_instance::take_forwarded_paths();
                if paths.is_empty() {
                    continue;
                }
                let opened = this.update(cx, |view, cx| {
                    view.pending_activate = true;
                    for path in paths {
                        view.open_external_path(path, cx);
                    }
                    cx.notify();
                });
                if opened.is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.on_app_quit(|view, cx| {
            view.save_session_now(cx);
            view.persist_main_window_close(None);
            async {}
        })
        .detach();
        // Workspace-wide commands, handled at app level so they work wherever the focus is.
        {
            let weak = cx.weak_entity();
            (**cx).on_action(move |_: &NewQueryTab, cx: &mut App| {
                let _ = weak.update(cx, |view, cx| view.open_new_query(cx));
            });
            let weak = cx.weak_entity();
            (**cx).on_action(move |_: &RefreshPage, cx: &mut App| {
                let _ = weak.update(cx, |view, cx| view.refresh_current_page(cx));
            });
            let weak = cx.weak_entity();
            (**cx).on_action(move |_: &CloseActiveTab, cx: &mut App| {
                let _ = weak.update(cx, |view, cx| view.close_active_tab(cx));
            });
            let weak = cx.weak_entity();
            (**cx).on_action(move |_: &Quit, cx: &mut App| {
                let _ = weak.update(cx, |view, cx| view.request_quit_shortcut(cx));
            });
            // The keyboard's 关闭其他选项卡 / 全部关闭 act on the tab that is active, like their
            // menu rows act on the tab that was right-clicked.
            let weak = cx.weak_entity();
            (**cx).on_action(move |_: &CloseOtherTabs, cx: &mut App| {
                let _ = weak.update(cx, |view, cx| {
                    if let Some(target) = view.current_tab(cx) {
                        view.close_other_tabs(target, cx);
                    }
                });
            });
            let weak = cx.weak_entity();
            (**cx).on_action(move |_: &CloseAllTabs, cx: &mut App| {
                let _ = weak.update(cx, |view, cx| view.close_all_tabs(cx));
            });
            let weak = cx.weak_entity();
            (**cx).on_action(move |_: &NextTab, cx: &mut App| {
                let _ = weak.update(cx, |view, cx| view.cycle_tab(1, cx));
            });
            let weak = cx.weak_entity();
            (**cx).on_action(move |_: &PrevTab, cx: &mut App| {
                let _ = weak.update(cx, |view, cx| view.cycle_tab(-1, cx));
            });
        }
        // The native OS application menu (see `build_app_menus`): About / Settings / Quit, since
        // nothing else populates it and macOS otherwise shows a bare "RustGrid" entry with no ⌘Q.
        {
            let weak = cx.weak_entity();
            (**cx).on_action(move |_: &OpenAboutMenu, cx: &mut App| {
                let _ = weak.update(cx, |view, cx| view.open_about(cx));
            });
            let weak = cx.weak_entity();
            (**cx).on_action(move |_: &OpenSettingsMenu, cx: &mut App| {
                let _ = weak.update(cx, |view, cx| view.open_options(cx));
            });
        }
        cx.set_menus(build_app_menus());
        let app = cx.weak_entity();
        let app_entity = cx.entity();
        let tree_pane = cx.new(|cx| TreePane::new(app.clone(), cx));
        let sidebar_host = cx.new(|cx| SidebarHost::new(app.clone(), &app_entity, cx));
        let info_pane = cx.new(|cx| InfoPane::new(app.clone(), &app_entity, &tree_pane, cx));
        let window_closed = cx.on_window_closed({
            let weak = app.clone();
            move |cx, id| {
                if let Some(app) = weak.upgrade() {
                    app.update(cx, |app, cx| app.on_window_closed(id, cx));
                }
            }
        });

        Self {
            registry,
            config,
            pending_session_tables: Vec::new(),
            pending_session_active: None,
            pending_session_databases: Vec::new(),
            pending_session_current: None,
            session_restored: false,
            session_signature_saved: 0,
            session_save_pending: false,
            runtime,
            mcp: mcp::AgentState::default(),
            connections,
            grids: Vec::new(),
            designs: Vec::new(),
            queries: Vec::new(),
            active_design: None,
            tab_sequence: RefCell::new(Vec::new()),
            next_design_id: 0,
            active_query: None,
            next_query_id: 0,
            query_files,
            saved_query_selected: None,
            query_selection: ListSelection::default(),
            query_row_rects: std::collections::HashMap::new(),
            query_clipboard: None,
            table_clipboard: None,
            query_rename: None,
            query_rename_blur: None,
            query_rename_focus_pending: false,
            query_list_focus: cx.focus_handle(),
            query_timer_scheduled: false,
            query_sort: QuerySort::default(),
            query_grid: ColumnGrid::default(),
            backup_configs,
            transfer_configs,
            backup_files: Vec::new(),
            sync: {
                let mut sync = sync::SyncState::new(cx);
                sync.hide_same = settings.sync_hide_same;
                sync
            },
            backup_selected: None,
            new_backup_dialog: None,
            restore_dialog: None,
            extract_dialog: None,
            dump_dialog: None,
            run_sql_dialog: None,
            import_submenu: false,
            import_zone: Rc::new(RefCell::new(SubmenuZone::default())),
            backup_name_input: None,
            backup_name_focus_pending: false,
            backup_clipboard: None,
            backup_rename: None,
            backup_rename_blur: None,
            backup_rename_focus_pending: false,
            backup_focus: cx.focus_handle(),
            backup_detail_scroll: DetailScroll::default(),
            backup_columns: Rc::new(RefCell::new(DetailColumns::default())),
            backup_grid: ColumnGrid::default(),
            backup_search: String::new(),
            backup_search_input: {
                let weak = app.clone();
                cx.new(move |cx| {
                    TextInput::new(
                        Theme::dark(),
                        "",
                        TextInputOptions {
                            placeholder: t!("backup.search").to_string().into(),
                            icon: Some("icons/search.svg"),
                            clearable: true,
                            ..Default::default()
                        },
                        cx,
                    )
                    .on_change(Rc::new(move |text, _window, cx| {
                        let _ = weak.update(cx, |app, cx| {
                            app.backup_search = text.to_string();
                            cx.notify();
                        });
                    }))
                })
            },
            save_query_dialog: None,
            query_name_input: None,
            export_connections_dialog: None,
            export_connections_window: None,
            create_table_dialog: None,
            create_table_input: None,
            copy_table_dialog: None,
            copy_table_input: None,
            copy_tables_confirm: None,
            paste_table_dialog: None,
            paste_tables_progress: None,
            collection_dialog: None,
            collection_name_input: None,
            collection_validator_input: None,
            collection_level_combo: None,
            collection_action_combo: None,
            new_key_dialog: None,
            new_key_name_input: None,
            new_key_ttl_input: None,
            new_key_type_combo: None,
            new_key_value_input: None,
            new_key_field_input: None,
            new_key_score_input: None,
            key_ttl_dialog: None,
            key_ttl_input: None,
            save_connection_combo: None,
            save_database_combo: None,
            save_schema_combo: None,
            database_cache,
            save_query_focus_pending: false,
            query_focus: cx.focus_handle(),
            query_focus_pending: false,
            query_focus_attempts: 0,
            grid_focus_pending: false,
            query_editors: Vec::new(),
            query_diagnostic_tasks: Vec::new(),
            preview_editors: std::collections::HashMap::new(),
            preview_decorations: std::collections::HashMap::new(),
            completion_catalog: Arc::new(std::sync::RwLock::new(
                sql_completion::CompletionCatalog::default(),
            )),
            query_detail_scroll: DetailScroll::default(),
            query_detail_columns: Rc::new(RefCell::new(DetailColumns::default())),
            query_connection_combo: None,
            query_database_combo: None,
            query_schema_combo: None,
            query_result_height: QUERY_RESULT_DEFAULT_HEIGHT,
            query_column_cache: RefCell::new(std::collections::HashMap::new()),
            completion_generation: 0,
            active_grid: None,
            next_grid_id: 0,
            form: None,
            editing: None,
            test_status: TestStatus::Idle,
            test_abort: None,
            test_generation: 0,
            context_menu: None,
            context_menu_key: None,
            context_menu_view: None,
            context_menu_sub: None,
            tab_menu: None,
            tab_menu_key: None,
            tab_menu_view: None,
            tab_menu_sub: None,
            main_panes: None,
            main_panes_sub: None,
            query_split: None,
            theme_menu_open: false,
            theme_menu_anchor: Rc::new(RefCell::new(Point::default())),
            connect_menu_open: false,
            connect_menu_anchor: Rc::new(RefCell::new(Point::default())),
            object_pane: None,
            tab_bar: cx.new(|_| TabBar::new(app.clone())),
            tree_pane,
            main_tab: MainTab::Tables,
            db_dialog: None,
            db_charset_combo: None,
            db_collation_combo: None,
            db_owner_combo: None,
            db_recovery_combo: None,
            db_compat_combo: None,
            db_name_input: None,
            db_name_focus: cx.focus_handle(),
            db_collection_input: None,
            schema_name_input: None,
            schema_dialog: None,
            schema_focus_pending: false,
            db_remark_input: None,
            db_remark_dialog: None,
            db_remark_focus_pending: false,
            db_sql_focus: cx.focus_handle(),
            db_sql_layout: RefCell::new(TextLayout::default()),
            db_sql_text: RefCell::new(String::new()),
            db_sql_anchor: 0,
            db_sql_cursor: 0,
            db_sql_selecting: false,
            form_inputs: None,
            form_odbc_driver: None,
            form_errors: BTreeSet::new(),
            form_tunnel_errors: BTreeSet::new(),
            form_remote_errors: false,
            form_extra_inputs: BTreeMap::new(),
            form_engine_inputs: BTreeMap::new(),
            form_engine_select_open: None,
            form_engine_select_anchor: Rc::new(RefCell::new(Point::default())),
            form_tunnel_inputs: Vec::new(),
            form_remote_inputs: None,
            form_connection_string: None,
            form_notice: None,
            form_select_open: false,
            form_select_anchor: Rc::new(RefCell::new(Point::default())),
            form_tunnel_select_open: false,
            form_tunnel_select_anchor: Rc::new(RefCell::new(Point::default())),
            form_initial: None,
            form_db_picker: connection_form::FormDatabasePicker::default(),
            connection_window: None,
            form_focus: cx.focus_handle(),
            caret_visible: true,
            password_prompt: None,
            password_focus_pending: false,
            rename_edit: None,
            rename_blur: None,
            rename_focus_pending: false,
            page_size: DEFAULT_PAGE_SIZE,
            limit_records: true,
            grid_show_comments: settings.grid_show_comments,
            grid_show_types: settings.grid_show_types,
            designer_show_defaults: settings.designer_show_defaults,
            tree_group_schemas: settings.tree_group_schemas,
            grid_auto_save: settings.grid_auto_save,
            grid_field_layouts: settings.grid_field_layouts.clone(),
            object_list_layouts: settings.object_list_layouts.clone(),
            object_list_sorts: settings.object_list_sorts.clone(),
            object_columns_open: false,
            object_columns_anchor: Rc::new(RefCell::new(Point::default())),
            object_columns_drag: None,
            shortcuts: settings.shortcuts.clone(),
            preserve_object_search: settings.preserve_object_search,
            restore_session: settings.restore_session,
            window_geometry: if restore_session {
                settings.window_geometry
            } else {
                None
            },
            single_click_open: settings.single_click_open,
            max_statements_per_run: settings.max_statements_per_run,
            stop_on_error: settings.stop_on_error,
            update_source: settings.update_source,
            query_info_editors: std::collections::HashMap::new(),
            sequence_inputs: std::collections::HashMap::new(),
            batch_error_editors: std::collections::HashMap::new(),
            last_shown_tab: None,
            bound_keys,
            object_searches: BTreeMap::new(),
            search_box_page: None,
            backup_objects_scroll: ScrollHandle::new(),
            object_search_input: {
                let weak = app.clone();
                cx.new(move |cx| {
                    TextInput::new(
                        Theme::dark(),
                        "",
                        TextInputOptions {
                            placeholder: t!("object.search").to_string().into(),
                            icon: Some("icons/search.svg"),
                            clearable: true,
                            ..Default::default()
                        },
                        cx,
                    )
                    .on_change(Rc::new({
                        let weak = weak.clone();
                        move |text, _window, cx| {
                            let _ = weak.update(cx, |app, cx| {
                                app.set_object_search(text.to_string(), cx);
                            });
                        }
                    }))
                    // Esc clears the search and lists every object again. Deferred: this runs
                    // inside the field's own key handler, and clearing writes back to the field,
                    // which must not be updated while it is handling the key (that aborted the app).
                    .on_cancel(Rc::new(move |_window, cx| {
                        let weak = weak.clone();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |app, cx| app.clear_object_search(cx));
                        });
                    }))
                })
            },
            tree_search: String::new(),
            tree_search_expansion: BTreeMap::new(),
            tree_search_input: {
                let weak = app.clone();
                cx.new(move |cx| {
                    TextInput::new(
                        Theme::dark(),
                        "",
                        TextInputOptions {
                            placeholder: t!("sidebar.search").to_string().into(),
                            icon: Some("icons/search.svg"),
                            clearable: true,
                            ..Default::default()
                        },
                        cx,
                    )
                    .on_change(Rc::new({
                        let weak = weak.clone();
                        move |text, _window, cx| {
                            let _ = weak.update(cx, |app, cx| {
                                app.set_tree_search(text.to_string(), cx);
                            });
                        }
                    }))
                    // Down / Up moves the focus from the field into the filtered rows — the first
                    // / last table result — so a found table can be picked from the keyboard; the
                    // tree's own arrows and Enter take over from there. Select the row straight
                    // through the tree entity: `TreePane::nav_select` writes the app's tree
                    // selection, so running it inside an `AppView` update would re-enter that
                    // update and panic.
                    .on_arrow(Rc::new({
                        let weak = weak.clone();
                        move |down, window, cx| {
                            let Some(app) = weak.upgrade() else {
                                return;
                            };
                            let tree = app.read(cx).tree_pane.clone();
                            tree.update(cx, |tree, cx| tree.focus_search_result(down, window, cx));
                        }
                    }))
                    // Esc clears the filter and shows the whole tree again. Deferred for the same
                    // reason as the object search: clearing writes back to the field, which must
                    // not happen while it is handling the key.
                    .on_cancel(Rc::new(move |_window, cx| {
                        let weak = weak.clone();
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |app, cx| app.clear_tree_search(cx));
                        });
                    }))
                })
            },
            delete_confirm: None,
            error_dialog: workspace_load_error,
            workspace_combo: workspaces_view::workspace_combo(&workspaces, app.clone(), cx),
            workspaces,
            workspace_config_writable,
            workspace_dialog: None,
            workspace_manager_open: false,
            workspace_delete_confirm: None,
            workspace_name_input: None,
            workspace_search_input: None,
            busy: None,
            grid_clipboard: Rc::new(RefCell::new(GridClipboard::default())),
            pending_toasts: Vec::new(),
            refresh_toasts: Vec::new(),
            refresh_object_feedback: None,
            refresh_tree_feedback: Vec::new(),
            refresh_tree_failed: false,
            unsaved_confirm: None,
            dialog_focus_done: false,
            opened_dialog: None,
            log_handle: gpui_kit::base::TextSelectionHandle::new(String::new(), cx),
            log_menu: None,
            log_select_all: false,
            window_bounds_subscription: None,
            theme_setting,
            theme: Theme::dark(),
            synced_input_theme: None,
            language,
            options_language: language,
            language_combo: None,
            options_theme: theme_setting,
            theme_combo: None,
            update_source_combo: None,
            editor_font_family: settings.editor_font_family.clone(),
            editor_font_size: settings.editor_font_size,
            nav_font_family: settings.nav_font_family.clone(),
            nav_font_size: settings.nav_font_size.clamp(9.0, 24.0),
            main_font_family: settings.main_font_family.clone(),
            main_font_size: settings.main_font_size.clamp(9.0, 24.0),
            grid_font_family: settings.grid_font_family.clone(),
            grid_font_size: settings.grid_font_size.clamp(9.0, 24.0),
            ui_ctrl_wheel_zoom: settings.ui_ctrl_wheel_zoom,
            editor_line_numbers: settings.editor_line_numbers,
            editor_word_wrap: settings.editor_word_wrap,
            editor_ctrl_wheel_zoom: settings.editor_ctrl_wheel_zoom,
            options_section: OptionsSection::General,
            options_editor_font_family: settings.editor_font_family.clone(),
            options_editor_font_size: settings.editor_font_size,
            options_nav_font_family: settings.nav_font_family.clone(),
            options_nav_font_size: settings.nav_font_size,
            options_main_font_family: settings.main_font_family.clone(),
            options_main_font_size: settings.main_font_size,
            options_grid_font_family: settings.grid_font_family.clone(),
            options_grid_font_size: settings.grid_font_size,
            options_ui_ctrl_wheel_zoom: settings.ui_ctrl_wheel_zoom,
            options_editor_line_numbers: settings.editor_line_numbers,
            options_editor_word_wrap: settings.editor_word_wrap,
            options_editor_ctrl_wheel_zoom: settings.editor_ctrl_wheel_zoom,
            options_grid_show_comments: settings.grid_show_comments,
            options_grid_show_types: settings.grid_show_types,
            options_grid_show_defaults: settings.designer_show_defaults,
            options_grid_auto_save: settings.grid_auto_save,
            options_preserve_object_search: settings.preserve_object_search,
            options_restore_session: settings.restore_session,
            options_single_click_open: settings.single_click_open,
            options_tree_group_schemas: settings.tree_group_schemas,
            options_data_dir: data_dir,
            options_data_dir_input: None,
            options_data_dir_error: None,
            options_data_dir_moving: false,
            options_data_dir_close: false,
            users_sort: DetailSort::default(),
            backup_sort: DetailSort::default(),
            options_max_statements: settings.max_statements_per_run.to_string(),
            options_max_statements_input: None,
            options_stop_on_error: settings.stop_on_error,
            options_update_source: settings.update_source,
            options_copy_menu: None,
            options_highlight: None,
            options_shortcuts: settings.shortcuts.clone(),
            recording_shortcut: None,
            options_shortcut_focus: keymap::COMMANDS.iter().map(|_| cx.focus_handle()).collect(),
            options_shortcut_search: None,
            options_shortcut_filter: String::new(),
            editor_font_combo: None,
            editor_size_combo: None,
            nav_font_combo: None,
            nav_size_combo: None,
            main_font_combo: None,
            main_size_combo: None,
            grid_font_combo: None,
            grid_size_combo: None,
            options_window: None,
            options_font_families: Vec::new(),
            options_focus: cx.focus_handle(),
            update_status: update::UpdateStatus::Idle,
            update_version: None,
            update_notes: None,
            update_progress: None,
            update_checked: false,
            update_check_serial: 0,
            tree_revision: 0,
            tab_revision: 0,
            tree_layout,
            connection_colors: settings.connection_colors.clone(),
            database_remarks: settings.database_remarks.clone(),
            group_rename: None,
            group_rename_focus_pending: false,
            pending_group: None,
            connect_menu_group: None,
            tree_press: None,
            tree_drag: None,
            tree_row_rects: std::collections::HashMap::new(),
            tree_selection: ListSelection::default(),
            file_drop_active: false,
            file_drop_checked: false,
            pending_activate: false,
            pending_open_databases: BTreeSet::new(),
            tree_marquee: None,
            tree_bounds: None,
            sidebar_host,
            info_pane,
            sidebar_open: true,
            // The info pane stays hidden until the user reveals it; the choice is remembered in
            // settings, so it is restored here instead of being forced open on the Users tab.
            info_open: settings.show_info_pane,
            form_open: false,
            view_modes: settings.view_modes.clone(),
            queries_dir_missing: settings
                .queries_dir
                .as_ref()
                .is_some_and(|path| std::fs::read_dir(path).is_err()),
            queries_dir: settings.queries_dir.clone(),
            remembered_db_expansion,
            info_loaded_for: None,
            info_refresh: false,
            info_request_id: 0,
            info_server: Loadable::Idle,
            info_database: Loadable::Idle,
            info_table_selected: None,
            info_table_status: Loadable::Idle,
            info_table_ddl: Loadable::Idle,
            info_table_ddl_view: false,
            info_table_ddl_copied: false,
            info_routine_selected: None,
            info_routine: Loadable::Idle,
            users: Loadable::Idle,
            users_connection: None,
            users_connection_arc: None,
            user_search: String::new(),
            user_search_input: {
                let weak = app.clone();
                cx.new(move |cx| {
                    TextInput::new(
                        Theme::dark(),
                        "",
                        TextInputOptions {
                            placeholder: t!("user.search").to_string().into(),
                            icon: Some("icons/search.svg"),
                            clearable: true,
                            ..Default::default()
                        },
                        cx,
                    )
                    .on_change(Rc::new(move |text, _window, cx| {
                        let _ = weak.update(cx, |app, cx| {
                            app.user_search = text.to_string();
                            cx.notify();
                        });
                    }))
                })
            },
            routine_find_input: {
                let weak = app.clone();
                let submit = weak.clone();
                cx.new(move |cx| {
                    TextInput::new(
                        Theme::dark(),
                        "",
                        TextInputOptions {
                            placeholder: t!("routine.find").to_string().into(),
                            icon: Some("icons/search.svg"),
                            clearable: true,
                            ..Default::default()
                        },
                        cx,
                    )
                    .on_change(Rc::new(move |text, _window, cx| {
                        let _ = weak.update(cx, |app, cx| {
                            if let Some(routine) = app
                                .active_query
                                .and_then(|index| app.queries.get_mut(index))
                                .and_then(|tab| tab.routine.as_mut())
                            {
                                routine.find_query = text.to_string();
                            }
                            cx.notify();
                        });
                    }))
                    .on_submit(Rc::new(move |_window, cx| {
                        let _ = submit.update(cx, |app, cx| app.routine_find_next(cx));
                    }))
                })
            },
            selected_user: None,
            users_detail_scroll: DetailScroll::default(),
            users_columns: Rc::new(RefCell::new(DetailColumns::default())),
            users_selection: ListSelection::default(),
            users_scope: UserScope::Users,
            users_roles_supported: false,
            users_refresh_feedback: false,
            users_row_rects: std::collections::HashMap::new(),
            users_focus: cx.focus_handle(),
            users_grid: ColumnGrid::default(),
            backups_selection: ListSelection::default(),
            backups_row_rects: std::collections::HashMap::new(),
            transfers_selection: ListSelection::default(),
            transfers_row_rects: std::collections::HashMap::new(),
            sync_window: None,
            sync_window_focus: cx.focus_handle(),
            objects_selection: ListSelection::default(),
            objects_row_rects: std::collections::HashMap::new(),
            marquee: None,
            info_user: Loadable::Idle,
            create_user_dialog: None,
            create_user_user: None,
            create_user_host: None,
            create_user_password: None,
            create_user_confirm: None,
            create_user_plugin_combo: None,
            create_user_kind_combo: None,
            create_user_expiry_combo: None,
            create_user_expiry_days: None,
            create_user_password_valid_until: None,
            create_user_default_tablespace: None,
            create_user_profile: None,
            create_user_tablespace_quota: None,
            create_user_max_questions: None,
            create_user_max_updates: None,
            create_user_max_connections: None,
            create_user_max_user_connections: None,
            create_user_database_search: None,
            create_user_mapping_user: None,
            create_user_mapping_schema: None,
            create_user_verification_combo: None,
            create_user_default_database_combo: None,
            create_user_old_password: None,
            create_user_default_language: None,
            create_user_certificate: None,
            create_user_asymmetric_key: None,
            create_user_credential: None,
            create_user_ssl_combo: None,
            create_user_ssl_cipher: None,
            create_user_ssl_issuer: None,
            create_user_ssl_subject: None,
            create_user_window: None,
            create_user_focus: cx.focus_handle(),
            object_privileges: None,
            object_privileges_window: None,
            extension_manager: None,
            extension_window: None,
            backup_window: None,
            export_wizard: None,
            export_choice: None,
            export_choice_combo: None,
            export_window: None,
            import_wizard: None,
            import_window: None,
            export_focus: cx.focus_handle(),
            import_focus: cx.focus_handle(),
            export_connections_focus: cx.focus_handle(),
            backup_window_focus: cx.focus_handle(),
            main_window_id: None,
            _window_closed: window_closed,
        }
    }

    fn set_theme(&mut self, setting: ThemeSetting, cx: &mut Context<'_, Self>) {
        if self.theme_setting == setting {
            return;
        }
        self.theme_setting = setting;
        // The 常规 page offers the same setting. If the titlebar menu changes it while the Options
        // window is open, the staged value and its dropdown follow instead of keeping a stale
        // draft that 应用 would write back.
        self.options_theme = setting;
        self.sync_theme_combo(cx);
        self.persist_settings();
        // The resolved palette needs the window's appearance, so it is computed at the next render;
        // that render pushes it into the cached children (see `sync_input_themes`). Notifying the
        // object pane here would send it the *old* palette for one frame.
        cx.notify();
    }

    fn set_language(&mut self, language: LanguageSetting, cx: &mut Context<'_, Self>) {
        if self.language == language {
            return;
        }
        self.language = language;
        rust_i18n::set_locale(language.locale());
        // The native menu's labels are plain strings baked in at `set_menus` time, so a language
        // change has to rebuild and re-apply them.
        cx.set_menus(build_app_menus());
        // The newer release's notes are fetched in the UI language (see `changelog`), so an
        // available release's notes have to be re-read in the new one.
        self.refresh_update_notes(cx);
        self.sync_search_placeholders(cx);
        self.persist_settings();
        self.notify_object_pane(cx);
        cx.notify();
    }

    /// Re-translate the search fields' baked-in placeholders after a language change. Most
    /// placeholders resolve through `t!` on every render (or when their transient dialog/window is
    /// created), but the shared search boxes live in `AppView` (or a long-lived child state) and
    /// are built once with the locale of that moment, so their text has to be pushed explicitly or
    /// it stays in the previous language. The Options window's shortcut search and the Sync
    /// window's table search are in that set even though their windows are re-opened later: the
    /// entities survive the window (the Options one is even built before the language is applied),
    /// so a language change has to retranslate them too.
    fn sync_search_placeholders(&mut self, cx: &mut Context<'_, Self>) {
        let key_list = self
            .object_pane
            .as_ref()
            .is_some_and(|pane| pane.read(cx).key_value);
        self.object_search_input.update(cx, |input, cx| {
            input.set_placeholder(
                if key_list {
                    t!("redis.key.search").to_string()
                } else {
                    t!("object.search").to_string()
                },
                cx,
            );
        });
        self.user_search_input.update(cx, |input, cx| {
            input.set_placeholder(t!("user.search").to_string(), cx);
        });
        self.backup_search_input.update(cx, |input, cx| {
            input.set_placeholder(t!("backup.search").to_string(), cx);
        });
        self.tree_search_input.update(cx, |input, cx| {
            input.set_placeholder(t!("sidebar.search").to_string(), cx);
        });
        self.routine_find_input.update(cx, |input, cx| {
            input.set_placeholder(t!("routine.find").to_string(), cx);
        });
        self.sync.search_input.update(cx, |input, cx| {
            input.set_placeholder(t!("sync.search").to_string(), cx);
        });
        self.sync.transfer_search_input.update(cx, |input, cx| {
            input.set_placeholder(t!("sync.config.search").to_string(), cx);
        });
        if let Some(input) = self.sync.config_name_input.clone() {
            input.update(cx, |input, cx| {
                input.set_placeholder(t!("sync.config.name_placeholder").to_string(), cx);
            });
        }
        if let Some(input) = self.options_shortcut_search.clone() {
            input.update(cx, |input, cx| {
                input.set_placeholder(t!("keymap.search").to_string(), cx);
            });
        }
        // The grids' 字段筛选 search box and find widget are built with each grid, not per popup,
        // so they do not pick up a locale change by themselves either.
        for grid in &self.grids {
            grid.update(cx, |grid, cx| {
                grid.sync_search_placeholder(cx);
                grid.sync_find_placeholders(cx);
            });
        }
        // The table designer's 列名 search box and the backup windows' object searches are
        // likewise built once with each designer/dialog, so an open one keeps the old language
        // unless it is retranslated here.
        for design in &self.designs {
            design.update(cx, |design, cx| design.sync_search_placeholder(cx));
        }
        for input in [
            self.new_backup_dialog
                .as_ref()
                .and_then(|dialog| dialog.object_search_input.clone()),
            self.restore_dialog
                .as_ref()
                .and_then(|dialog| dialog.object_search_input.clone()),
            self.extract_dialog
                .as_ref()
                .and_then(|dialog| dialog.object_search_input.clone()),
            self.dump_dialog
                .as_ref()
                .and_then(|dialog| dialog.object_search_input.clone()),
        ]
        .into_iter()
        .flatten()
        {
            input.update(cx, |input, cx| {
                input.set_placeholder(t!("backup.object_search").to_string(), cx);
            });
        }
        if let Some(manager) = self.extension_manager.as_ref() {
            manager.update(cx, |manager, cx| manager.retranslate(cx));
        }
    }

    /// Show or hide the right-hand object-info pane and remember the choice, so the next launch
    /// restores it. This is the only way the pane is revealed from the chrome; it is never shown
    /// automatically. Opening it closes the row form, which shares the right-hand side.
    pub(super) fn set_info_open(&mut self, open: bool, cx: &mut Context<'_, Self>) {
        let form_closed = open && std::mem::take(&mut self.form_open);
        if self.info_open == open {
            if form_closed {
                // The grid footer's 编辑表单 button follows the form state.
                self.notify_grids(cx);
                cx.notify();
            }
            return;
        }
        self.info_open = open;
        self.persist_settings();
        if form_closed {
            self.notify_grids(cx);
        }
        cx.notify();
    }

    /// The environment colour of the connection at `index`, if the user set one.
    pub(super) fn connection_color(&self, index: usize) -> Option<ConnectionColor> {
        let id = &self.connections.get(index)?.profile.id;
        self.connection_colors
            .get(id)
            .and_then(|value| ConnectionColor::from_id(value))
    }

    /// Set (or clear, with `None`) a connection's environment colour and persist the choice.
    pub(super) fn set_connection_color(
        &mut self,
        index: usize,
        color: Option<ConnectionColor>,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(id) = self
            .connections
            .get(index)
            .map(|node| node.profile.id.clone())
        else {
            return;
        };
        match color {
            Some(color) => {
                self.connection_colors.insert(id, color.id().to_string());
            }
            None => {
                self.connection_colors.remove(&id);
            }
        }
        self.persist_settings();
        cx.notify();
    }

    /// The user remark configured for `(connection_id, database)`, if any.
    pub(super) fn database_remark(&self, connection_id: &str, database: &str) -> Option<&str> {
        self.database_remarks
            .get(connection_id)
            .and_then(|remarks| remarks.get(database))
            .map(String::as_str)
    }

    /// Save (or clear when blank) a remark for `(connection_id, database)` and persist settings.
    pub(super) fn set_database_remark(
        &mut self,
        connection_id: &str,
        database: &str,
        remark: &str,
        cx: &mut Context<'_, Self>,
    ) {
        let normalized = normalize_database_remark(remark);
        let changed = if normalized.is_empty() {
            let removed = self
                .database_remarks
                .get_mut(connection_id)
                .and_then(|remarks| remarks.remove(database))
                .is_some();
            if removed
                && self
                    .database_remarks
                    .get(connection_id)
                    .is_some_and(BTreeMap::is_empty)
            {
                self.database_remarks.remove(connection_id);
            }
            removed
        } else {
            let entry = self
                .database_remarks
                .entry(connection_id.to_string())
                .or_default();
            if entry.get(database).map(String::as_str) == Some(normalized.as_str()) {
                false
            } else {
                entry.insert(database.to_string(), normalized);
                true
            }
        };
        if changed {
            self.persist_settings();
            cx.notify();
        }
    }

    /// Write the current settings to disk. Every preference change funnels through here so new
    /// fields are persisted once.
    fn persist_settings(&self) {
        // Derive the expanded connection/database sets from the live tree so the next launch can
        // restore them.
        let expanded_connections: Vec<String> = self
            .connections
            .iter()
            .filter(|node| node.expanded)
            .map(|node| node.profile.id.clone())
            .collect();
        let mut expanded_databases: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for node in &self.connections {
            if let Loadable::Loaded(databases) = &node.databases {
                let names: Vec<String> = databases
                    .iter()
                    .filter(|database| database.expanded)
                    .map(|database| database.name.clone())
                    .collect();
                if !names.is_empty() {
                    expanded_databases.insert(node.profile.id.clone(), names);
                }
            }
        }
        if let Err(error) = self.config.save_settings(&AppSettings {
            theme: self.theme_setting,
            language: self.language,
            show_info_pane: self.info_open,
            view_modes: self.view_modes.clone(),
            queries_dir: self.queries_dir.clone(),
            editor_font_family: self.editor_font_family.clone(),
            editor_font_size: self.editor_font_size,
            nav_font_family: self.nav_font_family.clone(),
            nav_font_size: self.nav_font_size,
            main_font_family: self.main_font_family.clone(),
            main_font_size: self.main_font_size,
            grid_font_family: self.grid_font_family.clone(),
            grid_font_size: self.grid_font_size,
            ui_ctrl_wheel_zoom: self.ui_ctrl_wheel_zoom,
            editor_line_numbers: self.editor_line_numbers,
            editor_word_wrap: self.editor_word_wrap,
            editor_ctrl_wheel_zoom: self.editor_ctrl_wheel_zoom,
            expanded_connections,
            expanded_databases,
            groups: self.tree_layout.clone(),
            connection_colors: self.connection_colors.clone(),
            database_remarks: self.database_remarks.clone(),
            grid_field_layouts: self.grid_field_layouts.clone(),
            object_list_layouts: self.object_list_layouts.clone(),
            object_list_sorts: self.object_list_sorts.clone(),
            grid_show_comments: self.grid_show_comments,
            grid_show_types: self.grid_show_types,
            designer_show_defaults: self.designer_show_defaults,
            tree_group_schemas: self.tree_group_schemas,
            grid_auto_save: self.grid_auto_save,
            sync_hide_same: self.sync.hide_same,
            shortcuts: self.shortcuts.clone(),
            preserve_object_search: self.preserve_object_search,
            restore_session: self.restore_session,
            single_click_open: self.single_click_open,
            max_statements_per_run: self.max_statements_per_run,
            stop_on_error: self.stop_on_error,
            update_source: self.update_source,
            window_geometry: if self.restore_session {
                self.window_geometry
            } else {
                None
            },
        }) {
            // Preferences failing to persist is not worth a modal; note it in the log line only.
            let _ = error;
        }
    }

    /// Whether this click performs a row's "open" action (双击打开 normally, 单击打开 when
    /// Options → General enables it). In single-click mode a Ctrl/Shift click only changes the
    /// selection, and the second click of a double-click does nothing, so an object is never opened
    /// twice.
    pub(super) fn click_opens(&self, click_count: usize, modifiers: Modifiers) -> bool {
        if self.single_click_open {
            click_count == 1 && !modifiers.shift && !modifiers.control && !modifiers.platform
        } else {
            click_count >= 2
        }
    }

    /// Whether a click should still run the row's plain single-click behaviour (showing info,
    /// expanding a closed node). In single-click mode the extra click of a double-click is
    /// ignored.
    pub(super) fn click_is_plain(&self, click_count: usize) -> bool {
        !self.single_click_open || click_count == 1
    }

    /// Whether the grid header shows each column's comment under its name.
    pub(super) fn show_column_comments(&self) -> bool {
        self.grid_show_comments
    }

    /// Whether the grid header shows each column's data type between its name and comment.
    pub(super) fn show_column_types(&self) -> bool {
        self.grid_show_types
    }

    /// Whether a single changed cell saves itself when its edit is left.
    pub(super) fn grid_auto_save(&self) -> bool {
        self.grid_auto_save
    }

    /// The persisted field layout for one table grid, if the user has configured one.
    pub(super) fn field_layout(
        &self,
        connection_id: &str,
        database: &str,
        table: &str,
    ) -> FieldLayout {
        self.grid_field_layouts
            .get(&field_layout_key(connection_id, database, table))
            .cloned()
            .unwrap_or_default()
    }

    /// Remember (or, when the layout is back to default, forget) one table grid's field layout.
    /// Returns `true` when the stored value changed, so the caller can skip a redundant write.
    pub(super) fn set_field_layout(
        &mut self,
        connection_id: &str,
        database: &str,
        table: &str,
        layout: FieldLayout,
    ) -> bool {
        let key = field_layout_key(connection_id, database, table);
        let current = self.grid_field_layouts.get(&key);
        if current == Some(&layout) {
            return false;
        }
        if layout.order.is_empty() && layout.hidden.is_empty() {
            self.grid_field_layouts.remove(&key);
        } else {
            self.grid_field_layouts.insert(key, layout);
        }
        self.persist_settings();
        true
    }

    /// The SQL editor's font family (the built-in default when the setting is empty).
    pub(super) fn editor_font(&self) -> String {
        if self.editor_font_family.is_empty() {
            default_editor_font().to_string()
        } else {
            self.editor_font_family.clone()
        }
    }

    /// The SQL editor's font size in px, clamped to a usable range.
    pub(super) fn editor_font_size(&self) -> f32 {
        self.editor_font_size.clamp(8, 48) as f32
    }

    /// A panel's font family, or `None` for the system default.
    fn panel_font(family: &str) -> Option<SharedString> {
        (!family.is_empty()).then(|| SharedString::from(family))
    }

    pub(super) fn nav_font(&self) -> Option<SharedString> {
        Self::panel_font(&self.nav_font_family)
    }

    pub(super) fn main_font(&self) -> Option<SharedString> {
        Self::panel_font(&self.main_font_family)
    }

    pub(super) fn grid_font(&self) -> Option<SharedString> {
        Self::panel_font(&self.grid_font_family)
    }

    pub(super) fn nav_font_size(&self) -> f32 {
        self.nav_font_size.clamp(9.0, 24.0)
    }

    pub(super) fn main_font_size(&self) -> f32 {
        self.main_font_size.clamp(9.0, 24.0)
    }

    pub(super) fn grid_font_size(&self) -> f32 {
        self.grid_font_size.clamp(9.0, 24.0)
    }

    /// Ctrl + wheel over the navigation panel: step its font size and remember it. Returns whether
    /// the gesture was consumed (an unconsumed wheel still scrolls the tree).
    pub(super) fn zoom_nav_font(&mut self, step: f32, cx: &mut Context<'_, Self>) -> bool {
        if !self.ui_ctrl_wheel_zoom || step == 0.0 {
            return false;
        }
        let Some(next) = next_ui_font_size(self.nav_font_size, step) else {
            return false;
        };
        self.nav_font_size = next;
        self.options_nav_font_size = next;
        self.tree_pane.update(cx, |_, cx| cx.notify());
        self.persist_settings();
        cx.notify();
        true
    }

    /// Ctrl + wheel over the main panel: step its font size and remember it.
    pub(super) fn zoom_main_font(&mut self, step: f32, cx: &mut Context<'_, Self>) -> bool {
        if !self.ui_ctrl_wheel_zoom || step == 0.0 {
            return false;
        }
        let Some(next) = next_ui_font_size(self.main_font_size, step) else {
            return false;
        };
        self.main_font_size = next;
        self.options_main_font_size = next;
        self.persist_settings();
        cx.notify();
        true
    }

    /// Ctrl + wheel over a table grid: step its font size and remember it.
    pub(super) fn zoom_grid_font(&mut self, step: f32, cx: &mut Context<'_, Self>) -> bool {
        if !self.ui_ctrl_wheel_zoom || step == 0.0 {
            return false;
        }
        let Some(next) = next_ui_font_size(self.grid_font_size, step) else {
            return false;
        };
        self.grid_font_size = next;
        self.options_grid_font_size = next;
        for grid in &self.grids {
            grid.update(cx, |_, cx| cx.notify());
        }
        self.persist_settings();
        cx.notify();
        true
    }

    /// Ctrl + wheel over a SQL editor: step the font size to the next/previous size the 编辑器
    /// page offers (`step > 0` zooms in), apply it to every open editor and remember it. The step
    /// keeps the size inside the dropdown's list, so the 字号 field always shows what is in use.
    /// Returns whether the gesture was consumed (an unconsumed wheel still scrolls the editor).
    pub(super) fn zoom_editor_font(&mut self, step: f32, cx: &mut Context<'_, Self>) -> bool {
        if !self.editor_ctrl_wheel_zoom || step == 0.0 {
            return false;
        }
        let sizes = options::EDITOR_FONT_SIZES;
        let current = self.editor_font_size;
        let next = if step > 0.0 {
            sizes.iter().copied().find(|size| *size > current)
        } else {
            sizes.iter().rev().copied().find(|size| *size < current)
        };
        let Some(next) = next else {
            return false;
        };
        self.editor_font_size = next;
        // Mirror the change into the staged value, so the Options window's live preview follows the
        // zoom and a later 确定 does not put the old size back.
        self.options_editor_font_size = next;
        self.apply_editor_font(cx);
        self.persist_settings();
        cx.notify();
        true
    }

    /// The SQL editors the app owns in the main window: the query editors and the routine/view
    /// SQL 预览 panes. The result 信息 log is excluded because it keeps a fixed 12px font.
    fn open_sql_editors(&self) -> Vec<Entity<ui::SqlEditor>> {
        self.query_editors
            .iter()
            .flatten()
            // The result/信息 log is deliberately not zoomed; it stays at its fixed 12px.
            .chain(self.preview_editors.values())
            .cloned()
            .collect()
    }

    /// Push the current editor font into every open SQL editor (the Ctrl + wheel zoom path; the
    /// font is what the editor renders, so no window is needed).
    fn apply_editor_font(&mut self, cx: &mut Context<'_, Self>) {
        let font: SharedString = self.editor_font().into();
        let size = self.editor_font_size();
        for editor in self.open_sql_editors() {
            editor.update(cx, |editor, cx| editor.set_font(font.clone(), size, cx));
        }
    }

    /// Apply the 编辑器 settings (font, size, 显示行号, 自动换行) to every open SQL editor, so a
    /// change takes effect at once instead of only in editors opened afterwards. The 信息 log and
    /// the SQL 预览 panes keep their line numbers off, exactly as they are created.
    pub(super) fn apply_editor_display_settings(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let font: SharedString = self.editor_font().into();
        let size = self.editor_font_size();
        let word_wrap = self.editor_word_wrap;
        let line_numbers = self.editor_line_numbers;
        let query_editors = self.query_editors.clone();
        for editor in query_editors.into_iter().flatten() {
            editor.update(cx, |editor, cx| {
                editor.set_display_options(font.clone(), size, line_numbers, word_wrap, window, cx)
            });
        }
        // The result/信息 log is fixed at 12px; only the SQL 预览 panes follow the editor font.
        for editor in self.query_info_editors.values() {
            editor.update(cx, |editor, cx| {
                editor.set_display_options(font.clone(), 12.0, false, word_wrap, window, cx)
            });
        }
        for editor in self.batch_error_editors.values() {
            editor.update(cx, |editor, cx| {
                editor.set_display_options(font.clone(), 12.0, false, word_wrap, window, cx)
            });
        }
        for editor in self.preview_editors.values() {
            editor.update(cx, |editor, cx| {
                editor.set_display_options(font.clone(), size, false, word_wrap, window, cx)
            });
        }
    }

    /// The remembered list layout for a page, defaulting to 详细列表.
    pub(super) fn view_mode(&self, page: &str) -> ViewMode {
        self.view_modes
            .get(page)
            .map(|value| ViewMode::from_id(value))
            .unwrap_or(match page {
                // Where a query is filed matters as much as its name, so its columns show first.
                VIEW_PAGE_QUERIES => ViewMode::Detail,
                _ => ViewMode::default(),
            })
    }

    /// A page's list layout, using `default` until the user picks one explicitly. Key-value
    /// engines default to the detailed key table instead of the tile grid.
    pub(super) fn view_mode_or(&self, page: &str, default: ViewMode) -> ViewMode {
        self.view_modes
            .get(page)
            .map(|value| ViewMode::from_id(value))
            .unwrap_or(default)
    }

    /// Remember a page's list layout and re-render it.
    pub(super) fn set_view_mode(&mut self, page: &str, mode: ViewMode, cx: &mut Context<'_, Self>) {
        if self.view_mode(page) == mode {
            return;
        }
        self.view_modes
            .insert(page.to_string(), mode.id().to_string());
        self.persist_settings();
        cx.notify();
        // The 平铺 grid scrolls horizontally, and its scroll extents are only known after a layout
        // pass; schedule one more frame so the scrollbar appears without waiting for a resize.
        if mode == ViewMode::Grid {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(32))
                    .await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
    }

    /// The main section the active document belongs to: query tabs map to Queries/Views/
    /// Functions/Sequences, grids and designers to Tables/Views. With no active document this is
    /// `main_tab` itself (the Objects section). Opening a document leaves `main_tab` alone so the
    /// Objects tab keeps its list, as Navicat's main window does when a query window opens; this
    /// helper covers the places whose behavior still follows the document's own section.
    fn effective_main_tab(&self, cx: &App) -> MainTab {
        if let Some(tab) = self.active_query.and_then(|index| self.queries.get(index)) {
            if tab.view.is_some() {
                return MainTab::Views;
            }
            if tab.routine.is_some() {
                return MainTab::Functions;
            }
            if tab.sequence.is_some() {
                return MainTab::Sequences;
            }
            return MainTab::Queries;
        }
        if let Some(design) = self.active_design.and_then(|index| self.designs.get(index)) {
            return if design.read(cx).is_view {
                MainTab::Views
            } else {
                MainTab::Tables
            };
        }
        if let Some(grid) = self.active_grid.and_then(|index| self.grids.get(index)) {
            let grid = grid.read(cx);
            if grid.state.sql.is_none() {
                return if grid.state.is_view {
                    MainTab::Views
                } else {
                    MainTab::Tables
                };
            }
        }
        self.main_tab
    }

    /// Re-render the object pane (if any) after state it reads from `AppView` — loaded tables,
    /// theme, search text — changed.
    fn notify_object_pane(&self, cx: &mut Context<'_, Self>) {
        if let Some(pane) = self.object_pane.as_ref() {
            let theme = self.theme;
            pane.update(cx, |pane, cx| {
                pane.theme = theme;
                cx.notify();
            });
        }
    }

    /// Whether the driver behind `connection_index` supports `capability`. An unknown connection or
    /// driver keeps the historical "supported" behaviour so nothing is hidden by accident.
    fn driver_supports(&self, connection_index: usize, capability: DriverCapability) -> bool {
        let Some(node) = self.connections.get(connection_index) else {
            return true;
        };
        let Some(driver) = self.registry.get(&node.profile.driver) else {
            return true;
        };
        // 只读安全模式 (Advanced → Read-Only mode) turns every grid read-only the same way an
        // engine whose rows cannot be edited does: the toolbar offers Refresh and 只读 instead of
        // edit/insert/delete actions. The driver itself also refuses writes on the wire.
        if capability == DriverCapability::ReadOnlyGrid && node.profile.settings.read_only {
            return true;
        }
        driver.capabilities_for(&node.profile).has(capability)
    }

    /// Whether the connection profile with `connection_id` was saved in 只读安全模式 (Advanced →
    /// Read-Only mode). Empty ids (query results, previews) are never read-only profiles.
    fn connection_is_read_only(&self, connection_id: &str) -> bool {
        !connection_id.is_empty()
            && self
                .connections
                .iter()
                .any(|node| node.profile.id == connection_id && node.profile.settings.read_only)
    }

    /// Whether the connection may open the table designer (the MySQL driver's StarRocks
    /// compatibility mode cannot run MySQL table DDL, so it turns this off).
    fn driver_supports_table_designer(&self, connection_index: usize) -> bool {
        let Some(node) = self.connections.get(connection_index) else {
            return true;
        };
        if node.profile.settings.read_only {
            return false;
        }
        let Some(driver) = self.registry.get(&node.profile.driver) else {
            return true;
        };
        driver.supports_table_designer(&node.profile)
    }

    /// Whether the connection may use RustGrid's `.rgbak` backup/restore.
    fn driver_supports_backup(&self, connection_index: usize) -> bool {
        let Some(node) = self.connections.get(connection_index) else {
            return true;
        };
        let Some(driver) = self.registry.get(&node.profile.driver) else {
            return true;
        };
        driver.supports_backup(&node.profile)
    }

    /// The SQL dialect of the driver behind `connection_index` (generic when unknown).
    fn driver_dialect(&self, connection_index: usize) -> rustgrid_core::DriverDialect {
        self.connections
            .get(connection_index)
            .and_then(|node| {
                self.registry
                    .get(&node.profile.driver)
                    .map(|driver| driver.dialect_for(&node.profile))
            })
            .unwrap_or_default()
    }

    /// The table-designer shape of the driver behind `connection_index` (the default when
    /// unknown).
    fn driver_table_designer(&self, connection_index: usize) -> rustgrid_core::TableDesignerSpec {
        self.connections
            .get(connection_index)
            .and_then(|node| {
                self.registry
                    .get(&node.profile.driver)
                    .map(|driver| driver.table_designer_for(&node.profile))
            })
            .unwrap_or_default()
    }

    /// The engine's database-dialog layout for `connection_index` (falls back to MySQL's
    /// charset + collation).
    fn database_editor_spec(&self, connection_index: usize) -> DatabaseEditorSpec {
        self.connections
            .get(connection_index)
            .and_then(|node| self.registry.get(&node.profile.driver))
            .map(|driver| driver.database_editor())
            .unwrap_or_default()
    }

    /// The engine's user-editor layout for `connection_index` (falls back to MySQL's model).
    fn user_editor_spec(&self, connection_index: usize) -> UserEditorSpec {
        self.connections
            .get(connection_index)
            .and_then(|node| self.registry.get(&node.profile.driver))
            .map(|driver| driver.user_editor())
            .unwrap_or_else(UserEditorSpec::mysql)
    }

    /// The privilege catalog of the connection behind `connection_index` (empty when unknown).
    fn user_privilege_catalog(&self, connection_index: usize) -> PrivilegeCatalog {
        self.connection_arc(connection_index)
            .map(|connection| connection.privilege_catalog())
            .unwrap_or_default()
    }

    /// The recovery models offered by the database dialog for `connection_index`.
    fn database_recovery_models(&self, connection_index: usize) -> Vec<&'static str> {
        self.connections
            .get(connection_index)
            .and_then(|node| self.registry.get(&node.profile.driver))
            .map(|driver| driver.database_recovery_models())
            .unwrap_or_default()
    }

    /// The compatibility levels offered by the database dialog for `connection_index`.
    fn database_compatibility_levels(&self, connection_index: usize) -> Vec<&'static str> {
        self.connections
            .get(connection_index)
            .and_then(|node| self.registry.get(&node.profile.driver))
            .map(|driver| driver.database_compatibility_levels())
            .unwrap_or_default()
    }

    /// The rename editor's row data for `pane`, or `None` while the editor belongs to the other
    /// pane (or no editor is open).
    fn rename_row(&self, pane: RowPane) -> Option<RenameRow> {
        self.rename_edit
            .as_ref()
            .filter(|edit| edit.pane == pane)
            .map(|edit| RenameRow {
                connection_index: edit.connection_index,
                database_index: edit.database_index,
                old_name: edit.old_name.clone(),
                input: edit.input.clone(),
            })
    }

    /// Re-render the pane that draws the rename editor. Deferred on purpose: the rename can be
    /// committed from inside that same pane's update (a row click while editing), where notifying
    /// it synchronously would re-enter the borrowed entity.
    fn notify_rename_pane(&self, pane: RowPane, cx: &mut Context<'_, Self>) {
        match pane {
            RowPane::Objects => {
                if let Some(target) = self.object_pane.clone() {
                    cx.defer(move |cx| target.update(cx, |_, cx| cx.notify()));
                }
            }
            RowPane::Tree => {
                let target = self.tree_pane.clone();
                cx.defer(move |cx| target.update(cx, |_, cx| cx.notify()));
            }
        }
    }

    /// The focus handle of the pane drawing the rename editor, so the list keeps the keyboard and
    /// F2 keeps working once the editor closes.
    fn rename_owner_focus(&self, cx: &App) -> Option<FocusHandle> {
        match self.rename_edit.as_ref()?.pane {
            RowPane::Objects => self
                .object_pane
                .as_ref()
                .map(|pane| pane.read(cx).focus_handle()),
            RowPane::Tree => Some(self.tree_pane.read(cx).focus_handle()),
        }
    }

    /// Re-render every open grid. Their cached subtrees don't observe `AppView`, so changes they
    /// read from it (theme, window size) must be pushed explicitly.
    fn notify_grids(&self, cx: &mut Context<'_, Self>) {
        for grid in &self.grids {
            grid.update(cx, |_, cx| cx.notify());
        }
    }

    /// A cheap revision of everything [`TreePane`] reads from `AppView`. Notifying the tree only
    /// when this changes lets it stay cached across unrelated frames (e.g. grid scrolling).
    fn tree_revision(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.theme.is_dark().hash(&mut hasher);
        self.tree_layout.hash(&mut hasher);
        // The tree's search box filters every row, so its text is part of what the tree shows;
        // while it is active an opened database's tables are read even when that database is
        // collapsed (a hit expands it), so those are hashed then too.
        self.tree_search.hash(&mut hasher);
        // Search-local branch expand/collapse choices change what the filtered tree shows.
        self.tree_search_expansion.hash(&mut hasher);
        let searching = !self.tree_search.trim().is_empty();
        // Environment colours change the tree node/subtree backgrounds, so a colour edit must
        // invalidate the cached tree even when nothing else about the connection changed.
        self.connection_colors.hash(&mut hasher);
        self.database_remarks.hash(&mut hasher);
        self.group_rename
            .as_ref()
            .map(|edit| edit.id)
            .hash(&mut hasher);
        self.connections.len().hash(&mut hasher);
        for node in &self.connections {
            node.profile.name.hash(&mut hasher);
            match &node.status {
                ConnectionStatus::Connected(_) => 0u8.hash(&mut hasher),
                ConnectionStatus::Connecting => 1u8.hash(&mut hasher),
                ConnectionStatus::Disconnected => 3u8.hash(&mut hasher),
            }
            node.expanded.hash(&mut hasher);
            match &node.databases {
                Loadable::Idle => 0u8.hash(&mut hasher),
                Loadable::Loading => 1u8.hash(&mut hasher),
                Loadable::Failed(error) => {
                    2u8.hash(&mut hasher);
                    error.hash(&mut hasher);
                }
                Loadable::Loaded(databases) => {
                    3u8.hash(&mut hasher);
                    databases.len().hash(&mut hasher);
                    for database in databases {
                        database.name.hash(&mut hasher);
                        database.opened.hash(&mut hasher);
                        database.expanded.hash(&mut hasher);
                        database.opened_schemas.hash(&mut hasher);
                        database.expanded_schemas.hash(&mut hasher);
                        for category in Category::ALL {
                            database.categories.get(category).hash(&mut hasher);
                        }
                        for (schema, expansion) in &database.schema_categories {
                            schema.hash(&mut hasher);
                            for category in Category::ALL {
                                expansion.get(category).hash(&mut hasher);
                            }
                        }
                        if database.expanded || (searching && database.opened) {
                            match &database.tables {
                                Loadable::Idle => 0u8.hash(&mut hasher),
                                Loadable::Loading => 1u8.hash(&mut hasher),
                                Loadable::Failed(error) => {
                                    2u8.hash(&mut hasher);
                                    error.hash(&mut hasher);
                                }
                                Loadable::Loaded(tables) => {
                                    3u8.hash(&mut hasher);
                                    tables.len().hash(&mut hasher);
                                    for table in tables.iter() {
                                        table.name.hash(&mut hasher);
                                    }
                                }
                            }
                        }
                        if database.expanded {
                            match &database.routines {
                                Loadable::Idle => 0u8.hash(&mut hasher),
                                Loadable::Loading => 1u8.hash(&mut hasher),
                                Loadable::Failed(error) => {
                                    2u8.hash(&mut hasher);
                                    error.hash(&mut hasher);
                                }
                                Loadable::Loaded(routines) => {
                                    3u8.hash(&mut hasher);
                                    routines.len().hash(&mut hasher);
                                    for routine in routines.iter() {
                                        routine.name.hash(&mut hasher);
                                        routine.kind.hash(&mut hasher);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // The multi-selection changes the row highlight, so it must invalidate the cached tree.
        self.tree_selection.items().hash(&mut hasher);
        // Saved queries and backups are tree leaves: a save, rename or delete must redraw them,
        // and the leaves paint the same selection their list does.
        for file in &self.query_files {
            file.name.hash(&mut hasher);
            file.group_id.hash(&mut hasher);
            file.database.hash(&mut hasher);
            file.schema.hash(&mut hasher);
        }
        self.query_selection.items().hash(&mut hasher);
        for file in &self.backup_files {
            file.name.hash(&mut hasher);
            file.database.hash(&mut hasher);
            file.connection_id.hash(&mut hasher);
        }
        for config in &self.backup_configs {
            config.name.hash(&mut hasher);
            config.database.hash(&mut hasher);
            config.connection_id.hash(&mut hasher);
        }
        self.backups_selection.items().hash(&mut hasher);
        self.main_tab.hash(&mut hasher);
        self.query_rename
            .as_ref()
            .map(|edit| edit.index)
            .hash(&mut hasher);
        self.backup_rename
            .as_ref()
            .map(|edit| match edit.target {
                BackupSelection::File(index) => (0u8, index),
                BackupSelection::Config(index) => (1u8, index),
            })
            .hash(&mut hasher);
        hasher.finish()
    }

    /// A cheap revision of everything [`TabBar`] reads from `AppView`: which tabs exist and what
    /// they show, their environment colours, and the width the panes leave the strip (the bar is a
    /// cached child, so it must be notified when that changes, not just when tabs change).
    fn tab_revision(&self, window: &Window, cx: &App) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.theme.is_dark().hash(&mut hasher);
        f32::from(window.viewport_size().width)
            .to_bits()
            .hash(&mut hasher);
        self.sidebar_open.hash(&mut hasher);
        self.info_open.hash(&mut hasher);
        self.form_open.hash(&mut hasher);
        self.sidebar_host
            .read(cx)
            .width()
            .to_bits()
            .hash(&mut hasher);
        self.info_pane.read(cx).width().to_bits().hash(&mut hasher);
        self.connection_colors.hash(&mut hasher);
        // Batch-query tab titles name their group, so a group rename must refresh the bar.
        self.tree_layout.hash(&mut hasher);
        self.active_grid.hash(&mut hasher);
        self.active_design.hash(&mut hasher);
        self.active_query.hash(&mut hasher);
        self.grids.len().hash(&mut hasher);
        for grid in &self.grids {
            let grid = grid.read(cx);
            grid.state.id.hash(&mut hasher);
            grid.state.sql.is_some().hash(&mut hasher);
            grid.state.table.hash(&mut hasher);
            grid.state.database.hash(&mut hasher);
        }
        self.designs.len().hash(&mut hasher);
        for design in &self.designs {
            let design = design.read(cx);
            design.id.hash(&mut hasher);
            design.dirty.hash(&mut hasher);
            design.is_view.hash(&mut hasher);
            design.table.hash(&mut hasher);
        }
        self.queries.len().hash(&mut hasher);
        for query in &self.queries {
            query.id.hash(&mut hasher);
            query.name.hash(&mut hasher);
            query.database.hash(&mut hasher);
            if let Some(routine) = &query.routine {
                routine.name.hash(&mut hasher);
                routine.kind.hash(&mut hasher);
            }
            if let Some(view) = &query.view {
                view.name.hash(&mut hasher);
                view.original_name.hash(&mut hasher);
            }
            if let Some(batch) = &query.batch {
                batch.group_id.hash(&mut hasher);
            }
        }
        hasher.finish()
    }

    /// Re-render the cached long-lived children only when their inputs changed.
    fn sync_cached_children(&mut self, window: &Window, cx: &mut Context<'_, Self>) {
        let tree_revision = self.tree_revision();
        if tree_revision != self.tree_revision {
            self.tree_revision = tree_revision;
            self.tree_pane.update(cx, |_, cx| cx.notify());
        }
        let tab_revision = self.tab_revision(window, cx);
        if tab_revision != self.tab_revision {
            self.tab_revision = tab_revision;
            self.tab_bar.update(cx, |_, cx| cx.notify());
        }
    }

    /// Push the resolved theme into every managed [`TextInput`] so the fields track light/dark
    /// changes. `TextInput::set_theme` only notifies when the value actually changed.
    fn sync_input_themes(&mut self, cx: &mut Context<'_, Self>) {
        let theme = self.theme;
        if let Some(inputs) = self.form_inputs.as_ref() {
            for input in &inputs.fields {
                input.update(cx, |input, cx| input.set_theme(theme, cx));
            }
        }
        self.form_db_picker.set_theme(theme, cx);
        self.object_search_input
            .update(cx, |input, cx| input.set_theme(theme, cx));
        self.tree_search_input
            .update(cx, |input, cx| input.set_theme(theme, cx));
        self.user_search_input
            .update(cx, |input, cx| input.set_theme(theme, cx));
        self.backup_search_input
            .update(cx, |input, cx| input.set_theme(theme, cx));
        self.sync
            .search_input
            .update(cx, |input, cx| input.set_theme(theme, cx));
        self.sync
            .transfer_search_input
            .update(cx, |input, cx| input.set_theme(theme, cx));
        if let Some(input) = self.sync.config_name_input.clone() {
            input.update(cx, |input, cx| input.set_theme(theme, cx));
        }
        self.routine_find_input
            .update(cx, |input, cx| input.set_theme(theme, cx));
        if let Some(input) = self.db_name_input.as_ref() {
            input.update(cx, |input, cx| input.set_theme(theme, cx));
        }
        if let Some(input) = self.db_collection_input.as_ref() {
            input.update(cx, |input, cx| input.set_theme(theme, cx));
        }
        if let Some(input) = self.schema_name_input.as_ref() {
            input.update(cx, |input, cx| input.set_theme(theme, cx));
        }
        if let Some(input) = self.db_remark_input.as_ref() {
            input.update(cx, |input, cx| input.set_theme(theme, cx));
        }
        if let Some(prompt) = self.password_prompt.as_ref() {
            prompt
                .input
                .update(cx, |input, cx| input.set_theme(theme, cx));
        }
        if let Some(edit) = self.rename_edit.as_ref() {
            edit.input
                .update(cx, |input, cx| input.set_theme(theme, cx));
        }
        if let Some(input) = self.query_name_input.as_ref() {
            input.update(cx, |input, cx| input.set_theme(theme, cx));
        }
        if let Some(input) = self.backup_name_input.as_ref() {
            input.update(cx, |input, cx| input.set_theme(theme, cx));
        }
        if let Some(input) = self
            .export_wizard
            .as_ref()
            .and_then(|wizard| wizard.dir_input.as_ref())
        {
            input.update(cx, |input, cx| input.set_theme(theme, cx));
        }
        if let Some(combo) = self
            .export_wizard
            .as_ref()
            .and_then(|wizard| wizard.field_combo.as_ref())
        {
            combo.update(cx, |combo, cx| combo.set_theme(theme, cx));
        }
        if let Some(edit) = self.backup_rename.as_ref() {
            edit.input
                .update(cx, |input, cx| input.set_theme(theme, cx));
        }
        if let Some(edit) = self.query_rename.as_ref() {
            edit.input
                .update(cx, |input, cx| input.set_theme(theme, cx));
        }
        for design in &self.designs {
            design.update(cx, |design, cx| design.set_theme(theme, cx));
        }
        if let Some(manager) = self.object_privileges.as_ref() {
            manager.update(cx, |manager, cx| manager.set_theme(theme, cx));
        }
        if let Some(manager) = self.extension_manager.as_ref() {
            manager.update(cx, |manager, cx| manager.set_theme(theme, cx));
        }
        for combo in [
            self.db_charset_combo.as_ref(),
            self.db_collation_combo.as_ref(),
            self.db_owner_combo.as_ref(),
            self.db_recovery_combo.as_ref(),
            self.db_compat_combo.as_ref(),
            self.query_connection_combo.as_ref(),
            self.query_database_combo.as_ref(),
            self.query_schema_combo.as_ref(),
            self.save_connection_combo.as_ref(),
            self.save_database_combo.as_ref(),
            self.save_schema_combo.as_ref(),
            Some(&self.workspace_combo),
            self.language_combo.as_ref(),
            self.theme_combo.as_ref(),
            self.update_source_combo.as_ref(),
            self.editor_font_combo.as_ref(),
            self.editor_size_combo.as_ref(),
            self.nav_font_combo.as_ref(),
            self.nav_size_combo.as_ref(),
            self.main_font_combo.as_ref(),
            self.main_size_combo.as_ref(),
            self.grid_font_combo.as_ref(),
            self.grid_size_combo.as_ref(),
            self.sync.source_combo.as_ref(),
            self.sync.source_database_combo.as_ref(),
            self.sync.target_combo.as_ref(),
            self.sync.target_database_combo.as_ref(),
        ]
        .into_iter()
        .flatten()
        {
            combo.update(cx, |combo, cx| combo.set_theme(theme, cx));
        }
    }

    // ----- Bottom status bar --------------------------------------------------------------------

    /// A small toggle in the status bar's bottom-right corner, mirroring Navicat's pane controls:
    /// a filled "panel" icon whose column is on the left (navigation pane) or right (info pane),
    /// so the two buttons are mirror images.
    fn pane_toggle(
        &self,
        open: bool,
        icon: &'static str,
        id: &'static str,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let theme = self.theme;
        let color = if open {
            theme.icon_connection
        } else {
            theme.text_muted
        };
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .w(px(20.0))
            .h(px(18.0))
            .flex_none()
            .rounded(px(2.0))
            .cursor_pointer()
            .text_color(rgb(color))
            .when(open, move |style| style.bg(rgb(theme.tree_selected_bg)))
            .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
            .on_click(on_click)
            .child(
                svg()
                    .path(icon)
                    .w(px(16.0))
                    .h(px(16.0))
                    .flex_none()
                    .text_color(rgb(color)),
            )
    }

    /// The window's fixed bottom status bar: the active view's status in the middle and the
    /// side-pane toggles in the bottom-right corner. It meets the window's bottom edge, so it
    /// rounds with the frame's bottom corners.
    fn render_status_bar(&self, radii: Corners<Pixels>, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let main_tab = self.effective_main_tab(cx);
        let center: AnyElement = if main_tab == MainTab::Backups {
            let count = self.visible_backup_files(cx).len() + self.visible_backup_configs(cx).len();
            div()
                .flex_1()
                .min_w(px(0.0))
                .px_2()
                .text_size(px(12.0))
                .text_color(rgb(theme.text))
                .child(format!("{count} {}", t!("common.backup")))
                .into_any_element()
        } else if main_tab == MainTab::Users {
            div()
                .flex_1()
                .min_w(px(0.0))
                .child(self.render_users_status())
                .into_any_element()
        } else if main_tab == MainTab::Sync {
            let count = self.visible_transfer_indices().len();
            div()
                .flex_1()
                .min_w(px(0.0))
                .px_2()
                .text_size(px(12.0))
                .text_color(rgb(theme.text))
                .child(t!("sync.status_bar_configs", count = count).to_string())
                .into_any_element()
        } else if self.active_grid.is_none()
            && self.active_query.is_none()
            && self.active_design.is_none()
            && let Some(pane) = self.object_pane.clone()
        {
            div()
                .flex_1()
                .min_w(px(0.0))
                .child(self.render_object_status(&pane, cx))
                .into_any_element()
        } else {
            div().flex_1().min_w(px(0.0)).into_any_element()
        };

        let bar = div()
            .flex()
            .flex_row()
            .items_center()
            .h(px(24.0))
            .flex_none()
            .px_2()
            .bg(rgb(theme.toolbar_bg))
            .rounded_bl(radii.bottom_left)
            .rounded_br(radii.bottom_right)
            .border_t_1()
            .border_color(rgb(theme.border))
            .text_size(px(12.0))
            // The navigation-pane toggle sits at the far left (it controls the pane that starts
            // there); the info-pane toggle stays in the far-right group, so the two remain
            // mirror images on opposite ends of the bar.
            .child(self.pane_toggle(
                self.sidebar_open,
                "icons/panel-left.svg",
                "pane-toggle-sidebar",
                cx.listener(|this, _event, _window, cx| {
                    this.sidebar_open = !this.sidebar_open;
                    cx.notify();
                }),
            ))
            .child(center)
            .child(self.render_mcp_status(cx))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .flex_none()
                    .child(self.pane_toggle(
                        self.info_open,
                        "icons/panel-right.svg",
                        "pane-toggle-info",
                        cx.listener(|this, _event, _window, cx| {
                            this.set_info_open(!this.info_open, cx);
                        }),
                    )),
            );
        bar.into_any_element()
    }
}

/// A layout style for `Entity::cached`, built from the same `div()` DSL used elsewhere. Caching
/// skips measuring the child, so the caller must describe its slot (e.g. `flex_1`/`size_full`).
fn cached_style(build: impl FnOnce(Div) -> Div) -> gpui::StyleRefinement {
    let mut element = build(div());
    std::mem::take(element.style())
}

fn is_valid_identifier(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// The `(connection_index, database_index, schema)` a connection-tree row addresses, for rows that
/// scope a database: a database (`db-…`), a schema (`schema-…`), a category (`cat-…`, which may
/// carry a `<schema>` segment — or none, for a synthetic id), or a table/routine/sequence/query/
/// backup/key-namespace leaf. Object leaves carry no schema in their id, so their schema is `None`
/// here and the caller may resolve it from the object pane. Any other row returns `None`.
pub(super) fn parse_tree_scope(selected: &str) -> Option<(usize, usize, Option<String>)> {
    if let Some(rest) = selected.strip_prefix("db-") {
        let mut parts = rest.splitn(2, '-');
        return Some((
            parts.next()?.parse().ok()?,
            parts.next()?.parse().ok()?,
            None,
        ));
    }
    if let Some(rest) = selected.strip_prefix("schema-") {
        let mut parts = rest.splitn(3, '-');
        let connection_index = parts.next()?.parse().ok()?;
        let database_index = parts.next()?.parse().ok()?;
        let schema = parts.next()?;
        return Some((
            connection_index,
            database_index,
            (!schema.is_empty()).then(|| schema.to_string()),
        ));
    }
    // Leaves scope like their database row; their own schema (an object may live under one) is not
    // encoded in the id, so the list's database scope is used.
    if let Some(rest) = selected
        .strip_prefix("tbl-")
        .or_else(|| selected.strip_prefix("rtn-"))
        .or_else(|| selected.strip_prefix("seq-"))
        .or_else(|| selected.strip_prefix("qry-"))
        .or_else(|| selected.strip_prefix("bak-"))
        .or_else(|| selected.strip_prefix("keys-"))
    {
        let mut parts = rest.splitn(3, '-');
        return Some((
            parts.next()?.parse().ok()?,
            parts.next()?.parse().ok()?,
            None,
        ));
    }

    let rest = selected.strip_prefix("cat-")?;
    let mut parts = rest.splitn(3, '-');
    let connection_index = parts.next()?.parse().ok()?;
    let database_index = parts.next()?.parse().ok()?;
    // The tail is `<schema>-<category>` or just `<category>` (a synthetic, scope-less id).
    let tail = parts.next()?;
    let scope = tail.rsplit_once('-').map(|(scope, _)| scope).unwrap_or("");
    let schema = (!scope.is_empty()).then(|| scope.to_string());
    Some((connection_index, database_index, schema))
}

/// The blue rounded "+" badge used by the sort panel's add bar.
fn sort_plus_badge(theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(15.0))
        .h(px(15.0))
        .flex_none()
        .rounded_sm()
        .bg(rgb(theme.primary))
        .child(
            svg()
                .path("icons/plus.svg")
                .w(px(10.0))
                .h(px(10.0))
                .flex_none()
                .text_color(rgb(0xffffff)),
        )
}

/// The built-in SQL editor font, matching VS Code's default monospace family for the platform.
pub(super) fn default_editor_font() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "Consolas"
    }
    #[cfg(target_os = "macos")]
    {
        "Menlo"
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        "Droid Sans Mono"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", unix)))]
    {
        "Consolas"
    }
}

/// One colour-only syntax style. `ThemeStyle`'s fields are private, so it is built from the same
/// JSON shape the kit's own theme files use.
fn vscode_style(color: u32) -> gpui_kit::component::highlighter::ThemeStyle {
    serde_json::from_value(serde_json::json!({
        "color": format!("#{color:06X}"),
    }))
    .expect("a colour-only ThemeStyle parses")
}

/// Install the app's editor chrome (background, foreground, gutter, active line) into gpui-kit's
/// editor highlight theme. The wrapped SQL editor (gpui-kit's `Editor`) takes these from the global
/// `highlight_theme`. The SQL syntax colors are intentionally left at gpui-kit's default palette so
/// the editor matches the table info pane's DDL view, which renders with that same palette.
fn install_editor_highlight_theme(theme: Theme, cx: &mut App) {
    use gpui::Hsla;
    use gpui_kit::component::ThemeMode;
    use gpui_kit::component::highlighter::HighlightTheme;

    let dark = theme.is_dark();
    // 0.9 made the theme structs `#[non_exhaustive]`, so the kit's own theme is cloned and its
    // fields assigned instead of built with a struct literal.
    let highlight = if dark {
        HighlightTheme::default_dark()
    } else {
        HighlightTheme::default_light()
    };
    let mut highlight = (*highlight).clone();
    highlight.name = if dark {
        "RustGrid Dark"
    } else {
        "RustGrid Light"
    }
    .to_string();
    highlight.appearance = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    let style_set = &mut highlight.style;
    style_set.editor_background = Some(Hsla::from(rgb(theme.editor_bg)));
    style_set.editor_foreground = Some(Hsla::from(rgb(theme.text)));
    style_set.editor_line_number = Some(Hsla::from(rgb(theme.text_muted)));
    style_set.editor_active_line_number = Some(Hsla::from(rgb(theme.text)));
    style_set.editor_active_line = Some(Hsla::from(rgb(theme.row_alt_bg)));
    // The gutter (line-number column) background, so it reads as a distinct column.
    style_set.editor_gutter_background = Some(Hsla::from(rgb(theme.header_bg)));
    // JSON is the only language gpui-kit itself highlights here (SQL/Redis are painted by the
    // app's own scanner with `syntax_style`), so its tree-sitter colours are set to VS Code's
    // Dark+/Light+ palette. Every JSON surface — the row form's JSON view, the `json` code blocks
    // of the field editors and the Redis JSON preview — reads this one palette.
    let (property, string, escape, number, boolean, constant, comment) = if dark {
        (
            0x9CDCFE, 0xCE9178, 0xD7BA7D, 0xB5CEA8, 0x569CD6, 0x569CD6, 0x6A9955,
        )
    } else {
        (
            0x0451A5, 0xA31515, 0xEE0000, 0x098658, 0x0000FF, 0x0000FF, 0x008000,
        )
    };
    let syntax = &mut style_set.syntax;
    syntax.property = Some(vscode_style(property));
    syntax.string = Some(vscode_style(string));
    syntax.string_escape = Some(vscode_style(escape));
    syntax.number = Some(vscode_style(number));
    syntax.boolean = Some(vscode_style(boolean));
    syntax.constant = Some(vscode_style(constant));
    syntax.comment = Some(vscode_style(comment));
    // The editor's SQL syntax colours deliberately stay out of this map: the app paints SQL and
    // Redis itself (see `ui::sql_editor::syntax_style`), so tuning the JSON palette here cannot
    // recolour them.

    gpui_kit::component::Theme::global_mut(cx).highlight_theme = Arc::new(highlight);
}

/// Dim gpui-kit's own text tokens to the app's foreground in dark mode.
///
/// The kit's default dark theme paints its text tokens at neutral-50 (`#fafafa`), and the
/// controls the app wraps — inputs, combo boxes, buttons, popup menus, dialogs — take their text
/// from those tokens. Leaving them alone would keep the brightest text in the window inside a
/// form field while everything around it is dimmed. `Theme::update` is the kit's write path that
/// keeps `colors` and the renderable `tokens` (plus the Base projection) in step.
fn sync_kit_text_color(theme: Theme, cx: &mut App) {
    use gpui::Hsla;

    if !theme.is_dark() {
        return;
    }
    let text = Hsla::from(rgb(theme.text));
    gpui_kit::component::Theme::update(cx, |kit| {
        kit.colors.foreground = text;
        kit.colors.popover_foreground = text;
        kit.colors.button_foreground = text;
        kit.colors.secondary_foreground = text;
        kit.colors.accent_foreground = text;
        kit.colors.tab_active_foreground = text;
        kit.colors.sidebar_foreground = text;
        kit.colors.sidebar_accent_foreground = text;
        kit.colors.group_box_foreground = text;
        kit.colors.description_list_label_foreground = text;
    });
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.mcp.start(cx);
        self.track_session(cx);
        // A main tab the current connection cannot use (Users/Functions/Sequences/Backups hidden
        // on engines without them, or a tab needing an open database) must not stay active after
        // the connection scope changes.
        let main_tab = self.main_tab;
        if !self.main_tab_usable(main_tab, cx) {
            self.main_tab = MainTab::Tables;
        }
        self.theme = Theme::resolve(self.theme_setting, window.appearance());
        if self.pending_activate {
            self.pending_activate = false;
            window.activate_window();
        }
        // Keep gpui-kit's own theme in lockstep with the app palette so its components (and the
        // shadcn tokens they read) follow the user's Light/Dark/System setting.
        let want_dark = self.theme.is_dark();
        if gpui_kit::component::Theme::global(cx).is_dark() != want_dark {
            gpui_kit::component::Theme::change(
                if want_dark {
                    gpui_kit::component::ThemeMode::Dark
                } else {
                    gpui_kit::component::ThemeMode::Light
                },
                Some(window),
                cx,
            );
        }
        if self.synced_input_theme != Some(self.theme) {
            self.sync_input_themes(cx);
            // Cached grids/designers don't see a parent re-render, so push the new theme to them.
            self.notify_grids(cx);
            // The object list draws from its own palette; repaint it with the freshly resolved one.
            self.notify_object_pane(cx);
            // The editor's syntax colors and line-number gutter are owned by gpui-kit's highlight
            // theme, so install the app's palette over the kit default (see the helper).
            install_editor_highlight_theme(self.theme, cx);
            // The kit's own components (inputs, combo boxes, buttons, popup menus, dialogs) paint
            // their text from its theme, so a dark palette needs the same dimming the app uses.
            sync_kit_text_color(self.theme, cx);
            self.synced_input_theme = Some(self.theme);
        }
        self.sync_cached_children(window, cx);
        // The one search box is shared by 表 / 视图 / 函数 / 查询: swap in the shown page's own text
        // before the content pane renders its toolbar.
        self.sync_object_search(cx);
        self.ensure_query_combos(cx);
        self.sync_db_combos(cx);
        self.sync_db_option_combos(cx);
        self.sync_query_combos(cx);
        self.sync_save_dialog_combos(cx);
        self.sync_language_combo(cx);
        self.sync_theme_combo(cx);
        self.sync_editor_combos(cx);
        self.ensure_sync_combos(cx);
        self.sync_sync_combos(cx);
        self.sync_info(cx);
        self.sync_users(cx);
        // Check for a newer release once per launch. The result only becomes visible if there is
        // one (a titlebar button) or the user opens 选项 → 关于.
        if !self.update_checked {
            self.update_checked = true;
            self.check_for_updates(false, cx);
        }
        // Remember the main window so closing it can take the Backup/Restore window with it.
        if self.main_window_id.is_none() {
            self.main_window_id = Some(window.window_handle().window_id());
        }
        let theme = self.theme;

        // gpui does not re-run `render` when the window is resized, so the object list would
        // keep its initial rows-per-column. Observe bounds and force a follow-up frame so the
        // count is recomputed from the freshly measured scroll viewport.
        if self.window_bounds_subscription.is_none() {
            self.capture_window_geometry(window);
            self.window_bounds_subscription =
                Some(cx.observe_window_bounds(window, |this, window, cx| {
                    this.capture_window_geometry(window);
                    // The cached object pane / grids don't re-render on their own when the
                    // viewport changes, so notify them (the pane's rows-per-column and the
                    // grids' scrollbar extents depend on it).
                    this.notify_object_pane(cx);
                    this.notify_grids(cx);
                    cx.notify();
                    cx.on_next_frame(window, |this, _window, cx| {
                        this.notify_object_pane(cx);
                        this.notify_grids(cx);
                        cx.notify();
                    });
                }));
        }

        if self.password_focus_pending {
            if let Some(prompt) = self.password_prompt.as_ref() {
                let handle = prompt.input.read(cx).focus_handle();
                window.focus(&handle, cx);
            }
            self.password_focus_pending = false;
        }

        if self.rename_focus_pending {
            if let Some(edit) = self.rename_edit.as_ref() {
                let handle = edit.input.read(cx).focus_handle();
                window.focus(&handle, cx);
            }
            self.rename_focus_pending = false;
        }

        if self.group_rename_focus_pending {
            self.group_rename_focus_pending = false;
            if let Some(edit) = self.group_rename.as_ref() {
                // Focus the inner gpui-kit input so it emits `Blur` on click-away.
                edit.input
                    .update(cx, |input, cx| input.focus_state(window, cx));
            }
        }

        if self.save_query_focus_pending {
            self.save_query_focus_pending = false;
            // The dialog opens on a later frame, so focus the field once more after that frame;
            // by then its lazily-created inner input state exists and will actually take input.
            if let Some(input) = self.query_name_input.clone() {
                cx.on_next_frame(window, move |_this, window, cx| {
                    input.update(cx, |input, cx| input.focus_state(window, cx));
                });
            }
        }

        if self.schema_focus_pending {
            self.schema_focus_pending = false;
            // Same as the save-query dialog: the field's inner gpui-kit state is created on the
            // dialog's first render, so focus it again on the next frame.
            if let Some(input) = self.schema_name_input.clone() {
                cx.on_next_frame(window, move |_this, window, cx| {
                    input.update(cx, |input, cx| input.focus_state(window, cx));
                });
            }
        }

        if self.db_remark_focus_pending {
            self.db_remark_focus_pending = false;
            if let Some(input) = self.db_remark_input.clone() {
                cx.on_next_frame(window, move |_this, window, cx| {
                    input.update(cx, |input, cx| {
                        input.focus_state(window, cx);
                        input.select_all(cx);
                    });
                });
            }
        }

        // When the shown tab changed (click, Ctrl+Tab, a close): give the newly shown pane the
        // keyboard focus, and clear the object search unless the user keeps it.
        let shown = self.current_tab(cx);
        if self.last_shown_tab != Some(shown) {
            let first = self.last_shown_tab.is_none();
            self.last_shown_tab = Some(shown);
            if !first {
                self.clear_object_search_unless_kept(cx);
                match shown {
                    None => {
                        if let Some(pane) = self.object_pane.as_ref() {
                            let focus = pane.read(cx).focus.clone();
                            window.focus(&focus, cx);
                        }
                    }
                    Some(TabTarget::Grid(_)) => self.grid_focus_pending = true,
                    Some(TabTarget::Query(_)) => self.query_focus_pending = true,
                    Some(TabTarget::Design(_)) => {}
                }
            }
        }
        if self.grid_focus_pending {
            self.grid_focus_pending = false;
            if self.active_query.is_none()
                && let Some(grid) = self.active_grid.and_then(|index| self.grids.get(index))
            {
                let focus = grid.read(cx).focus.clone();
                window.focus(&focus, cx);
            }
        }
        if self.query_focus_pending {
            // Focus the editor itself so the caret is there and typing goes in. The editor is built
            // on its first render, so a just-opened tab gets it on the next frame.
            let editor = self
                .active_query
                .and_then(|index| self.query_editors.get(index).cloned().flatten());
            let focused = editor
                .is_some_and(|editor| editor.update(cx, |editor, cx| editor.focus(window, cx)));
            if focused || self.active_query.is_none() || self.query_focus_attempts >= 5 {
                if !focused {
                    window.focus(&self.query_focus, cx);
                }
                self.query_focus_pending = false;
                self.query_focus_attempts = 0;
            } else {
                self.query_focus_attempts += 1;
                cx.notify();
            }
        }

        if self.backup_name_focus_pending {
            self.backup_name_focus_pending = false;
            if let Some(input) = self.backup_name_input.clone() {
                cx.on_next_frame(window, move |_this, window, cx| {
                    input.update(cx, |input, cx| input.focus_state(window, cx));
                });
            }
        }

        if self.backup_rename_focus_pending {
            if let Some(edit) = self.backup_rename.as_ref() {
                let handle = edit.input.read(cx).focus_handle();
                window.focus(&handle, cx);
            }
            self.backup_rename_focus_pending = false;
        }

        if self.query_rename_focus_pending {
            if let Some(edit) = self.query_rename.as_ref() {
                let handle = edit.input.read(cx).focus_handle();
                window.focus(&handle, cx);
            }
            self.query_rename_focus_pending = false;
        }

        // The wrapped gpui-kit editor owns its own caret blink, so the app no longer tracks an
        // editor blink loop here.

        // The three main panes are one kit horizontal resizable group: the side panes keep a
        // user-dragged width (and their own min/max), the content pane takes the rest, and the
        // group owns the dividers. Hidden panes stay in the group so its state is not reset when
        // the sidebar or info pane is toggled.
        let panes = match self.main_panes.clone() {
            Some(state) => state,
            None => {
                let state = cx.new(|_| ResizableState::default());
                let sub = cx.observe(&state, |this, state, cx| {
                    let sizes = state.read(cx).sizes().clone();
                    if let (Some(sidebar), Some(info)) =
                        (sizes.first().copied(), sizes.get(2).copied())
                    {
                        this.sidebar_host
                            .update(cx, |pane, cx| pane.set_width(f32::from(sidebar), cx));
                        this.info_pane
                            .update(cx, |pane, cx| pane.set_width(f32::from(info), cx));
                    }
                    // The content pane's width (and with it the tab strip's) changes during the
                    // drag, and the group does not re-render `AppView`.
                    this.notify_tab_bar(cx);
                });
                self.main_panes = Some(state.clone());
                self.main_panes_sub = Some(sub);
                state
            }
        };
        let body = div()
            .flex()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .overflow_hidden()
            .child(
                h_resizable("main-panes")
                    .with_state(&panes)
                    .child(
                        resizable_panel()
                            .visible(self.sidebar_open)
                            .size(px(self.sidebar_host.read(cx).width()))
                            .size_range(px(SIDEBAR_MIN_WIDTH)..px(SIDEBAR_MAX_WIDTH))
                            .fixed()
                            .child(self.sidebar_host.clone()),
                    )
                    .child(resizable_panel().child(self.render_content(window, cx)))
                    .child(
                        resizable_panel()
                            .visible(self.info_open || self.form_open)
                            .size(px(self.info_pane.read(cx).width()))
                            .size_range(px(INFO_MIN_WIDTH)..px(INFO_MAX_WIDTH))
                            .fixed()
                            .child(self.info_pane.clone()),
                    ),
            );

        // The window's own background is what covers the kit frame's rounded corners, so it rounds
        // with the same radii (`ui::window_radii`); the status bar rounds its bottom edge the same
        // way.
        let window_radii = ui::window_radii(window, cx);
        let mut root = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme.window_bg))
            .rounded_tl(window_radii.top_left)
            .rounded_tr(window_radii.top_right)
            .rounded_bl(window_radii.bottom_left)
            .rounded_br(window_radii.bottom_right)
            .text_color(rgb(theme.text))
            .text_size(px(12.5))
            // A file dragged onto the window opens through the generic drop frame (SQLite or SQL).
            // The move handler only flips the scrim on a change, so a drag over the window costs no
            // repaints beyond the one it needs; `on_drop` receives the platform paths through
            // gpui's `ExternalPaths` payload.
            .on_drag_move::<ExternalPaths>(cx.listener(
                |this, event: &DragMoveEvent<ExternalPaths>, _window, cx| {
                    if let Some(paths) = event.dragged_item().downcast_ref::<ExternalPaths>() {
                        this.file_drop_entered(paths, cx);
                    }
                },
            ))
            .on_file_drop_exit(
                cx.listener(|this, _event: &gpui::FileDropEvent, _window, cx| {
                    this.file_drop_exited(cx);
                }),
            )
            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                this.file_drop_submitted(paths, cx);
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                this.tree_drag_move(event, cx);
                this.drag_tree_marquee(event, cx);
                // A cancelled platform drag does not always deliver `FileDropEvent::Exited`; the
                // next ordinary pointer move (no button held) takes the drop frame down.
                if event.pressed_button.is_none() && this.file_drop_active {
                    this.file_drop_exited(cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _event: &MouseUpEvent, _window, cx| {
                    this.tree_drag_end(cx);
                    this.end_tree_marquee(cx);
                    if this.file_drop_active {
                        this.file_drop_exited(cx);
                    }
                }),
            )
            .child(self.render_titlebar(cx))
            .child(self.render_main_toolbar(cx))
            .child(body)
            .child(self.render_status_bar(window_radii, cx));

        // Build (once) the kit menu entities for an open context/tab menu before drawing them.
        self.sync_context_menu(window, cx);
        self.sync_tab_menu(window, cx);

        if let Some(layer) = self.render_mcp_layer(cx) {
            root = root.child(layer);
        }

        if self.theme_menu_open {
            root = root.child(self.render_theme_menu(cx));
        }

        if self.close_object_columns_if_unavailable(cx) {
            root = root.child(self.render_object_columns_layer(cx));
        }

        if self.connect_menu_open {
            root = root.child(self.render_connect_menu(cx));
        }

        if let (Some(menu), Some(view)) =
            (self.context_menu.as_ref(), self.context_menu_view.as_ref())
        {
            root = root.child(ui::popup_menu_layer(view.clone(), menu.position));
        }

        // The connection-tree drag-and-drop drop indicator, drawn in window coordinates so it
        // follows the pointer as `AppView` re-renders on each drag move.
        if let Some(hint) = self.tree_drop_indicator() {
            root = root.child(sidebar::tree_drop_indicator_element(hint, theme));
        }

        // The connection tree's rubber-band selection rectangle, in window coordinates.
        if let Some((origin, current, bounds)) = self.tree_marquee_rect() {
            root = root.child(sidebar::tree_marquee_element(
                origin, current, bounds, theme,
            ));
        }

        if let (Some(menu), Some(view)) = (self.tab_menu.as_ref(), self.tab_menu_view.as_ref()) {
            root = root.child(ui::popup_menu_layer(view.clone(), menu.position));
        }

        // The file-drag scrim sits above every pane (but under `Root`'s dialogs).
        if self.file_drop_active {
            root = root.child(self.render_file_drop_overlay(theme, cx));
        }

        // Dialogs are hosted by `Root` (opened imperatively); AppView state remains the source
        // of truth and this reconciles it with the Root dialog stack.
        self.sync_dialog(window, cx);
        // Deliver any transient notifications queued during this frame.
        self.flush_toasts(window, cx);

        root
    }
}

fn tree_chevron(expanded: bool, color: u32) -> AnyElement {
    svg()
        .path(if expanded {
            "icons/chevron-down.svg"
        } else {
            "icons/chevron-right.svg"
        })
        .w(px(14.0))
        .h(px(14.0))
        .flex_none()
        .text_color(rgb(color))
        .into_any_element()
}

fn chevron_spacer() -> AnyElement {
    div().w(px(14.0)).flex_none().into_any_element()
}

/// A connection icon, drawn from the driver's descriptor: the engine's mark as a white glyph on a
/// solid badge. The badge keeps the mark legible on a tinted — environment-coloured — row, which a
/// bare glyph would blend into.
fn tree_driver_icon(
    icon: &'static str,
    style: DriverIconStyle,
    badge: u32,
    connected: bool,
) -> AnyElement {
    let block = match style {
        // Brand marks keep the engine colour only while the connection is open; a closed one uses
        // the status badge colour (grey) instead of staying colourful.
        DriverIconStyle::Brand(brand) if connected => brand,
        DriverIconStyle::Brand(_) | DriverIconStyle::SolidBadge | DriverIconStyle::Plain => badge,
    };
    div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(16.0))
        .h(px(16.0))
        .flex_none()
        .bg(rgb(block))
        .child(
            svg()
                .path(icon)
                .w(px(12.0))
                .h(px(12.0))
                .flex_none()
                .text_color(rgb(0xffffff)),
        )
        .into_any_element()
}

/// The next panel size on [`UI_FONT_SIZES`] in the zoom direction, if any.
fn next_ui_font_size(current: f32, step: f32) -> Option<f32> {
    if step > 0.0 {
        UI_FONT_SIZES.iter().copied().find(|size| *size > current)
    } else {
        UI_FONT_SIZES
            .iter()
            .rev()
            .copied()
            .find(|size| *size < current)
    }
}

/// A compact human-readable byte size for list columns, e.g. `512 B`, `2 KB`, `1.5 MB`.
pub(super) fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 10.0 || value.fract() < 0.05 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// A filesystem timestamp for list columns, e.g. `2026-09-18 11:20:15`.
pub(super) fn format_file_time(time: std::time::SystemTime) -> String {
    let time: chrono::DateTime<chrono::Local> = time.into();
    time.format("%Y-%m-%d %H:%M:%S").to_string()
}

/// The settings key of one table grid's remembered field layout. The unit separator cannot appear in
/// an identifier, so it keeps the three parts apart even when a name contains the others' characters.
fn field_layout_key(connection_id: &str, database: &str, table: &str) -> String {
    format!("{connection_id}\u{1f}{database}\u{1f}{table}")
}

/// Collapse free text (routine/table comments, which may contain newlines) into one line for a
/// single-line list cell.
pub(super) fn single_line(text: &str) -> String {
    text.replace(['\r', '\n', '\t'], " ").trim().to_string()
}

fn tree_icon(path: &'static str, color: u32) -> Svg {
    svg()
        .path(path)
        .w(px(16.0))
        .h(px(16.0))
        .flex_none()
        .text_color(rgb(color))
}

/// The asset path for a stored routine's icon: Navicat shows `fx` for functions and a distinct
/// code-block glyph for procedures.
pub(super) fn routine_icon(kind: RoutineKind) -> &'static str {
    match kind {
        RoutineKind::Function => "icons/function.svg",
        RoutineKind::Procedure => "icons/procedure.svg",
    }
}

/// The tint for a stored routine's icon, matched to [`routine_icon`].
pub(super) fn routine_icon_color(kind: RoutineKind, theme: Theme) -> u32 {
    match kind {
        RoutineKind::Function => theme.icon_functions,
        RoutineKind::Procedure => theme.icon_procedure,
    }
}

fn tree_message(text: String, indent: f32, color: u32) -> impl IntoElement {
    div()
        .w_full()
        .pl(px(indent))
        .pr_2()
        .py_0p5()
        .text_color(rgb(color))
        .child(text)
}

/// The base name of a temporal column's engine type: the part before its precision/scale or its
/// `WITH TIME ZONE` words. SQL Server reports `datetime2(0)`/`datetimeoffset(7)`, PostgreSQL
/// `timestamp without time zone` and ClickHouse `DateTime64(3, 'UTC')`.
fn temporal_base_type(data_type: &str) -> String {
    data_type
        .trim()
        .split(['(', ' '])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Whether a column holds a date/time value. This is the whole family the drivers report, not
/// only MySQL's three exact names: `date32`, `datetime2(0)`, `smalldatetime`, `timestamp(6)` and
/// `timestamp without time zone` are all temporal. A time-only type is not: the picker is a
/// calendar plus an optional time row, so `time` has no useful date to offer.
fn is_temporal_type(data_type: &str) -> bool {
    let base = temporal_base_type(data_type);
    base.starts_with("date") || base.starts_with("timestamp") || base == "smalldatetime"
}

/// Whether a temporal column carries a time of day, so its picker shows the time row too.
/// Oracle's `DATE` is a date *and* time (second precision); the other engines' `date` types
/// (MySQL, SQL Server, PostgreSQL, SQLite, ClickHouse `Date`/`Date32`) have no time part.
fn temporal_has_time(dialect: DriverDialect, data_type: &str) -> bool {
    let base = temporal_base_type(data_type);
    base.starts_with("datetime")
        || base.starts_with("timestamp")
        || base == "smalldatetime"
        || (dialect == DriverDialect::Oracle && base == "date")
}

fn parse_datetime(value: &str) -> Option<NaiveDateTime> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    for format in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M",
    ] {
        if let Ok(parsed) = NaiveDateTime::parse_from_str(value, format) {
            return Some(parsed);
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        return date.and_hms_opt(0, 0, 0);
    }
    None
}

/// Collapse runs of whitespace in a database remark into single spaces so tree labels stay single-line.
fn normalize_database_remark(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_font_ladder_steps_between_offered_sizes() {
        assert_eq!(next_ui_font_size(12.5, 1.0), Some(13.0));
        assert_eq!(next_ui_font_size(12.5, -1.0), Some(12.0));
        assert_eq!(next_ui_font_size(16.0, 1.0), None);
        assert_eq!(next_ui_font_size(10.0, -1.0), None);
        assert_eq!(next_ui_font_size(9.0, 1.0), Some(10.0));
    }

    #[test]
    fn temporal_types_cover_every_engines_spelling() {
        for name in [
            "date",
            "datetime",
            "datetime2(0)",
            "datetime2(7)",
            "datetimeoffset(7)",
            "smalldatetime",
            "timestamp",
            "timestamp(6)",
            "timestamp without time zone",
            "Date32",
            "DateTime64(3, 'UTC')",
        ] {
            assert!(is_temporal_type(name), "{name} should be temporal");
        }
        for name in ["time", "time(7)", "int", "varchar(30)", "bigint"] {
            assert!(!is_temporal_type(name), "{name} should not be temporal");
        }
        assert!(temporal_has_time(DriverDialect::SqlServer, "datetime2(0)"));
        assert!(temporal_has_time(DriverDialect::SqlServer, "smalldatetime"));
        assert!(!temporal_has_time(DriverDialect::Mysql, "date"));
        assert!(!temporal_has_time(DriverDialect::ClickHouse, "Date32"));
        // Oracle DATE always carries a time of day, so its picker needs the time row.
        assert!(temporal_has_time(DriverDialect::Oracle, "DATE"));
        assert!(temporal_has_time(DriverDialect::Oracle, "TIMESTAMP"));
        assert!(!temporal_has_time(DriverDialect::Postgres, "date"));
    }

    #[test]
    fn a_fractional_datetime_keeps_its_second() {
        assert_eq!(
            parse_datetime("2026-10-16 10:33:49.123"),
            NaiveDate::from_ymd_opt(2026, 10, 16)
                .and_then(|date| date.and_hms_milli_opt(10, 33, 49, 123))
        );
    }

    #[test]
    fn multi_range_selection_unions_cells() {
        let mut selection = CellSelection::new(0, 0);
        selection.ranges.push(CellRange::new(2, 2));
        selection.active = selection.ranges.len() - 1;
        assert!(selection.contains(0, 0));
        assert!(selection.contains(2, 2));
        assert!(!selection.contains(1, 1));
        assert_eq!(selection.row_indices(), vec![0, 2]);
        assert_eq!(selection.col_indices(), vec![0, 2]);
        assert_eq!(selection.cells().len(), 2);
        assert_eq!(selection.active_cursor(), (2, 2));
    }

    #[test]
    fn rectangular_selection_covers_block() {
        let selection = CellSelection::single((1, 1), (2, 3));
        assert_eq!(selection.rows(), (1, 2));
        assert_eq!(selection.cols(), (1, 3));
        assert_eq!(selection.cells().len(), 6);
        assert!(selection.contains(2, 3));
        assert!(!selection.contains(0, 1));
    }

    #[test]
    fn tree_scope_parses_databases_schemas_and_categories() {
        // A database row, a schema row, a schema-qualified category and both category id shapes
        // (the tree's own `cat-<ci>-<di>-<scope>-<id>` and a synthetic scope-less one).
        assert_eq!(parse_tree_scope("db-0-2"), Some((0, 2, None)));
        assert_eq!(
            parse_tree_scope("schema-0-2-dbo"),
            Some((0, 2, Some("dbo".to_string())))
        );
        assert_eq!(
            parse_tree_scope("cat-0-2-dbo-q"),
            Some((0, 2, Some("dbo".to_string())))
        );
        assert_eq!(parse_tree_scope("cat-0-2--q"), Some((0, 2, None)));
        assert_eq!(parse_tree_scope("cat-0-2-q"), Some((0, 2, None)));
        assert_eq!(parse_tree_scope("cat-0-2-t"), Some((0, 2, None)));
        // Query and backup leaves scope their database, like the list row they stand for.
        assert_eq!(parse_tree_scope("qry-0-2-7"), Some((0, 2, None)));
        assert_eq!(parse_tree_scope("bak-0-2-f-7"), Some((0, 2, None)));
        // Object and key-namespace leaves also scope their database.
        assert_eq!(parse_tree_scope("tbl-0-2-dbo.users"), Some((0, 2, None)));
        assert_eq!(parse_tree_scope("rtn-0-2-my_fn"), Some((0, 2, None)));
        assert_eq!(parse_tree_scope("seq-0-2-my_seq"), Some((0, 2, None)));
        assert_eq!(parse_tree_scope("keys-0-2-user:1"), Some((0, 2, None)));
        assert_eq!(parse_tree_scope("conn-1"), None);
    }

    #[test]
    fn connection_color_ids_round_trip() {
        for color in ConnectionColor::ALL {
            assert_eq!(ConnectionColor::from_id(color.id()), Some(color));
        }
        assert_eq!(ConnectionColor::from_id("purple"), None);
    }

    #[test]
    fn a_first_launch_follows_the_system_locale() {
        assert_eq!(
            language_from_system_locale(Some("zh-CN")),
            LanguageSetting::ZhCn
        );
        assert_eq!(
            language_from_system_locale(Some("zh-Hans")),
            LanguageSetting::ZhCn
        );
        assert_eq!(
            language_from_system_locale(Some("zh-TW")),
            LanguageSetting::ZhTw
        );
        assert_eq!(
            language_from_system_locale(Some("zh-HK")),
            LanguageSetting::ZhTw
        );
        assert_eq!(
            language_from_system_locale(Some("zh-Hant-HK")),
            LanguageSetting::ZhTw
        );
        assert_eq!(
            language_from_system_locale(Some("zh_MO")),
            LanguageSetting::ZhTw
        );
        assert_eq!(
            language_from_system_locale(Some("zh-Hans-TW")),
            LanguageSetting::ZhCn
        );
        assert_eq!(
            language_from_system_locale(Some("ja-JP")),
            LanguageSetting::Ja
        );
        assert_eq!(
            language_from_system_locale(Some("ko-KR")),
            LanguageSetting::Ko
        );
        assert_eq!(
            language_from_system_locale(Some("ru-RU")),
            LanguageSetting::Ru
        );
        assert_eq!(
            language_from_system_locale(Some("de-DE")),
            LanguageSetting::En
        );
        assert_eq!(language_from_system_locale(None), LanguageSetting::En);
    }

    #[test]
    fn every_locale_file_has_the_english_keys() {
        use std::collections::BTreeSet;

        fn keys(text: &str) -> BTreeSet<&str> {
            text.lines()
                .filter_map(|line| {
                    if line.starts_with('#') {
                        return None;
                    }
                    let (key, value) = line.split_once(": \"")?;
                    (!key.is_empty() && !value.is_empty()).then_some(key)
                })
                .collect()
        }

        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("locales");
        let english = std::fs::read_to_string(dir.join("en.yml")).expect("en.yml is readable");
        let english = keys(&english);
        for name in ["zh-CN.yml", "zh-TW.yml", "ja.yml", "ko.yml", "ru.yml"] {
            let text = std::fs::read_to_string(dir.join(name)).expect("locale file is readable");
            let locale = keys(&text);
            let missing: Vec<_> = english.difference(&locale).collect();
            let extra: Vec<_> = locale.difference(&english).collect();
            assert!(missing.is_empty(), "{name} is missing keys: {missing:?}");
            assert!(extra.is_empty(), "{name} has keys not in en.yml: {extra:?}");
        }
    }

    #[test]
    fn normalize_database_remark_collapses_whitespace_and_trims() {
        assert_eq!(normalize_database_remark("   "), "");
        assert_eq!(
            normalize_database_remark("  国际版 \n  主库\t "),
            "国际版 主库"
        );
    }
}
