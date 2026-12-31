# Settings

Open **Options** from the gear in the title bar. The left navigation has seven pages — **General**, **Appearance**, **Editor**, **Grid**, **SQL Execution**, **Shortcuts** and **About** — and each page has its own **Reset to Defaults** button at the top. The footer holds **Reset All to Defaults** on the left and **OK**, **Cancel** and **Apply** on the right.

Every change is kept as a draft until you click **Apply** or **OK**; **Cancel** discards it. **Reset to Defaults** restores the current page's built-in values and **Reset All to Defaults** restores every page (both stay staged until you apply). **Apply** is only enabled while there is something to apply. Right-click most setting rows to copy the setting's name or its path (for example `Options › General › Interface language`).

![Options, General page](./assets/en/settings.png)

The window itself is deliberately terse: each row shows only the option's name and its control. The notes below explain what each option does.

## General

Configures the interface language, startup/workspace behaviour and the data directory.

### Interface language

- **Interface language** changes the display language of menus and messages. English, Simplified Chinese (简体中文), Traditional Chinese (繁體中文), Japanese (日本語), Korean (한국어) and Russian (Русский) are available. The choice takes effect when you click **Apply** or **OK**.

### Startup & Workspace

- **Restore on startup** restores query tabs, connections, open databases, table tabs, and the main window's size, position and maximized state at the next start. If a display or resolution change makes the saved window position invisible, the window falls back to the default centered window. Turn it off for a clean start where the tree begins collapsed and the window opens centered at its default size.
- **Single-click mode** opens connections, databases, tables and other objects with a single click. Off (the default) uses double-click, like Navicat.
- **Keep the object search** keeps each list's own search (tables, views, functions, queries) when switching tabs, databases or connections. Clicking a main tab still clears that tab's search.

### Storage location

Sets where RustGrid keeps its user data. Connections, queries, backups and session data are all stored here; changing the directory moves the existing data to the new location first.

- **Data directory** is the folder that holds everything below. Use **Browse...** to pick another folder; **Restore default location** points the field back at the platform's default configuration directory (it is disabled while that directory is already selected).
- The move runs when you click **Apply** or **OK**: existing data is copied to the new folder and the app switches to it, leaving nothing behind in the old one. A target folder that already contains RustGrid data is refused, as is a folder inside the current data directory (or containing it) and one inside or containing the RustGrid configuration directory. The move cannot start while a backup, restore or export is running, and the window waits for an in-progress move before closing.

#### What is stored here

| Data | Files |
| --- | --- |
| Connections and passwords | `connections.json`, `secrets.json`, `secret.key` |
| Saved queries | `queries/` |
| Backups and their configurations | `backups/`, `backups.json` |
| Options, session and remembered lists | `settings.json`, `session.json`, `databases.json`, `transfers.json` |

## Appearance

Configures the theme, interface fonts and panel font zoom.

![Options, Appearance page](./assets/en/settings-appearance.png)

### Theme

- **Theme** switches between Follow System, Light Mode and Dark Mode. It is the same setting as the title bar's theme menu, kept here as a second entry point; the pick takes effect with **Apply** or **OK**.

### Interface Fonts

- **Navigation panel** sets the font family and size of the connection tree and the object lists.
- **Main panel** sets the default font family and size for tab bars, status bars and dialogs.
- Font drop-downs (navigation panel, main panel, editor font and data grid font) list the families installed on this machine. The editor has its own built-in default (Consolas), while the panel and grid drop-downs offer **Default (System)**. A saved font that is not installed stays in the list marked **(not installed)** so the choice stays visible.
- Panel and grid sizes are chosen from a fixed list from 10px to 16px (12.5px by default); editor sizes range from 10px to 24px (14px by default).

### Mouse & Zoom

- **Ctrl + mouse wheel resizes panel fonts** turns the gesture on or off. While it is on, hold Ctrl and scroll over the navigation panel, main panel or table grid to step that panel's font size; the change is saved immediately.

