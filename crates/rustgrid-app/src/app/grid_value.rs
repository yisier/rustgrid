//! The grid's cell editor panel (编辑), opened by F2, the toolbar's 编辑 item or the grid context
//! menu: a Navicat-style panel under the rows with 文本 / JSON / 十六进制 / 图像 / 图形 tabs for
//! the selected cell.
//!
//! The 文本 tab is the multi-line editor (issue #80); JSON pretty-prints and edits valid JSON;
//! hex, image and geometry are viewers for the same cell. 保存 (Ctrl/⌘+S) stages the value through
//! the in-place editor's commit path (undo, pending inserts and the unsaved marker behave exactly
//! as for an inline edit) and keeps the panel open with the saved value as the new baseline. F2
//! (or the toolbar / context-menu 编辑 action) saves and closes, and Esc closes without applying.
//! Read-only grids keep every tab as a viewer.

use std::sync::Arc;

use super::geometry_preview;
use super::*;
use base64::Engine as _;
use gpui::{Image, ImageFormat, ObjectFit};
use gpui_kit::base::SelectableText;

/// The cell editor's default height in a table grid, in px; dragged by its top handle.
pub(super) const VALUE_EDITOR_HEIGHT: f32 = 280.0;
/// A query result grid opens the cell editor at a compact height so the result rows stay visible.
pub(super) const QUERY_VALUE_EDITOR_HEIGHT: f32 = 160.0;
const VALUE_EDITOR_MIN_HEIGHT: f32 = 120.0;
/// The grid rows keep at least this much height when the editor panel grows.
const VALUE_EDITOR_KEEP_GRID_HEIGHT: f32 = 140.0;
const VALUE_EDITOR_FALLBACK_MAX_HEIGHT: f32 = 720.0;
/// How much of a binary value the 十六进制 tab dumps before truncating.
const HEX_DUMP_LIMIT: usize = 16 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditorTab {
    Text,
    Json,
    Hex,
    Image,
    Geometry,
}

