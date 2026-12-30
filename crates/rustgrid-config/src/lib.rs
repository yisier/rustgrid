pub mod connection_string;
mod secrets;
pub mod transfer;
pub mod workspaces;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use directories::ProjectDirs;
use rustgrid_core::{ConnectionProfile, SavedBackup, SavedQuery, SavedTransfer};
use serde::{Deserialize, Serialize};
pub use workspaces::{Workspace, WorkspaceScript, WorkspacesFile};

const CURRENT_VERSION: u32 = 3;
/// Profiles written before this version carried the connection form's old pre-filled 30-second
/// query timeout. Applying it server-side cut off large-table paging and backups (issue #113), so
/// loading one drops that old default (a value the user chose differently is kept).
const DROP_OLD_QUERY_TIMEOUT_BEFORE: u32 = 3;
const PROFILES_FILE: &str = "connections.json";
const SETTINGS_VERSION: u32 = 24;
const SETTINGS_FILE: &str = "settings.json";
/// The settings version that introduced 保留对象搜索 as a deliberate choice. Files written before
/// it kept the old `false` default, so loading turns the switch on once; a file that version or
/// newer carries whatever the user chose.
const PRESERVE_OBJECT_SEARCH_SINCE: u32 = 14;
const QUERIES_VERSION: u32 = 1;
const QUERIES_FILE: &str = "queries.json";
const QUERIES_DIR: &str = "queries";
const BACKUPS_VERSION: u32 = 1;
const BACKUPS_FILE: &str = "backups.json";
const TRANSFERS_VERSION: u32 = 1;
const TRANSFERS_FILE: &str = "transfers.json";
const BACKUPS_DIR: &str = "backups";
const DATABASES_VERSION: u32 = 1;
const DATABASES_FILE: &str = "databases.json";
const SESSION_FILE: &str = "session.json";
const SESSION_VERSION: u32 = 1;
const WORKSPACES_FILE: &str = "workspaces.json";
const WORKSPACES_VERSION: u32 = 1;
/// The pointer kept in the OS configuration directory when the user data lives elsewhere. It
/// cannot live in the data directory itself: the app has to find it before it can find anything
/// else.
const DATA_DIR_FILE: &str = "data-dir.json";
const DATA_DIR_VERSION: u32 = 1;

/// What the main window had open when it last saved its session, restored on the next start
/// ("return to where I was"). Tables are restored lazily, once their connection is connected.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceSession {
    /// Profile ids of the connections that were open.
    #[serde(default)]
    pub connections: Vec<String>,
    /// The query tabs, in tab order.
    #[serde(default)]
    pub queries: Vec<SessionQuery>,
    /// The table / view data tabs, in tab order.
    #[serde(default)]
    pub tables: Vec<SessionTable>,
    /// The tab that was active.
    #[serde(default)]
    pub active: Option<SessionActive>,
    /// The databases that were open in the connection tree, reopened when their connection
    /// connects.
    #[serde(default)]
    pub databases: Vec<SessionDatabase>,
    /// The database whose objects the object list showed (Navicat's current database).
    #[serde(default)]
    pub current_database: Option<SessionDatabase>,
}

/// A database of a [`WorkspaceSession`], by its connection's profile id and its name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SessionDatabase {
    pub connection_id: String,
    pub database: String,
}

/// One query tab of a [`WorkspaceSession`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionQuery {
    #[serde(default)]
    pub connection_id: Option<String>,
    /// The connection-tree group this tab targets, for a group query (one result page per
    /// connection). `None` for a normal single-connection query.
    #[serde(default)]
    pub group_id: Option<u64>,
    #[serde(default)]
    pub database: Option<String>,
    #[serde(default)]
    pub schema: Option<String>,
    /// The saved query's name and file, when the tab is bound to one.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub saved_path: Option<PathBuf>,
    /// The editor text. `None` for a saved query without unsaved edits, which reloads from its
    /// file; otherwise the text itself ("hot exit": unsaved edits survive a restart).
    #[serde(default)]
    pub sql: Option<String>,
    #[serde(default)]
    pub caret: usize,
}

/// One table / view data tab of a [`WorkspaceSession`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTable {
    pub connection_id: String,
    pub database: String,
    pub table: String,
    #[serde(default)]
    pub is_view: bool,
    #[serde(default)]
    pub page_index: u64,
}

/// The active tab of a [`WorkspaceSession`]: an index into its `queries` or `tables`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "index", rename_all = "snake_case")]
pub enum SessionActive {
    Query(usize),
    Table(usize),
}

#[derive(Serialize, Deserialize)]
struct SessionFile {
    version: u32,
    #[serde(flatten)]
    session: WorkspaceSession,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("could not determine a configuration directory for this platform")]
    NoConfigDir,

    #[error("could not read or write configuration: {0}")]
    Io(#[from] std::io::Error),

    #[error("could not parse configuration: {0}")]
    Parse(#[from] serde_json::Error),

    #[error("workspaces.json version {found} is newer than supported version {supported}")]
    UnsupportedWorkspacesVersion { found: u32, supported: u32 },

    #[error("could not encrypt or decrypt stored credentials")]
    Crypto,

    #[error("the target directory already contains \"{0}\"")]
    DataDirConflict(String),

    #[error("the new data directory must not be inside the current one, or contain it")]
    DataDirNested,

    #[error("choose a directory outside the RustGrid configuration directory")]
    DataDirOutsideHome,

    #[error("the new query folder must not be inside the current query folder")]
    QueryDirNested,
}

pub type ConfigResult<T> = std::result::Result<T, ConfigError>;

#[derive(Debug, Clone)]
pub struct ConfigStore {
    /// The OS configuration directory, where the data-directory pointer lives.
    home: PathBuf,
    /// The directory holding the actual user data.
    root: PathBuf,
    /// The configured query folder (`Some(None)`: the default one), read from the settings once.
    /// The UI asks for it on every frame, so it must not parse `settings.json` each time.
    queries_dir: Arc<RwLock<Option<Option<PathBuf>>>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ProfilesFile {
    version: u32,
    #[serde(default)]
    profiles: Vec<ConnectionProfile>,
}

impl Default for ProfilesFile {
    fn default() -> Self {
        Self {
            version: CURRENT_VERSION,
            profiles: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeSetting {
    Light,
    Dark,
    #[default]
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LanguageSetting {
    #[default]
    #[serde(rename = "en")]
    En,
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "zh-TW")]
    ZhTw,
    #[serde(rename = "ru")]
    Ru,
    #[serde(rename = "ja")]
    Ja,
    #[serde(rename = "ko")]
    Ko,
}

impl LanguageSetting {
    pub fn locale(self) -> &'static str {
        match self {
            LanguageSetting::En => "en",
            LanguageSetting::ZhCn => "zh-CN",
            LanguageSetting::ZhTw => "zh-TW",
            LanguageSetting::Ru => "ru",
            LanguageSetting::Ja => "ja",
            LanguageSetting::Ko => "ko",
        }
    }
}

/// Where the updater reads its release manifest and downloads the archive from.
///
/// Both sources serve the same `latest.json` manifest; GitHub is the
/// canonical release host, CNB (`cnb.cool`) its mirror for networks that cannot reach GitHub
/// reliably. Stored in `settings.json` (`"github"` / `"cnb"`), chosen on 选项 → 关于.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum UpdateSource {
    #[default]
    #[serde(rename = "github")]
    Github,
    #[serde(rename = "cnb")]
    Cnb,
}

impl UpdateSource {
    /// The stored `settings.json` spelling.
    pub fn value(self) -> &'static str {
        match self {
            UpdateSource::Github => "github",
            UpdateSource::Cnb => "cnb",
        }
    }

    /// The source for a stored `settings.json` value (anything unknown means GitHub).
    pub fn from_value(value: &str) -> Self {
        match value {
            "cnb" => UpdateSource::Cnb,
            _ => UpdateSource::Github,
        }
    }
}

/// A table grid's remembered field layout (the 字段筛选 popup): the order its fields are shown in and
/// which of them are hidden. Persisted per connection/database/table, so a table opens with the
/// field set the user last chose.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldLayout {
    /// Every field name in display order. A field the saved layout does not know (a column added to
    /// the table afterwards) is appended in the table's own order.
    #[serde(default)]
    pub order: Vec<String>,
    /// The fields currently hidden from the grid.
    #[serde(default)]
    pub hidden: Vec<String>,
}

/// One detail list's remembered default sort: the stable column id and whether it runs descending.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListSortSetting {
    #[serde(default)]
    pub column: String,
    #[serde(default)]
    pub descending: bool,
}

/// The main window's saved geometry in logical pixels. `maximized` remembers that the window was
/// maximized when it was closed; its bounds are then the restore size to use when it is unmaximized.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowGeometry {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
}

/// One group in the connection tree. Groups nest: a group's `children` may hold both nested groups
/// and connections (referenced by their `ConnectionProfile::id`). Group names are not required to be
/// unique, so the numeric `id` is what identifies a group.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ConnectionGroup {
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub expanded: bool,
    #[serde(default)]
    pub children: Vec<GroupEntry>,
}

