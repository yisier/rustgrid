# AGENTS.md

RustGrid is a Navicat-style database GUI (MySQL/MariaDB, SQLite/SQLCipher, SQL Server,
PostgreSQL, Oracle, ClickHouse, Redis, MongoDB; generic ODBC for DB2, Dameng, ...) built in
Rust 2024 + GPUI (`gpui-kit` on `gpui-fast`) for Windows/macOS/Linux.
**Extensibility is a first-class requirement** (engine behavior stays in driver crates/specs,
never in UI code) and **small install size is a hard requirement**.

## Workspace map

- Root `Cargo.toml` owns every version under `[workspace.dependencies]` (members use
  `dep.workspace = true`); `Cargo.lock` is committed. Edition 2024, MSRV 1.100, stable toolchain,
  rustfmt max_width 100. Changelogs: `CHANGELOG.md` (English), `CHANGELOG_zh.md`,
  `CHANGELOG_ru.md`. `site/` is the
  website; `packaging/macos/` builds the `.app`; `.github/workflows/release.yml` builds and
  UPX-packs release archives (not macOS); `tools/` holds `fxc-shim`, `rgbench` (workspace member,
  `harness` profile), and test proxies/labs.
- `crates/rustgrid-core` — engine-agnostic traits/models (`Driver`/`Connection`, `CellValue`,
  `ConnectionProfile`, `FilterNode`, `Error`, `DriverRegistry`/`DriverSource`,
  `DriverCapability`, `ConnectionFormSpec`, `TableDesignerSpec`, spatial, sequences, sync,
  scripts). **No sqlx / GPUI / OS deps.**
- `crates/rustgrid-config` — OS config dir + migrations: `connections.json`, `settings.json`,
  `queries.json`, `backups.json`, `transfers.json`, `databases.json`, `session.json`,
  `workspaces.json` (versioned workspace registry),
  `data-dir.json`, encrypted `secrets.json` + `secret.key` (XChaCha20-Poly1305 keyed by profile
  id; passwords never in profile). `transfer.rs` imports/exports connections (`.rgc` with groups,
  Navicat `.ncx`, DBX `.json`, DataGrip clipboard/`dataSources.xml`). `RUSTGRID_CONFIG_DIR`
  overrides the config dir (tests/portable).
- `rustgrid-backup` (`.rgbak`: zstd chunks + JSON manifest), `rustgrid-export` (`.xlsx` via
  rust_xlsxwriter, `.csv`, `.sql`, `.txt`), `rustgrid-import` (calamine workbooks, built-in RFC
  4180 CSV/TXT with GB18030 fallback + delimiter detect, `infer_columns`, `dtparse` day-first).
- Driver crates: `rustgrid-mysql` (MySQL + MariaDB; `engine.rs` dialect data),
  `rustgrid-sqlite` (SQLite + SQLCipher), `rustgrid-sqlserver` (tiberius + bb8),
  `rustgrid-postgresql` (sqlx postgres, pool per database), `rustgrid-oracle` (oracledb),
  `rustgrid-clickhouse` (HTTP client), `rustgrid-redis` (redis-rs, RESP2), `rustgrid-mongodb`
  (official driver), `rustgrid-odbc` (default app feature `driver-odbc`, runtime ODBC manager),
  `rustgrid-tunnel` (shared SSH/SOCKS5/HTTP used by network drivers).
- Application MCP (`docs/mcp.md`, `app/mcp/`): `rustgrid-server bridge`/`mcp` carry framed requests
  over a private Unix socket; the app serves them with rmcp. Resolve connections only through
  `agent_connection` (per-connection `allow_ai_agents`), run SQL only through `start_agent_run` (it
  uses `run_query`), and answer approvals by run id. `access.rs` errs toward asking: extend its
  function list, never its trust in the parser. One SSH bridge per host account
  (`bridge.rs`); its agents only see connections of that host (`agent_may_use`). A new bridge takes
  the socket over; the replaced one does not reconnect. `read_frame` is not cancel safe.
- `rustgrid-remote` + `rustgrid-server` — run a connection's driver on a Linux host over SSH
  (`docs/remote-ssh.md`): protocol, `Connection` proxy, server loop; the headless binary is a
  static musl build without ODBC.
- `vendor/*` — patched crates via `[patch.crates-io]`: `sqlx-mysql` (middleware fixes: no
  `CLIENT_DEPRECATE_EOF`, `select_database`, `server_version_string`), `libsqlite3-sys`
  (SQLCipher + libtomcrypt, no OpenSSL/Perl), `oracledb`/`tiberius` (rustls `ring`, no aws-lc),
  `image`/`moxcms` (drop unused codecs, stub colour stack), `mongodb` 3.10.2 (MongoDB 3.6 floor +
  pre-4.4 SCRAM round). Each has `RUSTGRID_PATCHES.md`; don't unpatch casually or edit
  `~/.cargo/registry`.
- `crates/rustgrid-app` — binary `RustGrid`. `src/app/` splits views by feature; new view code
  goes in its submodule, **not** `src/app/mod.rs` (`AppView` state, `Render`, tests).
  `src/app/ui/` owns shared chrome + gpui-kit wrappers. Child `Entity` views use
  `WeakEntity<AppView>` + `notify_*`: `ObjectPane`, `TabBar`, `TreePane`, and one `GridView` per
  grid (owns `GridState`). Other files: `src/main.rs`, `session.rs`, `form.rs`, `theme.rs`,
  `assets.rs`, `runtime.rs` (tokio bridge), `sql.rs`, `list_select.rs`, `win_resize.rs`,
  `dock_icon.rs`; locales `locales/{en,zh-CN,zh-TW,ja,ko,ru}.yml`.

## Commands, build & releases

- **After every code change always run `cargo fmt --all` then `cargo build` before finishing.**
  Iterate with `cargo check -p rustgrid-app` / `cargo check --workspace`; test with
  `cargo test --workspace`; lint with `cargo clippy --workspace --all-targets -- -D warnings`;
  run with `cargo run -p rustgrid-app` (binary `RustGrid`). ODBC is a default app feature
  (`--no-default-features` disables it; no build-time ODBC dependency).
- **Windows (this machine)**: no MSVC linker — prepend `RUSTUP_TOOLCHAIN=stable-x86_64-pc-windows-gnu`,
  `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=gcc`, `CC=gcc` (MinGW gcc on PATH; binary at
  `target/debug/RustGrid.exe`). Local gitignored `.cargo/config.toml` caps parallel jobs and sets
  `GPUI_FXC_PATH` to the gitignored shim `fxc.exe` (build once
  `gcc -O2 -o fxc.exe tools/fxc-shim/fxc.c -lkernel32`; track only `fxc.c`). Every Windows window
  build needs it (`gpui-fast-d3d11` compiles HLSL in all profiles); `relative = true` resolves
  from the repo root, and after changing it run `cargo clean -p gpui-fast-d3d11`.
- No `DATABASE_URL`/sqlx offline cache: use runtime `sqlx::query` (never `query!`; don't enable
  sqlx `macros`). sqlx 0.9 takes `&'static str`: wrap dynamic SQL in
  `sqlx::query(sqlx::AssertSqlSafe(sql))` / `raw_sql(AssertSqlSafe(...))`; quote identifiers, bind
  values. MySQL DDL must use `sqlx::raw_sql(...).execute` (prepared statements -> error 1295).