impl EditorTab {
    const ALL: [Self; 5] = [
        Self::Text,
        Self::Json,
        Self::Hex,
        Self::Image,
        Self::Geometry,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Json => "json",
            Self::Hex => "hex",
            Self::Image => "image",
            Self::Geometry => "geometry",
        }
    }

    fn label(self) -> String {
        match self {
            Self::Text => t!("grid.editor.tab.text").to_string(),
            Self::Json => t!("grid.editor.tab.json").to_string(),
            Self::Hex => t!("grid.editor.tab.hex").to_string(),
            Self::Image => t!("grid.editor.tab.image").to_string(),
            Self::Geometry => t!("grid.editor.tab.geometry").to_string(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditorFocus {
    Text,
    Json,
    /// A viewer tab has no editable widget: keep keyboard focus on the panel so Esc / F2 /
    /// Ctrl+Enter still work.
    Panel,
}

/// The values and content flags a cell contributes to the editor tabs when it is loaded.
struct EditorCellSnapshot {
    value: String,
    column: String,
    /// The raw bytes when the underlying cell is a binary value (`CellValue::Bytes`).
    bytes: Option<Vec<u8>>,
    /// The SRID carried by the cell itself, when it was a spatial value.
    geometry_srid: Option<u32>,
    geometry_swap: bool,
    geometry_auto_swapped: bool,
    image: Option<Arc<Image>>,
}

/// An open cell editor panel.
pub(super) struct ValueEditor {
    row: usize,
    col: usize,
    column: String,
    /// The value it was loaded with, to tell whether the panel's text was changed.
    original: String,
    /// The 文本 tab's multi-line editor; also the canonical source for the viewer tabs.
    editor: Entity<ui::SqlEditor>,
    /// The JSON tab's editor, built lazily the first time a valid JSON value is shown there.
    json_editor: Option<Entity<ui::SqlEditor>>,
    /// The pretty JSON last loaded into the JSON editor, so merely viewing/switching tabs does
    /// not dirty the cell.
    json_baseline: String,
    json_error: Option<String>,
    active_tab: EditorTab,
    /// An error shown above the active tab (for example, refusing to save invalid JSON).
    tab_error: Option<String>,
    focus_pending: Option<EditorFocus>,
    panel_focus: FocusHandle,
    bytes: Option<Vec<u8>>,
    geometry_srid: Option<u32>,
    geometry_swap: bool,
    geometry_auto_swapped: bool,
    image: Option<Arc<Image>>,
    /// Whether each editable tab differs from what was loaded (文本 vs the cell value, JSON vs
    /// the pretty JSON baseline). Updated from the editors' change callbacks without reading the
    /// editor currently raising the event.
    text_dirty: bool,
    json_dirty: bool,
}

impl GridView {
    /// F2 / toolbar / context menu 编辑: open the cell editor on the cursor cell, or save and
    /// close it when it is already open (closing any in-place editor first).
    pub(super) fn open_value_editor(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.value_editor.is_some() {
            self.save_and_close_value_editor(window, cx);
            return;
        }
        let Some((row, col)) = self
            .state
            .selection
            .as_ref()
            .map(|selection| selection.active_cursor())
        else {
            return;
        };
        if row >= self.display_row_count() || col >= self.state.visible_columns {
            return;
        }
        if self.cell_editor.is_some() {
            self.commit_editor(cx);
        }
        let snapshot = self.editor_cell_snapshot(row, col);
        let options = ui::SqlEditorOptions {
            language: "text".into(),
            line_number: true,
            readonly: !self.state.editable,
            ..Default::default()
        };
        let weak = self.self_weak.clone();
        let editor = cx.new(|cx| {
            ui::SqlEditor::new(cx)
                .options(options)
                .on_change(Rc::new(move |text, cx| {
                    let _ = weak.update(cx, |grid, cx| {
                        grid.editor_text_changed(false, text, cx);
                    });
                }))
        });
        editor.update(cx, |editor, cx| {
            editor.set_text(snapshot.value.clone(), cx);
            // Focus it as soon as it exists: the very next key belongs to the panel.
            editor.focus_when_ready(window, cx);
        });
        let panel_focus = cx.focus_handle();
        self.state.selection = Some(CellSelection::new(row, col));
        self.value_editor = Some(ValueEditor {
            row,
            col,
            column: snapshot.column,
            original: snapshot.value,
            editor,
            json_editor: None,
            json_baseline: String::new(),
            json_error: None,
            active_tab: EditorTab::Text,
            tab_error: None,
            focus_pending: None,
            panel_focus,
            bytes: snapshot.bytes,
            geometry_srid: snapshot.geometry_srid,
            geometry_swap: snapshot.geometry_swap,
            geometry_auto_swapped: snapshot.geometry_auto_swapped,
            image: snapshot.image,
            text_dirty: false,
            json_dirty: false,
        });
        if self.state.sql.is_some()
            && let Some(app) = self.app.upgrade()
        {
            let grid_id = self.state.id;
            let editor_height = self.value_editor_height;
            cx.defer_in(window, move |_grid, window, cx| {
                app.update(cx, |app, cx| {
                    app.ensure_query_result_height_for_grid(grid_id, editor_height, window, cx);
                });
            });
        }
        cx.notify();
    }

    /// Read everything a cell contributes to the panel. The text is the staged edit when one
    /// exists (exactly like the grid), else the loaded cell's edit string.
    fn editor_cell_snapshot(&self, row: usize, col: usize) -> EditorCellSnapshot {
        let column_info = self.state.columns.get(col);
        let column = column_info
            .map(|column| column.name.clone())
            .unwrap_or_default();
        let staged = self.staged_value(row, col).cloned();
        let staged_present = staged.is_some();
        let mut underlying: Option<&CellValue> = None;
        let mut page_value = String::new();
        let mut page_null = true;
        if let Some(GridRow::Data(data)) = self.row_at(row)
            && let Some(cell) = self
                .state
                .rows
                .get(data)
                .and_then(|values| values.get(self.state.source_col(col)))
        {
            underlying = Some(cell);
            page_value = cell.as_edit_string();
            page_null = matches!(cell, CellValue::Null);
        }
        let (value, _is_null) = match staged {
            Some(Some(value)) => (value, false),
            Some(None) => (String::new(), true),
            None => (page_value, page_null),
        };
        let bytes = if staged_present {
            None
        } else {
            match underlying {
                Some(CellValue::Bytes(bytes)) => Some(bytes.clone()),
                _ => None,
            }
        };

        // A driver-decoded geometry (or WKT text in a spatial column) supplies the SRID and the
        // initial X/Y axis order for the 图形 tab. Normal text stays cheap: WKT parsing bails on
        // the first non-geometry keyword.
        let cell_geometry = underlying
            .zip(column_info)
            .and_then(|(cell, column)| geometry_preview::cell_geometry_value(cell, column));
        let cell_srid = cell_geometry.as_ref().and_then(|(_, srid)| *srid);
        let probe = cell_geometry
            .as_ref()
            .map(|(wkt, _)| wkt.as_str())
            .unwrap_or(value.as_str());
        let preview = geometry_preview::preview_from_wkt(probe, cell_srid);
        let geometry_srid = preview
            .as_ref()
            .and_then(|preview| preview.srid)
            .or(cell_srid);
        let geometry_swap = preview.as_ref().is_some_and(|preview| preview.swap_xy);
        let geometry_auto_swapped = geometry_swap;
        let image = image_from_value(bytes.as_deref(), &value);

        EditorCellSnapshot {
            value,
            column,
            bytes,
            geometry_srid,
            geometry_swap,
            geometry_auto_swapped,
            image,
        }
    }

    /// Switch the panel to another tab. Leaving the JSON tab keeps any JSON edits by copying them
    /// into the text editor; entering JSON pretty-prints a valid value.
    fn switch_editor_tab(&mut self, tab: EditorTab, cx: &mut Context<'_, Self>) {
        let editable = self.state.editable;
        let Some(active) = self.value_editor.as_ref().map(|panel| panel.active_tab) else {
            return;
        };
        if active == tab {
            if let Some(panel) = self.value_editor.as_mut() {
                panel.tab_error = None;
                panel.focus_pending = Some(match tab {
                    EditorTab::Text => EditorFocus::Text,
                    EditorTab::Json if panel.json_error.is_none() => EditorFocus::Json,
                    _ => EditorFocus::Panel,
                });
                cx.notify();
            }
            return;
        }
        if active == EditorTab::Json
            && let Some(panel) = self.value_editor.as_mut()
        {
            if panel.json_error.is_none()
                && let Some(editor) = &panel.json_editor
            {
                let json_text = editor.read(cx).text().to_string();
                if json_text != panel.json_baseline {
                    panel
                        .editor
                        .update(cx, |editor, cx| editor.set_text(json_text, cx));
                }
            }
            panel.json_error = None;
            panel.tab_error = None;
        }
        let Some(panel) = self.value_editor.as_mut() else {
            return;
        };
        panel.tab_error = None;
        match tab {
            EditorTab::Text => {
                panel.active_tab = EditorTab::Text;
                panel.focus_pending = Some(EditorFocus::Text);
            }
            EditorTab::Json => {
                let text = panel.editor.read(cx).text().to_string();
                prepare_json_panel(panel, &text, editable, cx);
                panel.active_tab = EditorTab::Json;
                panel.focus_pending = Some(if panel.json_error.is_some() {
                    EditorFocus::Panel
                } else {
                    EditorFocus::Json
                });
            }
            EditorTab::Image => {
                let text = panel.editor.read(cx).text().to_string();
                panel.image = image_from_value(panel.bytes.as_deref(), &text);
                panel.active_tab = EditorTab::Image;
                panel.focus_pending = Some(EditorFocus::Panel);
            }
            other => {
                panel.active_tab = other;
                panel.focus_pending = Some(EditorFocus::Panel);
            }
        }
        self.sync_editor_dirty(cx);
        cx.notify();
    }

    /// An edit changed one of the two editor entities (typing or undo/redo). This runs inside
    /// that editor's own update/subscription, so it must never `read` the editor entity again:
    /// compare the text handed to the callback instead.
    fn editor_text_changed(&mut self, json: bool, text: &str, cx: &mut Context<'_, Self>) {
        let Some(panel) = self.value_editor.as_mut() else {
            return;
        };
        let was_dirty = panel.text_dirty || panel.json_dirty;
        if json {
            panel.json_dirty = text != panel.json_baseline.as_str();
        } else {
            panel.text_dirty = text != panel.original.as_str();
        }
        if was_dirty != (panel.text_dirty || panel.json_dirty) {
            cx.notify();
        }
    }

    /// Recompute the header 保存 state safely outside any editor callback (loading a cell,
    /// switching tabs, formatting JSON). Read-only programmatic `set_text` calls suppress
    /// `on_change`, so viewing a tab or changing cells never dirty the panel.
    fn sync_editor_dirty(&mut self, cx: &mut Context<'_, Self>) {
        let Some(panel) = self.value_editor.as_mut() else {
            return;
        };
        let was_dirty = panel.text_dirty || panel.json_dirty;
        panel.text_dirty = panel.editor.read(cx).text() != panel.original.as_str();
        panel.json_dirty = panel.active_tab == EditorTab::Json
            && panel.json_error.is_none()
            && panel
                .json_editor
                .as_ref()
                .is_some_and(|editor| editor.read(cx).text() != panel.json_baseline.as_str());
        if was_dirty != (panel.text_dirty || panel.json_dirty) {
            cx.notify();
        }
    }

    fn toggle_editor_geometry_swap(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(panel) = self.value_editor.as_mut() {
            panel.geometry_swap = !panel.geometry_swap;
            cx.notify();
        }
    }

    /// Write `text` into `(row, col)` through the in-place editor's commit path (undo, pending
    /// inserts and auto-commit behave as for an inline edit), keeping the current selection.
    fn store_cell_text(
        &mut self,
        (row, col): (usize, usize),
        text: String,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if !self.state.editable {
            return;
        }
        let selection = self.state.selection.take();
        self.state.selection = Some(CellSelection::new(row, col));
        self.begin_edit((row, col), None, window, cx);
        if let Some(cell_editor) = self.cell_editor.as_mut() {
            cell_editor.value = text;
        }
        self.commit_editor(cx);
        self.state.selection = selection;
    }

    /// While the panel is open, follow the grid's cursor: when it moved to another cell, save a
    /// changed value into the old cell first, then show the new cell's value.
    fn follow_cursor(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(cursor) = self
            .state
            .selection
            .as_ref()
            .map(|selection| selection.active_cursor())
        else {
            return;
        };
        let Some(old) = (|| {
            let panel = self.value_editor.as_ref()?;
            (cursor != (panel.row, panel.col)).then_some((panel.row, panel.col))
        })() else {
            return;
        };
        if cursor.0 >= self.display_row_count() || cursor.1 >= self.state.visible_columns {
            return;
        }
        let (text, original) = {
            let Some(panel) = self.value_editor.as_ref() else {
                return;
            };
            if panel.active_tab == EditorTab::Json
                && panel.json_error.is_none()
                && let Some(editor) = &panel.json_editor
            {
                let json_text = editor.read(cx).text().to_string();
                if json_text != panel.json_baseline {
                    panel
                        .editor
                        .update(cx, |editor, cx| editor.set_text(json_text, cx));
                }
            }
            (
                panel.editor.read(cx).text().to_string(),
                panel.original.clone(),
            )
        };
        if text != original {
            self.store_cell_text(old, text, window, cx);
        }
        let snapshot = self.editor_cell_snapshot(cursor.0, cursor.1);
        let editable = self.state.editable;
        let active = self
            .value_editor
            .as_ref()
            .map(|panel| panel.active_tab)
            .unwrap_or(EditorTab::Text);
        let Some(panel) = self.value_editor.as_mut() else {
            return;
        };
        panel.row = cursor.0;
        panel.col = cursor.1;
        panel.column = snapshot.column;
        panel.original = snapshot.value.clone();
        panel.bytes = snapshot.bytes;
        panel.geometry_srid = snapshot.geometry_srid;
        panel.geometry_swap = snapshot.geometry_swap;
        panel.geometry_auto_swapped = snapshot.geometry_auto_swapped;
        panel.image = snapshot.image;
        panel.tab_error = None;
        panel.json_error = None;
        panel.text_dirty = false;
        panel.json_dirty = false;
        panel
            .editor
            .update(cx, |editor, cx| editor.set_text(snapshot.value.clone(), cx));
        if active == EditorTab::Json {
            prepare_json_panel(panel, &snapshot.value, editable, cx);
        }
    }

    /// Apply the cell editor's active value to its cell (when the grid is editable) and keep the
    /// panel open on the same cell. The loaded baseline becomes the saved value, so 保存 turns
    /// muted again until the next change. Returns false when the JSON tab holds invalid JSON and
    /// nothing was applied.
    fn save_value_editor(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> bool {
        if self.saving || self.busy.is_some() {
            return false;
        }
        let Some(panel) = self.value_editor.as_mut() else {
            return false;
        };
        let active_tab = panel.active_tab;
        if active_tab == EditorTab::Json {
            if panel.json_error.is_some() {
                panel.tab_error = Some(t!("grid.editor.invalid_json_save").to_string());
                panel.focus_pending = Some(EditorFocus::Panel);
                cx.notify();
                return false;
            }
            if let Some(json_editor) = &panel.json_editor {
                let json_text = json_editor.read(cx).text().to_string();
                if serde_json::from_str::<serde_json::Value>(&json_text).is_err() {
                    panel.tab_error = Some(t!("grid.editor.invalid_json_save").to_string());
                    panel.focus_pending = Some(EditorFocus::Json);
                    cx.notify();
                    return false;
                }
                if json_text != panel.json_baseline {
                    panel
                        .editor
                        .update(cx, |editor, cx| editor.set_text(json_text.clone(), cx));
                }
            }
        }
        let Some(panel) = self.value_editor.as_mut() else {
            return false;
        };
        let text = panel.editor.read(cx).text().to_string();
        let original = panel.original.clone();
        let (row, col) = (panel.row, panel.col);
        let changed = self.state.editable && text != original;
        if changed {
            self.store_cell_text((row, col), text.clone(), window, cx);
        }
        let Some(panel) = self.value_editor.as_mut() else {
            return false;
        };
        let json_text = if active_tab == EditorTab::Json && panel.json_error.is_none() {
            panel
                .json_editor
                .as_ref()
                .map(|editor| editor.read(cx).text().to_string())
        } else {
            None
        };
        panel.original = text;
        panel.text_dirty = false;
        panel.json_dirty = false;
        panel.tab_error = None;
        if let Some(json_text) = json_text {
            panel.json_baseline = json_text;
        }
        panel.focus_pending = Some(match active_tab {
            EditorTab::Text => EditorFocus::Text,
            EditorTab::Json if panel.json_error.is_none() => EditorFocus::Json,
            _ => EditorFocus::Panel,
        });
        cx.notify();
        if changed || self.has_pending_edits() {
            // 保存 writes the cell immediately like the grid's own Save / Ctrl+S: the drivers
            // commit the update transaction before the page reloads, while the panel stays open.
            self.save_grid(cx);
        }
        true
    }

    /// Begin dragging the cell editor panel's top handle to change its height.
    fn start_value_editor_resize(&mut self, pointer_y: f32, cx: &mut Context<'_, Self>) {
        self.value_editor_resize = Some((pointer_y, self.value_editor_height));
        cx.notify();
    }

    /// The height limits of the cell editor panel: a usable minimum and enough room left for the
    /// grid rows above it. A query result grid also keeps its result toolbar and footer visible.
    fn value_editor_height_bounds(&self) -> (f32, f32) {
        let pane = f32::from(self.grid_pane_bounds.borrow().size.height);
        let keep = if self.state.sql.is_some() {
            QUERY_GRID_CHROME_HEIGHT + QUERY_RESULT_VISIBLE_GRID_MIN_HEIGHT
        } else {
            VALUE_EDITOR_KEEP_GRID_HEIGHT
        };
        let max = if pane > 0.0 {
            (pane - keep).max(VALUE_EDITOR_MIN_HEIGHT)
        } else {
            VALUE_EDITOR_FALLBACK_MAX_HEIGHT
        };
        (VALUE_EDITOR_MIN_HEIGHT, max)
    }

    /// Follow the pointer while the cell editor's top handle is dragged (dragging up grows the
    /// panel).
    pub(super) fn value_editor_resize_drag(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<'_, Self>,
    ) {
        let Some((start_y, start_height)) = self.value_editor_resize else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.value_editor_resize = None;
            cx.notify();
            return;
        }
        let (min, max) = self.value_editor_height_bounds();
        let delta = start_y - f32::from(event.position.y);
        self.value_editor_height = (start_height + delta).clamp(min, max);
        cx.notify();
    }

    /// Apply the active value and close the panel (F2 / the toolbar or context-menu Edit action
    /// while it is already open). Invalid JSON keeps the panel open with its error.
    fn save_and_close_value_editor(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.save_value_editor(window, cx) {
            self.close_value_editor(window, cx);
        }
    }

    /// Whether the open cell editor panel holds unsaved text. Switching to the whole-page JSON
    /// view drops the panel, so it blocks the switch like a staged cell edit.
    pub(super) fn value_editor_dirty(&self, cx: &App) -> bool {
        let Some(panel) = self.value_editor.as_ref() else {
            return false;
        };
        panel.text_dirty
            || panel.json_dirty
            || panel.editor.read(cx).live_text(cx) != panel.original.as_str()
            || (panel.active_tab == EditorTab::Json
                && panel.json_error.is_none()
                && panel.json_editor.as_ref().is_some_and(|editor| {
                    editor.read(cx).live_text(cx) != panel.json_baseline.as_str()
                }))
    }

    /// Close the cell editor without saving.
    fn close_value_editor(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let sql_grid = self.state.sql.is_some();
        if self.value_editor.take().is_some() {
            window.focus(&self.focus, cx);
            if sql_grid && let Some(app) = self.app.upgrade() {
                cx.defer_in(window, move |_grid, _window, cx| {
                    app.update(cx, |_app, cx| cx.notify());
                });
            }
            cx.notify();
        }
    }

    /// The cell editor panel under the grid, when it is open.
    pub(super) fn render_value_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Option<AnyElement> {
        self.follow_cursor(window, cx);
        let theme = self.theme;
        let editable = self.state.editable;
        let busy = self.saving || self.busy.is_some();
        let value_editor_height = self.value_editor_height;
        let value_editor = self.value_editor.as_mut()?;
        if let Some(target) = value_editor.focus_pending {
            let focused = match target {
                EditorFocus::Text => value_editor
                    .editor
                    .update(cx, |editor, cx| editor.focus(window, cx)),
                EditorFocus::Json => value_editor
                    .json_editor
                    .as_ref()
                    .is_some_and(|editor| editor.update(cx, |editor, cx| editor.focus(window, cx))),
                EditorFocus::Panel => {
                    window.focus(&value_editor.panel_focus, cx);
                    true
                }
            };
            if focused {
                value_editor.focus_pending = None;
            } else {
                cx.notify();
            }
        }
        let panel_focus = value_editor.panel_focus.clone();
        let column = value_editor.column.clone();
        let active_tab = value_editor.active_tab;
        let tab_error = value_editor.tab_error.clone();
        let json_error = value_editor.json_error.clone();
        let json_editor = value_editor.json_editor.clone();
        let text_editor = value_editor.editor.clone();
        let image = value_editor.image.clone();
        let bytes = value_editor.bytes.clone();
        let geometry_srid = value_editor.geometry_srid;
        let geometry_swap = value_editor.geometry_swap;
        let geometry_auto_swapped = value_editor.geometry_auto_swapped;
        let dirty = value_editor.text_dirty || value_editor.json_dirty;

        let mut tabs = div().flex().flex_row().items_center().h_full();
        for tab in EditorTab::ALL {
            let active = active_tab == tab;
            tabs =
                tabs.child(
                    div()
                        .id(SharedString::from(format!("editor-tab-{}", tab.id())))
                        .flex()
                        .flex_row()
                        .items_center()
                        .h_full()
                        .px_3()
                        .cursor_pointer()
                        .text_size(px(12.0))
                        .whitespace_nowrap()
                        .font_weight(if active {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(rgb(if active {
                            theme.brand
                        } else {
                            theme.text_muted
                        }))
                        .border_b_2()
                        .border_color(rgb(if active {
                            theme.brand
                        } else {
                            theme.toolbar_bg
                        }))
                        .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
                        .on_click(cx.listener(move |this, _event, _window, cx| {
                            this.switch_editor_tab(tab, cx)
                        }))
                        .child(tab.label()),
                );
        }
        let tab_bar = div()
            .flex()
            .flex_row()
            .items_center()
            .h(px(28.0))
            .flex_none()
            .bg(rgb(theme.toolbar_bg))
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .h_full()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(tabs),
            )
            .child({
                let save_shortcut = shortcut_label("secondary-s", cx.platform_info().os);
                let save_button = editor_header_action(
                    theme,
                    "editor-save",
                    "icons/save.svg",
                    t!("grid.editor.save").to_string(),
                    format!("{} ({save_shortcut})", t!("grid.editor.save")),
                    editable && dirty && !busy,
                    true,
                    cx.listener(|this, _event, window, cx| {
                        this.save_value_editor(window, cx);
                    }),
                );
                let close_button = editor_header_action(
                    theme,
                    "editor-close",
                    "icons/cross.svg",
                    t!("grid.editor.close").to_string(),
                    format!("{} (Esc)", t!("grid.editor.close")),
                    true,
                    false,
                    cx.listener(|this, _event, window, cx| this.close_value_editor(window, cx)),
                );
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .flex_none()
                    .gap_1()
                    .pr_2()
                    .child(
                        div()
                            .px_1()
                            .whitespace_nowrap()
                            .text_size(px(11.0))
                            .text_color(rgb(theme.text_muted))
                            .child(column.clone()),
                    )
                    .child(save_button)
                    .child(close_button)
            });

        let text_body = div()
            .flex()
            .flex_1()
            .min_h(px(0.0))
            .child(text_editor.clone())
            .into_any_element();

        let json_body = if let Some(error) = json_error {
            editor_message(theme, error)
        } else if let Some(editor) = json_editor {
            div()
                .flex()
                .flex_1()
                .min_h(px(0.0))
                .child(editor)
                .into_any_element()
        } else {
            editor_message(theme, t!("grid.editor.invalid_json").to_string())
        };

        let hex_body = {
            let current = match &bytes {
                Some(bytes) => bytes.clone(),
                None => text_editor.read(cx).text().as_bytes().to_vec(),
            };
            if current.is_empty() {
                editor_message(theme, t!("grid.editor.empty").to_string())
            } else {
                let count = current.len();
                let (dump, truncated) = hex_dump(&current, HEX_DUMP_LIMIT);
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .flex_none()
                            .px_3()
                            .pt_1()
                            .pb_1()
                            .text_size(px(11.0))
                            .text_color(rgb(theme.text_muted))
                            .child(t!("grid.editor.bytes", count = count).to_string())
                            .when(truncated, |row| {
                                row.child(
                                    t!("grid.editor.hex_truncated", count = HEX_DUMP_LIMIT)
                                        .to_string(),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("cell-editor-hex-scroll")
                            .flex_1()
                            .min_h(px(0.0))
                            .overflow_y_scroll()
                            .px_3()
                            .pb_2()
                            .font_family("Consolas")
                            .text_size(px(11.5))
                            .text_color(rgb(theme.text))
                            .child(SelectableText::new("cell-editor-hex-dump", dump)),
                    )
                    .into_any_element()
            }
        };

        let image_body = if let Some(image) = image {
            div()
                .flex()
                .flex_1()
                .min_h(px(0.0))
                .items_center()
                .justify_center()
                .p_3()
                .child(
                    img(ImageSource::Image(image))
                        .w_full()
                        .h_full()
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element()
        } else {
            editor_message(theme, t!("grid.editor.not_image").to_string())
        };

        let geometry_text = text_editor.read(cx).text().to_string();
        let geometry_body = match geometry_preview::preview_from_wkt(&geometry_text, geometry_srid)
        {
            Some(preview) => {
                let srid_text = preview
                    .srid
                    .map(|srid| srid.to_string())
                    .unwrap_or_else(|| t!("grid.geometry.srid_unknown").to_string());
                let copy_wkt = geometry_text.clone();
                let header = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .flex_none()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .min_w(px(0.0))
                            .child(editor_stat(
                                theme,
                                t!("grid.geometry.type").to_string(),
                                preview.kind.to_string(),
                            ))
                            .child(editor_stat(
                                theme,
                                t!("grid.geometry.srid").to_string(),
                                srid_text,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .flex_none()
                            .child(ui::popup_button(
                                "editor-geometry-swap",
                                t!("grid.geometry.swap_xy").to_string(),
                                false,
                                theme,
                                cx.listener(|this, _event, _window, cx| {
                                    this.toggle_editor_geometry_swap(cx)
                                }),
                            ))
                            .child(ui::popup_button(
                                "editor-geometry-copy",
                                t!("grid.geometry.copy_wkt").to_string(),
                                false,
                                theme,
                                move |_event, _window, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        copy_wkt.clone(),
                                    ));
                                },
                            )),
                    );
                let mut body = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .min_w(px(0.0))
                    .gap_1()
                    .px_3()
                    .pt_1()
                    .pb_2()
                    .child(header)
                    .child(geometry_preview::geometry_canvas_flex(
                        theme,
                        preview.features.clone(),
                        geometry_swap,
                    ));
                if geometry_auto_swapped && geometry_swap {
                    body = body.child(
                        div()
                            .flex_none()
                            .text_size(px(11.0))
                            .text_color(rgb(theme.text_muted))
                            .child(t!("grid.geometry.auto_swapped").to_string()),
                    );
                }
                body.into_any_element()
            }
            None => editor_message(theme, t!("grid.geometry.unparsable").to_string()),
        };
        let body = match active_tab {
            EditorTab::Text => text_body,
            EditorTab::Json => json_body,
            EditorTab::Hex => hex_body,
            EditorTab::Image => image_body,
            EditorTab::Geometry => geometry_body,
        };
        let resize_handle = div()
            .id("grid-value-editor-resize")
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .w_full()
            .h(px(7.0))
            .flex_none()
            .bg(rgb(theme.toolbar_bg))
            .cursor_row_resize()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                    this.start_value_editor_resize(f32::from(event.position.y), cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .w(px(32.0))
                    .h(px(2.0))
                    .rounded_full()
                    .bg(rgb(theme.border)),
            );

        let mut content = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0));
        if let Some(error) = tab_error {
            content = content.child(
                div()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .bg(rgb(theme.danger))
                    .text_color(rgb(0xFFFFFF))
                    .text_size(px(11.5))
                    .child(error),
            );
        }
        content = content.child(body);

        Some(
            div()
                .id("grid-value-editor")
                .flex()
                .flex_col()
                .flex_none()
                .w_full()
                .h(px(value_editor_height))
                .border_t_1()
                .border_color(rgb(theme.border))
                .bg(rgb(theme.input_bg))
                .track_focus(&panel_focus)
                // Ctrl/⌘+S applies the value and keeps the panel open; F2 applies and closes;
                // Esc closes without applying. Captured before the editor sees them.
                .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    let keystroke = &event.keystroke;
                    let secondary = keystroke.modifiers.control || keystroke.modifiers.platform;
                    if keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_value_editor(window, cx);
                    } else if keystroke.key == "f2" && !secondary {
                        cx.stop_propagation();
                        this.save_and_close_value_editor(window, cx);
                    } else if keystroke.key.eq_ignore_ascii_case("s")
                        && secondary
                        && !keystroke.modifiers.shift
                    {
                        cx.stop_propagation();
                        this.save_value_editor(window, cx);
                    }
                }))
                .child(resize_handle)
                .child(tab_bar)
                .child(content)
                .into_any_element(),
        )
    }
}

