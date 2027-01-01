# Changelog

English | [简体中文](CHANGELOG_zh.md) | [Русский](CHANGELOG_ru.md)

All notable changes to RustGrid are documented in this file. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project follows
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

UI labels are quoted as the app shows them, so this file quotes the English strings;
[`CHANGELOG_zh.md`](CHANGELOG_zh.md) and [`CHANGELOG_ru.md`](CHANGELOG_ru.md) quote the 简体中文 and
Russian ones.

## [0.2.1] - 2027-01-01

### Added

- Connections: `Paste Connection (URL)` in the import menus and on the connection tree accepts
  JDBC, R2DBC and `scheme://` URLs for supported engines
  ([#187](https://github.com/yisier/rustgrid/pull/187) by [@balkin](https://github.com/balkin)).
- Command Line Interface: connection and database context menus open a terminal-style tab that
  runs SQL, prints ASCII tables, keeps history, and offers SQL completion and scrolling; MyCat
  `mycat_config` results now display as well
  ([#173](https://github.com/yisier/rustgrid/issues/173),
  [#177](https://github.com/yisier/rustgrid/issues/177),
  [#178](https://github.com/yisier/rustgrid/pull/178) by [@tobinSen](https://github.com/tobinSen)).
- Query: `Open`, `Open Local SQL`, `Recent Files` and `Save to Local File` (`.sql`) manage saved
  and local query files ([#179](https://github.com/yisier/rustgrid/pull/179) by [@mingruankeji](https://github.com/mingruankeji)).

### Changed

- Query: Options → SQL Execution adds a `Query row limit` setting (`0` = no limit) that cuts large
  results and asks the server for fewer rows where supported; FROM/JOIN and comma-separated
  table-list completion now offers table names and their columns
  ([#169](https://github.com/yisier/rustgrid/issues/169)).
- Search: connection tree, object lists and pickers ignore word separators (`_`, `-`, `.`,
  spaces), so `order item` finds `order_item`
  ([#171](https://github.com/yisier/rustgrid/issues/171)).
- Table Designer: preview, DDL and trigger editors follow the SQL editor font; clicking another
  table while viewing DDL switches directly to its DDL and loads only the needed data
  ([#180](https://github.com/yisier/rustgrid/issues/180),
  [#181](https://github.com/yisier/rustgrid/pull/181) by [@tobinSen](https://github.com/tobinSen)).
- Grid: filter and sort panel action buttons match the app style, and the footer is hidden while
  there are no conditions or rules
  ([#182](https://github.com/yisier/rustgrid/issues/182),
  [#184](https://github.com/yisier/rustgrid/issues/184),
  [#185](https://github.com/yisier/rustgrid/pull/185) by [@tobinSen](https://github.com/tobinSen)).
- SQL editor: adds a 13.5px font size option.
- Documentation: refreshes the settings guide and screenshots, and the website remembers the
  chosen language across navigation.

### Fixed

- MySQL: `caching_sha2_password` full authentication after an auth switch uses the new nonce, and
  empty passwords and MariaDB-style plugin packets work without TLS
  ([#165](https://github.com/yisier/rustgrid/issues/165)).
- MySQL: MyCat connections collapse DDL whitespace and drop the selected schema qualifier, and
  deduplicate table listings, so table designer changes succeed
  ([#170](https://github.com/yisier/rustgrid/issues/170),
  [#175](https://github.com/yisier/rustgrid/pull/175) by [@tobinSen](https://github.com/tobinSen)).
- MySQL: MyCat charset and collation metadata queries select a database first, so designer option
  lists load ([#180](https://github.com/yisier/rustgrid/issues/180),
  [#181](https://github.com/yisier/rustgrid/pull/181) by [@tobinSen](https://github.com/tobinSen)).
- SQL editor: `APPLY` is highlighted only on dialects that support it, and new query and designer
  editors use the connection's dialect from the first render
  ([#166](https://github.com/yisier/rustgrid/issues/166),
  [#167](https://github.com/yisier/rustgrid/pull/167) by [@muhlisgursoy](https://github.com/muhlisgursoy)).
- Build: fixes failing tests and a macOS clippy error
  ([#190](https://github.com/yisier/rustgrid/pull/190) by [@balkin](https://github.com/balkin)).

## [0.1.33] - 2026-12-30

### Changed

- Connections: DataGrip clipboard paste moves into the Import Connections submenu.

### Fixed

- MySQL: proxies that reject server-side prepares (MyCat) fall back to the text protocol and
  select the database, so tables open
  ([#160](https://github.com/yisier/rustgrid/issues/160)).
- MySQL: MySQL 8 `caching_sha2_password` accounts connect without TLS using the server's RSA
  public key ([#165](https://github.com/yisier/rustgrid/issues/165)).
- SQL Server: supports SQL Server 2008 R2 / 2012, falling back to an unencrypted login when TLS
  is older than 1.2 and avoiding `DROP ... IF EXISTS`
  ([#159](https://github.com/yisier/rustgrid/issues/159)).
- Grid: trackpad scroll gestures lock to one axis
  ([#163](https://github.com/yisier/rustgrid/issues/163)).
- Grid: column header hover tooltips always show the full name and comment (when shown)
  ([#156](https://github.com/yisier/rustgrid/issues/156)).
- Export: follows the grid's column order, keeps integers over 15 digits exact in Excel, and
  writes Oracle dates in a clean format
  ([#156](https://github.com/yisier/rustgrid/issues/156)).
- Oracle: `DATE` and `TIMESTAMP` cells display as `YYYY-MM-DD HH:MM:SS`, and `DATE` pickers
  include the time row ([#156](https://github.com/yisier/rustgrid/issues/156)).
- Import: column type inference scans the whole sheet
  ([#155](https://github.com/yisier/rustgrid/issues/155)).
- Query: a new query defaults to the active query page's connection, database and schema
  ([#161](https://github.com/yisier/rustgrid/issues/161)).
- Connection Tree: category expansion is stored per schema.
- Objects tab: closing the active tab returns to the Objects page.

## [0.1.32] - 2026-12-29

### Added

- Tables: copy tables and paste them into any database or connection; cross-engine paste maps
  column types and can rename, skip or overwrite existing tables
  ([#140](https://github.com/yisier/rustgrid/issues/140)).
- Read-Only mode: Oracle and SQL Server connections refuse writes and SQL that is not read-only,
  open grids read-only and hide designer and import actions
  ([#141](https://github.com/yisier/rustgrid/issues/141)).
- Grid: Ctrl+Shift+F opens the Fields popup, where clicking a field name or pressing Enter jumps
  to that column; query-result grids get the same searchable picker
  ([#141](https://github.com/yisier/rustgrid/issues/141)).
- Install: Scoop on Windows and Homebrew on macOS and Linux
  ([#133](https://github.com/yisier/rustgrid/issues/133)).

### Changed

- Grid: field types and comments show in column headers by default.
- Query: Save, Format SQL and Export Results move to the right end of the run bar, removing the
  extra toolbar row.

### Fixed

- Import: oversized integers stay text and decimal precision and scale widen to fit the values,
  fixing failed imports ([#154](https://github.com/yisier/rustgrid/issues/154)).
- SQL Server: paging and data sync fall back to `ROW_NUMBER()` on servers before SQL Server 2012
  ([#149](https://github.com/yisier/rustgrid/issues/149)).
- SQL editor: double-clicking selects the whole CJK phrase
  ([#152](https://github.com/yisier/rustgrid/issues/152)).
- SQL editor: Format SQL keeps `[bracketed identifiers]` intact on every engine.
- SSH tunnel: connection errors surface immediately, and legacy SSH algorithms are accepted for
  older servers.
- Connection form: the test-connection error banner text can be selected and copied.
- Objects tab: opening query and designer tabs keeps the current Objects section.

## [0.1.31] - 2026-12-27

### Added

- Import: new tables infer each column's type in the destination engine's own types, and the
  mapping list adds a Type column to choose each column's type
  ([#142](https://github.com/yisier/rustgrid/issues/142)).

### Changed

- Documentation: the website homepage and documentation layout are redesigned.

### Fixed

- Connection Tree: scrolling no longer snaps back to the selected row, and manual scrolling
  cancels a pending jump ([#147](https://github.com/yisier/rustgrid/issues/147)).
- Object List: large detailed lists and tile grids render only visible rows and columns, keeping
  databases with thousands of tables responsive
  ([#146](https://github.com/yisier/rustgrid/issues/146)).
- MySQL: `BIT` columns display and edit as numbers, and filters and key comparisons treat them
  numerically ([#144](https://github.com/yisier/rustgrid/issues/144)).
- Software Update: restarting after installing an update on Windows closes the app's windows
  cleanly instead of showing a crash dialog
  ([#143](https://github.com/yisier/rustgrid/issues/143)).
- Import: with a schema selected, new tables are created in it and existing tables only match in
  it ([#142](https://github.com/yisier/rustgrid/issues/142)).
- Connection Tree: proxied MySQL servers that hide a pre-8.0 backend behind an 8.x greeting load
  catalog metadata through `SHOW` statements
  ([#139](https://github.com/yisier/rustgrid/issues/139)).

## [0.1.30] - 2026-12-26

### Added

- Object List: configure visible columns and their order in detailed Tables and Views lists, and
  remember the default sort ([#119](https://github.com/yisier/rustgrid/issues/119)).
- Query: dropped or command-line `.sql` files open in a query tab bound to the file, where Save
  overwrites it in place ([#137](https://github.com/yisier/rustgrid/issues/137)).
- Shortcuts: Ctrl+D designs the selected object and Ctrl+N creates a new object
  ([#135](https://github.com/yisier/rustgrid/issues/135)).
- Completion: after `FROM`, `JOIN`, `INTO`, `UPDATE` and `TABLE`, completion lists the current
  database's tables and views ([#136](https://github.com/yisier/rustgrid/issues/136)).
- Grid: MongoDB collection grids add a whole-page JSON document view
  ([#124](https://github.com/yisier/rustgrid/issues/124)), and table row and data size status is
  reported across more engines.

### Changed

- Completion: after a table reference, clause keywords lead with `WHERE`, and matched typed
  characters are highlighted ([#120](https://github.com/yisier/rustgrid/issues/120)).
- MongoDB: collection toolbar buttons use shorter labels (Open, Design, New, Delete).
- Redis: the key list toolbar uses the same flat icon-and-label style as other object lists.
- Menus: context menu labels no longer end with ellipses, and Design appears above Refresh in the
  grid menu.

### Fixed

- Connection Tree: sidebar rows are virtualized for connections with many databases, and MySQL
  5.7/MariaDB catalog metadata loads through SHOW statements instead of scanning every schema
  ([#139](https://github.com/yisier/rustgrid/issues/139)).
- PostgreSQL: dropping a database releases its cached pools first, and the delete dialog stays
  open in a busy state until the drop finishes
  ([#138](https://github.com/yisier/rustgrid/issues/138)).
- Connection Tree: clicking a category or leaf row switches the main ribbon to it.
- Database: empty placeholder tabs are removed from the database editor, and the Users list
  refreshes after connecting.
- Query: gutter run buttons are hidden on disconnected query tabs.

## [0.1.29] - 2026-12-24

### Added

- SQL editor: every SQL statement gets a run button in the editor gutter that runs that statement
  ([#122](https://github.com/yisier/rustgrid/issues/122)).
- Table Designer: a read-only DDL tab shows the table's current formatted definition with a Copy
  button ([#131](https://github.com/yisier/rustgrid/issues/131)).
- Completion: completion rows show short field types and kind icons in a wider popup that fits its
  content, can be resized by dragging its edge, and shows full text in hover tooltips
  ([#120](https://github.com/yisier/rustgrid/issues/120)).

### Changed

- SQL editor: Save is enabled only for modified queries and shows a saved confirmation.
- Completion: qualified tables (`schema.table`) resolve to their fields, all matching fields are
  listed above keywords, and hover tooltips show the comment
  ([#120](https://github.com/yisier/rustgrid/issues/120)).
- Table Designer: tabs are simplified — Excludes, Rules and Partition are removed and
  MySQL/MariaDB's table comment moves to Options; field action icons are redesigned.

### Fixed

- Connection Tree: clicking a category only selects it; double-click expands or collapses it (the
  chevron toggles on one click) unless Single-click mode is on.
- Connection Tree: switching main tabs keeps the selected table highlighted, and query and backup
  tabs resolve their schema from the selected table or other leaf row.

## [0.1.28] - 2026-12-23

### Added

- Options: settings are regrouped into General, Appearance, Editor, Grid, SQL Execution,
  Shortcuts and About pages, each with Reset to Defaults and a footer Reset All to Defaults.
- Toolbar: main tabs the engine cannot use or that have no open database are hidden instead of
  greyed out, and the table actions get new Open, Design, New and Delete icons.
- MongoDB: the query tab accepts shell-style queries (`find`, `findOne`, `aggregate`,
  `countDocuments`, `distinct`, ...) alongside JSON commands, and the grid status bar shows the
  equivalent shell query with its filter, sort and paging
  ([#125](https://github.com/yisier/rustgrid/issues/125)).

### Fixed

- SQLite: legacy GBK/GB18030 text decodes instead of showing as NULL, editors normalize CRLF and
  CR line breaks so long text no longer overlaps, and adding a column no longer crashes the grid
  ([#128](https://github.com/yisier/rustgrid/issues/128)).
- Object Info: switching table tabs updates the pane to the active table instead of keeping the
  previous one ([#123](https://github.com/yisier/rustgrid/issues/123)).
- Query: a new query leaves Schema empty to use the engine's default schema (such as `public` in
  PostgreSQL) instead of preselecting the first schema
  ([#121](https://github.com/yisier/rustgrid/issues/121)).

## [0.1.27] - 2026-12-22

### Added

- SQL editor: typing a space after a clause keyword opens the field list, and completion
  suggests multi-word clauses (`ORDER BY`, `LEFT JOIN`, ...) and engine-specific keywords
  ([#120](https://github.com/yisier/rustgrid/issues/120)).
- Table Designer: drag header edges to resize columns in field lists and sub-tab grids
  ([#117](https://github.com/yisier/rustgrid/issues/117)).
- Grid and objects: field filter rows add Jump to column, column headers add Copy Column Name,
  and object context menus and Ctrl+C copy selected names
  ([#112](https://github.com/yisier/rustgrid/issues/112)).
- Object Info: refresh and close buttons, a textual DDL tab, and Object Info in connection and
  database context menus.
- ODBC: IBM Db2 and DuckDB support, including connection settings, paging, schema-qualified
  names and primary keys.

### Fixed

- Object Info: details and DDL refresh after queries, schema changes and table refreshes
  ([#115](https://github.com/yisier/rustgrid/issues/115)).
- Tables: rename shows progress, copying asks for the new name (confirming multi-table
  pastes), and multi-selection opens, copies, exports, dumps and deletes every selected table;
  MySQL table lists use catalog row estimates instead of counting every table, so rename and
  drop no longer stall ([#116](https://github.com/yisier/rustgrid/issues/116)).
- Options: font dropdowns list installed fonts and mark saved fonts that are not installed
  ([#118](https://github.com/yisier/rustgrid/issues/118)).

## [0.1.26] - 2026-12-19

### Added

- Sequences: browse and edit sequences from the tree, with Properties and DDL tabs (PostgreSQL,
  Oracle, SQL Server, MariaDB, Dameng).
- Table Designer: the field list shows each field's default in an editable Default column;
  Options → Grid adds Show field defaults
  ([#109](https://github.com/yisier/rustgrid/issues/109)).
- Table Designer: SQL Server identity columns add Seed, Increment and Current Identity Value
  settings, existing columns can be made identity (the table is rebuilt on save), and the field
  list shows an Auto Increment check box.
- Tables: the right-click menu's Script As opens SELECT, INSERT, UPDATE or DELETE in a new query
  tab (SELECT only for views).
- Tables: copy a table from the context menu (Structure and Data / Structure Only) or with
  Ctrl+C / Ctrl+V, and delete the selected tables with Delete.
- Connections: import DataGrip/IntelliJ IDEA connections from `.idea/dataSources.xml` or paste
  them from the clipboard ([#107](https://github.com/yisier/rustgrid/issues/107)).
- ODBC: Dameng DM8 connections support browsing and the table designer.

### Changed

- Startup: faster cold start.
- Table Designer: SQL Server's field list drops the Scale, Computed and Sparse columns.

### Fixed

- MySQL: new connections have no default query timeout and old profiles drop the 30-second
  default, so large-table paging and backups are no longer cut off
  ([#113](https://github.com/yisier/rustgrid/issues/113)).
- Grid: Copy as INSERT quotes names with the engine's own quoting.

## [0.1.25] - 2026-12-16

### Added

- Grid: a resizable bottom Edit panel (F2) edits long text
  ([#80](https://github.com/yisier/rustgrid/issues/80)), JSON, hex and images; Save (Ctrl+S) applies
  and commits the change and Close (Esc) discards it. Query results open the same panel.
- PostgreSQL: extension management from a database's right-click menu — browse, install, update,
  relocate, comment and drop extensions
  ([#101](https://github.com/yisier/rustgrid/issues/101)).
- Spatial: geometry columns show as WKT and preview natively in the Edit panel's Geometry tab with SRID
  and Swap X/Y; SQL export and backups use the engine's spatial constructors, and non-ASCII text no
  longer breaks parsing ([#100](https://github.com/yisier/rustgrid/issues/100)).
- Connections: Test Connection can be stopped, and a blank connection name is generated.
- The main window remembers its size, position and maximized state with Restore on startup
  ([#103](https://github.com/yisier/rustgrid/issues/103)).

### Changed

- Table Designer: the sub-tabs form a segmented strip above the toolbar.
- Object toolbar: table actions are shortened to Open, Design, New and Delete.
- Hover tooltips and context menus show each command's keyboard shortcut.

### Fixed

- MySQL: servers without a usable `INFORMATION_SCHEMA` list tables, show data and design tables
  ([#91](https://github.com/yisier/rustgrid/issues/91)).
- MySQL: filter values use standard SQL literals, so servers such as Doris accept them
  ([#104](https://github.com/yisier/rustgrid/issues/104)).
- Connection Tree: branches can collapse while searching
  ([#102](https://github.com/yisier/rustgrid/issues/102)).

## [0.1.24] - 2026-12-13

### Added

- Grid: find and replace on the current page, with match case, whole word and Replace All
  ([#92](https://github.com/yisier/rustgrid/issues/92)).
- Completion: a table's comment is shown instead of its database name
  ([#95](https://github.com/yisier/rustgrid/issues/95)).
- macOS: a native application menu with About, Options and Quit
  ([#99](https://github.com/yisier/rustgrid/issues/99)).
- macOS: ⌘Q quits the app and ⌘W closes the tab or the front window
  ([#98](https://github.com/yisier/rustgrid/issues/98)).

### Changed

- Sync: Start Comparing runs on demand, compares four tables at a time without reading their DDL,
  and shows progress in the list and the inspector
  ([#96](https://github.com/yisier/rustgrid/issues/96)).
- Menus and popups near a window edge can extend past it.

### Fixed

- Theme: dark theme text is dimmer and no longer glares
  ([#97](https://github.com/yisier/rustgrid/issues/97)).

## [0.1.23] - 2026-12-11

### Added

- Connection Tree: right-click a database to set a local remark, shown muted after its name and
  matched by the search ([#79](https://github.com/yisier/rustgrid/issues/79)).
- Table Designer: timestamp and datetime columns offer ON UPDATE CURRENT_TIMESTAMP
  ([#89](https://github.com/yisier/rustgrid/issues/89)), and string fields get a default length in
  MySQL and Oracle ([#84](https://github.com/yisier/rustgrid/issues/84)).
- MongoDB: servers from 3.6 up are supported, including 4.2
  ([#87](https://github.com/yisier/rustgrid/issues/87)), and the user name is optional without
  authentication ([#88](https://github.com/yisier/rustgrid/issues/88)).
- Row Form: a close button, a password reveal toggle, and remembered multi-line editor heights.
- Options: the General page gains a theme selector
  ([#82](https://github.com/yisier/rustgrid/issues/82)).
- About: a GitHub repository link.

### Changed

- Row Form: switching rows and scrolling reuse the field editors instead of rebuilding them.

### Fixed

- Grid: date pickers recognise datetime2, datetimeoffset, smalldatetime and timestamp columns.
- Grid: unsorted MySQL pages are ordered by the primary key, so saving a record no longer reorders
  the rows.
- Grid: Select All / Invert in the field filter follow the search results.
- Query: a single-table result stays editable when the statement contains commas.
- Tabs: opening a table while a designer is active switches to that table
  ([#83](https://github.com/yisier/rustgrid/issues/83)).
- File Dialogs: files with an unknown extension can be picked through All Files
  ([#86](https://github.com/yisier/rustgrid/issues/86)).
- MongoDB: an anonymous connection to a server that requires authentication is reported at connect
  time with a localized hint.

## [0.1.22] - 2026-12-09

### Added

- Connections: the New/Edit Connection window gains a Database page that limits which databases the
  tree shows, with a name search, Select All / Clear and manual names for restricted accounts
  ([#78](https://github.com/yisier/rustgrid/issues/78)).
- Sync: Generate Migration SQL previews the script a run would apply to every compared table for the
  current mode (structure, data or both), with Copy and Export.
- Languages: Traditional Chinese, Japanese and Korean are available, and a first launch picks the
  system language.

### Fixed

- Sync: Sync counts only the checked tables, and the generated script fills the preview panel.
- Connections: a failed database listing keeps the tree in its error state instead of showing the
  configured names as real databases.
- Grid: clicking a column header focuses the grid.

## [0.1.21] - 2026-12-02

### Fixed

- Connections: the Tunnel/Proxy page shows its fields as soon as Use an SSH/HTTP/SOCKS tunnel is
  turned on ([#76](https://github.com/yisier/rustgrid/issues/76)).
- Software Update: picking another Update source checks it at once, and Cancel returns to the saved
  source's result.

## [0.1.20] - 2026-11-30

### Added

- Options: a Data page moves connections, queries, backups and session data to another folder,
  copying the files before the switch.
- Connection Tree: the search row gains Locate Active Tab and Collapse All buttons; collapsing keeps
  opened databases loaded.

### Changed

- Toolbar: the New Connection button shows a plug icon.

### Fixed

- Linux: window frames are rounded again, and each window's own background follows the corners
  ([#75](https://github.com/yisier/rustgrid/issues/75)).
- Oracle: TNS aliases the driver cannot use resolve before connecting
  ([#65](https://github.com/yisier/rustgrid/issues/65)).

## [0.1.19] - 2026-11-28

### Added

- Grid: saving or deleting records shows a loading card.
- Tables: emptying, truncating or dropping tables shows a loading card.
- Table Designer: saving the design shows a loading card.

### Changed

- Software Update: Options → About follows the Options layout and gains an Update source choice
  (GitHub / CNB); checks and installs use the release manifest with SHA-256 verification, avoiding
  GitHub's rate limit ([#61](https://github.com/yisier/rustgrid/issues/61)); versions before 0.1.19
  update manually.

### Fixed

- Options: Apply is disabled until a staged setting changes.
- Users: long labels wrap in the edit window, role columns widen, and the SQL preview no longer
  clips its first line ([#74](https://github.com/yisier/rustgrid/issues/74)).
- Connections: the New/Edit window keeps a minimum size and long field hints wrap.
- Backup: target lines wrap and long dump scope names truncate.

## [0.1.18] - 2026-11-27

### Added

- SQL editor: SQL Server keywords (`DBCC`, `MERGE`, `GO`, `TRY`/`CATCH`, ...) and data types are
  highlighted.

### Fixed

- PostgreSQL: servers before 10 (9.3 and later) connect, browse and design tables again, with
  auto-increment columns created as `serial` sequences
  ([#73](https://github.com/yisier/rustgrid/issues/73)).
- PostgreSQL: a query runs in the schema selected in the editor or Run SQL File, so unqualified
  table names resolve.
- Query: statements the keyword list did not recognise now show their result set (`DBCC`, MySQL
  `OPTIMIZE`, SQLite `RETURNING`, ...), and `SET`/`DECLARE` no longer open an empty result tab.
- Linux: every window reports the application id, so the desktop groups it under RustGrid and
  shows its icon.

## [0.1.17] - 2026-11-26

### Added

- Table Designer: Undo (beside Save, Ctrl+Z or Esc) steps back through the design, one step per
  change.
- Table Designer: Copy appends copies of the selected fields, and the Column Name header has a field
  search (Ctrl+F).
- Table Designer: typing or pasting over a selected range fills every selected cell, and changed
  fields keep the grid's edit colour until saved.
- Backup: the object list in a new backup, restore, extract and dump is searchable, and Select All /
  Deselect All follow the search.
- Documentation: the website guide is reorganised by module, with bilingual screenshots.

### Changed

- The UI toolkit is updated to gpui-kit 0.11, with its menus, steppers and resizable panes.
- Context and tab menus have submenus and checked rows, and close on Escape or a click outside.
- The main panes, the query editor/result split and the user window's grants resize by dragging
  their dividers.
- The import and export wizards show their steps as a compact stepper with shorter labels.
- Table Designer: the field toolbar labels are shorter, and Ctrl+C / Ctrl+V only copy and paste
  cell text.

### Fixed

- Table Designer: leaving the Type cell keeps the typed type, a language change updates the field
  search placeholder, and toolbar actions keep the grid focused.
- Connection tree: selecting a table, view, function, query or backup in its list highlights the
  same tree row, so two rows no longer look selected.
- Sync: the table filter now limits what a run writes and what the Sync button counts.
- Backup: the object search sits beside the selected count, and the count stays readable in narrow
  windows.
- Backup: the list drops the misleading Comment column, and the details label the stored value
  Profile Name ([#71](https://github.com/yisier/rustgrid/issues/71)).

## [0.1.16] - 2026-11-22

### Added

- Backup: Dump SQL File opens an object picker (Object Selection / Info Log tabs) for the database,
  a schema or a single table.
- Table designer: `ENUM` and `SET` values are edited in a member-list editor and offered as defaults
  ([#67](https://github.com/yisier/rustgrid/issues/67)).
- Table designer: the type cell accepts a typed type, such as `varchar(50)` or `int unsigned`.
- Query: Run SQL File is also available on a schema node and runs in that schema
  ([#70](https://github.com/yisier/rustgrid/issues/70)).
- Documentation: a website with English and Chinese guides and a benchmark report.

### Changed

- Backup: dump, extract and restore scripts drop objects before creating them, put referenced tables
  first and switch foreign-key checks off while data loads.
- Backup: extracted SQL is quoted with its own engine's dialect.
- Grid: a single pasted value fills every selected cell.
- Backup: logs are one selectable block, so Ctrl+C copies them across lines.
- Query: running a long SQL file keeps the window responsive, and the connection's objects refresh
  when it finishes.
- Options: each setting is listed without a description; the website's Settings page documents every
  option.

### Fixed

- Backup: a new backup stays on the schema selected in the connection tree.
- Table designer: `ENUM`/`SET` fields no longer show a length or decimals value.

## [0.1.15] - 2026-11-18

### Added

- ClickHouse support: connect over HTTP, browse databases, tables and views, run SQL and design
  tables.
- The grid saves a row when you leave it, opens a new record with the column defaults on the last
  row, and edits `ENUM` cells from a drop-down
  ([#66](https://github.com/yisier/rustgrid/pull/66)).
- The Table Designer works from the keyboard: arrows, Tab, Home/End, Insert, Ctrl+Delete and F6
  move between fields and details.
- Tabs reorder by dragging, with a floating tab preview and a drop marker, and the tab menu adds
  Close Tabs to the Right ([#64](https://github.com/yisier/rustgrid/issues/64)).
- The table menu adds Object Info and Dump SQL File.

### Changed

- The Sort panel matches the filter builder, and a rule reorders by dragging its row.
- Connection forms place an engine's own fields per engine; Oracle's connection type, TNS alias
  and descriptor are radio and multi-line fields.

### Fixed

- OceanBase 3.x connects and opens the table designer, routines and views
  ([#62](https://github.com/yisier/rustgrid/issues/62)).
- MySQL scripts run statements inside conditional comments.
- A read-only grid shows Refresh and a Read-only label instead of disabled row actions.
- Frozen columns keep the horizontal scrollbar draggable, and a read-only cell's text can be
  selected and copied.
- A double Save no longer inserts the same new row twice, and new-row defaults stay with their
  column when fields are hidden or reordered.
- The database name can be selected and copied while editing a database.
- The tab strip keeps its widths when a pane is resized, and dragging a tab no longer crashes.

## [0.1.14] - 2026-11-13

### Added

- Options adds navigation-panel, main-panel and table-grid fonts with Ctrl + mouse wheel zoom, an
  Apply button and a rebuilt layout ([#58](https://github.com/yisier/rustgrid/issues/58)).

### Changed

- Large result sets decode much faster, so a 1M-row query returns in a fraction of the time
  ([#58](https://github.com/yisier/rustgrid/issues/58)).

## [0.1.13] - 2026-11-12

### Added

- Group Query runs one script on every connection of a connection-tree group, keeps a result page
  per connection, and can be saved.
- Connection-tree search matches groups, nested group paths and `group.connection`.
- SQL completion offers SQL Server and SQLite built-in functions.

### Fixed

- UDAL/TeleDB DBProxy connections list tables, show database info and open the table designer
  ([#56](https://github.com/yisier/rustgrid/issues/56)).
- Queries through the proxy no longer fail with `buffer exhausted`
  ([#56](https://github.com/yisier/rustgrid/issues/56)).

## [0.1.12] - 2026-11-11

### Added

- Limit Records offers a 100-row page size.

### Changed

- A running fetch is shown as a centered loading card over the table.
- A table paints its rows before its total is counted, and the status line shows the total when it
  arrives.

### Fixed

- Filtering a large table no longer takes tens of seconds
  ([#57](https://github.com/yisier/rustgrid/issues/57)).
- A narrow filter counts its few matches from the page instead of scanning the table again.
- An empty table shows the empty state, and Insert and F5 work there
  ([#51](https://github.com/yisier/rustgrid/issues/51)).
- The empty state stays centered when the table is wider than the pane.
- Opening a database through UDAL/TeleDB's DBProxy no longer fails with "No database selected"
  ([#56](https://github.com/yisier/rustgrid/issues/56)).

## [0.1.11] - 2026-11-10

### Added

- SQLite connection settings add SQLCipher 3 and 4 encrypted database support
  ([#53](https://github.com/yisier/rustgrid/issues/53)).
- Table Designer pastes fields with their definitions into another table
  ([#54](https://github.com/yisier/rustgrid/pull/54)).
- The grid's record buttons show tooltips with their shortcuts, and Insert adds a row
  ([#51](https://github.com/yisier/rustgrid/issues/51)).

### Fixed

- The macOS Dock icon is no longer oversized
  ([#49](https://github.com/yisier/rustgrid/issues/49)).
- The grid scrollbar no longer flickers after filtering or sorting
  ([#50](https://github.com/yisier/rustgrid/issues/50)).
- Field Filter keeps its buttons inside the popup with long labels
  ([#52](https://github.com/yisier/rustgrid/issues/52)).
- Connection-tree search only covers opened schemas, and a schema's chevron opens it
  ([#44](https://github.com/yisier/rustgrid/issues/44)).
- A saved cell keeps its new value on screen while the page reloads.
- A loading tree row shows a spinner.

## [0.1.10] - 2026-11-09

### Added

- ODBC connections show object DDL, dump/back up and restore tables, create tables from the Import
  Wizard, and design views for SQL Server, PostgreSQL, SQLite and Oracle.

### Changed

- The navigation-pane toggle moved to the left end of the status bar.
- With a cell range selected the wheel scrolls the grid, and dragging past an edge auto-scrolls the
  selection.

### Fixed

- ODBC connections no longer hang on login, and their operations no longer overlap.
- ODBC: MySQL text in Chinese and other non-Latin scripts no longer turns into `?`, and filtering,
  sorting, paging and keyed edits work.
- SQLite tables show their data length and next auto-increment in the object list.
- SQL Server scripts treat `GO` and `GO n` as client-side batch separators.
- Connection-tree search no longer finds tables in schemas that were never opened
  ([#44](https://github.com/yisier/rustgrid/issues/44)).

## [0.1.9] - 2026-11-08

### Added

- MongoDB support: browse collections as grids, edit a row as a whole JSON document, filter, sort,
  run JSON commands, copy rows as an insert command, and create or design a collection (New Database
  creates the database with its first collection).
- JSON values use VS Code's colours in the grid, the row form and the JSON view.
- Limit Records picks the page size from a dropdown (500 to 10000).

### Changed

- The status bar keeps the whole SQL statement, the wheel pans it, and the selection summary
  moved to the record toolbar.
- Dropping a database asks in the shared confirm dialog.
- Downloads and the installed program are smaller.

### Fixed

- Enter in a filter value closed the app
  ([#40](https://github.com/yisier/rustgrid/issues/40)).
- SQL Server reaches servers that only offer TLS 1.0/1.1 with the new No encryption option
  ([#31](https://github.com/yisier/rustgrid/issues/31)).
- MySQL works through proxies that reject server-side prepares (UDAL/TeleDB DBProxy)
  ([#42](https://github.com/yisier/rustgrid/issues/42)).
- Importing a collection's own export updates matching documents instead of failing with a
  duplicate key.
- The collection dialog shows its Cancel and Create buttons.
- Escape in the page box no longer closes the app.
- Deleting a table, view or routine selects the parent row.
- Right-clicking a table in the tree keeps it selected
  ([#43](https://github.com/yisier/rustgrid/issues/43)).
- The row form scrolls.
- The backup window keeps its table list when routines or events cannot be read.

## [0.1.8] - 2026-11-05

### Added

- A grid selection's fill handle continues number and date series, or repeats values.
- Right-clicking a cell and choosing Filter filters the table by that value.
- Every list page has Refresh (also F5), and the Sync configuration list refreshes too.
- Ctrl+F focuses the search box in the connection tree, object lists, Users, Backups and Queries.
- The row form edits long text and JSON in a multi-line editor; JSON shows as a code block with a
  Format switch.
- Copying a table or view DDL confirms with Copied.

### Fixed

- A failed connection closes instead of staying red, and a connecting one shows a spinner.
- An empty grid shows a compact No data card.
- Removing a filter condition applies immediately, and the filter panel has Clear.
- SQL Server table DDL and comments, SQLite table/view DDL and Oracle virtual columns now read
  correctly.
- Opening an already-open table from the tree no longer crashes.
- The row-form toggle stays highlighted while the form is open.
- The Sync window's Schema picker no longer waits for both sides to be selected.

## [0.1.7] - 2026-11-04

### Added

- Right-clicking a column header offers Filter, Freeze Column / Unfreeze Column / Unfreeze All
  Columns, Hide Column and Refresh.
- Frozen columns stay pinned on the left, with a lock in the header and in Field Filter.
- Date and time filter values open a calendar and time picker.
- Dropping a SQLite file onto the window opens it as a connection; dropping it again reuses that
  connection.
- Crashes are written to `crash.log` in the config directory.

### Changed

- The Sync window is tidier, and Hide identical tables shows how many tables it hides.
- The query editor's right-click menu no longer lists Run and Redo.

### Fixed

- On macOS, open dialogs no longer grey out files such as `.db`, `.sqlite`, `.sql`, `.rgc` and
  `.ncx`.

## [0.1.6] - 2026-11-03

### Added

- The connection tree can be searched by name fragment, `schema.table` and `database.schema.table`.
- A form editing mode: select a row in the table and switch to the form view.
- Duplicate Row (Ctrl+D) copies the selected record, leaving auto-increment and generated columns
  unset.

### Changed

- A table page selects its first row when it opens.

## [0.1.5] - 2026-11-02

### Added

- The Redis key list has a Group column (the key's prefix through its first colon) and defaults to
  sorting by it.
- The query editor highlights and completes Redis commands and keys on a Redis connection.
- Right-clicking a Redis namespace in the tree offers New Key and Refresh.
- The JSON view on a key page now has syntax colours.

### Changed

- A Redis database's menu offers New Key instead of Run SQL File and Dump SQL File, and Redis query
  tabs hide Format SQL.
- New Key starts with the selected namespace's prefix.
- Paging, sorting and filtering keep a grid's horizontal scroll position, and sorting keeps its
  column widths.
- The connection tree's scrollbar appears only while scrolling and no longer overlaps the divider.
- Editors without line numbers no longer reserve a blank fold gutter.

### Fixed

- Clicking a Redis namespace in the tree no longer closes the app.
- Saving a string key reads the editor's current text and confirms with a Saved toast.
- Only the current Redis namespace stays highlighted, so a previously filtered one is cleared.

## [0.1.4] - 2026-11-01

### Added

- Redis connections (Standalone, Sentinel and Cluster): keys browsed by namespace, each with its
  type, TTL, memory and value preview and its own page (RAW/JSON for strings, editable tables for
  collections), plus New Key, Set TTL, Delete and Rename.
- Sync picks the source and target schema on SQL Server and PostgreSQL.

### Changed

- General turns TLS/SSL and tunnels on with switches, and their pages appear only then.
- The grid's field-layout button is named Fields (it was Filter).
- The mouse wheel pans the icon-grid object lists horizontally.
- The pager fields accept typing, paste and IME, and Up/Down steps the record limit by 100.
- Import continues past a failed row, and Backups in the tree expands to its files.
- The changelog in About, the sync log and error dialogs can be selected and copied.

### Fixed

- Right-clicking a saved query or a backup in the tree no longer closes the app.
- Closing a database closes its tabs, and the object list follows the tree's selection.
- A cell edit saved on leaving the field confirms it.
- The filter panel and the connection tree keep in step with the active view.
- Ctrl+clicking a cell out of Select All keeps the rest of the selection.
- Long backup names show in full in the icon grid.

## [0.1.3] - 2026-10-28

### Added

- MySQL connections gain an optional StarRocks compatibility mode (Advanced → Compatibility mode):
  browsing, paging and editing work, and unsupported features (Users, Functions, table designer,
  Backup/Restore) are hidden while it is on.
- Export Results in the query toolbar exports one or several result sets; several results become
  worksheets in one `.xlsx` workbook.
- Exporting a table grid offers all records or the current page's filtered, sorted rows.

### Changed

- With Restore on startup off, connections, databases and groups start collapsed.
- The backup dialog enables Save only after the name or the selected objects change.

### Fixed

- The filter panel and the applied WHERE clause stay in sync, so the column shown is the one used.
- MySQL TIMESTAMP columns show the server's time instead of raw bytes.

## [0.1.2] - 2026-10-26

### Added

- The table designer selects fields like the data grid: drag or Shift extends a range, Ctrl toggles
  cells, Ctrl+A selects all, a click on the row header selects whole rows, and Ctrl+C copies the
  selection.

### Changed

- The data grid's right-click menu no longer offers "Insert Row".
- Delete, Move Up and Move Down in the table designer act on every selected field row.

### Fixed

- Reordering a table's fields in the designer is saved instead of reported as no changes.
- Clicking a main tab clears that list's search, so the list shows every object again; "Keep the
  object search" now only covers database and connection switches.
- Backup: Delete, Restore and Extract act on the selected row in the current database, so a
  same-named file in another database is never targeted.
- Backup: the elapsed time keeps counting during a long run.
- Backup: a finished run selects the file it just wrote, and pasting a file keeps the list
  selection.
- Pasting copied records keeps their `NULL` values, so numeric columns save instead of failing with
  an incorrect-value error.
- Saving a table's edits confirms success, and Save / Ctrl+S reports when there is nothing to save.
- Refreshing a table confirms that it finished.
- Deleting records from the data grid's right-click menu no longer closes the app.

## [0.1.1] - 2026-10-22

### Added

- The Russian interface, with its own changelog
  ([#22](https://github.com/yisier/rustgrid/pull/22)).
- Options → General: "Single-click mode" opens connections, databases and tables with one click
  ([#14](https://github.com/yisier/rustgrid/issues/14)).
- Options → About reads a new version's notes in the interface language.

### Changed

- Every window uses the same title bar with the platform's own window buttons
  ([#21](https://github.com/yisier/rustgrid/issues/21)).

### Fixed

- MySQL 5.7 and other servers without `GENERATION_EXPRESSION` no longer break the table designer and
  structure sync with error 1054 ([#20](https://github.com/yisier/rustgrid/issues/20)).
- Clicking the Tables or Views category no longer makes the object list jump and re-lay-out
  ([#23](https://github.com/yisier/rustgrid/issues/23)).
- Long Russian labels no longer clip the sync controls.
- The Chinese connection tree shows its category names in Chinese again instead of English.
- Closing a window with unsaved work always asks first, including Alt+F4.

## [0.1.0] - 2026-10-21

### Added

- The Sync main tab (after Backup): compare a source database with a target — across engines too —
  and apply structure, data, both or a full copy, with per-table status, the row-level diff, a SQL
  preview, a run log and saved configurations.
- The table designer adds PostgreSQL's exclusion constraints and rewrite rules, triggers, and
  MySQL/MariaDB partitioning, and edits PostgreSQL identity columns (generation, start, increment).
- The designer suggests the common defaults that suit the selected column's type, and its field grid
  moves like the table grid (arrows, Tab, Enter/F2).
- Empty and Truncate act on every selected table at once.

### Fixed

- PostgreSQL: query results show their result sets again
  ([#12](https://github.com/yisier/rustgrid/issues/12)) and the table designer completes
  ([#15](https://github.com/yisier/rustgrid/issues/15)).
- PostgreSQL: ORDER BY keeps the column's native type instead of sorting numbers and dates as text.
- Search and filter placeholders follow a UI language change
  ([#19](https://github.com/yisier/rustgrid/issues/19)).
- Loading a grid page no longer pushes the rows down and back up.
- A menu opened from the pointer appears under it, the connection tree's group rename field accepts
  typing again, and the object list repaints as soon as the theme changes.
- Long labels wrap in the Options window and the sync options popup.

## [0.0.15] - 2026-10-19

### Added

- The detail lists sort: click a column header to order by it, click again to reverse — on Tables,
  Views, Functions, Users, Backup and the saved queries.
- Options → Editor: "Ctrl + mouse wheel resizes the font", on by default — hold Ctrl and scroll over
  a query editor to zoom it in or out.
- Options → General: "Restore on startup", on by default — the query tabs, connections, open
  databases and table tabs of the last run come back.
- The query result tabs page with ← / → when the result sets do not all fit.

### Changed

- Every detail list is more compact (28px rows), so more rows fit in the pane.
- Options → General: the object-search switch is now "Keep the object search", on by default, and
  each list keeps its own text — a table search no longer filters views, functions or queries.
- The Editor settings (font, size, Show Line Numbers, Word Wrap) reach the editors that are already
  open, instead of only the tabs opened afterwards.

## [0.0.14] - 2026-10-18

### Added

- Options → Shortcuts: every shortcut is a command you can rebind — search the list, click a field and
  press the new keys, ↺ restores its default, ✕ removes it, and a conflict is flagged on both rows.
- The connection tree and the object list work from the keyboard: arrows, Page Up / Page Down,
  Home / End, ← / → to collapse and expand, Enter, F2, and typing a name jumps to it.
- Tabs: Ctrl+Q opens a query, Ctrl+W closes the tab, Ctrl+Tab / Ctrl+Shift+Tab walk them in the tab
  bar's order, and the tab menu shows each action's shortcut.
- The table grid moves like a spreadsheet (arrows, Page Up / Page Down, Home / End, Ctrl+Home /
  Ctrl+End, Tab, Shift extends), F5 reloads in place, and F2 opens a value editor under the grid.
- The query editor: Ctrl+K or Ctrl+/ toggles a comment, Ctrl+D duplicates, Ctrl+T swaps lines,
  Alt+↑ / Alt+↓ move them, and Format SQL is undoable.
- Queries run statement by statement on one connection: each keeps its own result, error and time,
  and the Info tab logs them with the failing statement marked.
- A MySQL dump with `DELIMITER` and `CREATE PROCEDURE` bodies runs as it does in the mysql client.
- The next start reopens the query tabs (with unsaved text), the connections, the open databases and
  the table tabs that were open.
- Options → General: the statement limit per run, stopping at the first error, and keeping the object
  search across tabs; right-click a setting to copy its name or path.

### Changed

- Comments follow Navicat: `--`, `//`, `#` (MySQL) and an unclosed `/*` comment out the rest of the
  line with or without a space, and what looks commented out is never sent to the server.
- Completion offers the statement's own columns and aliases first where a column is expected.
- Clicking a cell that is already selected edits it; ← / → inside a cell stay there.
- Close Other Tabs and Close All are on Ctrl+Alt+W and Ctrl+Shift+W, rebindable like every command.

### Fixed

- A `DELIMITER GO` no longer ends a statement inside a word such as `CATEGORY`.
- `END$$` ends a statement, so a routine written without a space before its delimiter splits.

## [0.0.13] - 2026-10-16

### Added

- Each engine's designer shows its own shape: SQL Server gets Collation / Sparse, Size / Scale / Computed
  and Unique Keys / Checks tabs; SQLite, PostgreSQL and Oracle drop the pages they lack.
- SQL Server's designer edits unique constraints and check constraints as well.
- The index field editor is Navicat's field list: tick the fields, drag them into order, set Sort / Prefix.
- The designer's fields grid navigates with Tab / Shift+Tab, and its Type drop-down works from the keyboard.
- SQL Preview panes are selectable and copyable — the designer's, the user window's and Object Privileges'.

### Changed

- An index column carries its own options (`DESC`, MySQL's prefix) and round-trips them.
- The Fields / Referenced Fields cells are drop-downs: click the cell, no "..." button.
- The designer's field details, field list and Options page are no longer MySQL-shaped on every engine.
- The light palette reads like Navicat's: white chrome and visible separators instead of grey fills.
- The Indexes grid lists secondary indexes only; the primary key is managed from the Fields tab.
- The strip in front of the first field is narrower, and the designer's labels share one left edge.
- Index Type shows the engine's own type text; Index Method appears only where the engine has more than one.
- The designer's Triggers tab is gone — it could only ever show an empty grid.

### Fixed

- The designer's grids scroll with the mouse wheel.
- Auto Increment appears only on the types an engine accepts, never as a dead control.
- Saving a table's structure reports success and closes the open cell editor; a save with nothing to change
  says so.
- A changed index survives Save on every engine.
- Adding a field, unique key or check starts unnamed, scrolled into view and ready to type.
- The index field editor no longer opens off-screen, and its Index Type column is no longer clipped.
- A new table's SQL Preview works before the table has a name.

## [0.0.12] - 2026-10-15

### Added

- **Changelog** in Options → About: once a check has found a newer release, the panel shows that
  version's notes — what installing would bring, in the UI's own language — and stays off the page
  entirely while this build already is the newest release. The repository keeps its changelog in
  English and Chinese, and the release job publishes each version's section as the release notes
  (it fails when a version's section is missing).
- SQL completion matches loosely: a candidate is found by its exact name, a prefix, anything inside
  it or a subsequence of it, with the closest matches leading; the tables lead right after `FROM` /
  `JOIN` / `INTO` / `UPDATE` / `TABLE`, and the everyday keywords (in their most-typed order) come
  before the rest of the language. `Tab` accepts the highlighted candidate, and still indents when
  no popup is open.
- The query editor's run keystrokes are configurable in Options → **Shortcuts**: click a field, press
  the combination, and OK applies it (Default restores Navicat's Ctrl+R / Ctrl+Shift+R). Ctrl+R runs
  the whole editor, Ctrl+Shift+R only the selection, and Ctrl+Enter stays an alias for running.

### Fixed

- Grid cells and headers have 6px of horizontal padding, so a value no longer sits flush against the
  previous column's divider and its text (issue #5).
- The MySQL account editor lists a database the account only holds an entry for
  (`GRANT USAGE ON db.* WITH GRANT OPTION`), which Navicat and `SHOW DATABASES` report as well.
- **Close Connection** closes that connection's account window and Object Privileges window with it
  and drops the Users list, so no window is left editing an account over a dead connection.

## [0.0.11] - 2026-10-15

### Added

- Grid **Field Filter** popup: hide, reorder (drag handle) and search fields, with Reset /
  Select All / Invert; edits land on a draft and only OK applies them, and the layout is remembered
  per connection / database / table.
- Field comments and data types in the grid header, controlled by the new **Data** page of the
  Options window (Show field comments / Show field types, both off by default).

### Fixed

- Field Filter now applies the draft only on OK (Cancel / click-away discards), uses one state-aware
  icon, opens a taller popup, and Invert never hides the last visible field.
- The tree's **Refresh** re-fetches the open database's tables and routines, so external changes
  show up.
- Run SQL File releases its pinned session inside the Tokio runtime instead of crashing when a
  script finishes.
- Read-only errors and SQL text are selectable/copyable; a submenu flyout closes when the pointer
  leaves it; filter and tree interaction polish; an empty grid renders as a full empty table.

## [0.0.10] - 2026-10-14

### Added

- Connection tree multi-select, drag-and-drop into groups, and **Import Connections**
  (RustGrid / Navicat / DBX) plus **Export Connections** in the connection menus.
- macOS ships a `.app` bundle with a Dock icon, and the updater swaps the bundle as one.

### Fixed

- The grid keeps its selection while the scrollbar thumb is dragged.
- Search placeholders retranslate when the language changes.
- Docs: added the README screenshot grid.

## [0.0.9] - 2026-10-13

### Fixed

- Grid cursor-wheel scrolling, single-line cells, backup pause, and multi-row delete.

## [0.0.8] - 2026-10-13

### Added

- Per-connection environment colour (Red / Yellow / Green) that paints the connection node and its whole
  subtree in the tree, plus every tab of that connection.

### Fixed

- The account editor requires a new password when the authentication plugin changes.

## [0.0.7] - 2026-10-12

### Changed

- Upgraded gpui-kit to 0.7.3 and adopted its new components.

### Fixed

- The custom titlebar stays clear of the macOS window buttons.

## [0.0.6] - 2026-10-12

### Added

- Per-engine connection pages and engine-specific options (General / TLS / Tunnel/Proxy / Advanced), driven by the
  driver descriptor.
- Dump SQL file and Run SQL File, with one pinned session per script and a live log box.
- Connection groups (nested, rename, delete, drag-reorder) and multi-row table delete.
- Database dump/run SQL file, schema double-click, and dialog / log fixes.

### Fixed

- Connection type stays directly above the field it controls; the dump repeats the INSERT header on
  every batch; Copy Log placement; record counts in the run log.

## [0.0.5] - 2026-10-10

### Fixed

- Keep the tree selection when switching main tabs, gate schema objects, and widen the filter dropdown.
- PostgreSQL: decode `"char"` catalog columns as text.

## [0.0.4] - 2026-10-10

### Added

- Live download progress for the self-updater.

### Fixed

- Schema gating, cleaner chrome, and arrow-key cell navigation.
- Grid paste into new rows, backup dialog polish, and the search input.

## [0.0.3] - 2026-10-09

### Added

- MySQL **Advanced** section for SSL / REQUIRE in the account editor.

### Changed

- UX overhaul and a new app icon; table-designer edit fix.

### Fixed

- Decode the unsigned `password_lifetime` column; backup profile rename; only show the applicable
  schema action.

## [0.0.2] - 2026-10-09

### Added

- Engine-aware account and privilege management: SQL Server user mapping, securables and full login
  attributes, and `WITH GRANT OPTION` for server privileges.
- Open / close a schema in the tree and highlight the open schema.

### Fixed

- Guarded `CREATE USER` and server-scope grants run in `master`; server-securables matrix alignment
  and grant/deny cycling; column overlap in the server privileges grid.

## [0.0.1] - 2026-10-08

First release.

### Added

- Cargo workspace scaffold: engine-agnostic `rustgrid-core`, a MySQL driver, the config store and
  the GPUI application; licensed under Apache-2.0.
- Connection management (create / edit / delete, connect, password prompt, encrypted secrets) and
  database management (charset / collation).
- Tables and views with a paginated, editable grid — inserts, multi-range Excel-like selection,
  sorting, a filter builder, resizable columns and a sum of the selected numeric cells.
- SQL editor with syntax highlighting, keyword/table completion, Beautify SQL, Explain, saved named
  queries, multi-result tabs, and an Extract SQL window.
- Backup / restore with RustGrid's own `.rgbak` container, and the import / export wizards
  (Excel / CSV / TXT / `.xlsx` / `.sql`).
- User and privilege management, stored-routine and view designers, and a unified Explorer-style
  list interaction shared by every list page.
- Drivers: MySQL / MariaDB, SQLite, SQL Server, PostgreSQL, Oracle, and a runtime-loaded generic
  ODBC engine (DB2, Dameng, ...).
- gpui-kit / shadcn chrome with light, dark and system themes, in English and 简体中文.
- Portable GitHub Releases builds with a self-updater.

[0.0.11]: https://github.com/yisier/rustgrid/releases/tag/v0.0.11
[0.0.10]: https://github.com/yisier/rustgrid/releases/tag/v0.0.10
[0.0.9]: https://github.com/yisier/rustgrid/releases/tag/v0.0.9
[0.0.8]: https://github.com/yisier/rustgrid/releases/tag/v0.0.8
[0.0.7]: https://github.com/yisier/rustgrid/releases/tag/v0.0.7
[0.0.6]: https://github.com/yisier/rustgrid/releases/tag/v0.0.6
[0.0.5]: https://github.com/yisier/rustgrid/releases/tag/v0.0.5
[0.0.4]: https://github.com/yisier/rustgrid/releases/tag/v0.0.4
[0.0.3]: https://github.com/yisier/rustgrid/releases/tag/v0.0.3
[0.0.2]: https://github.com/yisier/rustgrid/releases/tag/v0.0.2
[0.0.1]: https://github.com/yisier/rustgrid/releases/tag/v0.0.1