/// One ordered entry of the connection tree: either a nested group or a connection (by profile id).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum GroupEntry {
    Group(ConnectionGroup),
    /// A connection, identified by its `ConnectionProfile::id`.
    Connection(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SettingsFile {
    version: u32,
    #[serde(default)]
    theme: ThemeSetting,
    #[serde(default)]
    language: LanguageSetting,
    /// Whether the right-hand object-info pane is shown. Remembered across launches; it is
    /// `false` until the user chooses to reveal it.
    #[serde(default)]
    show_info_pane: bool,
    /// The remembered list layout per page, keyed by a stable page id (e.g. `"queries"`).
    #[serde(default)]
    view_modes: BTreeMap<String, String>,
    /// Optional location for saved SQL documents. None uses `<data directory>/queries`.
    #[serde(default)]
    queries_dir: Option<PathBuf>,
    /// The SQL editor font family; empty means the built-in default.
    #[serde(default)]
    editor_font_family: String,
    /// The SQL editor font size in px.
    #[serde(default = "default_editor_font_size")]
    editor_font_size: u32,
    /// The navigation panel's (connection tree) font family; empty means the system default.
    #[serde(default)]
    nav_font_family: String,
    /// The navigation panel's font size in px.
    #[serde(default = "default_nav_font_size", alias = "tree_font_size")]
    nav_font_size: f32,
    /// The main panel's (content pane) font family; empty means the system default.
    #[serde(default)]
    main_font_family: String,
    /// The main panel's font size in px.
    #[serde(default = "default_nav_font_size")]
    main_font_size: f32,
    /// The table grid's font family; empty means the system default.
    #[serde(default)]
    grid_font_family: String,
    /// The table grid's font size in px.
    #[serde(default = "default_grid_font_size")]
    grid_font_size: f32,
    /// Ctrl/⌘ + mouse wheel over the navigation panel, main panel or table grid resizes its font.
    #[serde(default = "default_true")]
    ui_ctrl_wheel_zoom: bool,
    #[serde(default = "default_true")]
    editor_line_numbers: bool,
    #[serde(default = "default_true")]
    editor_word_wrap: bool,
    /// Ctrl + mouse wheel resizes the SQL editor's font (on by default).
    #[serde(default = "default_true")]
    editor_ctrl_wheel_zoom: bool,
    /// Connection-profile ids whose tree node is expanded.
    #[serde(default)]
    expanded_connections: Vec<String>,
    /// Expanded database names per connection-profile id, for restoring the tree.
    #[serde(default)]
    expanded_databases: BTreeMap<String, Vec<String>>,
    /// The connection tree's layout: nested groups (and the connections they hold), in display
    /// order. Connections are stored by profile id so the layout survives reordering the profiles.
    #[serde(default)]
    groups: Vec<GroupEntry>,
    /// The per-connection environment colour (Navicat-style), keyed by profile id so it survives
    /// reordering/renaming. The value is a colour id (`"red"`, `"green"` or `"blue"`).
    #[serde(default)]
    connection_colors: BTreeMap<String, String>,
    /// Per-database user remarks shown beside the database name in the connection tree, keyed by
    /// connection-profile id and then database name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    database_remarks: BTreeMap<String, BTreeMap<String, String>>,
    /// The remembered field layout (字段筛选) per table grid, keyed by a
    /// `"<connection id>\u{1f}<database>\u{1f}<table>"` string.
    #[serde(default)]
    grid_field_layouts: BTreeMap<String, FieldLayout>,
    /// The remembered display-column layout per object detail list, keyed by page id
    /// (`"tables"`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    object_list_layouts: BTreeMap<String, FieldLayout>,
    /// The remembered default sort per object detail list, keyed by page id (`"tables"`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    object_list_sorts: BTreeMap<String, ListSortSetting>,
    /// Whether the grid header shows each column's comment under its name.
    #[serde(default)]
    grid_show_comments: bool,
    /// Whether the grid header shows each column's data type between its name and comment.
    #[serde(default)]
    grid_show_types: bool,
    /// Whether the table designer's field list shows each column's default value (on by default).
    #[serde(default = "default_true")]
    designer_show_defaults: bool,
    /// Group the connection tree's objects by schema (on by default).
    #[serde(default = "default_true")]
    tree_group_schemas: bool,
    /// Save a single changed cell as soon as the edit is left (on by default).
    #[serde(default = "default_true")]
    grid_auto_save: bool,
    /// Hide the transfer table rows whose comparison found no difference (on by default).
    #[serde(default = "default_true")]
    sync_hide_same: bool,
    /// The user's keymap overrides: command id -> keystrokes (gpui keystroke strings). Only
    /// commands the user changed are stored; an empty list unbinds the command.
    #[serde(default)]
    shortcuts: BTreeMap<String, Vec<String>>,
    /// Keep each list's own search text (表 / 视图 / 函数 / 查询) when switching tabs or
    /// databases (off: switching clears them). On by default; a file written before version 14
    /// turned it on as well, since its old default (`false`) was never chosen deliberately.
    #[serde(default = "default_true")]
    preserve_object_search: bool,
    /// Restore the previous session (query tabs, connections, open databases and table tabs) on
    /// the next start.
    #[serde(default = "default_true")]
    restore_session: bool,
    /// Open tree/list objects with a single click (off: double-click, the default).
    #[serde(default)]
    single_click_open: bool,
    /// The most statements one query run may execute (0: no limit).
    #[serde(default = "default_max_statements")]
    max_statements_per_run: u32,
    /// Stop a script at its first failing statement (off: run the rest and report each).
    #[serde(default)]
    stop_on_error: bool,
    /// Where the updater checks and downloads from (`"github"` or `"cnb"`).
    #[serde(default)]
    update_source: UpdateSource,
    /// The main window's last saved geometry, restored when `restore_session` is on; absent when
    /// never saved or startup restore is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    window_geometry: Option<WindowGeometry>,
    /// Version 11's 运行 keystroke. Read so an upgrade keeps it (folded into `shortcuts`), never
    /// written.
    #[serde(default, skip_serializing)]
    run_shortcut: Option<String>,
    /// Version 11's 运行已选 keystroke; see `run_shortcut`.
    #[serde(default, skip_serializing)]
    run_selected_shortcut: Option<String>,
}

/// The default SQL editor font size, in px (VS Code's default `editor.fontSize`).
pub const DEFAULT_EDITOR_FONT_SIZE: u32 = 14;

/// The default font size of the navigation and main panels, in px (the app's own UI text size).
pub const DEFAULT_NAV_FONT_SIZE: f32 = 12.5;

/// The default font size of the table grid, in px.
pub const DEFAULT_GRID_FONT_SIZE: f32 = 12.5;

fn default_nav_font_size() -> f32 {
    DEFAULT_NAV_FONT_SIZE
}

fn default_grid_font_size() -> f32 {
    DEFAULT_GRID_FONT_SIZE
}

/// The keymap command ids the version-11 `run_shortcut` / `run_selected_shortcut` settings map
/// onto, and their built-in keystrokes then (Navicat's Ctrl+R / Ctrl+Shift+R).
const LEGACY_RUN_COMMAND: &str = "query.run";
const LEGACY_RUN_DEFAULT: &str = "secondary-r";
const LEGACY_RUN_SELECTED_COMMAND: &str = "query.run_selected";
const LEGACY_RUN_SELECTED_DEFAULT: &str = "secondary-shift-r";
/// Version 11 also bound Ctrl/⌘+Enter to 运行已选, unconditionally. It is now one of that
/// command's keystrokes, so a migrated custom keystroke keeps it alongside.
const LEGACY_RUN_SELECTED_ENTER: &str = "secondary-enter";

fn default_editor_font_size() -> u32 {
    DEFAULT_EDITOR_FONT_SIZE
}

fn default_true() -> bool {
    true
}

/// Fold version 11's two run keystrokes into the keymap overrides. A keystroke still at its old
/// default is not an override, and an existing override for the command wins.
fn fold_legacy_shortcuts(
    mut shortcuts: BTreeMap<String, Vec<String>>,
    run: Option<String>,
    run_selected: Option<String>,
) -> BTreeMap<String, Vec<String>> {
    for (command, value, default, also) in [
        (LEGACY_RUN_COMMAND, run, LEGACY_RUN_DEFAULT, None),
        (
            LEGACY_RUN_SELECTED_COMMAND,
            run_selected,
            LEGACY_RUN_SELECTED_DEFAULT,
            Some(LEGACY_RUN_SELECTED_ENTER),
        ),
    ] {
        if let Some(value) = value.filter(|value| value != default) {
            shortcuts.entry(command.to_string()).or_insert_with(|| {
                let also = also.filter(|also| *also != value).map(str::to_string);
                let mut keys = vec![value];
                keys.extend(also);
                keys
            });
        }
    }
    shortcuts
}

/// The default cap on statements per query run: a whole dump pasted into the editor by mistake
/// stops before it runs (Navicat caps it too). Options → General changes it; 0 removes it.
pub const DEFAULT_MAX_STATEMENTS: u32 = 20;

fn default_max_statements() -> u32 {
    DEFAULT_MAX_STATEMENTS
}

#[derive(Debug, Clone)]
pub struct AppSettings {
    pub theme: ThemeSetting,
    pub language: LanguageSetting,
    pub show_info_pane: bool,
    pub view_modes: BTreeMap<String, String>,
    /// Optional location for saved SQL documents. None uses `<data directory>/queries`.
    pub queries_dir: Option<PathBuf>,
    /// The SQL editor font family; empty means the built-in default.
    pub editor_font_family: String,
    /// The SQL editor font size in px.
    pub editor_font_size: u32,
    /// The navigation panel's font family; empty means the system default.
    pub nav_font_family: String,
    /// The navigation panel's font size in px.
    pub nav_font_size: f32,
    /// The main panel's font family; empty means the system default.
    pub main_font_family: String,
    /// The main panel's font size in px.
    pub main_font_size: f32,
    /// The table grid's font family; empty means the system default.
    pub grid_font_family: String,
    /// The table grid's font size in px.
    pub grid_font_size: f32,
    /// Ctrl/⌘ + mouse wheel over a panel resizes its font.
    pub ui_ctrl_wheel_zoom: bool,
    pub editor_line_numbers: bool,
    pub editor_word_wrap: bool,
    /// Whether Ctrl + mouse wheel resizes the SQL editor's font in place.
    pub editor_ctrl_wheel_zoom: bool,
    /// Connection-profile ids whose tree node is expanded.
    pub expanded_connections: Vec<String>,
    /// Expanded database names per connection-profile id.
    pub expanded_databases: BTreeMap<String, Vec<String>>,
    /// The connection tree's layout (nested groups and their connections).
    pub groups: Vec<GroupEntry>,
    /// The per-connection environment colour, keyed by connection-profile id. The value is a
    /// colour id (`"red"`, `"green"` or `"blue"`); a missing entry means no colour.
    pub connection_colors: BTreeMap<String, String>,
    /// Per-database user remarks shown beside the database name in the connection tree, keyed by
    /// connection-profile id -> (database name -> remark).
    pub database_remarks: BTreeMap<String, BTreeMap<String, String>>,
    /// The remembered field layout (字段筛选) per table grid, keyed by connection/database/table.
    pub grid_field_layouts: BTreeMap<String, FieldLayout>,
    /// The remembered display-column layout per object detail list, keyed by page id.
    pub object_list_layouts: BTreeMap<String, FieldLayout>,
    /// The remembered default sort per object detail list, keyed by page id.
    pub object_list_sorts: BTreeMap<String, ListSortSetting>,
    /// Whether the grid header shows each column's comment under its name.
    pub grid_show_comments: bool,
    /// Whether the grid header shows each column's data type between its name and comment.
    pub grid_show_types: bool,
    /// Whether the table designer's field list shows each column's default value.
    pub designer_show_defaults: bool,
    /// Whether the connection tree shows a schema level above each schema's objects (on), or lists
    /// every schema's objects together under qualified names (off).
    pub tree_group_schemas: bool,
    /// Whether a single changed cell is saved as soon as the edit is left (arrow keys, Enter,
    /// Tab, a click elsewhere). Off: every change waits for Save, like a multi-cell edit.
    pub grid_auto_save: bool,
    /// Hide the transfer table rows whose comparison found no difference.
    pub sync_hide_same: bool,
    /// The keymap overrides edited on the Options window's 快捷键 page: command id -> gpui
    /// keystroke strings (`"secondary-r"`). Commands not listed keep their built-in keystrokes;
    /// an empty list unbinds the command.
    pub shortcuts: BTreeMap<String, Vec<String>>,
    /// Keep each list's own search text (表 / 视图 / 函数 / 查询) when switching tabs or databases
    /// (off: switching clears them, so coming back shows every object).
    pub preserve_object_search: bool,
    /// Restore the previous session (open connections, query tabs, open databases and table tabs)
    /// on the next start.
    pub restore_session: bool,
    /// Open connections, databases, tables and the other tree/list objects with a single click
    /// (off: double-click, the default).
    pub single_click_open: bool,
    /// The most statements one query run may execute, against accidents (0: no limit).
    pub max_statements_per_run: u32,
    /// Stop a script at its first failing statement (off: run the rest and report each).
    pub stop_on_error: bool,
    /// Where the updater checks for and downloads a new release: GitHub (canonical) or CNB (the
    /// mirror for networks that cannot reach GitHub reliably).
    pub update_source: UpdateSource,
    /// The main window's last saved geometry, restored as part of 启动时恢复 (`restore_session`);
    /// `None` when never saved or startup restore is off.
    pub window_geometry: Option<WindowGeometry>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemeSetting::default(),
            language: LanguageSetting::default(),
            show_info_pane: false,
            view_modes: BTreeMap::new(),
            queries_dir: None,
            editor_font_family: String::new(),
            editor_font_size: DEFAULT_EDITOR_FONT_SIZE,
            nav_font_family: String::new(),
            nav_font_size: DEFAULT_NAV_FONT_SIZE,
            main_font_family: String::new(),
            main_font_size: DEFAULT_NAV_FONT_SIZE,
            grid_font_family: String::new(),
            grid_font_size: DEFAULT_GRID_FONT_SIZE,
            ui_ctrl_wheel_zoom: true,
            editor_line_numbers: true,
            editor_word_wrap: true,
            editor_ctrl_wheel_zoom: true,
            expanded_connections: Vec::new(),
            expanded_databases: BTreeMap::new(),
            groups: Vec::new(),
            connection_colors: BTreeMap::new(),
            database_remarks: BTreeMap::new(),
            grid_field_layouts: BTreeMap::new(),
            object_list_layouts: BTreeMap::new(),
            object_list_sorts: BTreeMap::new(),
            grid_show_comments: true,
            grid_show_types: true,
            designer_show_defaults: true,
            tree_group_schemas: true,
            grid_auto_save: true,
            sync_hide_same: true,
            shortcuts: BTreeMap::new(),
            preserve_object_search: true,
            restore_session: true,
            single_click_open: false,
            max_statements_per_run: DEFAULT_MAX_STATEMENTS,
            stop_on_error: false,
            update_source: UpdateSource::default(),
            window_geometry: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct QueriesFile {
    version: u32,
    #[serde(default)]
    queries: Vec<SavedQuery>,
}

impl Default for QueriesFile {
    fn default() -> Self {
        Self {
            version: QUERIES_VERSION,
            queries: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupsFile {
    version: u32,
    #[serde(default)]
    backups: Vec<SavedBackup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TransfersFile {
    version: u32,
    #[serde(default)]
    transfers: Vec<SavedTransfer>,
}

/// The last database list seen for each connection (keyed by `ConnectionProfile::id`), so the save
/// dialog can offer databases without opening the connection.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct DatabasesFile {
    version: u32,
    #[serde(default)]
    databases: BTreeMap<String, Vec<String>>,
}

/// The pointer kept in the home directory when the data lives elsewhere.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct DataDirFile {
    version: u32,
    path: PathBuf,
}

impl Default for BackupsFile {
    fn default() -> Self {
        Self {
            version: BACKUPS_VERSION,
            backups: Vec::new(),
        }
    }
}

/// A data-directory move whose entries have been copied but whose pointer has not been written
/// yet. The caller can copy on a blocking pool and then [`PendingDataDir::finish`] on the UI
/// thread, where the final reconcile sees a stable file set.
#[derive(Debug)]
pub struct PendingDataDir {
    home: PathBuf,
    source: PathBuf,
    target: PathBuf,
    source_canonical: PathBuf,
    home_canonical: PathBuf,
    /// The source and target resolve to the same directory; only the pointer needs recording.
    same: bool,
    entries: Vec<std::ffi::OsString>,
    /// Each copied file's size and modification time at manifest time. Files whose source stamp
    /// did not change since then are already up to date in the target.
    manifest: BTreeMap<PathBuf, (u64, Option<std::time::SystemTime>)>,
}

impl ConfigStore {
    /// The normal per-user configuration directory.
    ///
    /// `RUSTGRID_CONFIG_DIR` overrides it. The app itself does not need the override; it exists so
    /// tests (and a portable install) can point the whole store — connections, secrets and
    /// session — at a temporary directory instead of the user's real one.
    pub fn new() -> ConfigResult<Self> {
        let home = match std::env::var_os("RUSTGRID_CONFIG_DIR") {
            Some(root) if !root.is_empty() => PathBuf::from(root),
            _ => {
                let dirs = ProjectDirs::from("", "", "rustgrid").ok_or(ConfigError::NoConfigDir)?;
                dirs.config_dir().to_path_buf()
            }
        };
        let root = load_data_dir(&home).unwrap_or_else(|| home.clone());
        Ok(Self::at(home, root))
    }

    /// A store rooted at `root`, for tests and tools that already know the directory.
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self::at(root.clone(), root)
    }

    fn at(home: PathBuf, root: PathBuf) -> Self {
        Self {
            home,
            root,
            queries_dir: Arc::default(),
        }
    }

    fn remember_queries_dir(&self, path: Option<PathBuf>) {
        if let Ok(mut cached) = self.queries_dir.write() {
            *cached = Some(path);
        }
    }

    /// The OS configuration directory: where the `data-dir.json` pointer is kept. It stays put
    /// when the data directory moves.
    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The pointer file recording a custom data directory, if one was chosen.
    pub fn data_dir_pointer_path(&self) -> PathBuf {
        self.home.join(DATA_DIR_FILE)
    }

    /// Copy every user-data entry to `root` and return a move that can be finished later.
    ///
    /// The data directory is not switched yet: the pointer is written by
    /// [`PendingDataDir::finish`], after the app has reconciled any edits made while the copy ran.
    /// A failed copy removes its own partial target entries and leaves the source untouched.
    pub fn copy_data_dir(&self, root: impl Into<PathBuf>) -> ConfigResult<PendingDataDir> {
        let target = root.into();
        let target = if target.is_absolute() {
            target
        } else {
            std::path::absolute(&target)?
        };
        fs::create_dir_all(&target)?;
        let target_canonical = fs::canonicalize(&target)?;
        let source = fs::canonicalize(&self.root).unwrap_or_else(|_| self.root.clone());
        let home = fs::canonicalize(&self.home).unwrap_or_else(|_| self.home.clone());

        if source == target_canonical {
            return Ok(PendingDataDir {
                home: self.home.clone(),
                source: self.root.clone(),
                target,
                source_canonical: source,
                home_canonical: home,
                same: true,
                entries: Vec::new(),
                manifest: BTreeMap::new(),
            });
        }
        if target_canonical.starts_with(&source) || source.starts_with(&target_canonical) {
            return Err(ConfigError::DataDirNested);
        }
        // Keep the data directory and the pointer directory separate: a data directory that
        // contains (or sits inside) the pointer directory would drag the pointer into a later
        // move. Selecting the pointer directory itself is how 恢复默认 works.
        if target_canonical != home
            && (target_canonical.starts_with(&home) || home.starts_with(&target_canonical))
        {
            return Err(ConfigError::DataDirOutsideHome);
        }

        // Preflight every entry so a name collision fails before anything is copied.
        let mut entries: Vec<std::ffi::OsString> = Vec::new();
        if self.root.exists() {
            for entry in fs::read_dir(&self.root)? {
                let entry = entry?;
                let name = entry.file_name();
                let name_text = name.to_string_lossy();
                if name_text == DATA_DIR_FILE || name_text == format!("{DATA_DIR_FILE}.tmp") {
                    continue;
                }
                if target.join(&name).exists() {
                    return Err(ConfigError::DataDirConflict(
                        target.join(&name).display().to_string(),
                    ));
                }
                entries.push(name);
            }
        }

        // Record the source stamps before copying: a file edited while the copy runs then looks
        // changed to `finish` and is copied again.
        let mut manifest = BTreeMap::new();
        for name in &entries {
            collect_manifest(&self.root, Path::new(name), &mut manifest)?;
        }

        // Copy first. A failure removes whatever this call copied and leaves the original intact.
        for name in &entries {
            let source_entry = self.root.join(name);
            let destination = target.join(name);
            if let Err(error) = copy_entry(&source_entry, &destination) {
                for name in &entries {
                    let _ = remove_entry(&target.join(name));
                }
                return Err(ConfigError::Io(error));
            }
        }

        Ok(PendingDataDir {
            home: self.home.clone(),
            source: self.root.clone(),
            target,
            source_canonical: source,
            home_canonical: home,
            same: false,
            entries,
            manifest,
        })
    }

    /// Move every user-data entry synchronously to `root` and return a store rooted there.
    pub fn relocate_to(&self, root: impl Into<PathBuf>) -> ConfigResult<Self> {
        self.copy_data_dir(root)?.finish()
    }

    /// Write (or clear) the custom data-directory pointer in the home directory.
    fn record_data_dir(&self, root: &Path) -> ConfigResult<()> {
        fs::create_dir_all(&self.home)?;
        let pointer = self.data_dir_pointer_path();
        let home = fs::canonicalize(&self.home).unwrap_or_else(|_| self.home.clone());
        let root_canonical = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        if root_canonical == home {
            if pointer.exists() {
                fs::remove_file(pointer)?;
            }
            return Ok(());
        }
        let file = DataDirFile {
            version: DATA_DIR_VERSION,
            path: root.to_path_buf(),
        };
        let contents = serde_json::to_string_pretty(&file)?;
        let temporary = self.home.join(format!("{DATA_DIR_FILE}.tmp"));
        fs::write(&temporary, contents)?;
        fs::rename(temporary, pointer)?;
        Ok(())
    }

    pub fn profiles_path(&self) -> PathBuf {
        self.root.join(PROFILES_FILE)
    }

    pub fn settings_path(&self) -> PathBuf {
        self.root.join(SETTINGS_FILE)
    }

    pub fn session_path(&self) -> PathBuf {
        self.root.join(SESSION_FILE)
    }

    pub fn workspaces_path(&self) -> PathBuf {
        self.root.join(WORKSPACES_FILE)
    }

    /// Load workspace definitions. Parse errors are returned to the caller so damaged data is
    /// visible and cannot be mistaken for an empty configuration.
    pub fn load_workspaces(&self) -> ConfigResult<WorkspacesFile> {
        let path = self.workspaces_path();
        if !path.exists() {
            return Ok(WorkspacesFile::default());
        }
        let contents = fs::read_to_string(path)?;
        let file: WorkspacesFile = serde_json::from_str(&contents)?;
        if file.version > WORKSPACES_VERSION {
            return Err(ConfigError::UnsupportedWorkspacesVersion {
                found: file.version,
                supported: WORKSPACES_VERSION,
            });
        }
        Ok(file)
    }

    /// Save workspace definitions atomically. Refuse to replace an existing corrupt file so a
    /// caller cannot silently erase workspaces after treating a failed load as empty.
    pub fn save_workspaces(&self, file: &WorkspacesFile) -> ConfigResult<()> {
        let path = self.workspaces_path();
        if path.exists() {
            let contents = fs::read_to_string(&path)?;
            let existing: WorkspacesFile = serde_json::from_str(&contents)?;
            if existing.version > WORKSPACES_VERSION {
                return Err(ConfigError::UnsupportedWorkspacesVersion {
                    found: existing.version,
                    supported: WORKSPACES_VERSION,
                });
            }
        }
        fs::create_dir_all(&self.root)?;
        let mut file = file.clone();
        file.version = WORKSPACES_VERSION;
        let contents = serde_json::to_string_pretty(&file)?;
        let temporary = self.root.join(format!("{WORKSPACES_FILE}.tmp"));
        fs::write(&temporary, contents)?;
        fs::rename(temporary, path)?;
        Ok(())
    }

    /// Remove a deleted connection from every workspace and persist the result.
    pub fn remove_connection_from_workspaces(&self, connection_id: &str) -> ConfigResult<()> {
        let mut file = self.load_workspaces()?;
        let mut changed = false;
        for workspace in &mut file.workspaces {
            let before = workspace.connection_ids.len();
            workspace.connection_ids.retain(|id| id != connection_id);
            changed |= before != workspace.connection_ids.len();
        }
        if changed {
            self.save_workspaces(&file)?;
        }
        Ok(())
    }

    pub fn set_workspace_script(
        &self,
        workspace_id: &str,
        script: WorkspaceScript,
    ) -> ConfigResult<()> {
        let mut file = self.load_workspaces()?;
        let Some(workspace) = file
            .workspaces
            .iter_mut()
            .find(|item| item.id == workspace_id)
        else {
            return Ok(());
        };
        if let Some(existing) = workspace
            .scripts
            .iter_mut()
            .find(|item| item.name == script.name)
        {
            *existing = script;
        } else {
            workspace.scripts.push(script);
        }
        self.save_workspaces(&file)
    }

    pub fn rename_workspace_script(
        &self,
        workspace_id: &str,
        old_name: &str,
        new_name: &str,
    ) -> ConfigResult<()> {
        let mut file = self.load_workspaces()?;
        let Some(workspace) = file
            .workspaces
            .iter_mut()
            .find(|item| item.id == workspace_id)
        else {
            return Ok(());
        };
        if let Some(script) = workspace
            .scripts
            .iter_mut()
            .find(|item| item.name == old_name)
        {
            script.name = new_name.to_string();
            self.save_workspaces(&file)?;
        }
        Ok(())
    }

    pub fn remove_workspace_script(&self, workspace_id: &str, name: &str) -> ConfigResult<()> {
        let mut file = self.load_workspaces()?;
        let Some(workspace) = file
            .workspaces
            .iter_mut()
            .find(|item| item.id == workspace_id)
        else {
            return Ok(());
        };
        let before = workspace.scripts.len();
        workspace.scripts.retain(|item| item.name != name);
        if before != workspace.scripts.len() {
            self.save_workspaces(&file)?;
        }
        Ok(())
    }

    pub fn remove_workspace(&self, workspace_id: &str) -> ConfigResult<()> {
        let mut file = self.load_workspaces()?;
        let before = file.workspaces.len();
        file.workspaces.retain(|item| item.id != workspace_id);
        if file.active_workspace_id.as_deref() == Some(workspace_id) {
            file.active_workspace_id = None;
        }
        if before != file.workspaces.len() {
            self.save_workspaces(&file)?;
        }
        Ok(())
    }

    /// The last saved workspace session; empty when there is none or it cannot be read (a damaged
    /// session must never stop the app from starting).
    pub fn load_session(&self) -> WorkspaceSession {
        fs::read_to_string(self.session_path())
            .ok()
            .and_then(|contents| serde_json::from_str::<SessionFile>(&contents).ok())
            .map(|file| file.session)
            .unwrap_or_default()
    }

    /// Save the workspace session atomically (write a temporary file, then rename it over the old
    /// one), so a crash mid-write never leaves a half-written session.
    pub fn save_session(&self, session: &WorkspaceSession) -> ConfigResult<()> {
        fs::create_dir_all(&self.root)?;
        let file = SessionFile {
            version: SESSION_VERSION,
            session: session.clone(),
        };
        let contents = serde_json::to_string_pretty(&file)?;
        let temporary = self.root.join(format!("{SESSION_FILE}.tmp"));
        fs::write(&temporary, contents)?;
        fs::rename(&temporary, self.session_path())?;
        Ok(())
    }

    pub fn queries_path(&self) -> PathBuf {
        self.root.join(QUERIES_FILE)
    }

    /// The root directory of saved queries. Each query is a `.sql` file under
    /// `<root>/queries/<connection_id>/<database>/<name>.sql`, or under an extra
    /// `<schema>/` segment when the query was saved while a schema was selected. A group query is
    /// filed under `<root>/queries/_groups/<group_id>/<name>.sql`.
    pub fn queries_dir(&self) -> PathBuf {
        let cached = self.queries_dir.read().ok().and_then(|dir| dir.clone());
        let configured = cached.unwrap_or_else(|| {
            let configured = self
                .load_settings()
                .ok()
                .and_then(|settings| settings.queries_dir);
            self.remember_queries_dir(configured.clone());
            configured
        });
        configured.unwrap_or_else(|| self.root.join(QUERIES_DIR))
    }

    /// Copy the saved-query tree to another folder without replacing any existing file. Returns
    /// `(copied, skipped)`; an error aborts the operation and leaves the configured location alone.
    pub fn copy_queries_to(&self, destination: &Path) -> ConfigResult<(usize, usize)> {
        fn copy_tree(
            source: &Path,
            destination: &Path,
            copied: &mut usize,
            skipped: &mut usize,
        ) -> std::io::Result<()> {
            for entry in fs::read_dir(source)? {
                let entry = entry?;
                let target = destination.join(entry.file_name());
                if entry.file_type()?.is_dir() {
                    fs::create_dir_all(&target)?;
                    copy_tree(&entry.path(), &target, copied, skipped)?;
                } else if entry.file_type()?.is_file()
                    && entry
                        .path()
                        .extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("sql"))
                {
                    if target.exists() {
                        *skipped += 1;
                    } else {
                        fs::copy(entry.path(), target)?;
                        *copied += 1;
                    }
                }
            }
            Ok(())
        }
        let source = self.queries_dir();
        if !source.exists() {
            return Ok((0, 0));
        }
        if destination == source {
            return Ok((0, 0));
        }
        if destination.starts_with(&source) {
            return Err(ConfigError::QueryDirNested);
        }
        fs::create_dir_all(destination)?;
        let (mut copied, mut skipped) = (0, 0);
        copy_tree(&source, destination, &mut copied, &mut skipped)?;
        Ok((copied, skipped))
    }

    /// The file a saved query is written to. A `schema` files the query one level deeper. A group
    /// query lives under `_groups/<group_id>/` instead of a connection/database folder.
    pub fn query_file_path(
        &self,
        connection_id: &str,
        database: &str,
        schema: Option<&str>,
        name: &str,
    ) -> PathBuf {
        let mut path = self
            .queries_dir()
            .join(sanitize_component(connection_id))
            .join(sanitize_component(database));
        if let Some(schema) = schema.filter(|schema| !schema.is_empty()) {
            path = path.join(sanitize_component(schema));
        }
        path.join(format!("{}.sql", sanitize_component(name)))
    }

    /// The folder holding group queries, one subfolder per connection-tree group.
    pub fn group_queries_dir(&self) -> PathBuf {
        self.queries_dir().join("_groups")
    }

    /// The file a saved group query is written to: `queries/_groups/<group_id>/<name>.sql`.
    pub fn group_query_file_path(&self, group_id: u64, name: &str) -> PathBuf {
        self.group_queries_dir()
            .join(group_id.to_string())
            .join(format!("{}.sql", sanitize_component(name)))
    }

    pub fn workspace_queries_dir(&self, workspace_id: &str) -> PathBuf {
        self.queries_dir()
            .join("_workspaces")
            .join(sanitize_component(workspace_id))
    }

    pub fn workspace_query_file_path(&self, workspace_id: &str, name: &str) -> PathBuf {
        self.workspace_queries_dir(workspace_id)
            .join(format!("{}.sql", sanitize_component(name)))
    }

    /// Write (or overwrite) one saved query's `.sql` file.
    pub fn save_query_file(&self, query: &SavedQuery) -> ConfigResult<PathBuf> {
        let path = if let Some(workspace_id) = query.workspace_id.as_deref() {
            self.workspace_query_file_path(workspace_id, &query.name)
        } else {
            match query.group_id {
                Some(group_id) => self.group_query_file_path(group_id, &query.name),
                None => self.query_file_path(
                    &query.connection_id,
                    &query.database,
                    query.schema.as_deref(),
                    &query.name,
                ),
            }
        };
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&path, &query.sql)?;
        if let Some(workspace_id) = query.workspace_id.as_deref() {
            let file_name = path
                .file_stem()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| query.name.clone());
            self.set_workspace_script(
                workspace_id,
                WorkspaceScript {
                    name: file_name,
                    connection_id: (!query.connection_id.is_empty())
                        .then(|| query.connection_id.clone()),
                    database: (!query.database.is_empty()).then(|| query.database.clone()),
                    schema: query.schema.clone(),
                },
            )?;
        }
        Ok(path)
    }

    /// Remove one saved query's `.sql` file.
    pub fn delete_query_file(&self, query: &SavedQuery) -> ConfigResult<()> {
        let path = if let Some(workspace_id) = query.workspace_id.as_deref() {
            self.workspace_query_file_path(workspace_id, &query.name)
        } else {
            match query.group_id {
                Some(group_id) => self.group_query_file_path(group_id, &query.name),
                None => self.query_file_path(
                    &query.connection_id,
                    &query.database,
                    query.schema.as_deref(),
                    &query.name,
                ),
            }
        };
        if path.exists() {
            fs::remove_file(path)?;
        }
        if let Some(workspace_id) = query.workspace_id.as_deref() {
            self.remove_workspace_script(workspace_id, &query.name)?;
        }
        Ok(())
    }

    /// Move a set of legacy `queries.json` entries into the per-file tree (once). The old file is
    /// renamed to `queries.json.bak` so the migration does not run again.
    pub fn migrate_legacy_queries(&self) -> ConfigResult<()> {
        let path = self.queries_path();
        if !path.exists() {
            return Ok(());
        }
        if let Ok(contents) = fs::read_to_string(&path)
            && let Ok(file) = serde_json::from_str::<QueriesFile>(&contents)
        {
            for query in &file.queries {
                let _ = self.save_query_file(query);
            }
        }
        let _ = fs::rename(&path, self.root.join(format!("{QUERIES_FILE}.bak")));
        Ok(())
    }

    /// The root directory of this app's NB3 backups. Files live under
    /// `<root>/backups/<connection_id>/<database>/<name>.nb3`.
    pub fn backups_dir(&self) -> PathBuf {
        self.root.join(BACKUPS_DIR)
    }

    pub fn load_profiles(&self) -> ConfigResult<Vec<ConnectionProfile>> {
        let path = self.profiles_path();
        if !path.exists() {
            return Ok(Vec::new());
        }
        let contents = fs::read_to_string(path)?;
        let file: ProfilesFile = serde_json::from_str(&contents)?;
        Ok(migrate(file).profiles)
    }

    pub fn save_profiles(&self, profiles: &[ConnectionProfile]) -> ConfigResult<()> {
        fs::create_dir_all(&self.root)?;
        let file = ProfilesFile {
            version: CURRENT_VERSION,
            profiles: profiles.to_vec(),
        };
        let contents = serde_json::to_string_pretty(&file)?;
        fs::write(self.profiles_path(), contents)?;
        Ok(())
    }

    pub fn load_secrets(&self) -> ConfigResult<BTreeMap<String, String>> {
        secrets::load(&self.root)
    }

    pub fn save_secrets(&self, secrets: &BTreeMap<String, String>) -> ConfigResult<()> {
        secrets::save(&self.root, secrets)
    }

    pub fn load_settings(&self) -> ConfigResult<AppSettings> {
        let path = self.settings_path();
        if !path.exists() {
            return Ok(AppSettings::default());
        }
        let contents = fs::read_to_string(path)?;
        let file: SettingsFile = serde_json::from_str(&contents)?;
        Ok(AppSettings {
            theme: file.theme,
            language: file.language,
            show_info_pane: file.show_info_pane,
            view_modes: file.view_modes,
            queries_dir: file.queries_dir,
            editor_font_family: file.editor_font_family,
            editor_font_size: file.editor_font_size,
            nav_font_family: file.nav_font_family,
            nav_font_size: file.nav_font_size,
            main_font_family: file.main_font_family,
            main_font_size: file.main_font_size,
            grid_font_family: file.grid_font_family,
            grid_font_size: file.grid_font_size,
            ui_ctrl_wheel_zoom: file.ui_ctrl_wheel_zoom,
            editor_line_numbers: file.editor_line_numbers,
            editor_word_wrap: file.editor_word_wrap,
            editor_ctrl_wheel_zoom: file.editor_ctrl_wheel_zoom,
            expanded_connections: file.expanded_connections,
            expanded_databases: file.expanded_databases,
            groups: file.groups,
            connection_colors: file.connection_colors,
            database_remarks: file.database_remarks,
            grid_field_layouts: file.grid_field_layouts,
            object_list_layouts: file.object_list_layouts,
            object_list_sorts: file.object_list_sorts,
            grid_show_comments: file.grid_show_comments,
            grid_show_types: file.grid_show_types,
            designer_show_defaults: file.designer_show_defaults,
            tree_group_schemas: file.tree_group_schemas,
            grid_auto_save: file.grid_auto_save,
            sync_hide_same: file.sync_hide_same,
            shortcuts: fold_legacy_shortcuts(
                file.shortcuts,
                file.run_shortcut,
                file.run_selected_shortcut,
            ),
            preserve_object_search: file.preserve_object_search
                || file.version < PRESERVE_OBJECT_SEARCH_SINCE,
            restore_session: file.restore_session,
            single_click_open: file.single_click_open,
            max_statements_per_run: file.max_statements_per_run,
            stop_on_error: file.stop_on_error,
            update_source: file.update_source,
            window_geometry: file.window_geometry,
        })
    }

    pub fn save_settings(&self, settings: &AppSettings) -> ConfigResult<()> {
        fs::create_dir_all(&self.root)?;
        let file = SettingsFile {
            version: SETTINGS_VERSION,
            theme: settings.theme,
            language: settings.language,
            show_info_pane: settings.show_info_pane,
            view_modes: settings.view_modes.clone(),
            queries_dir: settings.queries_dir.clone(),
            editor_font_family: settings.editor_font_family.clone(),
            editor_font_size: settings.editor_font_size,
            nav_font_family: settings.nav_font_family.clone(),
            nav_font_size: settings.nav_font_size,
            main_font_family: settings.main_font_family.clone(),
            main_font_size: settings.main_font_size,
            grid_font_family: settings.grid_font_family.clone(),
            grid_font_size: settings.grid_font_size,
            ui_ctrl_wheel_zoom: settings.ui_ctrl_wheel_zoom,
            editor_line_numbers: settings.editor_line_numbers,
            editor_word_wrap: settings.editor_word_wrap,
            editor_ctrl_wheel_zoom: settings.editor_ctrl_wheel_zoom,
            expanded_connections: settings.expanded_connections.clone(),
            expanded_databases: settings.expanded_databases.clone(),
            groups: settings.groups.clone(),
            connection_colors: settings.connection_colors.clone(),
            database_remarks: settings.database_remarks.clone(),
            grid_field_layouts: settings.grid_field_layouts.clone(),
            object_list_layouts: settings.object_list_layouts.clone(),
            object_list_sorts: settings.object_list_sorts.clone(),
            grid_show_comments: settings.grid_show_comments,
            grid_show_types: settings.grid_show_types,
            designer_show_defaults: settings.designer_show_defaults,
            tree_group_schemas: settings.tree_group_schemas,
            grid_auto_save: settings.grid_auto_save,
            sync_hide_same: settings.sync_hide_same,
            shortcuts: settings.shortcuts.clone(),
            preserve_object_search: settings.preserve_object_search,
            restore_session: settings.restore_session,
            single_click_open: settings.single_click_open,
            max_statements_per_run: settings.max_statements_per_run,
            stop_on_error: settings.stop_on_error,
            update_source: settings.update_source,
            window_geometry: settings.window_geometry,
            run_shortcut: None,
            run_selected_shortcut: None,
        };
        let contents = serde_json::to_string_pretty(&file)?;
        fs::write(self.settings_path(), contents)?;
        self.remember_queries_dir(settings.queries_dir.clone());
        Ok(())
    }

    pub fn load_queries(&self) -> ConfigResult<Vec<SavedQuery>> {
        let path = self.queries_path();
        if !path.exists() {
            return Ok(Vec::new());
        }
        let contents = fs::read_to_string(path)?;
        let file: QueriesFile = serde_json::from_str(&contents)?;
        Ok(file.queries)
    }

    pub fn save_queries(&self, queries: &[SavedQuery]) -> ConfigResult<()> {
        fs::create_dir_all(&self.root)?;
        let file = QueriesFile {
            version: QUERIES_VERSION,
            queries: queries.to_vec(),
        };
        let contents = serde_json::to_string_pretty(&file)?;
        fs::write(self.queries_path(), contents)?;
        Ok(())
    }

    pub fn load_backups(&self) -> ConfigResult<Vec<SavedBackup>> {
        let path = self.root.join(BACKUPS_FILE);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let contents = fs::read_to_string(path)?;
        let file: BackupsFile = serde_json::from_str(&contents)?;
        Ok(file.backups)
    }

    pub fn save_backups(&self, backups: &[SavedBackup]) -> ConfigResult<()> {
        fs::create_dir_all(&self.root)?;
        let file = BackupsFile {
            version: BACKUPS_VERSION,
            backups: backups.to_vec(),
        };
        let contents = serde_json::to_string_pretty(&file)?;
        fs::write(self.root.join(BACKUPS_FILE), contents)?;
        Ok(())
    }

    /// The saved 传输 configurations (`transfers.json`), independent of any open connection.
    pub fn load_transfers(&self) -> ConfigResult<Vec<SavedTransfer>> {
        let path = self.root.join(TRANSFERS_FILE);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let contents = fs::read_to_string(path)?;
        let file: TransfersFile = serde_json::from_str(&contents)?;
        Ok(file.transfers)
    }

    pub fn save_transfers(&self, transfers: &[SavedTransfer]) -> ConfigResult<()> {
        fs::create_dir_all(&self.root)?;
        let file = TransfersFile {
            version: TRANSFERS_VERSION,
            transfers: transfers.to_vec(),
        };
        let contents = serde_json::to_string_pretty(&file)?;
        fs::write(self.root.join(TRANSFERS_FILE), contents)?;
        Ok(())
    }

    /// The remembered database names per connection profile id.
    pub fn load_database_cache(&self) -> ConfigResult<BTreeMap<String, Vec<String>>> {
        let path = self.root.join(DATABASES_FILE);
        if !path.exists() {
            return Ok(BTreeMap::new());
        }
        let contents = fs::read_to_string(path)?;
        let file: DatabasesFile = serde_json::from_str(&contents)?;
        Ok(file.databases)
    }

    pub fn save_database_cache(
        &self,
        databases: &BTreeMap<String, Vec<String>>,
    ) -> ConfigResult<()> {
        fs::create_dir_all(&self.root)?;
        let file = DatabasesFile {
            version: DATABASES_VERSION,
            databases: databases.clone(),
        };
        let contents = serde_json::to_string_pretty(&file)?;
        fs::write(self.root.join(DATABASES_FILE), contents)?;
        Ok(())
    }
}