/// A compact flat action for the cell editor's header (save / close), with a shortcut tooltip.
#[allow(clippy::too_many_arguments)]
fn editor_header_action(
    theme: Theme,
    id: &'static str,
    icon: &'static str,
    label: String,
    tooltip: String,
    enabled: bool,
    accent: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let color = if enabled {
        if accent { theme.brand } else { theme.text }
    } else {
        theme.text_muted
    };
    let mut action = div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .h(px(22.0))
        .px_2()
        .rounded_sm()
        .whitespace_nowrap()
        .text_size(px(11.5))
        .text_color(rgb(color))
        .tooltip(ui::text_tooltip(tooltip))
        .child(
            svg()
                .path(icon)
                .w(px(13.0))
                .h(px(13.0))
                .flex_none()
                .text_color(rgb(color)),
        )
        .child(label);
    if enabled {
        action = action
            .cursor_pointer()
            .hover(move |style| style.bg(rgb(theme.button_hover_bg)))
            .on_click(on_click);
    }
    action
}

fn editor_stat(theme: Theme, label: String, value: String) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .child(
            div()
                .text_size(px(11.0))
                .text_color(rgb(theme.text_muted))
                .child(label),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(theme.text))
                .child(value),
        )
}

fn editor_message(theme: Theme, message: String) -> AnyElement {
    div()
        .flex()
        .flex_1()
        .min_h(px(0.0))
        .items_center()
        .justify_center()
        .px_4()
        .text_size(px(12.0))
        .text_color(rgb(theme.text_muted))
        .child(message)
        .into_any_element()
}