- Ignored live tests (`cargo test -p <crate> -- --ignored`) read env vars: MySQL/MariaDB
  (`rustgrid-mysql`, `rustgrid-app` `live_mariadb`/`live_routine`): `RUSTGRID_MYSQL_PASSWORD`
  (+ `_HOST/_PORT/_USER/_DATABASE/_TLS`); PostgreSQL: `RUSTGRID_PG_*`; Oracle:
  `RUSTGRID_ORACLE_*` (+ `_SERVICE`/`_SID`); SQL Server: `RUSTGRID_SQLSERVER_*`; ClickHouse:
  `RUSTGRID_CLICKHOUSE_*`; Redis: `RUSTGRID_REDIS_*`; MongoDB: `RUSTGRID_MONGODB_*` or
  `RUSTGRID_MONGODB_AUTH=none`; ODBC: `RUSTGRID_ODBC_CONNECTION_STRING`; Dameng
  (`rustgrid-odbc/tests/live_dameng*`): `RUSTGRID_DAMENG_*` + `DM_HOME`; MySQL-compatible:
  `RUSTGRID_OCEANBASE_*`, `RUSTGRID_STARROCKS_*`, `RUSTGRID_UDAL_*` (see test files). The
  `*_PASSWORD` variable is the trigger; host/port/user/database defaults live in each test.
- **This repository is a fork that publishes itself**: every merge into `main` that is not
  docs-only runs `release.yml`, which tests, builds and publishes `<workspace version>-fork.<run
  number>` as the latest release. `develop` integrates the feature branches and publishes nothing:
  `ci.yml` checks it and every pull request. Merge it into `main` with a merge commit (a squash
  loses the release notes). A manual `release.yml` run on `develop` only builds the archives. The app updates only from there (`update.rs`), never from the
  original project. The number is written on the runners only (`tools/release/set-version.mjs`).
- **Never bump the workspace version, tag or publish by hand**: it follows the original project and
  changes only when its releases are merged. It must keep growing, or installed copies stop seeing
  updates. `changelog.rs` fails unless `CHANGELOG.md` and `CHANGELOG_zh.md` document it.
  `CHANGELOG.md` must be English throughout (CJK fails a test). Release notes come from the
  `feat`/`fix`/`perf` commit subjects since the previous release (`tools/release/release-notes.sh`), so
  write those for users. 更新日志 (Options → About) shows the *newer* release's section, never this
  build's own, and hides the section while this build is newest.
- Dependencies: don't reinvent the wheel; prefer mature, small crates. SQL work uses
  `sqlparser`/`sqlformat` (no custom lexer/formatter). Use gpui-kit components; genuinely
  missing widgets go under `src/app/ui/` with upstream Apache-2.0 attribution. Release profile:
  `lto`, `strip`, `opt-level = "z"`, `codegen-units = 1`, `panic = "abort"`; Windows/Linux UPX
  `--best` (not `--lzma`), macOS not UPX-packed; one TLS provider (`rustls` `ring`); enable only
  needed sqlx/redis/clickhouse features.

## Architecture & extensibility

- UI depends only on `rustgrid_core::{Driver, Connection}` and core models — never
  `sqlx::MySql*`, engine ids, or raw SQL. Driver loading uses `DriverRegistry` + `DriverSource`.
  Drivers return raw server messages or structured errors (e.g. MongoDB anonymous connection ->
  `Error::AuthenticationRequired`); **never write UI sentences in a driver crate**.
- **Connection form spec** (`DriverDescriptor::connection_form`): `home`
  (`Network`/`File`/`Odbc`), `tabs` (`Databases`/`Tls`/`Tunnel`/`Advanced`), `labels` renames/hides
  standard fields (`visible_when`), `options` (`ConnectionFieldSpec` stored in
  `profile.options`, i18n `label_key`/`hint_key`, `ConnectionFieldKind`, page, `visible_when`,
  rendered before 记住密码), `advanced` gates standard advanced fields, `optional_fields` drops
  the `*` (Redis blank user = password-only AUTH/`default`). TLS/tunnel tabs appear only while
  their switches are on; options round-trip without migrating `connections.json`. ODBC keeps only
  the plain form (no TLS/tunnel/advanced). `Driver::default_username` seeds new forms
  (`root`/`postgres`/`sa`/empty).
- **Connection strings** (`rustgrid_config::connection_string`, dialog in
  `app/connection_string.rs`): parsing never touches the UI and reports what it did not apply in
  `ignored`; errors must not repeat the pasted text (it holds a password). A new form switches to
  the string's engine, a saved connection never does. ODBC keeps its own raw field.