/// The custom data directory recorded in `home`, when its directory is reachable. A pointer whose
/// directory is missing (an unplugged drive, for instance) falls back to the default location so
/// the app can still start; the pointer itself is left in place for the next launch.
fn load_data_dir(home: &Path) -> Option<PathBuf> {
    let contents = fs::read_to_string(home.join(DATA_DIR_FILE)).ok()?;
    let file: DataDirFile = serde_json::from_str(&contents).ok()?;
    if file.path.is_dir() {
        return Some(file.path);
    }
    // A deleted data folder whose parent still exists is recreated instead of silently switching
    // back to the default location.
    if file.path.parent().is_some_and(Path::is_dir) {
        fs::create_dir_all(&file.path).ok()?;
        if file.path.is_dir() {
            return Some(file.path);
        }
    }
    None
}

/// Copy a file or directory tree, used when the data directory moves to another volume.
fn copy_entry(source: &Path, destination: &Path) -> std::io::Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    if metadata.is_dir() {
        fs::create_dir_all(destination)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_entry(&entry.path(), &destination.join(entry.file_name()))?;
        }
        Ok(())
    } else if metadata.is_file() {
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(source, destination)?;
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "unsupported file type in the data directory",
        ))
    }
}

/// Remove a copied file or directory tree again; only used to roll back a failed move.
fn remove_entry(path: &Path) -> std::io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