/// Pretty-print `text` into the JSON tab's editor (creating it on first use), or record that the
/// value is not valid JSON. An existing editor is reused so its undo history survives tab
/// switches while the panel opens different cells.
fn prepare_json_panel(
    panel: &mut ValueEditor,
    text: &str,
    editable: bool,
    cx: &mut Context<'_, GridView>,
) {
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(value) => {
            let pretty = serde_json::to_string_pretty(&value).unwrap_or_else(|_| text.to_string());
            panel.json_baseline = pretty.clone();
            if let Some(editor) = &panel.json_editor {
                editor.update(cx, |editor, cx| editor.set_text(pretty, cx));
            } else {
                let options = ui::SqlEditorOptions {
                    language: "json".into(),
                    line_number: true,
                    readonly: !editable,
                    ..Default::default()
                };
                let weak = cx.weak_entity();
                let editor = cx.new(|cx| {
                    ui::SqlEditor::new(cx)
                        .options(options)
                        .on_change(Rc::new(move |text, cx| {
                            let _ = weak.update(cx, |grid, cx| {
                                grid.editor_text_changed(true, text, cx);
                            });
                        }))
                });
                editor.update(cx, |editor, cx| editor.set_text(pretty, cx));
                panel.json_editor = Some(editor);
            }
            panel.json_error = None;
        }
        Err(_) => {
            panel.json_error = Some(t!("grid.editor.invalid_json").to_string());
        }
    }
}