- **Remote server** (`ConnectionOptions::remote`): app code opens connections with
  `rustgrid_remote::connect`, never `driver.connect` directly, or remote profiles would silently
  run locally. A new `Connection` method (defaulted ones too) must be added to
  `rustgrid-remote`'s `client.rs` and `server.rs` (`every_trait_method_is_forwarded` fails
  otherwise) and its models need serde derives. Synchronous trait methods block the caller for a
  round trip (5 s cap, cached until the next async call), so keep them pure and cheap. Lost links
  fail running calls and the next async call reconnects; nothing is retried. The SSH secret is
  `serde(skip)`: it lives in `secrets.json` under `<profile id>#ssh` and never reaches the server.
  `rustgrid_tunnel::remote` drives the system `ssh` once per connection; its script must stay one
  line without `'`, `\` or `!`. For `ssh -o`, the first value given wins. Server stdout carries only
  protocol bytes. App and server versions must match exactly.
- **Database filter** (`ConnectionOptions::visible_databases`, empty = all): 数据库 page has
  使用自定义数据库列表, search/仅看已选/全选/清空, manual 库名 box (unmatched entries badged
  未在服务端找到), `ConnectionForm::custom_databases` held in memory while off. Tree applies via
  `tree.rs::resolve_visible_databases`: matched keep server order, manual appended, configured
  list is a fallback **only when the server refused listing** (`Error::Query`/`Other`) — never
  invent rows for unreachable/rejected connections. A filter-only save reloads the tree DB list
  without reconnecting; `db_create`/`db_drop` keep list in sync; picker renders at most
  `FORM_DB_RENDER_LIMIT` rows/frame (search reaches the rest; 全选/清空 act on filtered rows).
- **Table designer spec** (`Driver::table_designer_for`, defaulting to descriptor; generic ODBC
  overrides to pick Dameng — never match engine ids): `tabs`, `column_options` (`Default`,
  `EnumValues`, `Collation`, `IdentityGeneration`, `IdentityStart/Increment`, ...),
  `field_columns` (Length/Size, Decimals/Scale, Generated/Computed share cells; `Default` cell
  hidden when Options → 表格 → 展示默认值 (`designer_show_defaults`, on) is off, then detail-panel
  默认 row shows; active Default cell carries 常用默认值 chevron), `option_fields`,
  `default_suggestions` (filtered by `DefaultSuggestion::applies`), `length_default` (255 for
  empty/0 string length, MySQL/MariaDB + Oracle), `on_update` (verbatim in `ColumnDef::extra`,
  MySQL temporal only; dropped when type leaves temporal), ENUM/SET members edited as quoted list
  in `ColumnDef::length` (save rejects empty/duplicates). Only controls the engine's DDL honors
  are listed; char-set/collation catalogs load only when `needs_option_catalogs`.
  `AutoIncrementRule::change_existing`: SQL Server true (identity save rebuilds table), Dameng
  false. `ColumnDef` carries `sparse` etc.; `TableSchema` carries SQL Server-only
  `unique_keys`/`checks`.
- **Designer behavior traps**: selection mirrors table grid (`CellSelection`/`CellRange`; click
  selects, second click/double-click/Enter/F2 edits, drags never edit). Tab/Shift+Tab must be a
  keymap binding (element `on_key_down` never sees Tab), walking `field_cell_chain` then falling
  through to focus chain; check-box/detail values are `FieldCell::Flag` stops. Keymap commands:
  `designer.find/insert_row/delete_rows/move_up/move_down/details`; Down on last field appends a
  row (Up removes still-unnamed); inside an editor Up/Down commit+move, Enter commits and stays,
  Esc restores. Multi-row ops act on all selected rows; TSV copy/paste + typing over a range
  writes cells; duplicate drops key/auto-increment/identity, unique names (`pasted_columns`).
  Invalid/repeated names are underlined (`invalid_field_names`) and block save. Undo stack
  (`undo_stack`, `DESIGN_UNDO_LIMIT`) snapshots before each mutation; 撤销/Ctrl+Z/Esc over grid
  restore and re-evaluate `dirty`. 保存/Ctrl+S is the only write and reloads schema, clearing
  `changed_field_rows` highlights (`cell_edit_bg`; moved fields not highlighted). Index grid
  lists secondary indexes only — PK entry is pushed last (`push_primary_index_last`) so
  `index_row_count` stays aligned with scroll extent/insert position; 索引 cell opens
  `IndexFieldsDraft` (draft until 确定; engine `index_columns`: `Sort`, MySQL `PrefixLength`).
  List cells use `design_picker_cell` + per-row `DesignPickerAnchors`. 类型 cell is an editable
  combo (unmatched text accepted verbatim, plain `base(params)` split into type + 长度/小数, blur
  commits via `finish_type_edit`). All designer grids use
  `TableDesignView::render_grid_scaffold`: `uniform_list` has no wheel handler, so a capture
  canvas moves selection via `scroll_to_item`; never set scroll offsets directly
  (`design_scroll_extent` from row count).
- **i18n**: all user-facing strings via `t!`; add new keys to **all six** locale files
  (`en`, `zh-CN`, `zh-TW`, `ja`, `ko`, `ru`). `t!` returns `Cow` — `.to_string()` before gpui.
- **Keymap**: every user-facing shortcut is a `keymap::Command` in `src/app/keymap.rs` (id in
  `settings.json`, label, group, context, defaults) — never a bare `KeyBinding`. Contexts:
  `PAGE_CONTEXT` (F5 `general.refresh_page`, deeper `grid.refresh` wins), `QUERY_EDITOR_CONTEXT`
  (Ctrl/Cmd+S), `ROW_FORM_CONTEXT` (`form.save`), `TableDesigner`, `GridStatus`,
  `QUERY_LIST_CONTEXT`. Every list page offers 刷新 in toolbar and context menu.
- **SQL text is lexed once** in `src/app/sql_lex.rs` (highlighting, comments `--`/`//`/`#` on
  MySQL, unclosed `/*` to end, DDL rewrite, MySQL script split with `DELIMITER`). Completion
  sets explicit `CompletionTextEdit::Edit` on every item anchored at
  `SqlCompletionContext::prefix_start..caret` (gpui otherwise replaces after the trigger
  keystroke). Schema-aware SQL completion keeps object names schema-qualified; local parser
  diagnostics are advisory, debounced, and never block execution. Unknown-object warnings require
  a fully loaded schema/table catalog and never trigger their own database query.
- **Config**: always `rustgrid_config::ConfigStore`; bump the matching `*_VERSION` and extend
  `migrate()` on schema changes. Secrets only in encrypted `secrets.json`/`secret.key`. Keymap
  overrides, grid field layouts, colours/remarks, group tree, UI state live in `settings.json`.
- **Async bridge**: gpui's executor is not tokio. Run DB futures via `Runtime::spawn` inside
  `cx.spawn` and await the handle (direct sqlx awaits panic). Never drop a pooled connection/session
  on gpui's thread — release it on the tokio runtime (see `runsql.rs::ScriptSessionGuard`). A
  driver pinning a `ScriptSession` must override `ScriptSession::execute_many`; the default
  forwards to `execute`, which drops rows for Run SQL File (PostgreSQL result tabs vanished).
  Blocking libraries (calamine) run through `Runtime::spawn_blocking`; sync `rfd` pickers crash
  inside gpui handling — use `rfd::AsyncFileDialog` from a gpui task, and separate windows for
  wizards.
- **Window lifecycle**: main window opens with `gpui_kit::open_window` and is wrapped in
  `Root::new(view, window, cx)` (`window.open_dialog` panics otherwise). OS-window tasks are
  stored via `mod.rs::store_opened_window` (builder `'static`; dropping the task cancels the
  window). On macOS `main.rs::application()` uses `gpui::Application::new_inaccessible` because
  GPUI's accesskit subclassing crashes AppKit Touch Bar KVO on window close (zed#64819 /
  gpui-kit#3192, no fix in `gpui-fast` 0.1.22); VoiceOver is the trade-off. Remove that arm once
  gpui-fast ships the fix.

## UI conventions

- **Look**: shadcn/ui chrome on Navicat layout (34px titlebar, menu, toolbar, tree left, content
  right). Draw titles via `src/app/ui/titlebar.rs` / `ui::window_options(title)` (transparent
  titlebar, `app_owns_titlebar_drag`) and report `WINDOW_APP_ID` (`"RustGrid"`) in
  `WindowOptions::app_id`. Kit draws window controls itself — no app-drawn buttons. Main
  window's theme/GitHub/update/settings cluster must stay in `ui::action_cluster` (occludes the
  kit drag hitbox or Windows returns `HTCAPTION` and clicks fail). Close goes through platform
  path + `Window::on_window_should_close` (main window unsaved-work confirmation lives there).
- **Window corners**: `Theme::window_radius` comes from `main.rs`; GPUI clips rectangularly, so
  every window root and bottom-edge footer that paints its own background rounds with
  `ui::window_radii(window, cx)` (e.g. `*_window_contents`, status bar, Options/account/
  privileges/backup/sync footers).
- **gpui-kit first**: use kit components (`Button`, `checkbox`, `Dialog`, `Input`, `Combobox`,
  `Scrollbar`, `Tab`, `Table`, `Theme`) before hand-drawing. Shared chrome lives in
  `src/app/ui/`. `ui::TextInput`/`ui::ComboBox` wrap kit state and create it lazily on first
  `render` (kit states need `&mut Window`); never use `InputState`/`ComboboxState` directly in
  feature code. `ui::TextInput` is kit `Size::Small`, no focus ring, 12.5px; in-place editors
  pass `TextInputOptions { bare: true, .. }`; dropdowns are compact `Size::XSmall` (search +
  right check). Dialog controls stay compact (~24px buttons).