impl PendingDataDir {
    /// Reconcile edits made while the copy ran, write the pointer and drop the old entries.
    ///
    /// This runs on the caller's thread (the UI thread in the app), so no new edits can slip in
    /// between the reconcile and the pointer switch.
    pub fn finish(self) -> ConfigResult<ConfigStore> {
        let store = ConfigStore::at(self.home.clone(), self.target.clone());
        if self.same {
            store.record_data_dir(&self.target)?;
            return Ok(store);
        }
        // The app can create a whole new top-level entry (a first backup folder, a new session
        // file) while the copy runs; reconcile those too.
        let mut entries = self.entries.clone();
        if self.source.exists() {
            for entry in fs::read_dir(&self.source)? {
                let entry = entry?;
                let name = entry.file_name();
                let name_text = name.to_string_lossy();
                if name_text == DATA_DIR_FILE || name_text == format!("{DATA_DIR_FILE}.tmp") {
                    continue;
                }
                if !entries.contains(&name) {
                    if self.target.join(&name).exists() {
                        for name in &entries {
                            let _ = remove_entry(&self.target.join(name));
                        }
                        return Err(ConfigError::DataDirConflict(
                            self.target.join(&name).display().to_string(),
                        ));
                    }
                    entries.push(name);
                }
            }
        }
        // A file deleted (or replaced by a directory) while the copy ran must not survive in the
        // target. Only paths recorded in the manifest are touched, never user files.
        for relative in self.manifest.keys() {
            if !self.source.join(relative).is_file() {
                let target = self.target.join(relative);
                if target.exists() {
                    let _ = remove_entry(&target);
                }
            }
        }
        for name in &entries {
            if !self.source.join(name).exists() {
                let _ = remove_entry(&self.target.join(name));
                continue;
            }
            if let Err(error) =
                reconcile_entry(&self.source, &self.target, Path::new(name), &self.manifest)
            {
                for name in &entries {
                    let _ = remove_entry(&self.target.join(name));
                }
                return Err(ConfigError::Io(error));
            }
        }
        if let Err(error) = store.record_data_dir(&self.target) {
            for name in &entries {
                let _ = remove_entry(&self.target.join(name));
            }
            return Err(error);
        }
        // The target is complete and the pointer is in place; the old entries are now only extra
        // copies, so a failed removal can be ignored.
        for name in &entries {
            let _ = remove_entry(&self.source.join(name));
        }
        if self.source_canonical != self.home_canonical {
            let _ = fs::remove_dir(&self.source);
        }
        Ok(store)
    }
}

