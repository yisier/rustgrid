# Tables & data grid

A table opens as a paged data grid with in-place editing. It is the main place to inspect and change rows, and the same grid is reused for query results and views.

![A table grid with the record toolbar, pager and status bar](./assets/en/tables.png)

## Open and page

- Double-click a table in the object list (or press **Enter**) to open it in a tab. Each tab keeps its own page, filter and sort.
- The default page is 1,000 rows. The **Limit records** panel offers 100 to 10,000 rows or no limit; the pager shows the total row count and jumps to a typed page.
- Paging is stable because the grid orders by the primary key. A table without a primary key falls back to the engine's natural order.

## Read

- The header shows the field name. **Options → Grid** can add the field's data type and comment underneath.
- JSON, long text and binary values get a short preview; the **row form** shows the whole value, with a JSON format switch and a date/time picker, and the **Edit** panel below has tabs for text, JSON, hex, images and geometry.
- Geometry columns are decoded to readable WKT (with their SRID) and shown as text in the grid; the **Edit** panel's **Geometry** tab plots the selected value.
- The **Form** button at the right end of the footer opens the selected row as a vertical form. It is the easiest way to edit a wide table or a long text value.
- MongoDB collection grids have a **Table / JSON** switch at the right end of the toolbar. **JSON** shows the complete documents of the current page in a read-only, syntax-coloured viewer (one document per record) with line numbers, horizontal scrolling, a **Format** switch, mouse selection, **Copy Selection** and **Copy All**; switching back to **Table** keeps the same page, filter, sort and selection. The switch is only shown on collection pages, not query results or Redis key pages.

## Edit

- Double-click a cell, press **Enter**, or start typing to edit in place. **Enter** and **Tab** move between cells; the edit is staged, not written yet. **F2** opens the bottom **Edit** panel instead (see below).
- Leaving the row with **Up** / **Down** or a click on another row saves it when **Options → Grid → Save changes when leaving a row** is on. **Ctrl+S** saves the staged changes immediately.
- The toolbar's `+` appends a record; **Duplicate row** copies the selected record beneath it; the delete action removes selected rows. A new record shows column defaults, `(Auto)` or `(Generated)` values.
- Unsaved changes are counted beside the save / discard buttons. **Esc** or **Discard** asks for confirmation before dropping them.
- A table with no primary key is edited with every column as the row identity. This still works, but a duplicate row is ambiguous.

## The Edit panel

**F2**, the grid toolbar's **Edit** item or the cell context menu's **Edit** opens a panel under the grid for the selected cell; **F2** again saves and closes it, and **Esc** closes it without applying. Drag the grip along the panel's top edge up or down to resize it. The panel follows the selection: moving to another cell applies a changed value to the previous cell first and then loads the new one.

The panel has five tabs for the same cell:

- **Text** edits the full value in a multi-line editor; this is the most comfortable place for long text, JSON and other large values.
- **JSON** pretty-prints a valid JSON value and edits it in a syntax-coloured editor. Invalid JSON shows an error and cannot be saved; edits made there are carried back to the Text tab.
- **Hex** shows a read-only hex and ASCII dump of binary data (the first 16 KB, with a note when truncated).
- **Image** previews binary images, `data:image/...` URIs and SVG text.
- **Geometry** plots the cell's WKT/EWKT or hex EWKB geometry natively: points, lines, polygons with holes, multi-geometries and collections are auto-fitted to the canvas. The header shows the geometry **Type** and **SRID**, with **Swap X/Y** and **Copy WKT** actions. For geographic SRIDs whose coordinates clearly use MySQL/MariaDB's latitude/longitude order, X/Y is swapped automatically and a note says so; use **Swap X/Y** to flip it back.

The panel's header has **Save** (`Ctrl+S`, `Cmd+S` on macOS) and **Close** (`Esc`) with their shortcuts in the hover tooltips. **Save** stays muted and disabled until the active Text or JSON editor differs from the loaded (or last saved) value (undoing back to it disables it again; merely switching tabs or viewing formatted JSON does not count), and it is always disabled on read-only grids. Saving applies the value through the normal edit/undo path and automatically commits it to the database (the driver commits its update transaction before the page reloads) while keeping the panel open — the saved value becomes the new baseline, so **Save** turns muted again until the next change. **Close** discards changes made in the panel since it was opened or last saved and closes it; **F2** (or the toolbar / context-menu **Edit** action) saves and closes.

## Filter

**Filter** opens a tree builder: conditions can be grouped with **AND** / **OR**, and each node (including a whole group) has an enable check box.

![Two conditions joined with AND](./assets/en/table-filter.png)

- Choose a field, an operator (`=`, `<>`, `<`, `>`, `LIKE`-style contains / starts / ends) and a value.
- `+` adds a condition or a group; `−` removes the row; the pill between groups flips AND / OR.
- **Apply** sends the tree to the engine, so paging and counts reflect the filtered result. **Clear** removes every condition.
- A disabled node is skipped without being deleted, which is handy for keeping a filter for later.

## Find and replace

**Find** (or **Ctrl+F**) opens a compact find widget above the grid. It searches the current page; NULL, binary and pending-insert cells are skipped.