- **Dialogs are `Root`-managed**: `AppView` holds dialog state (`form`, `db_dialog`,
  `password_prompt`, `error_dialog`, `delete_confirm`, `options_open`, ...) mapped by
  `dialogs.rs::sync_dialog` to `DialogKind` -> `window.open_dialog(...)`; bodies rebuild each
  render via `Entity<AppView>::update`; centered, not draggable. No hand-drawn overlay dialogs.
- **Popups**: any hand-built floating surface uses `ui::popup_panel(theme)` (absolute +
  `.occlude()` + face/shadow). GPUI sends `ScrollEvent` to every scrollable hitbox under the
  cursor, so without `BlockMouse` occlusion a popup scrolls the pane behind it. Context/tab menus
  are kit `PopupMenu` entities kept by `AppView` (`sync_context_menu`/`sync_tab_menu`) painted
  via `ui::popup_menu_layer` with `deferred(anchored().position(pointer)...)` +
  `Deferred::beyond_window()` — never rebuild per frame or hand-draw menus (only New Connection →
  导入连接 is a hand-built flyout; its hover submenu uses a two-rect `SubmenuZone` with no gap).
- **Resizable panes** are kit resizable groups: `h_resizable("main-panes")` (hidden panes stay
  in the group with `.visible(false)`; `AppView` observes `ResizableState` to update widths/tab
  bar), `v_resizable("query-split")` (clamped heights), `h_resizable("user-create-grants")`.
  Never reintroduce hand-rolled dividers/window-level drag routing.
- **Theme & assets**: colors from `Theme` (`src/theme.rs`, shadcn zinc light/dark kept in sync)
  resolved per render and mirrored into `gpui_kit::component::Theme::change`; never hardcode
  palette. Register custom SVGs in `Assets::load` (`src/assets.rs`) and load with
  `svg().path("icons/foo.svg")` (unknown non-Lucide paths fail silently). Bitmaps must use
  `img(ImageSource::Resource(Resource::Embedded("logo.png".into())))` — `img("name")` treats it
  as a URI.
- **Toolbars** are flat ghost icon+label items with thin separators (`ui::toolbar_item`: 16px
  icon/12px label); push buttons (`win_button`/`dialog_button`) belong in dialogs.
- **Grid header** optionally shows type (数据) then comment (`grid_show_types`/`grid_show_comments`,
  both on by default) as muted 10px lines; header grows `GRID_HEADER_LINE_HEIGHT` (14px) per
  line and truncates with hover tooltip. Date picker positions from `header_height`.
- **Copyable read-only text**: `SelectableText` drag-selects but Ctrl+C only reaches it when
  focused; render copyable previews via read-only `ui::SqlEditor` (owns Copy + highlighting).
  Wrap windows opened with `cx.open_window` in `gpui_kit::component::Root` if they need the
  selection layer. Grid status SQL line has its own layout/selection and `"GridStatus"` context
  (double-click = select-all; auto-pan wheel/edge-scroll; selection summary/sum in toolbar left;
  staged edits preview actual `UPDATE` via `pending_update_sql`; empty for document stores).
- **gpui-fast 0.1.14+ reuses the previous frame unless notified**: call `cx.notify()` (or update
  an entity) after every state mutation. API deltas in use: `Window::focus(&h, cx)`,
  `ScrollHandle::max_offset() -> Point<Pixels>`, `ShapedLine::paint(TextAlign, Option<Pixels>)`,
  `BoxShadow { inset }`, `track_scroll(&h)`, `Entity::update` returns `R`, `WeakEntity::update`
  returns `Result<R>`.
- **Input traps**: a key-down listener must not `stop_propagation()` a printable char unless it
  inserts text (Windows suppresses `WM_CHAR`); type-ahead handlers leave it propagating and skip
  during inline rename. Never re-enter `TreePane` from a tree row action (gpui runs listeners
  inside the entity update; double borrow aborts) — defer via `cx.defer` like `activate_grid`.
  `uniform_list` has no wheel handler; use capture-phase canvas + `scroll_to_item` (grid/
  designer scaffolds). Use `cx.defer` for delayed focus/toggle effects.

## Grid, query & list invariants