/// Record every file's size and modification time under `relative`, so a later
/// [`reconcile_entry`] can skip the files that did not change while the copy ran.
fn collect_manifest(
    root: &Path,
    relative: &Path,
    manifest: &mut BTreeMap<PathBuf, (u64, Option<std::time::SystemTime>)>,
) -> std::io::Result<()> {
    let path = root.join(relative);
    let metadata = fs::symlink_metadata(&path)?;
    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            collect_manifest(root, &relative.join(entry.file_name()), manifest)?;
        }
    } else if metadata.is_file() {
        manifest.insert(
            relative.to_path_buf(),
            (metadata.len(), metadata.modified().ok()),
        );
    }
    Ok(())
}

/// Bring one copied entry in line with the source, copying only files whose stamp changed since
/// the manifest was recorded and any file that appeared after it.
fn reconcile_entry(
    source_root: &Path,
    target_root: &Path,
    relative: &Path,
    manifest: &BTreeMap<PathBuf, (u64, Option<std::time::SystemTime>)>,
) -> std::io::Result<()> {
    let source = source_root.join(relative);
    let target = target_root.join(relative);
    let metadata = fs::symlink_metadata(&source)?;
    if metadata.is_dir() {
        fs::create_dir_all(&target)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            reconcile_entry(
                source_root,
                target_root,
                &relative.join(entry.file_name()),
                manifest,
            )?;
        }
        Ok(())
    } else if metadata.is_file() {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let stamp = (metadata.len(), metadata.modified().ok());
        let unchanged = manifest
            .get(relative)
            .is_some_and(|recorded| *recorded == stamp);
        if !(unchanged && target.is_file()) {
            fs::copy(source, target)?;
        }
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "unsupported file type in the data directory",
        ))
    }
}