![Find and replace with match case and whole word](./assets/en/table-find.png)

- The **Aa** toggle switches case sensitivity and the whole-word toggle keeps only matches delimited by non-word characters. **F3** / **Shift+F3** (or Enter in the field) walk the matches with wrap-around and scroll the active cell into view.
- The replace row stages replacements in the normal pending edits: **Replace** changes the active match, **Replace All** changes every match on the page as one undo step. **Ctrl+S** writes them.
- Text inserted by a replacement is not matched again until the query changes, so replacing `ab` with `abc` cannot keep replacing its own output.
- The widget is find-only on read-only grids, query results, document stores and Redis key pages. The panel sits in normal flow, so find, filter and sort can stay open together.

## Sort

**Sort** holds an ordered list of fields. Drag a rule by its grip to change precedence, and use the direction control to switch between ascending and descending.

![Two sort rules, both descending](./assets/en/table-sort.png)

- **Apply** runs the request; **Clear** removes it.
- Sorting is also sent to the engine, so the first page is the first page of the sorted result, not a client-side reorder.

## Field layout

**Fields** (or **Ctrl+Shift+F**, **Cmd+Shift+F** on macOS; rebindable in Options → Shortcuts) opens the field filter popup: search, toggle visibility, drag fields into a new order and jump to a column.

![Field visibility and ordering](./assets/en/table-fields.png)

- The layout edit is a draft until **OK**; **Cancel** or a click outside discards it.
- **Clicking a field name** jumps to its column: it selects the whole column, scrolls it into view, closes the popup without applying the draft, and returns focus to the grid. Fields hidden by the applied layout have nothing to jump to.
- The search box filters by field name or comment. **Up** / **Down** move the keyboard highlight between the fields that can be jumped to, and **Enter** jumps to the highlighted field (or the first match when nothing is highlighted).
- Pressing **Ctrl+Shift+F** again while the popup is open closes it.
- On a query result grid, **Fields** (in the compact result toolbar) or **Ctrl+Shift+F** opens the same popup as a jump-only picker over the result columns: search, click a field name, or use **Up** / **Down** and **Enter** to jump; there is no layout to edit there.
- The layout is remembered per connection, database and table. A field added to the table later is appended rather than lost.
- Right-click a column header for **Copy Column Name**, **Freeze column**, **Unfreeze**, **Unfreeze all**, **Hide column** and **Refresh**. Frozen fields stay at the left while the rest scrolls.

## The row form

The **Form** button opens the selected row in the right-hand pane. Each field becomes a labelled editor with its type and comment, so a wide table or a long JSON document is easier to read than in a horizontal grid.

![The row form on the right](./assets/en/table-form.png)

- Typing stages the value in the grid's pending edit; **Enter** or **Ctrl+S** saves it.
- **Esc** restores the page's value for that field.
- A temporal field has the same `…` picker as the grid cell; a long text or JSON value gets a resizable multi-line editor with a format switch.

## Table actions

- **Design Table** (**Ctrl+D**) opens the [table designer](./table-designer.html) with fields, indexes, foreign keys, unique keys, checks and options; its **SQL Preview** shows the script before saving.
- The object context menu also offers **Object Info**, **Script As**, **Copy**, **Dump SQL File**, **Rename** (**F2**), **Empty Table**, **Truncate Table** and **Delete**. Destructive actions go through the shared confirmation dialog. **Object Info** opens the table's details and DDL in the right-hand pane (see [The main window](./workspace.html)).
- The detailed object list shows the engine's table overview: rows, data length, index length, engine, collation, auto-increment and modification date. Row counts and data sizes are reported across the supported engines whenever their catalogs expose them.
- In the Tables detailed list, the **Configure Columns** button at the right end of the toolbar toggles columns and lets you drag them into a new order; **Reset to Default** restores the default layout. Click a column header to sort the list; the chosen sort is remembered for each list page.
- **Import** and **Export** open the [wizards](./import-export.html) for Excel, CSV, TXT, SQL and `.xlsx`.

## Multi-selection and copying

- The object list supports multi-selection: **Ctrl/Cmd + click** toggles a row, **Shift + click** extends from the anchor, and a rubber-band drag selects every intersected row.
- **Open** or **Enter** opens every selected table as a tab; a table that is already open is activated instead of duplicated. **Export** and **Dump SQL File** work on every selected table or view, while **Empty Table**, **Truncate Table**, **Delete** and **Copy** apply to every selected table. Actions that only make sense for one object — **Design**, **Rename**, **Import**, **Script As** and **Object Info** — are disabled while several rows are selected.
- **Copy** in the object context menu duplicates structure and data or structure only. Copying one table opens a **Copy Table** dialog with the next free name in the `<name>-copy`, `<name>-copy1`, `<name>-copy2` pattern filled in; copying several tables from **Copy** gives each a free name in that pattern, while pasting several copied tables with **Ctrl+V** asks for confirmation first. Renaming and copying show a progress card while the server works.
- **Copy Table Name** in the object context menu copies the selected table name(s) to the clipboard, one per line for a multi-selection.
- **Ctrl+C** in the object list also copies the selected object name(s) to the clipboard and, for SQL tables, remembers them so **Ctrl+V** duplicates those tables in their database.