## Editor

Customizes the SQL editor's typography and interactions. Changes apply to editors that are already open as well as new ones once you click **Apply** or **OK**.

![Options, Editor page](./assets/en/settings-editor.png)

### Editor Display

- **Live Preview** renders sample SQL with the staged font family, size and syntax colors; the header shows the resolved family and size.
- **Editor font** and **Font size** choose the typeface and size used by the query editor. A monospaced family keeps fields and indentation aligned; the built-in default is **Default (Consolas)** at 14px.
- **Show Line Numbers** shows a line-number gutter beside the editor.
- **Word Wrap** wraps long lines at the editor's visible width.
- **Ctrl + mouse wheel resizes the font** lets you hold Ctrl and scroll over a query editor to zoom its font through the Font Size list. A normal wheel still scrolls the editor; turn this off to disable the gesture.

## Grid

Controls how the data grid and the table designer present columns.

![Options, Grid page](./assets/en/settings-grid.png)

### Data Grid

- **Data grid font** sets the font family and size of cells in query results and table data.
- **Show field comments** shows each column's comment under its name in the grid header. On by default.
- **Show field types** shows each column's data type (for example `VARCHAR`, `INT`) in the header. On by default.
- Both header lines make the header taller; turn them off to keep the header compact.

### Editing & Saving

- **Save changes when leaving a row** saves a row when you leave it (**Up** / **Down** or a click on another row); **Enter** and **Tab** only move between cells. A change that spans several cells, a paste or a fill waits for **Save**. A new record is saved the same way once it has a value. Turn this off to collect edits and press **Ctrl+S** yourself.

### Table Designer

- **Show field defaults** shows each field's default value as a column in the table designer's field list (with the common-defaults chevron); the detail panel hides its duplicate Default row while the column is shown. It is on by default.

## SQL Execution

![Options, SQL Execution page](./assets/en/settings-execution.png)

### Script Execution

- **Statement limit per run** runs at most this many statements from one script and skips the rest with a notice that links back to this setting (20 by default). `0` means no limit.
- **Stop running a script when a statement fails** stops a multi-statement script at the first failed statement. When off, the remaining statements still run and each error is reported.

### Query

- **Query row limit** is the most rows one query result set may return; larger results are cut off at that many rows, and `SELECT` queries also carry a limit on engines that support it. `0` (the default) means no limit. When a result reaches the limit, a notice appears with a **Change the limit** link that opens this page and highlights the row.

## Shortcuts

Search commands by name, command id or bound key; the search box stays fixed while the command list scrolls. Click a command's field and press the new combination (**Esc** cancels; a shortcut needs Ctrl, Alt or ⌘, or a function/navigation key on its own). `↺` restores the command's default binding and `✕` removes it.

![Options, Shortcuts page](./assets/en/settings-shortcuts.png)

- **Reset to Defaults** on this page clears every custom keyboard binding.
- Conflicts are marked in red under the command with the name of the other command, so two commands do not silently share a keystroke.

## About

Shows the current version, a link to the GitHub repository, update controls and the changelog of a newer release.

![Options, About page](./assets/en/settings-about.png)

- **Update source** chooses **GitHub** or the **CNB** mirror. Changing it re-checks for updates immediately so the status line describes the newly selected source, but the pick is only saved by **Apply** or **OK**; closing without applying discards it. **Reset to Defaults** here restores the default source (GitHub).
- **Check for Updates** checks the selected source; when a newer release is available, a **Download & Install** button and its download progress appear. The status line reports whether the current version is the latest or shows any error.
- When a newer release is available, its changelog is shown below; **Copy** copies the whole section and its text can be selected. This build's own changelog is not shown here.

Settings and shortcut bindings are stored in `settings.json`; passwords are never written there. The site follows the browser language on a first visit — English by default, Chinese for a Chinese browser — and remembers a manual choice from the language menu.
