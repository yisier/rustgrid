# Queries

The query editor is a full SQL workspace: write, format, run and keep results as editable grids.

![A query, its result grid and the Info tab](./assets/en/queries.png)

## Start a query

- **New Query** (or **Ctrl+Q**) opens an editor tab. It uses the connection and database selected in the tree; both can be changed from the tab's own toolbar.
- The connection + database pair belongs to that tab, so different tabs can target different servers.
- A **group query** opened from a connection group runs the same SQL against every member and gives each connection its own result page.
- Drop a `.sql` file onto the window (or pass it on the command line) to open it without running it. The file is decoded as UTF-8 (with or without BOM), falling back to GB18030.
- **Open** selects a saved query by connection, database and name; **Open Local SQL** chooses a file. **Recent Files** reopens the last ten internal or external files.
- Recent internal queries show their name and connection / database / schema (or group) instead of their full configuration path.
- Recent local files show the filename first, followed by its folder.

## Write and run

- Syntax highlighting, keyword / table completion (**Ctrl+Space**), **Format SQL**, **Explain**, find (**Ctrl+F**), line numbers and word wrap.
- Completion opens automatically: typing a space after a clause keyword (for example `SELECT`, `WHERE`, `ON`, `GROUP BY`, `ORDER BY` or `SET`) opens the field list, and suggestions include multi-word clauses such as `ORDER BY` and `LEFT JOIN` as well as engine-specific keywords.
- After a table-name keyword (`FROM`, `JOIN`, `INTO`, `UPDATE`, `TABLE`), typing a space lists the current database's tables and views, with view icons; typing a fragment switches back to normal table/keyword ranking. After a table reference, clause keywords lead with `WHERE` at the top, and completion highlights the characters that match what you typed.
- **Ctrl + mouse wheel** zooms the editor. The font, line-number and wrap settings from **Options → Editor** apply to editors that are already open.
- Every SQL statement shows a run button in the editor gutter; click it to run just that statement without moving the caret.
- **Ctrl+R** runs the script; **Ctrl+Shift+R** or **Ctrl+Enter** runs the selection. The statement limit and stop-on-error behavior are in **Options → SQL Execution**.
- A multi-statement script runs on one pinned session, so `SET`, transactions and `USE` survive between statements where the driver supports it.

## Results

- Every statement that returns rows gets a **Result N** tag beside **Info**; click a tag to switch grids. The result strip scrolls and shows ◀ / ▶ when the tags do not fit.
- The result grid reuses the table grid's rows, selection and editing, but replaces the table toolbar (WHERE, sort, field layout and import/export belong to table browsing) with a compact result toolbar above the grid whose right end carries **Fields** and **Cell Editor**. **Fields** (or **Ctrl+Shift+F**) opens a searchable jump-only column list: clicking a column name selects and scrolls to it. Click **Cell Editor** (or press **F2** / use the cell context menu's **Edit**) to open the bottom **Edit** panel for the selected cell; the result pane grows to fit both the rows and the editor, and the grip along the editor's top edge resizes its height, so the editor never covers the result grid.
- Results that map to one table are editable: double-click or **Enter** edits in place, and the Edit panel's **Save** applies and commits the change immediately while keeping the panel open. Other results are read-only: double-click opens a read-only in-place field for selecting and copying text, and the Edit panel opens read-only with **Save** disabled.
- Query grids page on the client: the whole result is held by the tab, and paging does not re-run the statement.
- **Export Results** writes one result set, or several selected results into one `.xlsx` workbook (one sheet per result). Other formats keep one file per result.

## Save and reuse

- **Ctrl+S** saves the query. An internally saved query overwrites its file; a new query or an edited external file prompts for a name and location.
- In the save dialog, **Save to Local File** chooses a `.sql` path instead; later saves of that external file prompt again.
- **Queries** lists saved queries with name, connection and database columns. The list follows the tree selection: a database shows its queries, a connection shows all of its databases, and any other selection shows everything. Click a header to sort, double-click to open, **F2** to rename and the toolbar to delete.
- Saved queries live under the configuration directory's `queries/` folder and are restored with the same connection when possible.

## Group queries

- Select a group in the tree and choose **New Query** (or use the group's context menu). The editor's **Info** / connection tags show one page per server.
- A closed member is connected for the run but its tree row is not expanded. A missing password, connection error or SQL error is reported on that server's page, so one failure does not block the others.
- No database is selected for a group query: each connection runs in its own default context, so database-independent statements work and `USE` or fully-qualified names address a database per server.
- A saved group query lives under `queries/_groups/<group-id>/` and reopens as a group tab when its group or one of its members is selected.

::: tip Before a large run
Use **Explain** to check the plan, and wrap destructive statements in a transaction where the engine supports transactional DDL. A query tab has no undo history for data changes.
:::