/// Render bytes as a compact 16-byte-row hex dump, capped at `limit` bytes.
fn hex_dump(bytes: &[u8], limit: usize) -> (String, bool) {
    use std::fmt::Write as _;
    let shown = bytes.len().min(limit);
    let truncated = bytes.len() > shown;
    let mut out = String::with_capacity(shown * 4 + 64);
    for (row, chunk) in bytes[..shown].chunks(16).enumerate() {
        let _ = write!(out, "{:08X}  ", row * 16);
        for index in 0..16 {
            match chunk.get(index) {
                Some(byte) => {
                    let _ = write!(out, "{byte:02X} ");
                }
                None => out.push_str("   "),
            }
            if index == 7 {
                out.push(' ');
            }
        }
        out.push(' ');
        for &byte in chunk {
            out.push(if (0x20..=0x7e).contains(&byte) {
                byte as char
            } else {
                '.'
            });
        }
        out.push('\n');
    }
    (out, truncated)
}

/// Guess an image format from magic bytes. Returns `None` for anything that is not a previewable
/// image, so the 图像 tab can explain the value instead of trying to decode it.
fn image_format(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ImageFormat::Png)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(ImageFormat::Jpeg)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(ImageFormat::Gif)
    } else if bytes.starts_with(b"BM") {
        Some(ImageFormat::Bmp)
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(ImageFormat::Webp)
    } else if bytes.starts_with(&[0x49, 0x49, 0x2A, 0x00])
        || bytes.starts_with(&[0x4D, 0x4D, 0x00, 0x2A])
    {
        Some(ImageFormat::Tiff)
    } else if bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        Some(ImageFormat::Ico)
    } else if is_svg_text(std::str::from_utf8(bytes).unwrap_or_default()) {
        Some(ImageFormat::Svg)
    } else {
        None
    }
}

