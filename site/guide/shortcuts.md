# Keyboard shortcuts

These are the built-in defaults. Every command can be searched and rebound in **Options → Shortcuts**; the page's **Reset to Defaults** button restores the defaults. **Ctrl** means **Cmd** on macOS unless a separate Mac shortcut is shown.

## General

| Action | Shortcut |
| --- | --- |
| New query | `Ctrl+Q` (`Cmd+Shift+N` on macOS) |
| Run query | `Ctrl+R` |
| Run selection | `Ctrl+Shift+R` or `Ctrl+Enter` |
| Save query / designer / row form / Edit panel | `Ctrl+S` |
| SQL completion | `Ctrl+Space` (also opens automatically after a space following a clause keyword) |
| Find | `Ctrl+F` |
| Refresh page | `F5` |
| Design selected object | `Ctrl+D` (tree, object list or table grid) |
| New object (object list) | `Ctrl+N` |
| Rename selected object | `F2` |
| Select all | `Ctrl+A` |
| Copy / paste | `Ctrl+C` / `Ctrl+V` |
| Undo / redo (editor or form) | `Ctrl+Z` / `Ctrl+Y` (`Cmd+Shift+Z` on macOS) |
| Editor font size | `Ctrl` + mouse wheel |
| Close tab | `Ctrl+W` (`Cmd+W` on macOS; with no tab open, `Cmd+W` closes the front window) |
| Quit | `Cmd+Q` on macOS |
| Next / previous tab | `Ctrl+Tab` / `Ctrl+Shift+Tab` |

## Grid and form

| Action | Shortcut |
| --- | --- |
| Edit cell in place | `Enter`, double-click, or start typing |
| Open the Edit panel; press again to save and close | `F2` |
| Commit and move down / up | `Enter` / `Shift+Enter` |
| Stage and move right | `Tab` |
| Discard the cell edit / close the Edit panel without applying | `Esc` |
| Save the row | `Ctrl+S` |
| Delete selected rows | `Delete` |
| New record | `Down` on the last row, or the toolbar `+` |
| Find / replace on the page | `Ctrl+F`, or the toolbar **Find**; the selected cell's value or text selected in a cell editor is carried into the field (a page's automatic first selection is not); `Aa` matches case, whole-word matches whole words only |
| Next / previous match | `F3` / `Shift+F3` |
| Field filter popup (search, hide, reorder, jump to a column); press again to close | `Ctrl+Shift+F`, or the toolbar **Fields** |
| Switch form fields | `Tab` / `Shift+Tab` |

## Table designer

- `Tab` / `Shift+Tab` walks the field cells: name → type → every engine cell → next row.
- `Insert` adds a field, `Ctrl+Delete` deletes the selected fields, `Ctrl+Up` / `Ctrl+Down` moves them.
- `Ctrl+F` opens the field search, `Ctrl+S` saves the table, `F6` switches grid ⇄ detail panel.
- In a cell editor, `Up` / `Down` commits and moves one row; `Left` / `Right` stay with the caret.

## Lists and tree

- Arrow keys, `Page Up` / `Page Down` and `Home` / `End` move the selection.
- `Enter` opens the selected object or commits a cell; `Esc` cancels the editor or closes the current panel.
- In the connection tree, `Down` / `Up` from the search box moves into the filtered results.
- `Ctrl` / `Cmd` + click toggles a row, `Shift` + click extends from the anchor, and a rubber-band drag selects every intersected row.
- In the object list, `Ctrl+C` copies the selected object name(s) to the clipboard (one per line for a multi-selection) and, for SQL tables, remembers them so `Ctrl+V` duplicates those tables in their database.

## Customising

Open **Options → Shortcuts**, search for a command, click its key field and press the new combination. A conflict is marked in the list. `↺` restores one default, `✕` removes a binding, and the page's **Reset to Defaults** restores every command.