- **Field layout projection**: `GridState` stores engine columns in `all_columns`, display order
  in `column_order` (visible first), `visible_columns`, and `frozen_columns` (freeze order;
  frozen rows show lock, can't drag, hiding unfreezes). `columns`/`column_widths` are a
  projection while `rows` stay engine-ordered: every index-based path (reads, commits, selection,
  hit-test, sums) maps through `source_col`/`visible_columns`. Layout changes only re-project
  (`permute_in_place`, `reproject_fields`); layout persists per table in `settings.json`
  (`grid_field_layouts`) and new fields append. Frozen columns pan in their own clipped strip;
  hscrollbar track starts after gutter + frozen block (`grid_hscroll_track_left`).
- **字段筛选 popup** (`app/grid_fields.rs`): 筛选 toolbar item uses `theme.brand` when a layout
  is configured vs `theme.text`; opens deferred backdrop + `ui::popup_panel` under button
  (backdrop includes trigger so a second press dismisses). All edits hit `field_filter_draft`
  (visibility, drag-handle reorder, 重置/全选/反选 scoped to search and never hiding last field);
  确定 installs + remembers, 取消/Esc/click-away discards. Column-header menu: 冻结列 / 取消冻结 /
  取消冻结全部列 / 隐藏列 / 刷新 (shares `hidden` with popup).
- **Filter/sort builder**: `GridState::filters`/`filter_draft` are `Vec<FilterNode>` trees
  (`FilterCondition` | `FilterGroup`); each node carries its own `FilterConjunction` joining its
  previous sibling; root is implicit. UI rows are addressed by node path `Vec<usize>` — update
  paths on structural ops. `rustgrid-mysql::filter_clause` and
  `session.rs::filter_display_clause` recurse, skip disabled/incomplete nodes, drop empty groups,
  and must keep placeholder bind order identical to rendered `?`. Filter value inputs are
  `ui::TextInput` entities per `(path, slot)` in `filter_value_inputs`, dropped on structural
  change. Sort panel: one bordered card, same enable rail, drag-reorder anywhere outside row
  controls, no selected row, footer 应用/清空. 限制记录 uses `ui::ComboBox` page sizes
  (`PAGE_SIZE_OPTIONS`, default 1000) applied live; pager 页码 is digits-only `ui::TextInput`
  (Enter commits, Esc restores).
- **Selection & editing**: `CellSelection` is multi-range Excel-like (`Vec<CellRange>` + active);
  everything reading selection uses `contains`/`cells`/`row_indices`/`col_indices`. Typing over
  a multi-cell selection writes each selected cell; paste fills selection; drag past edges
  auto-scrolls (`gpui_base::AutoScroll`); wheel over range scrolls viewport while single-cell
  cursor keeps cursor walk. Read-only grids open the same in-place editor as `CellEditor::
  readonly` (focus/select/copy; closing stages nothing).
- **Record model**: Enter/Tab/blur only stage (`finish_cell_editor` -> `commit_editor`). Leaving
  a row — Up/Down or clicking another row (`save_row_on_leave`, `save_new_row_on_click`) — saves
  it as one UPDATE only when `grid_auto_save` (Options → 表格, on), no save in flight, no pending
  insert, not a multi-cell undo step, and edits are in one row; otherwise ✓/Ctrl+S with
  "N unsaved". Pending inserts are `GridView::inserts: PendingInsert { values, after }`: `+`
  appends (`after: None`), 复制行 anchors under the selected row (`after: Some(page row)`),
  **never index displayed rows into `state.rows`** — use `GridView::row_at`,
  `grid::row_origin`, `grid::display_of_insert`; `state.edits` is keyed by **page** row index.
  Duplicate unsets auto-increment/generated, skips `CellValue::Bytes`, copies hidden columns.
  Down on last row opens new amber record (`leave_row_vertically`), untouched cells show
  defaults from `NewRowColumn::from_def` (loaded once keyed by column name; `CURRENT_TIMESTAMP`
  -> now); untouched appended row removed on leave; empty `NOT NULL` without default keeps row,
  focuses it, names missing fields (`missing_required`); saving Down opens new record after reload
  (`open_row_after_save`). ✗/Esc discard via confirm (`discard_edits`). ENUM editor has ▾ list;
  temporal cells open picker only via `…` button, using kit `Calendar`+`TimeField` via
  `ui::calendar::compact_calendar` (jiff civil values converted at boundary; app locale keys;
  calendar ignores mouse-down to keep focus; 确定 syncs into editor without committing; blur
  skips auto-commit while picker open). Grid keys are PK, falling back to all columns; key values
  are `Option<String>` where `None` = `IS NULL`, never bound as `''` (1292 on numeric NULL).
- **Grid rendering**: empty grid floats kit `Empty` card over body (no hitboxes, no filler rows);
  loading overlay (`render_loading_overlay`, `.occlude()`) floats over grid body, never shifts
  layout. Editors render inside the editing cell (`editing_cell`), skip cell text, use bare
  `TextInput`; selected cells use `grid_selection_bg`/`grid_selection_text`.
- **Value panel** (`app/grid_value.rs`, bottom panel; F2 / toolbar / context 编辑): tabs 文本 /
  JSON / 十六进制 / 图像 / 图形; 保存 (Ctrl/Cmd+S) applies via normal commit path, 关闭 (Esc)
  discards; disabled until editor differs from loaded/last-saved value (tab switches/formatting
  don't count); F2 saves+commits+closes; read-only on non-editable grids; follows cursor.
  Spatial decoders in `rustgrid_core::spatial`: MySQL 4-byte SRID + WKB, PostGIS EWKB
  binary/hex (sqlx custom OID fallback), SQL Server CLR UDT (use `sys.dm_exec_describe_first_
  result_set` to tell geometry/geography), ClickHouse JSON geo. Any spatial-typed column with
  WKT/EWKT/hex text is previewable; SQLite blobs/Oracle object types aren't decoded. `.sql`
  export/backup use engine constructors (`ST_GeomFromText`, `ST_GeomFromEWKT`,
  `geometry::STGeomFromText`). 图形 uses GPUI paths only (all geometry types incl. holes/Multi*;
  auto-fit; 交换 X/Y auto-enables for geographic SRID lat/lon order).
- **查找/替换** (`app/grid_find.rs` + `ui/find_bar.rs`): Ctrl+F / toolbar 查找 opens an in-flow
  compact strip on the filter/sort header band (never floating). Panels can coexist. Ctrl+F
  seeds from selected cell or selected text in editor/viewer, not auto first-row selection;
  closing clears both query/replacement. Matching uses kit `SearchMatcher` over NUL-separated
  displayed visible-cell text mapped back to row/column; F3/Shift+F3/Enter walk with wrap;
  case-insensitive is ASCII-only. Replacements only stage edits (one undo step for bulk), saved
  by ✓/Ctrl+S; inserted replacement text excluded from matches until query changes or
  edit/undo/page load. Find-only on read-only grids/Redis/document views; skips NULL/binary/
  pending-insert cells; page-scoped. Kit's `SearchPanel` is not usable yet (gpui-kit#4740).
- **Row form** (`app/info_pane.rs`, footer 编辑表单, selected data row only; shares right pane
  with object details). Stages directly into grid `edits`; Enter saves via normal commit,
  Ctrl/Cmd+S `form.save`, Esc restores page value. Multi-line/long text + JSON use
  `ui::TextArea` (JSON grammar, 3-row default, per-grid+field remembered height, edge
  auto-scroll); JSON renders as code block with `json` label + 格式化 switch (pretty/compact,
  both stage rewritten text; scalar JSON stays single-line); NULL shows empty with `NULL`
  placeholder. Cache field values/flags; switching rows reuses widgets (only single<->multi/JSON
  changes rebuild); callbacks stage into current row and flush pending keystroke to the row typed
  on. **Never `set_text` a focused field** and don't notify grid per keystroke (grid clones page
  per repaint -> IME lag); repaint only first/last staged change + blur. Clicking a grid cell
  focuses its field (grid bumps `cell_click_serial` only on selection move; pane consumes one
  serial + `scroll_to_item`). Temporal fields reuse the picker.
- **Saved query library**: `Queries` always lists the indexed `.sql` files. No tree selection shows
  every query; connection selection includes that connection and its group's files; database
  selection includes every schema; schema selection includes its files and database-level files.
  The query root is `AppSettings::queries_dir` (`None` means `<data dir>/queries`); all query,
  workspace and group file paths use `ConfigStore::queries_dir`. Folder changes never move files;
  optional copy skips existing files. Unavailable configured folders stay configured and block saves.
- **Workspaces** (`app/workspaces_view.rs`, `workspaces.json`): each lists connection profile ids and
  owns `_workspaces/<id>/*.sql`. An active workspace filters the tree snapshot and the query list;
  the saved tree layout is never pruned (dragging is off). `ConfigStore` writes script entries
  straight to the file, so `persist_workspaces` takes `scripts` from disk before saving. Switching
  notifies `SidebarHost`: its handlers must be plain closures, not `cx.listener` (double borrow
  aborts). An unreadable file is reported and never overwritten.
  `Workspace::ssh` can replace a connection's own SSH settings (`RemoteOptions::workspace_id`): pass
  every profile through `AppView::resolve_remote` before connecting, exporting or reading its remote
  host. Its secret is `<workspace id>#ssh` in `secrets.json`.
- **Query tabs**: query grids are normal `GridState`s in `AppView::grids` with `sql = Some` and
  `show_toolbar = false`; `QueryTab::grid_id` links back; paging is client-side
  (`page_size = rows.len()`); reload re-runs stored SQL. A query tab's selected schema must carry through
  reruns, catalog metadata lookup, and result-grid writes; SQL Server qualifies only catalog-confirmed
  unqualified relation names in its pinned schema session. `Connection::execute_query` returns
  metadata only: re-attach catalog `primary_key`/`data_type` on first run **and every reload**
  (`run_query` + `reload_query`) or edits degrade to all-column keys (1292). Editable only when
  `sqlparser` infers one table (`sql::infer_single_table`). Result grids use compact result
  toolbar (right end 单元格编辑器; panel starts 160px, split grows via
  `ensure_query_result_height_for_grid`, grip clamped to keep toolbar/footer/rows visible; write
  reload keeps selection). Result tabs (信息 + one tag per result set) scroll with ◀/▶ measured
  post-layout (`QueryTab::result_tabs`). **导出结果**: one result, or multi-select -> one `.xlsx`
  workbook (one sheet each; other formats one file each). **Group queries** (from selected tree
  group) run same SQL on every member connection, one result page per connection; missing
  password/connect/statement errors show in that connection's page (never global dialog); no
  database selected so each runs in own default context; closed members connect without tree
  expansion; saved under `queries/_groups/<group-id>/<name>.sql`. Saved queries: Save/Ctrl+S
  overwrites bound `.sql` silently; prompts only if unsaved or bound file moved/deleted; Queries
  main tab lists sortable 3-column table scoped by tree selection.
- **Trees/object list/tabs/lists**: object list (Tables/Views) is column-major, wraps right into
  columns by viewport height, scrolls horizontally via `overflow_x_scroll` wrapped in
  `ScrollableMask::vertical_wheel` + own hscrollbar (`render_object_hscrollbar`; gpui-pre paints
  none for `overflow_*`). Schema-qualified engines (SQL Server, PostgreSQL, Oracle, Dameng) add
  a schema level (database -> schema -> 表/视图/函数/查询/备份); queries/backups duplicated under
  each schema. `tree_group_schemas` (Options → General / sidebar button, on) turned off drops that
  level: categories sit under the database and labels are qualified. Ask `lists_schemas_flat`;
  `open_object_pane`/`show_object_category` then ignore a schema scope. Whatever opens a database
  must also call `load_schemas`, or the tree falls back to the flat list. Plain click selects; clicking an already-open database/schema shows its objects
  for active tab (`show_database_objects`/`show_schema_objects`); double-click/Enter opens or
  toggles (`opened_schemas`, `select_schema`). Tree 刷新 merges loaded databases then reloads
  previously loaded/failed tables **and** routines by new list positions (keep pairing or
  Functions goes stale). Tree search matches only already-loaded data (no catalog queries):
  groups/paths, connections/`group.connection`, tables by bare/`schema.table`/
  `database.schema.table`, schemas, remarks; prune unmatched branches (only 表/视图 shown while
  filtering); Down/Up in search focuses results; Esc/✕ restores. Groups persist in `settings.json`
  (`ConnectionGroup`/`GroupEntry` by profile id; `reconcile_tree` prunes/appends; drag reorder
  before/after/into with deferred indicator, never into descendant; delete keeps children;
  F2 rename; new group 新分组 edits in place). Tree row colour/remark stored locally in
  `settings.json` (colour tints subtree + tabs). Tab strip sizes 260px..120px then scrolls with
  arrows/wheel; drag reorder uses gpui `on_drag` preview, `drag_over` edge, auto-scroll, reorder
  once in `on_drop` via deferred listeners (never notify tab bar inside its own listener); close
  right context menu. File drop uses `app/file_drop.rs` `classify_dropped_file` (SQLite only so
  far). List pages share `ListSelection` (`src/list_select.rs` + `app/list_ops.rs`: click/
  Ctrl-click/Shift-click/rubber-band), detail metrics (`DETAIL_ROW_HEIGHT` 28, header 32,
  `DETAIL_BADGE_SIZE` 18), sortable columns (`DetailSort`/`SortKey`), fitted drag-resizable
  columns (`ui::DetailColumns`), layout toggle per `VIEW_PAGE_*` (defaults 平铺网格; Tables key
  list detailed), row rects via `note_row_rect`, F2 rename, Ctrl/Cmd+A + bulk drop in Tables.
  Object search is per-list (`object_searches`), 保留对象搜索 preserves across db/schema/
  connection switches, clicking a main tab clears its own search; Users/Backup have own boxes.
- **Wizards/backup/transfer/extension**: Export/Import wizards, 导出连接, extension manager,
  sync, user window, backup are separate OS windows (never `Root` dialogs — sync `rfd` crashes
  gpui). Export streams `Connection::fetch_page` in `EXPORT_PAGE_SIZE` pages (PK order when
  present) into `rustgrid_export::TableWriter`; grid 导出 asks 全部记录 / 当前 N 条 / 取消 and
  passes on-screen rows as snapshot. Import runs calamine on blocking pool, keeps sheet in
  `ImportSheetFields` for inference; normalised name match targets existing table else auto
  Create Table; inserts via `Connection::insert_rows` in `IMPORT_BATCH_ROWS`; unmatched columns
  skipped; types integer->bigint, decimal->decimal(20,6), dates, bool->tinyint(1), text->
  varchar/longtext, `id` becomes PK. Conversion stays in import/export crates. Connection
  transfer: `.rgc` restores groups/order, other formats flat; Navicat `.ncx` passwords v2
  AES-128-CBC (`libcckeylibcckey`/`libcciv libcciv `) else v1 Blowfish; 导出连接 encrypts
  passwords with XChaCha20-Poly1305 under fixed built-in key (`password_protection: "builtin"`)
  only when 导出密码 is ticked; DataGrip import accepts `.idea/dataSources.xml` or clipboard,
  returns structured diagnostics, rejects unknown path macros. PostgreSQL extension manager
  (database menu when `DriverCapability::Extensions`): driver owns SQL via
  `list_extensions`/`apply_extension`/`extension_sql`; `supports_extension_cascade` hides CASCADE
  on PG 9.3–9.5; success reloads extensions + tables/routines/schemas; disconnect closes window.

## Driver gotchas

- **MySQL/MariaDB**: map auth failures via `MySqlDatabaseError::number()` (1044/1045/1698), not
  `DatabaseError::code()` (SQLSTATE). `decode_cell` uses checked `try_get` first, then unchecked
  bytes + UTF-8 fallback; keep that order. **UDAL/DBProxy middlewares** (issue #56):
  `text_protocol`/`needs_database` flags -> select DB with `COM_INIT_DB` (`select_database`,
  never `USE`), catalogs/designer via unqualified `SHOW FULL TABLES`/`SHOW FULL COLUMNS`/
  `SHOW TABLE STATUS`/`SHOW … STATUS`/`SHOW EVENTS`/`SHOW CREATE DATABASE` (never prepared
  `information_schema`), page/DML via `text_statement` (`_utf8mb4 0x…` literals, `raw_sql` when
  no params); detect UDAL from greeting `server_version_string` (`...-UDAL-DBPROXY...`) in
  `after_connect` and switch the pool before any prepare (one prepare makes the session return
  binary rows forever). **No usable `INFORMATION_SCHEMA`** (error 1049/1044/1109 naming it,
  issue #91): `catalog_via_show` falls back to classic `SHOW` statements independent of
  `text_protocol`; optional designer metadata lookups must not fail the editor.
  `vendor/sqlx-mysql` never negotiates `CLIENT_DEPRECATE_EOF` (UDAL sends plain OK after
  metadata). Query editor `execute_query` uses text protocol on a pinned pooled connection and
  classifies result sets by leading keyword (`returns_result_set` -> `raw_sql.fetch_all`, else
  `execute`); keep keyword list in sync. Pure column reorder is invisible to `ColumnDef` diff:
  `schema_sql` compares relative order (`reordered_column_names`) and emits `MODIFY COLUMN ...
  FIRST/AFTER`. Grants read `information_schema.*_PRIVILEGES` incl. `IS_GRANTABLE`; keep unknown
  `PRIVILEGE_TYPE` (e.g. `USAGE` from `GRANT USAGE ON db.* WITH GRANT OPTION`) and show grant
  option (`REVOKE GRANT OPTION ON db.*` removes it). Compat fixtures/tests:
  `rustgrid-mysql/tests/mysql_compatibility.rs`, `tools/udal-proxy`,
  `tools/information-schema-proxy`, `tests/live_udal.rs`.
- **SQLite/SQLCipher**: `database` is file path; no server/user; encryption in regular page
  options `sqlite.encryption` (`none`/`sqlcipher4`/`sqlcipher3`), key is the standard password
  field (encrypted secret, relabelled, never in profile options). Apply `PRAGMA key` (escaped
  literal, PRAGMA takes no params) in `after_connect` for every pooled connection + init SQL;
  verify with one probe connection before building pool (wrong key -> `Error::Authentication`,
  not `PoolTimedOut`); `sqlcipher3` runs `PRAGMA cipher_compatibility = 3` after key and before
  first read. Plain SQLite works because SQLCipher writes plaintext until keyed. SQLCipher is a
  patched library, not an attachable extension.
- **PostgreSQL**: schema-qualified names (`public.users`) + tree schema level; hide `pg_*` and
  `information_schema`. No cross-database queries: `PostgresConnection` lazily holds one
  `PgPool` per database (`pools`; default warm, others max 2 connections, idle timeout + LRU
  cap), all ops via `pool(database)`. Read paths project columns `"c"::text` (binary path can't
  decode numeric/uuid/json/arrays); writes cast params to `format_type` (`CAST($1 AS integer)`).
  `schema.rs` builds DDL from `pg_catalog` (no `SHOW CREATE`); `routine.rs` encodes identity
  args in routine name (`public.get_user(integer)`); multi-statement scripts run on one pinned
  connection via `raw_sql(...).fetch_many` so server splits dollar quotes. Extensions in
  `src/extension.rs` (database-scoped, not tree categories).
- **Oracle**: oracledb 26.0.0-beta.4 pinned exactly, synchronous -> every call in
  `tokio::task::spawn_blocking` with pooled connection (`connection.rs::with_conn`), `Pool` in
  `Arc`. Schema-first via `ALL_*` catalogs. Double-quote identifiers, `:n` binds without
  lower-casing, `TO_DATE`/`TO_TIMESTAMP`, `OFFSET … FETCH`; client-side splitter keeps PL/SQL
  blocks and `q'[...]'` whole, strips trailing semicolons. TNS aliases resolved in `tns.rs`
  (`oracle.config_dir`, else `TNS_ADMIN`, else `ORACLE_HOME/network/admin`) to work around
  oracledb beta bugs (issue #65: drops first char after comment and last line without newline);
  unresolved alias passed through. No OCI/Instant Client.
- **SQL Server**: tiberius `Client` is `Send` not `Sync` -> `bb8::Pool`, checkout per op; map
  login failures to `Error::Authentication`; Windows auth compiled only on Windows (`winauth`
  target dep; no Unix sspi-rs due to crypto-bigint conflict). Bracket identifiers, `@P1` binds,
  `OFFSET … FETCH NEXT` requires `ORDER BY` (PK else `ORDER BY (SELECT NULL)`). Parameterized
  RPC for SELECT/DML; DDL/`CREATE PROCEDURE` etc. as one text batch. `helpers::split_statements`
  splits top-level semicolons tracking `BEGIN`/`CASE … END` (unbalanced -> whole script), drops
  client-side `GO` lines and splits each batch (DDL shows end with `GO`); scripts starting with
  `DECLARE` sent whole (batch-scoped vars). `DROP VIEW`/`PROCEDURE`/`FUNCTION` reject
  database-qualified names (`DROP TABLE` allows) -> `USE db` + `[schema].[name]`;
  `SET IDENTITY_INSERT` doesn't survive `sp_executesql`, so wrap ON + INSERT + OFF in one plain
  batch (also when transfers carry identity). Decimal/numeric -> exact `CellValue::Text`, money
  -> Float. `list_tables`/`list_routine_infos` return schema-qualified names (`dbo.users`)
  parsed by `resolve_object`; tree adds schema level, tables/views/functions scoped to clicked
  schema, queries/backups per database duplicated per schema. Compatibility floor is SQL Server
  2008 R2 (10.50): never emit `DROP … IF EXISTS` (SQL Server 2016+) — use `helpers::drop_*_if_exists`
  and `DriverDialect::drop_table_if_exists_sql` (`OBJECT_ID` guards); paging falls back to
  `ROW_NUMBER()` before 2012; sequences (`sys.sequences`) are 2012+; guard
  `sys.dm_exec_describe_first_result_set` (2012+); with TLS/SSL off a failed login-only TLS
  handshake retries with `ENCRYPT_NOT_SUP` (legacy TLS servers).
- **ClickHouse**: official client over HTTP (8123/8443 TLS), no pool; driver builds its own
  hyper client for the standard TLS page; results read as `JSONCompactEachRowWithNamesAndTypes`
  (names+types+rows together); wide types `Int128`/`Decimal` stay text, Array/Map/Tuple compact
  JSON. Catalog from `system.databases`/`tables`/`columns`; view engines map to app views. Grid
  is **read-only** (`DriverCapability::ReadOnlyGrid`; `update_rows`/`delete_rows` refuse, UI
  hides editing) but `insert_rows` supports Import Wizard. Query editor pins `session_id` for
  `SET` and tracks `USE` client-side. Designer edits fields/defaults/comments via
  `MergeTree ORDER BY tuple()` + `ALTER TABLE … ADD/DROP/MODIFY COLUMN`/`MODIFY COMMENT`, one
  statement per request; engine/sorting key/partition/TTL/indexes stay in SQL editor. No
  users/routines/events/backup.
- **Redis**: redis-rs 0.32 (tokio, cluster, sentinel, tokio-rustls), RESP2 on purpose (2.8–7.x;
  RESP3 needs 6.0). DB -> container, key -> "table"; `TYPE` drives columns; edits use key's own
  commands (`SET`, `HSET`, `LSET`, `SADD`, `ZADD`, `HDEL`, `SREM`, `ZREM`, `UNLINK`, `RENAME`).
  Key listing `SCAN` capped by `redis.key_limit` (default 1000); cluster scans every master from
  `CLUSTER SLOTS`; per-database multiplexed connection (`SELECT` is connection state). Version
  gates from `INFO server`: `MEMORY USAGE`/`UNLINK`/`PTTL` need 4.0, streams 5.0, `SET …
  KEEPTTL`/ACL 6.0 (older string edit preserves PTTL around write). Query editor runs one
  command per line and refuses `SELECT`/`AUTH`/`MULTI`/`CLIENT REPLY`/blocking/`SHUTDOWN`.
  `DriverCapability::KeyValue`: tree DB expands namespace folders (`list_namespaces`), DB row is
  all-keys view; key table (键名/类型/TTL/内存/值, always detailed layout) previews via
  `TableStatus::preview`/`rows`; every key opens its own key page (`app/grid_key.rs`):
  string/ReJSON RAW/JSON toggle (JSON pretty read-only, invalid falls back RAW with warning,
  Java `103L` literals accepted), collections field tables (no `#` col), streams/ReJSON
  read-only; 新建键 & 设置 TTL are `Root` modals; SQL-only designer/import/export hidden; main
  ribbon only 表 / 查询.
- **MongoDB**: official `mongodb` 3.10 patched in `vendor/mongodb` to keep **3.6+** (floor wire
  6; pre-4.4 SCRAM final empty `saslContinue`). `DriverCapability::Documents`: DBs hold
  collections; collection columns = union of top-level fields of 50-doc sample; doc = row; `_id`
  is PK (edits `$set`, insert/delete keyed by it, `_id` edits ignored). Scalars keep
  `CellValue`; ObjectId/decimal/date/binary/embedded docs/arrays are text/Extended JSON parsed
  back through column BSON type (`value.rs`). Row form 表单/JSON switch loads/replaces whole
  document (`row_document`/`replace_row_document`, so un-sampled fields editable; per-row
  `GridState::document_edits`; blocked while either view dirty). Filter tree -> query document
  (`filter.rs`), paging/sort `skip`/`limit` + `_id` tie-breaker. Query tab runs **one JSON
  command** (`find`, `aggregate`, `count`, `distinct`, `listCollections`, `listDatabases`, else
  `runCommand`), result grids read-only, never JS. `serde_json` uses `preserve_order` (command
  name must be first key). UI calls collections 集合; collection dialog replaces SQL designer
  (`collection_definition`/`create_collection`/`alter_collection`); no backup/users/routines/
  Views. Anonymous connection -> `Error::AuthenticationRequired`.
- **ODBC/Dameng**: runtime-loaded via `libloading` (`api.rs`); synchronous, every op under
  connection `Mutex`. Engine from `odbc.engine`, then driver/DBMS names; unknown engine quote/
  catalog separator from `SQLGetInfo`, known engine uses dialect quote. Generic support: catalogs,
  tables/views, PKs (`SQLPrimaryKeys` + `SQLSpecialColumns` fallback skipping pseudo columns),
  paging/filter/ORDER BY, CRUD, `execute_query_many`, `object_ddl`/backup primitives, table
  overview, identity/generated/comment flags, view designer (MySQL + CREATE VIEW others), Import
  Wizard `CREATE TABLE`; table designer only for Dameng. **Dameng (DM8)** recognized from DBMS/
  driver name, schema-first: `SYS.SYSOBJECTS` `SCH` schemas as tree DBs (no catalog qualifier;
  HYC00), `ALTER SESSION SET CURRENT_SCHEMA`, views via `DBMS_METADATA.GET_DDL`, comments
  `ALL_COL_COMMENTS`, flags `SYS.SYSCOLUMNS.INFO2`/`ALL_TAB_COLS.VIRTUAL_COLUMN`, hide `##`
  tables; port written `TCP_PORT=` (driver ignores `Port=`); needs `DM_HOME` or login fails
  `-70089`; designer reads `ALL_TAB_COLS`/`ALL_CONSTRAINTS`/`ALL_INDEXES`/`ALL_TRIGGERS` +
  `IDENT_SEED`/`IDENT_INCR`; DM rejects multi-statement `SQLExecDirect`, so send each statement
  (and each trigger) separately; base-column changes drop/re-add virtual columns; identity
  `change_existing: false`. MySQL ODBC adds `CHARSET` if absent (`utf8mb4` Unicode driver, ANSI
  codepage MySQL name for ANSI driver) so old Connector/ODBC doesn't default latin1.

## Platform & build gotchas

- **macOS**: kit titlebar keeps native traffic lights (kit pads 80px, positions (9,9), no right
  controls); `app_owns_titlebar_drag: true` uses `start_window_move` and owns double-click;
  native close reaches `on_window_should_close` (unsaved-work confirmations live there). Dock
  icon set at runtime (`src/dock_icon.rs`) from padded `assets/logo_dock.png` via `objc2`
  (bundle-less fallback; real bundle uses `AppIcon.icns`). Release `.app` built from
  `packaging/macos/` (Info.plist + `make-icns.sh`), ad-hoc signed/unsigned/not notarized.
  `update.rs::configure_macos_layout` uses self_update **bundle mode**
  (`bundle_path_in_archive("RustGrid.app")`, whole-directory swap) inside a bundle, and
  `bin_path_in_archive` for bare executables; modes are mutually exclusive
  (`Error::ConflictingConfig`). Translocated quarantined apps fail with
  `Error::AppTranslocated` naming the fix.
- **Windows**: `src/win_resize.rs` installs a `SetWindowSubclass` hook answering
  `WM_NCHITTEST` with resize codes before gpui sees them (called from `open_window`) — do not
  edit the registry gpui copy. `crates/rustgrid-app/assets/RustGrid.manifest` is embedded as
  `RT_MANIFEST` id 1 by `build.rs` (gpui-kit sets `windows-manifest-provided-by-host`); without
  it common controls v5 lacks `TaskDialogIndirect` and any binary importing it (incl. test
  harness via rfd) dies `STATUS_ENTRYPOINT_NOT_FOUND` before main. Keep manifest in sync with
  gpui's; MinGW's extra default-manifest `.rsrc merge failure` warning is harmless. HLSL is
  compiled in every profile (`fxc.exe` shim above).
- **Dev artifact size**: `[profile.dev] debug = "line-tables-only"` keeps `target/debug` ~6GB
  (full `debug = 2` blew past 40GB); don't raise without checking. Old `RustGrid-<hash>.exe` and
  `target/debug/incremental` are deletable cache (`cargo clean -p rustgrid-app`).

## Implemented scope

Connections (groups, colours/remarks, import/export incl. DataGrip, tunnels/TLS, file drop for
SQLite); databases/schemas; tables/views (editable paginated grid + form, filter/sort/field
layout/freeze, find/replace, copy/paste, context actions incl. copy table + Script As);
per-engine table designer; SQL editor (highlight/completion/Beautify/Explain/multi-statement,
saved/group queries, Run/Dump SQL File, result export); users/privileges; routines/view
designers; PostgreSQL extensions; sequences; `.rgbak` backup/restore; cross-engine sync; spatial
WKT + geometry panel. Deliberately disabled stubs: unsupported table toolbar
`Design/New/Delete Table` buttons and query editor `Query Builder` — leave disabled unless asked.
Snippets (`app/sql_snippets.rs`) are static templates per `DriverDialect`; the kit has no snippet tab
stops, so `SqlEditor` selects the first part itself (`accepted`). Out of scope: engines beyond those listed above.
