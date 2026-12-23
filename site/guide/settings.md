# Settings

Open **Options** from the gear in the title bar. The window keeps its changes as a draft until **Apply** or **OK**; **Cancel** discards them, **Reset All to Defaults** restores every page's built-in values, and each page's **Reset to Defaults** restores only that page.

![Options, General page](./assets/en/settings.png)

The window itself is deliberately terse: each row shows only the option's name and its control. The notes below explain what each option does.

## General

Configures the interface language, start-up/workspace behaviour and the data directory.

### Interface language

- **Interface language** changes the display language of menus and messages immediately. English, Simplified Chinese and Russian are available.

### Startup & Workspace

- **Restore on startup** restores query tabs, connections, open databases, table tabs, and the main window's size, position and maximized state at the next start. If a display or resolution change makes the saved window position invisible, the window falls back to the default centered window. Turn it off for a clean start where the tree begins collapsed and the window opens centered at its default size.
- **Single-click mode** opens connections, databases, tables and other objects with a single click. Off (the default) uses double-click, like Navicat.
- **Keep the object search** keeps each list's own search (tables, views, functions, queries) when switching tabs, databases or connections. Clicking a main tab still clears that tab's search.

### Storage location

Sets where RustGrid keeps its user data. Connections, queries, backups and session data are all stored here; changing the directory moves the existing data to the new location first.

- **Data directory** is the folder that holds everything below. Use **Browse...** to pick another folder.
- Changing the directory copies the existing data there before switching, so nothing is left behind. A target folder that already contains RustGrid data is refused.
- **Restore default location** points the field back at the platform's default configuration directory.

#### What is stored here

| Data | Files |
| --- | --- |
| Connections and passwords | `connections.json`, `secrets.json`, `secret.key` |
| Saved queries | `queries/` |
| Backups and their configurations | `backups/`, `backups.json` |
| Options, session and remembered lists | `settings.json`, `session.json`, `databases.json`, `transfers.json` |

## Appearance

Configures the theme, interface fonts and panel font zoom.

### Theme

- **Theme** switches between light, dark and the system appearance. It is the same setting as the title bar's theme menu, kept here as a second entry point; the pick takes effect with **Apply** or **OK**.

### Interface Fonts

- **Navigation panel** sets the font family and size of the connection tree and the object lists.
- **Main panel** sets the default font for tab bars, status bars and dialogs.
- Font drop-downs (navigation panel, main panel, editor font and data grid font) list the families installed on this machine. A saved font that is not installed stays in the list marked **(not installed)** so the choice stays visible.

### Mouse & Zoom

- **Ctrl + mouse wheel resizes panel fonts** — hold Ctrl and scroll over the navigation panel, main panel or table grid to zoom that font.

## Editor

Customizes the SQL editor's typography and interactions. Changes apply to editors that are already open, not only to new ones.

![Options, Editor page](./assets/en/settings-editor.png)

### Editor Display

- **Editor font** and **Font size** choose the typeface used by the query editor. A monospaced family keeps fields and indentation aligned.
- **Show line numbers** shows a line-number gutter beside the editor.
- **Word wrap** wraps long lines at the editor's visible width.
- **Ctrl + mouse wheel resizes the font** lets you hold Ctrl and scroll over a query editor to zoom. A normal wheel still scrolls the editor.

## Grid

Controls how the data grid and the table designer present columns.

![Options, Grid page](./assets/en/settings-grid.png)

### Data Grid

- **Data grid font** sets the cell font in query results and table data.
- **Show field comments** shows each column's comment under its name in the grid header.
- **Show field types** shows each column's data type (for example `VARCHAR`, `INT`) in the header.
- Both header lines are off by default because every extra line makes the header taller.

### Editing & Saving

- **Save changes when leaving a row** saves a row when you leave it (**Up** / **Down** or a click on another row); **Enter** and **Tab** only stage cells. A change that spans several cells, a paste or a fill waits for **Save**. Turn this off to collect edits and press **Ctrl+S** yourself.

### Table Designer

- **Show field defaults** shows each field's default value as a column in the table designer's field list (with the common-defaults chevron); the detail panel hides its duplicate Default row while the column is shown. It is on by default.

## SQL Execution

- **Statement limit per run** runs at most this many statements at a time and skips the rest with a notice. `0` means no limit.
- **Stop running a script when a statement fails** stops a multi-statement script at the first failed statement.

## Shortcuts

Search commands by name or key, click a command's field and press the new combination (**Esc** cancels). `↺` restores the command's default binding and `✕` removes it.

![Options, Shortcuts page](./assets/en/settings-shortcuts.png)

- **Reset to Defaults** on this page clears every custom keyboard binding.
- Conflicts are marked in the list, so two commands cannot silently share a keystroke.

## About

Shows the current version, checks GitHub for a newer release and displays that release's changelog. The update source is part of this page, so **Reset to Defaults** here restores the default update source.

Settings and shortcut bindings are stored in `settings.json`; passwords are never written there. The site follows the browser language on a first visit — English by default, Chinese for a Chinese browser — and remembers a manual choice from the language menu.