fn is_svg_text(text: &str) -> bool {
    let trimmed = text.trim_start();
    (trimmed.starts_with("<svg")
        || trimmed.starts_with("<?xml")
        || trimmed.starts_with("<!DOCTYPE svg"))
        && trimmed.to_ascii_lowercase().contains("<svg")
}

fn decode_data_uri_image(text: &str) -> Option<Image> {
    let rest = text.trim().strip_prefix("data:image/")?;
    let (meta, payload) = rest.split_once(',')?;
    let (mime, is_base64) = meta
        .split_once(";base64")
        .map_or((meta, false), |(mime, _)| (mime, true));
    if !is_base64 {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload.trim())
        .ok()?;
    let format = match mime.to_ascii_lowercase().as_str() {
        "png" => ImageFormat::Png,
        "jpeg" | "jpg" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "bmp" => ImageFormat::Bmp,
        "webp" => ImageFormat::Webp,
        "svg+xml" => ImageFormat::Svg,
        "tiff" | "tif" => ImageFormat::Tiff,
        "x-icon" | "vnd.microsoft.icon" => ImageFormat::Ico,
        _ => image_format(&bytes)?,
    };
    Some(Image::from_bytes(format, bytes))
}

/// Build a GPUI image from the cell's raw bytes or from text holding a data URI / SVG.
fn image_from_value(bytes: Option<&[u8]>, value: &str) -> Option<Arc<Image>> {
    if let Some(bytes) = bytes {
        let format = image_format(bytes)?;
        return Some(Arc::new(Image::from_bytes(format, bytes.to_vec())));
    }
    let trimmed = value.trim();
    if trimmed.starts_with("data:image/")
        && let Some(image) = decode_data_uri_image(trimmed)
    {
        return Some(Arc::new(image));
    }
    if is_svg_text(trimmed) {
        return Some(Arc::new(Image::from_bytes(
            ImageFormat::Svg,
            value.as_bytes().to_vec(),
        )));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_dump_formats_offsets_and_ascii() {
        let (dump, truncated) = hex_dump(b"PNG\x00\x01", 64);
        assert!(!truncated);
        assert!(dump.starts_with("00000000  50 4E 47 00 01 "));
        assert!(dump.contains("PNG.."));
        let (dump, truncated) = hex_dump(&[0u8; 32], 16);
        assert!(truncated);
        assert_eq!(dump.lines().count(), 1);
    }

    #[test]
    fn detects_common_image_formats() {
        assert_eq!(
            image_format(b"\x89PNG\r\n\x1a\nrest"),
            Some(ImageFormat::Png)
        );
        assert_eq!(
            image_format(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some(ImageFormat::Jpeg)
        );
        assert_eq!(image_format(b"GIF89a..."), Some(ImageFormat::Gif));
        assert_eq!(image_format(b"RIFF1234WEBP..."), Some(ImageFormat::Webp));
        assert_eq!(image_format(b"definitely text"), None);
        assert_eq!(
            image_format(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"),
            Some(ImageFormat::Svg)
        );
    }

    #[test]
    fn builds_images_from_text_values() {
        // 1x1 transparent PNG as a data URI.
        let uri = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
        assert!(image_from_value(None, uri).is_some());
        assert!(image_from_value(None, "POINT(1 2)").is_none());
        assert!(image_from_value(None, "<svg></svg>").is_some());
    }
}