/// Make a filesystem-safe path component from a connection id or database name.
fn sanitize_component(value: &str) -> String {
    let sanitized: String = value
        .chars()
        .map(|character| match character {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => character,
        })
        .collect();
    if sanitized.is_empty() || sanitized == "." || sanitized == ".." {
        "_".to_string()
    } else {
        sanitized
    }
}

fn migrate(mut file: ProfilesFile) -> ProfilesFile {
    if file.version < DROP_OLD_QUERY_TIMEOUT_BEFORE {
        for profile in &mut file.profiles {
            if profile.settings.query_timeout == Some(30) {
                profile.settings.query_timeout = None;
            }
        }
    }
    if file.version < CURRENT_VERSION {
        file.version = CURRENT_VERSION;
    }
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_folder_setting_round_trips_and_defaults_to_data_queries() {
        let root =
            std::env::temp_dir().join(format!("rustgrid-query-folder-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let store = ConfigStore::with_root(&root);
        assert_eq!(store.queries_dir(), root.join("queries"));
        let settings = AppSettings {
            queries_dir: Some(root.join("outside")),
            ..Default::default()
        };
        store.save_settings(&settings).expect("save settings");
        assert_eq!(
            store.load_settings().expect("load settings").queries_dir,
            settings.queries_dir
        );
        assert_eq!(store.queries_dir(), root.join("outside"));
        assert_eq!(
            ConfigStore::with_root(&root).queries_dir(),
            root.join("outside")
        );
        assert_eq!(
            store.query_file_path("c", "db", Some("schema"), "q"),
            root.join("outside/c/db/schema/q.sql")
        );
        assert_eq!(
            store.group_query_file_path(7, "q"),
            root.join("outside/_groups/7/q.sql")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn copying_query_tree_skips_existing_files_without_overwriting() {
        let root = std::env::temp_dir().join(format!("rustgrid-query-copy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let store = ConfigStore::with_root(&root);
        let source = store.queries_dir();
        fs::create_dir_all(source.join("c/db/schema")).expect("source dir");
        fs::write(source.join("c/db/schema/a.sql"), "SELECT 1").expect("source query");
        let destination = root.join("destination");
        fs::create_dir_all(destination.join("c/db/schema")).expect("destination dir");
        fs::write(destination.join("c/db/schema/a.sql"), "KEEP").expect("existing query");
        fs::write(source.join("c/db/b.sql"), "SELECT 2").expect("source query 2");
        assert_eq!(store.copy_queries_to(&destination).expect("copy"), (1, 1));
        assert_eq!(
            fs::read_to_string(destination.join("c/db/schema/a.sql")).unwrap(),
            "KEEP"
        );
        assert_eq!(
            fs::read_to_string(destination.join("c/db/b.sql")).unwrap(),
            "SELECT 2"
        );
        let _ = fs::remove_dir_all(root);
    }

    fn keys(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn loading_old_profiles_drops_the_old_default_query_timeout() {
        let json = r#"{
          "version": 2,
          "profiles": [
            {"id":"a","name":"a","driver":"mariadb","host":"h","port":3306,"username":"u","settings":{"query_timeout":30}},
            {"id":"b","name":"b","driver":"postgresql","host":"h","port":5432,"username":"u","settings":{"query_timeout":60}},
            {"id":"c","name":"c","driver":"mysql","host":"h","port":3306,"username":"u","settings":{}}
          ]
        }"#;
        let migrated = migrate(serde_json::from_str(json).expect("parse"));
        assert_eq!(migrated.version, CURRENT_VERSION);
        assert_eq!(migrated.profiles[0].settings.query_timeout, None);
        assert_eq!(migrated.profiles[1].settings.query_timeout, Some(60));
        assert_eq!(migrated.profiles[2].settings.query_timeout, None);

        // A file already saved by this version keeps even a 30-second choice.
        let newer = json.replace("\"version\": 2", "\"version\": 3");
        let kept = migrate(serde_json::from_str(&newer).expect("parse"));
        assert_eq!(kept.profiles[0].settings.query_timeout, Some(30));
    }

    #[test]
    fn a_workspace_session_round_trips_and_tolerates_missing_fields() {
        let session = WorkspaceSession {
            connections: vec!["conn-1".to_string()],
            queries: vec![SessionQuery {
                connection_id: Some("conn-1".to_string()),
                sql: Some("SELECT 1;".to_string()),
                caret: 9,
                ..Default::default()
            }],
            tables: vec![SessionTable {
                connection_id: "conn-1".to_string(),
                database: "shop".to_string(),
                table: "orders".to_string(),
                is_view: false,
                page_index: 2,
            }],
            active: Some(SessionActive::Table(0)),
            databases: vec![SessionDatabase {
                connection_id: "conn-1".to_string(),
                database: "shop".to_string(),
            }],
            current_database: Some(SessionDatabase {
                connection_id: "conn-1".to_string(),
                database: "shop".to_string(),
            }),
        };
        let json = serde_json::to_string(&SessionFile {
            version: SESSION_VERSION,
            session: session.clone(),
        })
        .expect("serialize");
        let back: SessionFile = serde_json::from_str(&json).expect("parse");
        assert_eq!(back.session, session);

        let minimal: SessionFile = serde_json::from_str(r#"{ "version": 1 }"#).expect("minimal");
        assert_eq!(minimal.session, WorkspaceSession::default());
    }

    #[test]
    fn legacy_run_shortcuts_at_their_defaults_add_no_override() {
        let folded = fold_legacy_shortcuts(
            BTreeMap::new(),
            Some(LEGACY_RUN_DEFAULT.to_string()),
            Some(LEGACY_RUN_SELECTED_DEFAULT.to_string()),
        );
        assert!(folded.is_empty());
    }

    #[test]
    fn changed_legacy_run_shortcuts_become_overrides() {
        let folded = fold_legacy_shortcuts(
            BTreeMap::new(),
            Some("f9".to_string()),
            Some("f8".to_string()),
        );
        assert_eq!(folded.get(LEGACY_RUN_COMMAND), Some(&keys(&["f9"])));
        // Version 11 always bound Ctrl/⌘+Enter to 运行已选 as well; the override keeps it.
        assert_eq!(
            folded.get(LEGACY_RUN_SELECTED_COMMAND),
            Some(&keys(&["f8", "secondary-enter"]))
        );
    }

    #[test]
    fn a_legacy_run_selected_of_ctrl_enter_is_not_listed_twice() {
        let folded =
            fold_legacy_shortcuts(BTreeMap::new(), None, Some("secondary-enter".to_string()));
        assert_eq!(
            folded.get(LEGACY_RUN_SELECTED_COMMAND),
            Some(&keys(&["secondary-enter"]))
        );
    }

    #[test]
    fn an_existing_override_wins_over_a_legacy_value() {
        let mut shortcuts = BTreeMap::new();
        shortcuts.insert(LEGACY_RUN_COMMAND.to_string(), Vec::new());
        let folded = fold_legacy_shortcuts(shortcuts, Some("f9".to_string()), None);
        assert_eq!(folded.get(LEGACY_RUN_COMMAND), Some(&Vec::new()));
    }

    #[test]
    fn version_11_settings_load_and_save_without_the_legacy_fields() {
        let v11 = r#"{ "version": 11, "run_shortcut": "f9", "run_selected_shortcut": "secondary-shift-r" }"#;
        let file: SettingsFile = serde_json::from_str(v11).expect("parse v11");
        let shortcuts = fold_legacy_shortcuts(
            file.shortcuts,
            file.run_shortcut,
            file.run_selected_shortcut,
        );
        assert_eq!(shortcuts.len(), 1);
        assert_eq!(shortcuts.get(LEGACY_RUN_COMMAND), Some(&keys(&["f9"])));

        let saved = SettingsFile {
            version: SETTINGS_VERSION,
            shortcuts,
            run_shortcut: Some("ignored".to_string()),
            run_selected_shortcut: None,
            ..serde_json::from_str(r#"{ "version": 12 }"#).expect("parse v12")
        };
        let json = serde_json::to_string(&saved).expect("serialize");
        assert!(!json.contains("run_shortcut"));
        assert!(json.contains(r#""query.run":["f9"]"#));
    }

    #[test]
    fn preserve_object_search_turns_on_once_and_restore_session_defaults_on() {
        // A file written before version 14 kept the old default (`false`); upgrading turns the
        // setting on, because "保留对象搜索" is on by default now.
        let old = r#"{ "version": 13, "preserve_object_search": false }"#;
        let file: SettingsFile = serde_json::from_str(old).expect("parse v13");
        assert!(file.preserve_object_search || file.version < PRESERVE_OBJECT_SEARCH_SINCE);
        assert!(file.restore_session, "启动时恢复 defaults to on");
        assert!(
            file.editor_ctrl_wheel_zoom,
            "Ctrl + wheel zoom defaults to on"
        );

        // A file written once the switch became a deliberate choice keeps the user's decision.
        let chosen = format!(
            r#"{{ "version": {PRESERVE_OBJECT_SEARCH_SINCE}, "preserve_object_search": false }}"#
        );
        let file: SettingsFile = serde_json::from_str(&chosen).expect("parse v14");
        assert!(!(file.preserve_object_search || file.version < PRESERVE_OBJECT_SEARCH_SINCE));
    }

    #[test]
    fn sync_hide_same_defaults_on_and_keeps_a_saved_choice() {
        let older: SettingsFile = serde_json::from_str(r#"{ "version": 14 }"#).expect("parse v14");
        assert!(older.sync_hide_same, "隐藏一致 defaults to on");

        let chosen: SettingsFile =
            serde_json::from_str(r#"{ "version": 15, "sync_hide_same": false }"#)
                .expect("parse v15");
        assert!(!chosen.sync_hide_same);
    }

    #[test]
    fn single_click_open_defaults_off_and_keeps_a_saved_choice() {
        // 单击模式 is off by default: objects open on double-click.
        let older: SettingsFile = serde_json::from_str(r#"{ "version": 15 }"#).expect("parse v15");
        assert!(!older.single_click_open);

        let chosen: SettingsFile =
            serde_json::from_str(r#"{ "version": 16, "single_click_open": true }"#)
                .expect("parse v16");
        assert!(chosen.single_click_open);
    }

    #[test]
    fn update_source_defaults_to_github_and_keeps_a_saved_cnb_choice() {
        // 关于's 更新源 is remembered in settings.json; a file written before the field loads as the
        // canonical GitHub source instead of failing.
        let older: SettingsFile = serde_json::from_str(r#"{ "version": 18 }"#).expect("parse v18");
        assert_eq!(older.update_source, UpdateSource::Github);

        let chosen: SettingsFile =
            serde_json::from_str(r#"{ "version": 19, "update_source": "cnb" }"#)
                .expect("parse v19");
        assert_eq!(chosen.update_source, UpdateSource::Cnb);
        assert_eq!(chosen.update_source.value(), "cnb");
        assert_eq!(UpdateSource::from_value("cnb"), UpdateSource::Cnb);
        assert_eq!(UpdateSource::from_value("nonsense"), UpdateSource::Github);
    }

    #[test]
    fn window_geometry_round_trips_in_settings() {
        // Older files load with no saved geometry, so the default centered window stays.
        let older: SettingsFile = serde_json::from_str(r#"{ "version": 20 }"#).expect("parse v20");
        assert!(older.window_geometry.is_none());

        let geometry = WindowGeometry {
            x: -1280.0,
            y: 32.0,
            width: 1440.0,
            height: 900.0,
            maximized: true,
        };
        let dir = temp_dir("window-geometry");
        let store = ConfigStore::with_root(&dir);
        let mut settings = AppSettings {
            window_geometry: Some(geometry),
            ..AppSettings::default()
        };
        store.save_settings(&settings).expect("save settings");
        let loaded = store.load_settings().expect("load settings");
        assert_eq!(loaded.window_geometry, Some(geometry));

        settings.window_geometry = None;
        store
            .save_settings(&settings)
            .expect("save without geometry");
        let loaded = store.load_settings().expect("load without geometry");
        assert_eq!(loaded.window_geometry, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn designer_show_defaults_defaults_on_and_keeps_a_saved_choice() {
        // 展示默认值 is on by default: older files without the field turn it on.
        let older: SettingsFile = serde_json::from_str(r#"{ "version": 21 }"#).expect("parse v21");
        assert!(older.designer_show_defaults);

        let chosen: SettingsFile =
            serde_json::from_str(r#"{ "version": 22, "designer_show_defaults": false }"#)
                .expect("parse v22");
        assert!(!chosen.designer_show_defaults);
    }

    #[test]
    fn tree_group_schemas_defaults_on_and_keeps_a_saved_choice() {
        // Older files without the field group objects by schema, as before.
        let older: SettingsFile = serde_json::from_str(r#"{ "version": 23 }"#).expect("parse v23");
        assert!(older.tree_group_schemas);

        let chosen: SettingsFile =
            serde_json::from_str(r#"{ "version": 24, "tree_group_schemas": false }"#)
                .expect("parse v24");
        assert!(!chosen.tree_group_schemas);

        let dir = temp_dir("tree-group-schemas");
        let store = ConfigStore::with_root(&dir);
        let mut settings = AppSettings::default();
        assert!(settings.tree_group_schemas);
        settings.tree_group_schemas = false;
        store.save_settings(&settings).expect("save settings");
        let loaded = store.load_settings().expect("load settings");
        assert!(!loaded.tree_group_schemas);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn object_list_layouts_and_sorts_round_trip() {
        // Older files load with no remembered detail-list layout or sort.
        let older: SettingsFile = serde_json::from_str(r#"{ "version": 22 }"#).expect("parse v22");
        assert!(older.object_list_layouts.is_empty());
        assert!(older.object_list_sorts.is_empty());

        let root = temp_dir("object-lists");
        let store = ConfigStore::with_root(&root);
        let mut settings = AppSettings::default();
        settings.object_list_layouts.insert(
            "tables".to_string(),
            FieldLayout {
                order: vec!["name".to_string(), "rows".to_string()],
                hidden: vec!["rows".to_string()],
            },
        );
        settings.object_list_sorts.insert(
            "tables".to_string(),
            ListSortSetting {
                column: "rows".to_string(),
                descending: true,
            },
        );
        store.save_settings(&settings).expect("save");
        let loaded = store.load_settings().expect("load");
        assert_eq!(loaded.object_list_layouts, settings.object_list_layouts);
        assert_eq!(loaded.object_list_sorts, settings.object_list_sorts);
        let _ = fs::remove_dir_all(&root);
    }

    fn temp_dir(name: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "rustgrid-config-{name}-{}-{unique}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp dir");
        path
    }

    #[test]
    fn relocating_moves_the_data_and_records_a_pointer() {
        let home = temp_dir("move-home");
        let target = temp_dir("move-target");
        let store = ConfigStore::with_root(&home);
        fs::write(home.join("connections.json"), "[]").expect("profile");
        fs::create_dir_all(home.join("queries").join("conn-1")).expect("query dir");
        fs::write(
            home.join("queries").join("conn-1").join("a.sql"),
            "SELECT 1",
        )
        .expect("query");

        let moved = store.relocate_to(target.clone()).expect("relocate");
        assert_eq!(moved.home(), home);
        assert_eq!(moved.root(), target);
        assert!(target.join("connections.json").exists());
        assert!(target.join("queries").join("conn-1").join("a.sql").exists());
        assert!(!home.join("connections.json").exists());
        let pointer = fs::read_to_string(home.join(DATA_DIR_FILE)).expect("pointer");
        let pointer: DataDirFile = serde_json::from_str(&pointer).expect("pointer JSON");
        assert_eq!(pointer.path, target);

        let back = moved.relocate_to(home.clone()).expect("relocate back");
        assert_eq!(back.root(), home);
        assert!(home.join("connections.json").exists());
        assert!(!home.join(DATA_DIR_FILE).exists());
        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&target);
    }

    #[test]
    fn finishing_a_data_dir_move_picks_up_edits_made_during_the_copy() {
        let home = temp_dir("reconcile-home");
        let target = temp_dir("reconcile-target");
        let store = ConfigStore::with_root(&home);
        fs::write(home.join("connections.json"), "before").expect("profile");
        fs::write(home.join("settings.json"), "deleted").expect("settings");

        let pending = store.copy_data_dir(target.clone()).expect("copy");
        // The app keeps writing to the source while the copy runs.
        fs::write(home.join("connections.json"), "after").expect("edit");
        fs::write(home.join("session.json"), "new file").expect("new file");
        fs::remove_file(home.join("settings.json")).expect("delete");

        let moved = pending.finish().expect("finish");
        assert_eq!(moved.root(), target);
        assert_eq!(
            fs::read_to_string(target.join("connections.json")).expect("profile"),
            "after"
        );
        assert_eq!(
            fs::read_to_string(target.join("session.json")).expect("new file"),
            "new file"
        );
        assert!(
            !target.join("settings.json").exists(),
            "a file deleted during the copy does not reappear"
        );
        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&target);
    }

    #[test]
    fn relocating_refuses_a_target_that_already_has_app_data() {
        let home = temp_dir("conflict-home");
        let target = temp_dir("conflict-target");
        let store = ConfigStore::with_root(&home);
        fs::write(home.join("connections.json"), "old").expect("profile");
        fs::write(target.join("connections.json"), "other").expect("target profile");

        let error = store.relocate_to(target.clone()).expect_err("collision");
        assert!(error.to_string().contains("connections.json"));
        assert!(
            home.join("connections.json").exists(),
            "a failed move leaves the original data in place"
        );
        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&target);
    }

    #[test]
    fn database_remarks_default_empty_and_round_trip() {
        let older: SettingsFile = serde_json::from_str(r#"{ "version": 19 }"#).expect("parse v19");
        assert!(older.database_remarks.is_empty());

        let root = temp_dir("database-remarks");
        let store = ConfigStore::with_root(&root);
        let mut settings = AppSettings::default();
        store.save_settings(&settings).expect("save empty");
        let empty_json = fs::read_to_string(store.settings_path()).expect("read empty");
        assert!(!empty_json.contains("database_remarks"));

        settings
            .database_remarks
            .entry("conn-1".to_string())
            .or_default()
            .insert("fusion_gold".to_string(), "国际版".to_string());
        store.save_settings(&settings).expect("save with remarks");
        let loaded = store.load_settings().expect("load with remarks");
        assert_eq!(
            loaded
                .database_remarks
                .get("conn-1")
                .and_then(|map| map.get("fusion_gold"))
                .map(String::as_str),
            Some("国际版")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workspace_file_round_trips_shared_connection_and_rejects_corrupt_overwrite() {
        let root = std::env::temp_dir().join(format!("rustgrid-workspaces-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("temp root");
        let store = ConfigStore::at(root.clone(), root.join("data"));
        let file = WorkspacesFile {
            version: 0,
            active_workspace_id: Some("one".into()),
            workspaces: vec![
                Workspace {
                    id: "one".into(),
                    name: "One".into(),
                    connection_ids: keys(&["same"]),
                    scripts: vec![WorkspaceScript {
                        name: "remembered".into(),
                        connection_id: Some("same".into()),
                        database: Some("db".into()),
                        schema: Some("schema".into()),
                    }],
                },
                Workspace {
                    id: "two".into(),
                    name: "Two".into(),
                    connection_ids: keys(&["same"]),
                    scripts: vec![],
                },
            ],
        };
        store.save_workspaces(&file).expect("save workspaces");
        let loaded = store.load_workspaces().expect("load workspaces");
        assert_eq!(loaded.workspaces[0].connection_ids, keys(&["same"]));
        assert_eq!(loaded.workspaces[1].connection_ids, keys(&["same"]));
        store
            .remove_connection_from_workspaces("same")
            .expect("remove shared connection");
        let loaded = store.load_workspaces().expect("reload");
        assert!(
            loaded
                .workspaces
                .iter()
                .all(|workspace| workspace.connection_ids.is_empty())
        );
        assert_eq!(
            loaded.workspaces[0].scripts[0].connection_id.as_deref(),
            Some("same")
        );
        assert_eq!(
            loaded.workspaces[0].scripts[0].database.as_deref(),
            Some("db")
        );
        fs::write(store.workspaces_path(), "broken json").expect("corrupt file");
        assert!(store.load_workspaces().is_err());
        assert!(store.save_workspaces(&file).is_err());
        assert_eq!(
            fs::read_to_string(store.workspaces_path()).expect("preserved"),
            "broken json"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn newer_workspace_file_is_not_downgraded_or_overwritten() {
        let root = temp_dir("newer-workspaces");
        let store = ConfigStore::with_root(&root);
        fs::write(
            store.workspaces_path(),
            r#"{"version":999,"workspaces":[],"active_workspace_id":null}"#,
        )
        .expect("future file");
        assert!(matches!(
            store.load_workspaces(),
            Err(ConfigError::UnsupportedWorkspacesVersion { found: 999, .. })
        ));
        assert!(matches!(
            store.save_workspaces(&WorkspacesFile::default()),
            Err(ConfigError::UnsupportedWorkspacesVersion { found: 999, .. })
        ));
        assert!(
            fs::read_to_string(store.workspaces_path())
                .expect("preserved")
                .contains("999")
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn workspace_query_path_sanitizes_traversal() {
        let root = std::env::temp_dir().join("rustgrid-workspace-path");
        let store = ConfigStore::with_root(root);
        let path = store.workspace_query_file_path("../../outside", "../escape");
        assert!(path.starts_with(store.queries_dir().join("_workspaces")));
        assert!(!path.to_string_lossy().contains("/../"));
    }

    #[test]
    fn deleting_workspace_metadata_does_not_delete_script_files() {
        let root = temp_dir("workspace-delete-keeps-scripts");
        let store = ConfigStore::with_root(&root);
        let workspace = Workspace {
            id: "keep-me".into(),
            name: "Keep me".into(),
            connection_ids: Vec::new(),
            scripts: Vec::new(),
        };
        store
            .save_workspaces(&WorkspacesFile {
                workspaces: vec![workspace],
                ..WorkspacesFile::default()
            })
            .expect("save workspace");
        let script = store.workspace_query_file_path("keep-me", "script");
        fs::create_dir_all(script.parent().expect("script parent")).expect("script folder");
        fs::write(&script, "select 1").expect("script file");
        store.remove_workspace("keep-me").expect("remove workspace");
        assert!(script.is_file());
        assert!(store.load_workspaces().expect("load").workspaces.is_empty());
        let _ = fs::remove_dir_all(root);
    }
}
