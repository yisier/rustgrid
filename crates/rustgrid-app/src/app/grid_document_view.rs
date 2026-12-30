//! The whole-page JSON view for document-store table grids (MongoDB).
//!
//! A document-store grid's columns are only a projection of the fields a sample found. This
//! view asks the driver for the complete documents of the current page
//! (`Connection::page_documents`, same filter/sort/slice as `fetch_page`) and shows them in one
//! read-only, syntax-coloured JSON stream: one object per document, separated by a blank line.
//! It is presentation only — rows, filtering, sorting, paging and writes stay the table grid's.
//!
//! The stream is drawn by a fixed-line-height virtualized list (not a code-editor buffer): a page
//! of a thousand large documents is tens of thousands of lines, and a whole-buffer editor would
//! parse and lay all of it out on open. Only the visible lines are styled and shaped, and each
//! line is coloured by a tiny JSON scanner with the kit's own highlight theme.

use std::ops::Range;

use super::*;
use gpui::HitboxBehavior;
use gpui_kit::base::input::HighlightStyleResolver as _;
use gpui_kit::component::empty::{
    Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, IconName};

/// Line height as a multiple of the editor font size (matches the SQL editor's 1.5).
const DOCUMENT_LINE_HEIGHT_FACTOR: f32 = 1.5;
const DOCUMENT_MIN_LINE_HEIGHT: f32 = 16.0;
/// Approximate advance of one monospace column as a fraction of the font size, for the horizontal
/// scroll extent.
const DOCUMENT_CHAR_WIDTH_FACTOR: f32 = 0.6;
/// Padding between the line-number gutter and the start of the text.
const DOCUMENT_GUTTER_PADDING: f32 = 16.0;

/// Build the editor text for one page's documents: one JSON object per document. The pretty form
/// keeps each document's own pretty-printed text and separates documents with a blank line; the
/// compact form puts each document on one line. A document that cannot be parsed as JSON is kept
/// as the driver sent it.
pub(super) fn page_documents_text(documents: &[String], formatted: bool) -> String {
    if documents.is_empty() {
        return String::new();
    }
    let separator = if formatted { "\n\n" } else { "\n" };
    documents
        .iter()
        .map(|document| {
            let text = document.trim();
            if formatted {
                text.to_string()
            } else {
                serde_json::from_str::<serde_json::Value>(text)
                    .ok()
                    .and_then(|value| serde_json::to_string(&value).ok())
                    .unwrap_or_else(|| text.to_string())
            }
        })
        .collect::<Vec<_>>()
        .join(separator)
}

/// The line-split form of one page's JSON text: the flat text, each line's byte range (newline
/// excluded), and the widest line in columns for the horizontal scroll extent.
pub(super) struct DocumentTextLayout {
    pub text: String,
    pub lines: Vec<(usize, usize)>,
    pub max_columns: usize,
}

pub(super) fn document_text_layout(text: String) -> DocumentTextLayout {
    let mut lines = Vec::new();
    let mut line_start = 0usize;
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            lines.push((line_start, index));
            line_start = index + 1;
        }
    }
    lines.push((line_start, text.len()));
    let mut max_columns = 0usize;
    for &(start, end) in &lines {
        let columns: usize = text[start..end]
            .chars()
            .map(|character| match character {
                '\t' => 4,
                '\u{1100}'.. => 2,
                _ => 1,
            })
            .sum();
        max_columns = max_columns.max(columns);
    }
    DocumentTextLayout {
        text,
        lines,
        max_columns,
    }
}

/// Syntax colours for JSON, read from the kit's active highlight theme so keys, strings, numbers
/// and punctuation match the rest of the app's JSON editors.
#[derive(Clone, Copy, Default)]
struct JsonSyntaxStyles {
    property: Option<HighlightStyle>,
    string: Option<HighlightStyle>,
    number: Option<HighlightStyle>,
    boolean: Option<HighlightStyle>,
    null: Option<HighlightStyle>,
    punctuation: Option<HighlightStyle>,
}

impl JsonSyntaxStyles {
    fn from_app(cx: &App) -> Self {
        let theme = gpui_kit::component::Theme::global(cx);
        let highlight = theme.highlight_theme.as_ref();
        let first = |names: &[&str]| names.iter().find_map(|name| highlight.style(name));
        Self {
            property: first(&["property"]).or_else(|| first(&["string"])),
            string: first(&["string"]),
            number: first(&["number"]),
            boolean: first(&["boolean"]).or_else(|| first(&["keyword"])),
            null: first(&["constant.builtin"]).or_else(|| first(&["constant"])),
            punctuation: first(&["punctuation"]),
        }
    }
}

/// Colour one line of pretty/compact JSON: a tiny scanner covering exactly the tokens the page
/// view paints (strings, property keys, numbers, `true`/`false`, `null`, punctuation). Only the
/// visible lines are scanned, so a multi-megabyte page costs nothing while scrolling.
fn json_line_highlights(
    line: &str,
    styles: &JsonSyntaxStyles,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let bytes = line.as_bytes();
    let mut highlights = Vec::new();
    let mut push = |range: Range<usize>, style: Option<HighlightStyle>| {
        if let Some(style) = style
            && !range.is_empty()
            && style != HighlightStyle::default()
        {
            highlights.push((range, style));
        }
    };
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                let start = index;
                index += 1;
                while index < bytes.len() {
                    match bytes[index] {
                        b'\\' => index = (index + 2).min(bytes.len()),
                        b'"' => {
                            index += 1;
                            break;
                        }
                        _ => index += 1,
                    }
                }
                let mut probe = index;
                while matches!(bytes.get(probe), Some(b' ' | b'\t' | b'\r')) {
                    probe += 1;
                }
                let style = if bytes.get(probe) == Some(&b':') {
                    styles.property
                } else {
                    styles.string
                };
                push(start..index, style);
            }
            b'-' | b'0'..=b'9' => {
                let start = index;
                index += 1;
                while matches!(
                    bytes.get(index),
                    Some(b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
                ) {
                    index += 1;
                }
                push(start..index, styles.number);
            }
            b'{' | b'}' | b'[' | b']' | b',' | b':' => {
                push(index..index + 1, styles.punctuation);
                index += 1;
            }
            b't' if bytes
                .get(index..)
                .is_some_and(|rest| rest.starts_with(b"true")) =>
            {
                push(index..index + 4, styles.boolean);
                index += 4;
            }
            b'f' if bytes
                .get(index..)
                .is_some_and(|rest| rest.starts_with(b"false")) =>
            {
                push(index..index + 5, styles.boolean);
                index += 5;
            }
            b'n' if bytes
                .get(index..)
                .is_some_and(|rest| rest.starts_with(b"null")) =>
            {
                push(index..index + 4, styles.null);
                index += 4;
            }
            _ => index += 1,
        }
    }
    highlights
}

/// The byte offset of `col` characters into `line` (clamped to the end).
fn char_offset(line: &str, col: usize) -> usize {
    if col == 0 {
        return 0;
    }
    line.char_indices()
        .nth(col)
        .map(|(index, _)| index)
        .unwrap_or(line.len())
}

/// Slice `line` by character columns (both clamped to its length).
fn char_slice(line: &str, start_col: usize, end_col: usize) -> &str {
    let start = char_offset(line, start_col);
    let end = char_offset(line, end_col);
    if start <= end {
        line.get(start..end).unwrap_or("")
    } else {
        ""
    }
}

/// Combine a line's JSON token colours with search-match and mouse-selection backgrounds. The
/// first overlay covering a segment wins, so callers pass them in priority order. Overlay ranges
/// are in bytes of `line`; token runs are split at every overlay edge so the highlighted runs
/// stay sorted and non-overlapping.
fn line_render_highlights(
    line: &str,
    styles: &JsonSyntaxStyles,
    overlays: &[(Range<usize>, HighlightStyle)],
) -> Vec<(Range<usize>, HighlightStyle)> {
    let syntax = json_line_highlights(line, styles);
    let overlays: Vec<(Range<usize>, HighlightStyle)> = overlays
        .iter()
        .filter_map(|(range, style)| {
            let range = range.start.min(line.len())..range.end.min(line.len());
            (range.start < range.end).then_some((range, *style))
        })
        .collect();
    if overlays.is_empty() {
        return syntax;
    }
    let mut points = Vec::new();
    for (range, _) in &syntax {
        points.push(range.start);
        points.push(range.end);
    }
    for (range, _) in &overlays {
        points.push(range.start);
        points.push(range.end);
    }
    points.sort_unstable();
    points.dedup();
    let mut highlights = Vec::new();
    for pair in points.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if start >= end {
            continue;
        }
        let mut style = syntax
            .iter()
            .find(|(range, _)| range.start <= start && range.end >= end)
            .map(|(_, style)| *style)
            .unwrap_or_default();
        if let Some((_, overlay)) = overlays
            .iter()
            .find(|(range, _)| range.start < end && range.end > start)
        {
            if let Some(background) = overlay.background_color {
                style.background_color = Some(background);
            }
            if let Some(color) = overlay.color {
                style.color = Some(color);
            }
        }
        if style != HighlightStyle::default() {
            highlights.push((start..end, style));
        }
    }
    highlights
}

impl GridView {
    /// Whether this grid is a document-store table page the whole-page JSON view applies to
    /// (MongoDB collections/views; not query result grids or Redis key pages).
    pub(super) fn document_view_available(&self) -> bool {
        self.state.documents && self.state.sql.is_none() && self.state.key_status.is_none()
    }

    /// Whether this grid's body currently shows the whole-page JSON view.
    pub(super) fn document_view_active(&self) -> bool {
        self.document_view && self.document_view_available()
    }

    /// Switch the grid body between the table and the whole-page JSON view. The table's rows,
    /// selection, filters, sort and paging state are kept untouched either way, so switching back
    /// shows the same page again without a reload.
    pub(super) fn set_document_view(
        &mut self,
        json: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if !self.document_view_available() || self.document_view == json {
            return;
        }
        if json {
            // A click on the switch commits the in-place editor first, exactly like clicking
            // another cell; anything still unsaved then blocks the switch.
            if self.cell_editor.is_some() {
                self.finish_cell_editor(cx);
            }
            if self.has_pending_changes()
                || self.saving
                || self.busy.is_some()
                || self.value_editor_dirty(cx)
            {
                self.show_toast(ToastKind::Info, t!("info.form.save_first").to_string(), cx);
                return;
            }
            // Close cell-bound transient UI; none of it means anything over the document stream.
            // Dropping the value editor is safe: its dirty state just blocked the switch.
            self.value_editor = None;
            self.value_editor_resize = None;
            self.date_picker = None;
            self.enum_menu = None;
            self.field_filter_open = false;
            if let Some(app) = self.app.upgrade() {
                app.update(cx, |app, cx| {
                    if app.form_open {
                        app.toggle_form(cx);
                    }
                });
            }
            // Re-entering the view after a failed load retries instead of showing the old error.
            if self.document_view_page != Some(self.load_epoch)
                && self.document_view_error.is_some()
            {
                self.document_view_requested = None;
                self.document_view_error = None;
            }
            self.document_view = true;
            // The viewer owns the keyboard while it shows, so Ctrl+C / Ctrl+A reach its
            // selection right away (a click inside also focuses it).
            window.focus(&self.document_view_focus, cx);
            self.find.dirty = true;
            self.ensure_document_view_documents(cx);
        } else {
            self.document_view = false;
            self.document_view_selecting = false;
            self.document_view_autoscroll.stop();
            self.find.dirty = true;
            // The JSON view has left the tree; hand the keyboard back to the grid.
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// The page request the grid's rows came from: same filter, sort and slice as `fetch_page`,
    /// so the whole-page documents describe exactly the rows on screen.
    fn document_view_request(&self) -> PageRequest {
        PageRequest::new(self.state.page_index, self.state.page_size)
            .with_order_by(self.state.sort_columns())
            .with_filter(self.state.filter_conditions())
            .with_skip_total(true)
    }

    /// Fetch the complete documents for the current page when the JSON view is showing and has
    /// none for this page load yet. One request per `load_epoch`; a late response is dropped, and
    /// a failed request stays failed until a refresh (a new `load_epoch`) or a retry.
    pub(super) fn ensure_document_view_documents(&mut self, cx: &mut Context<'_, Self>) {
        if !self.document_view_active() {
            return;
        }
        let generation = self.load_epoch;
        if self.document_view_page == Some(generation)
            || self.document_view_requested == Some(generation)
        {
            return;
        }
        self.document_view_requested = Some(generation);
        self.document_view_error = None;
        let connection = self.state.connection.clone();
        let database = self.state.database.clone();
        let table = self.state.table.clone();
        let request = self.document_view_request();
        let runtime = self.runtime.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = match runtime
                .spawn(async move { connection.page_documents(&database, &table, request).await })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };
            let _ = this.update(cx, |grid, cx| {
                // A newer page load (or another retry) owns the view now.
                if grid.document_view_requested != Some(generation) || grid.load_epoch != generation
                {
                    return;
                }
                match result {
                    Ok(Some(documents)) => {
                        grid.document_view_page = Some(generation);
                        grid.document_view_docs = documents;
                        grid.document_view_error = None;
                        grid.rebuild_document_view_text();
                    }
                    Ok(None) => {
                        grid.document_view_error =
                            Some(t!("grid.json_view.unavailable").to_string());
                    }
                    Err(error) => {
                        grid.document_view_error = Some(match error {
                            Error::Query(text) => text,
                            other => other.to_string(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Rebuild the flat JSON stream, its line index and the horizontal extent for the current
    /// documents and 格式化 state. Called once per page load and per 格式化 toggle — never per
    /// frame — so a large page is only joined once.
    fn rebuild_document_view_text(&mut self) {
        let layout = document_text_layout(page_documents_text(
            &self.document_view_docs,
            self.document_view_formatted,
        ));
        self.document_view_text = Arc::new(layout.text);
        self.document_view_lines = Arc::new(layout.lines);
        self.document_view_max_columns = layout.max_columns;
        self.document_view_hscroll = 0.0;
        self.document_view_vscroll_grab = None;
        self.document_view_hscroll_grab = None;
        self.document_view_anchor = None;
        self.document_view_cursor = None;
        self.document_view_selecting = false;
        self.document_view_autoscroll.stop();
        self.document_view_list_scroll = UniformListScrollHandle::new();
        self.find.dirty = true;
    }

    /// The JSON view's 格式化 switch: pretty-print each document (on) or keep one line per
    /// document (off). Presentation only; no data is refetched.
    fn set_document_view_formatted(&mut self, formatted: bool, cx: &mut Context<'_, Self>) {
        if self.document_view_formatted == formatted {
            return;
        }
        self.document_view_formatted = formatted;
        self.rebuild_document_view_text();
        cx.notify();
    }

    /// Whether the JSON viewer has a non-empty mouse selection (anchor and cursor differ).
    fn document_view_has_selection(&self) -> bool {
        self.document_view_ordered_selection().is_some()
    }

    /// The ordered selection as `(start, end)` `(line, char column)` pairs.
    fn document_view_ordered_selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let anchor = self.document_view_anchor?;
        let cursor = self.document_view_cursor?;
        if anchor == cursor {
            return None;
        }
        Some(if anchor < cursor {
            (anchor, cursor)
        } else {
            (cursor, anchor)
        })
    }

    fn document_view_line(&self, row: usize) -> Option<&str> {
        let &(start, end) = self.document_view_lines.get(row)?;
        self.document_view_text.get(start..end)
    }

    /// The selected part of the displayed JSON stream, or `None` when nothing is selected.
    pub(super) fn document_view_selected_text(&self) -> Option<String> {
        let (start, end) = self.document_view_ordered_selection()?;
        let mut selected = String::new();
        for row in start.0..=end.0 {
            let Some(line) = self.document_view_line(row) else {
                break;
            };
            let line_chars = line.chars().count();
            let from = if row == start.0 {
                start.1.min(line_chars)
            } else {
                0
            };
            let to = if row == end.0 {
                end.1.min(line_chars)
            } else {
                line_chars
            };
            if row > start.0 {
                selected.push('\n');
            }
            if from < to {
                selected.push_str(char_slice(line, from, to));
            }
        }
        Some(selected)
    }

    /// Copy the selected JSON text, or the whole displayed JSON stream when nothing is selected.
    /// Line numbers are gutter-only and never included.
    fn copy_document_view(&mut self, cx: &mut Context<'_, Self>) {
        if self.document_view_page != Some(self.load_epoch) || self.document_view_error.is_some() {
            return;
        }
        let text = self
            .document_view_selected_text()
            .filter(|selected| !selected.is_empty())
            .unwrap_or_else(|| self.document_view_text.as_ref().clone());
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.show_toast(
            ToastKind::Success,
            t!("grid.json_view.copied").to_string(),
            cx,
        );
    }

    /// Select the whole JSON stream (Ctrl/Cmd+A while the viewer has focus).
    fn document_view_select_all(&mut self, cx: &mut Context<'_, Self>) {
        let Some(last_row) = self.document_view_lines.len().checked_sub(1) else {
            return;
        };
        let last_col = self
            .document_view_line(last_row)
            .map_or(0, |line| line.chars().count());
        self.document_view_anchor = Some((0, 0));
        self.document_view_cursor = Some((last_row, last_col));
        self.document_view_selecting = false;
        self.document_view_autoscroll.stop();
        cx.notify();
    }

    /// Map a pointer position to a `(line, char column)` caret position. A pointer past a line's
    /// end clamps to its end. A pointer above or below the viewport targets the first/last line
    /// currently visible: the drag's edge auto-scroll then reveals the next lines, so the
    /// selection walks into them instead of jumping to the document's end.
    fn document_view_pointer_position(
        &self,
        position: Point<Pixels>,
        line_height: f32,
        char_width: f32,
        gutter_width: f32,
    ) -> (usize, usize) {
        let list = self
            .document_view_list_scroll
            .0
            .borrow()
            .base_handle
            .clone();
        let bounds = list.bounds();
        let scroll = -f32::from(list.offset().y);
        let last_row = self.document_view_lines.len().saturating_sub(1);
        let line_height = line_height.max(1.0);
        let first_visible = ((scroll / line_height).floor().max(0.0) as usize).min(last_row);
        let visible_rows = ((f32::from(bounds.size.height) / line_height).ceil() as usize).max(1);
        let last_visible = (first_visible + visible_rows - 1).min(last_row);
        let raw_row =
            ((f32::from(position.y) - f32::from(bounds.top()) + scroll) / line_height).floor();
        let row = if raw_row < first_visible as f32 {
            first_visible
        } else if raw_row > last_visible as f32 {
            last_visible
        } else {
            raw_row as usize
        };
        let line_chars = self
            .document_view_line(row)
            .map_or(0, |line| line.chars().count());
        let text_x = f32::from(position.x) - f32::from(bounds.left()) - gutter_width
            + self.document_view_hscroll;
        let column = if text_x <= 0.0 {
            0
        } else {
            ((text_x / char_width.max(0.5)) + 0.5).floor() as usize
        };
        (row, column.min(line_chars))
    }

    fn document_view_mouse_down(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.document_view_lines.is_empty() {
            return;
        }
        self.document_view_autoscroll.stop();
        let (_, _, nominal_line_height, char_width) = self.document_view_metrics(cx);
        let line_height = self.document_view_measured_line_height(nominal_line_height);
        let gutter_width = self.document_view_gutter_width(char_width);
        let caret =
            self.document_view_pointer_position(position, line_height, char_width, gutter_width);
        self.document_view_anchor = Some(caret);
        self.document_view_cursor = Some(caret);
        self.document_view_selecting = true;
        window.focus(&self.document_view_focus, cx);
        cx.notify();
    }

    fn document_view_selection_moved(
        &mut self,
        position: Point<Pixels>,
        pressed: bool,
        cx: &mut Context<'_, Self>,
    ) {
        if !self.document_view_selecting {
            return;
        }
        if !pressed {
            self.document_view_selecting = false;
            self.document_view_autoscroll.stop();
            cx.notify();
            return;
        }
        let (_, _, nominal_line_height, char_width) = self.document_view_metrics(cx);
        let line_height = self.document_view_measured_line_height(nominal_line_height);
        let gutter_width = self.document_view_gutter_width(char_width);
        let caret =
            self.document_view_pointer_position(position, line_height, char_width, gutter_width);
        if self.document_view_cursor != Some(caret) {
            self.document_view_cursor = Some(caret);
        }
        // Dragging near (or past) the top/bottom edge keeps scrolling the list while the button
        // is held; each tick re-targets the cursor at the newly revealed line.
        let bounds = self
            .document_view_list_scroll
            .0
            .borrow()
            .base_handle
            .bounds();
        let delta = gpui_kit::base::AutoScroll::compute_delta(position.y, bounds);
        self.document_view_autoscroll.last_drag_position = Some(position);
        self.document_view_autoscroll
            .set(delta, cx, |delta, grid, cx| {
                grid.document_view_autoscroll_tick(delta, cx);
            });
        cx.notify();
    }

    fn document_view_selection_end(&mut self, cx: &mut Context<'_, Self>) {
        self.document_view_autoscroll.stop();
        if self.document_view_selecting {
            self.document_view_selecting = false;
            cx.notify();
        }
    }

    /// Scroll the virtualized line list by `delta` pixels (positive moves toward the bottom).
    fn document_view_scroll_vertical_by(&mut self, delta: f32, cx: &mut Context<'_, Self>) -> bool {
        let (_, _, nominal_line_height, _) = self.document_view_metrics(cx);
        let handle = self
            .document_view_list_scroll
            .0
            .borrow()
            .base_handle
            .clone();
        let viewport = f32::from(handle.bounds().size.height);
        let total = self.document_view_measured_total_height(nominal_line_height);
        let max = (total - viewport).max(0.0);
        if max <= 0.0 {
            return false;
        }
        let scroll = -f32::from(handle.offset().y);
        let next = (scroll + delta).clamp(0.0, max);
        if (next - scroll).abs() < 0.5 {
            return false;
        }
        handle.set_offset(Point::new(handle.offset().x, px(-next)));
        true
    }

    /// Bring a found line into view (used by find next/previous). Scrolls only when the line is
    /// outside the viewport, centering it for context.
    pub(super) fn document_view_reveal_row(&mut self, row: usize, cx: &mut Context<'_, Self>) {
        let (_, _, nominal_line_height, _) = self.document_view_metrics(cx);
        let line_height = self.document_view_measured_line_height(nominal_line_height);
        let handle = self
            .document_view_list_scroll
            .0
            .borrow()
            .base_handle
            .clone();
        let viewport = f32::from(handle.bounds().size.height);
        let total = self.document_view_measured_total_height(nominal_line_height);
        let max = (total - viewport).max(0.0);
        let scroll = -f32::from(handle.offset().y);
        let line_top = row as f32 * line_height;
        if line_top >= scroll && line_top + line_height <= scroll + viewport {
            return;
        }
        let target = (line_top - (viewport - line_height).max(0.0) * 0.5).clamp(0.0, max);
        handle.set_offset(Point::new(handle.offset().x, px(-target)));
        cx.notify();
    }

    /// One edge auto-scroll tick while selecting text: move the viewport, then recompute the
    /// cursor from the remembered pointer so the selection grows into the newly exposed lines.
    fn document_view_autoscroll_tick(&mut self, delta: Pixels, cx: &mut Context<'_, Self>) {
        if !self.document_view_selecting {
            return;
        }
        let Some(position) = self.document_view_autoscroll.last_drag_position else {
            return;
        };
        if !self.document_view_scroll_vertical_by(f32::from(delta), cx) {
            return;
        }
        let (_, _, nominal_line_height, char_width) = self.document_view_metrics(cx);
        let line_height = self.document_view_measured_line_height(nominal_line_height);
        let gutter_width = self.document_view_gutter_width(char_width);
        let caret =
            self.document_view_pointer_position(position, line_height, char_width, gutter_width);
        self.document_view_cursor = Some(caret);
        cx.notify();
    }

    /// Keyboard shortcuts of the focused JSON viewer: Ctrl/Cmd+C copies the selection,
    /// Ctrl/Cmd+A selects everything, Escape clears the selection.
    fn document_view_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<'_, Self>) {
        let keystroke = &event.keystroke;
        let secondary = keystroke.modifiers.control || keystroke.modifiers.platform;
        if secondary && keystroke.key.eq_ignore_ascii_case("c") {
            if self.document_view_has_selection() {
                self.copy_document_view(cx);
                cx.stop_propagation();
            }
        } else if secondary && keystroke.key.eq_ignore_ascii_case("a") {
            self.document_view_select_all(cx);
            cx.stop_propagation();
        } else if keystroke.key.eq_ignore_ascii_case("escape") && self.document_view_has_selection()
        {
            self.document_view_anchor = None;
            self.document_view_cursor = None;
            self.document_view_selecting = false;
            self.document_view_autoscroll.stop();
            cx.notify();
            cx.stop_propagation();
        }
    }

    /// The JSON stream's font family, size, line height and measured character width (the app's
    /// editor font settings, matching the other JSON views' monospace text).
    fn document_view_metrics(&self, cx: &App) -> (String, f32, f32, f32) {
        let (font, size) = self
            .app
            .upgrade()
            .map(|app| {
                let app = app.read(cx);
                (app.editor_font(), app.editor_font_size())
            })
            .unwrap_or_else(|| ("Consolas".to_string(), 13.0));
        let line_height = (size * DOCUMENT_LINE_HEIGHT_FACTOR).max(DOCUMENT_MIN_LINE_HEIGHT);
        let char_width = if self.document_view_char_width > 0.5 {
            self.document_view_char_width
        } else {
            size * DOCUMENT_CHAR_WIDTH_FACTOR
        };
        (font, size, line_height, char_width)
    }

    /// The height of the whole virtualized line list as actually laid out. The layout snaps row
    /// heights to the device pixel grid, so at fractional display scaling the real row height can
    /// differ from the nominal font-derived one; scrolling and pointer mapping must use the laid-out
    /// geometry, or a sub-pixel difference per row accumulates into an invisible selection far down
    /// a long page.
    fn document_view_measured_total_height(&self, fallback_line_height: f32) -> f32 {
        if let Some(height) = self
            .document_view_list_scroll
            .0
            .borrow()
            .last_item_size
            .map(|size| f32::from(size.contents.height))
            .filter(|height| *height > 0.0)
        {
            return height;
        }
        self.document_view_lines.len() as f32 * fallback_line_height
    }

    fn document_view_measured_line_height(&self, fallback_line_height: f32) -> f32 {
        let total = self.document_view_measured_total_height(fallback_line_height);
        total / self.document_view_lines.len().max(1) as f32
    }

    fn document_view_gutter_width(&self, char_width: f32) -> f32 {
        let digits = self.document_view_lines.len().max(1).to_string().len() as f32;
        (digits * char_width + DOCUMENT_GUTTER_PADDING).max(30.0)
    }

    fn document_view_hscroll_max(&self, gutter_width: f32, char_width: f32) -> f32 {
        let width = f32::from(
            self.document_view_list_scroll
                .0
                .borrow()
                .base_handle
                .bounds()
                .size
                .width,
        );
        let viewport = (width - gutter_width).max(0.0);
        (self.document_view_max_columns as f32 * char_width - viewport).max(0.0)
    }

    /// Apply one wheel gesture to the JSON viewer: the vertical delta scrolls the virtualized
    /// lines and the horizontal delta pans every line's text. Trackpad gestures are locked to
    /// their dominant axis so the two never scroll at once. Returns whether the event was
    /// claimed (moved, buffered, or swallowed cross-axis noise) and must not bubble.
    fn document_view_wheel(
        &mut self,
        delta: ScrollDelta,
        touch_phase: TouchPhase,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let (_, _, nominal_line_height, char_width) = self.document_view_metrics(cx);
        let line_height = self.document_view_measured_line_height(nominal_line_height);
        let locked = self
            .document_view_wheel_axis
            .apply(delta, line_height, touch_phase);
        let (dx, dy) = (locked.dx, locked.dy);
        if dx == 0.0 && dy == 0.0 {
            return locked.claimed;
        }
        let mut consumed = false;
        let gutter_width = self.document_view_gutter_width(char_width);
        if dy != 0.0 {
            let handle = self
                .document_view_list_scroll
                .0
                .borrow()
                .base_handle
                .clone();
            let viewport = f32::from(handle.bounds().size.height);
            let total = self.document_view_measured_total_height(nominal_line_height);
            let max = (total - viewport).max(0.0);
            if max > 0.0 {
                let scroll = -f32::from(handle.offset().y);
                let next = (scroll - dy).clamp(0.0, max);
                if (next - scroll).abs() >= 0.5 {
                    handle.set_offset(Point::new(handle.offset().x, px(-next)));
                    consumed = true;
                }
            }
        }
        if dx != 0.0 {
            let max = self.document_view_hscroll_max(gutter_width, char_width);
            if max > 0.0 {
                let next = (self.document_view_hscroll - dx).clamp(0.0, max);
                if (next - self.document_view_hscroll).abs() >= 0.5 {
                    self.document_view_hscroll = next;
                    consumed = true;
                }
            }
        }
        if consumed {
            cx.notify();
        }
        consumed || locked.claimed
    }

    fn document_view_vscroll_begin(&mut self, mouse_y: Pixels, cx: &mut Context<'_, Self>) {
        let (_, _, nominal_line_height, _) = self.document_view_metrics(cx);
        let line_height = self.document_view_measured_line_height(nominal_line_height);
        let handle = self
            .document_view_list_scroll
            .0
            .borrow()
            .base_handle
            .clone();
        let bounds = handle.bounds();
        let viewport = f32::from(bounds.size.height);
        let total = self.document_view_measured_total_height(nominal_line_height);
        let max = (total - viewport).max(0.0);
        let (thumb_h, travel) = scrollbar_thumb(viewport, max);
        if travel <= 0.0 {
            return;
        }
        let scroll = -f32::from(handle.offset().y);
        let thumb_y = (scroll / max) * travel;
        let relative = f32::from(mouse_y) - f32::from(bounds.top());
        let grab = if relative >= thumb_y && relative <= thumb_y + thumb_h {
            relative - thumb_y
        } else {
            thumb_h / 2.0
        };
        self.document_view_vscroll_grab = Some(grab);
        self.document_view_vscroll_set(relative, grab, line_height, cx);
    }

    fn document_view_vscroll_set(
        &mut self,
        relative: f32,
        grab: f32,
        line_height: f32,
        cx: &mut Context<'_, Self>,
    ) {
        let handle = self
            .document_view_list_scroll
            .0
            .borrow()
            .base_handle
            .clone();
        let viewport = f32::from(handle.bounds().size.height);
        let total = self.document_view_measured_total_height(line_height);
        let max = (total - viewport).max(0.0);
        let (_, travel) = scrollbar_thumb(viewport, max);
        if travel <= 0.0 {
            return;
        }
        let thumb_y = (relative - grab).clamp(0.0, travel);
        let scroll = thumb_y / travel * max;
        let x = handle.offset().x;
        handle.set_offset(Point::new(x, px(-scroll)));
        cx.notify();
    }

    fn document_view_vscroll_drag(&mut self, event: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        let Some(grab) = self.document_view_vscroll_grab else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.document_view_vscroll_grab = None;
            cx.notify();
            return;
        }
        let (_, _, nominal_line_height, _) = self.document_view_metrics(cx);
        let line_height = self.document_view_measured_line_height(nominal_line_height);
        let handle = self
            .document_view_list_scroll
            .0
            .borrow()
            .base_handle
            .clone();
        let relative = f32::from(event.position.y) - f32::from(handle.bounds().top());
        self.document_view_vscroll_set(relative, grab, line_height, cx);
    }

    fn document_view_hscroll_begin(&mut self, mouse_x: Pixels, cx: &mut Context<'_, Self>) {
        let (_, _, _, char_width) = self.document_view_metrics(cx);
        let gutter_width = self.document_view_gutter_width(char_width);
        let max = self.document_view_hscroll_max(gutter_width, char_width);
        if max <= 0.0 {
            return;
        }
        let width = f32::from(
            self.document_view_list_scroll
                .0
                .borrow()
                .base_handle
                .bounds()
                .size
                .width,
        );
        let viewport = (width - gutter_width).max(0.0);
        let (thumb_w, travel) = scrollbar_thumb(viewport, max);
        if travel <= 0.0 {
            return;
        }
        let track = *self.document_view_hscroll_track.borrow();
        let scroll = self.document_view_hscroll.clamp(0.0, max);
        let thumb_x = (scroll / max) * travel;
        let relative = f32::from(mouse_x) - f32::from(track.left());
        let grab = if relative >= thumb_x && relative <= thumb_x + thumb_w {
            relative - thumb_x
        } else {
            thumb_w / 2.0
        };
        self.document_view_hscroll_grab = Some(grab);
        self.document_view_hscroll_set(relative, grab, cx);
    }

    fn document_view_hscroll_set(&mut self, relative: f32, grab: f32, cx: &mut Context<'_, Self>) {
        let (_, _, _, char_width) = self.document_view_metrics(cx);
        let gutter_width = self.document_view_gutter_width(char_width);
        let max = self.document_view_hscroll_max(gutter_width, char_width);
        if max <= 0.0 {
            return;
        }
        let width = f32::from(
            self.document_view_list_scroll
                .0
                .borrow()
                .base_handle
                .bounds()
                .size
                .width,
        );
        let viewport = (width - gutter_width).max(0.0);
        let (_, travel) = scrollbar_thumb(viewport, max);
        if travel <= 0.0 {
            return;
        }
        let thumb_x = (relative - grab).clamp(0.0, travel);
        self.document_view_hscroll = thumb_x / travel * max;
        cx.notify();
    }

    fn document_view_hscroll_drag(&mut self, event: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        let Some(grab) = self.document_view_hscroll_grab else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.document_view_hscroll_grab = None;
            cx.notify();
            return;
        }
        let track = *self.document_view_hscroll_track.borrow();
        let relative = f32::from(event.position.x) - f32::from(track.left());
        self.document_view_hscroll_set(relative, grab, cx);
    }

    /// The toolbar's 表格 / JSON segmented switch for document-store table grids.
    pub(super) fn render_document_view_switch(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let active = self.document_view_active();
        let mut chips = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_0p5()
            .p_0p5()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.toolbar_bg));
        for (id, label, json) in [
            ("grid-view-table", t!("grid.view_table").to_string(), false),
            ("grid-view-json", t!("grid.view_json").to_string(), true),
        ] {
            let selected = active == json;
            chips = chips.child(
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .justify_center()
                    .px_2()
                    .h(px(20.0))
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .when(selected, move |chip| {
                        chip.bg(rgb(theme.button_bg))
                            .text_color(rgb(theme.text))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!selected, move |chip| {
                        chip.text_color(rgb(theme.text_muted))
                            .hover(move |style| style.text_color(rgb(theme.text)))
                    })
                    .on_click(cx.listener(move |this, _event, window, cx| {
                        this.set_document_view(json, window, cx);
                    }))
                    .child(label),
            );
        }
        chips.into_any_element()
    }

    /// The whole-page JSON view's root, rendered instead of the table grid's body while
    /// `document_view` is on. The toolbar, filter/sort panels, pager and status bar stay shared
    /// with the table view.
    pub(super) fn render_document_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let theme = self.theme;
        self.ensure_document_view_documents(cx);
        let mut root = div().relative().flex().flex_col().size_full();
        let (font, font_size) = self.grid_font(cx);
        root = root.text_size(px(font_size));
        if let Some(font) = font {
            root = root.font_family(font);
        }
        if self.state.show_toolbar {
            root = root.child(self.render_grid_toolbar(cx));
        }
        if self.find.open {
            root = root.child(self.render_grid_find_bar(cx));
        }
        if self.state.show_toolbar {
            if self.state.filter_open {
                root = root.child(self.render_filter_panel(cx));
            }
            if self.state.sort_open {
                root = root.child(self.render_sort_panel(cx));
            }
        }
        // The filter builder's temporal value picker is a deferred popup, so the calendar is
        // never clipped by the filter panel's scroll container.
        if self.state.filter_open && self.filter_date_picker.is_some() {
            root = root.child(self.render_filter_date_backdrop(cx));
            root = root.child(self.render_filter_date_picker(cx));
        }
        if let Some(error) = self.state.error.clone() {
            root = root.child(
                div()
                    .id("grid-error")
                    .flex_none()
                    .px_3()
                    .py_1()
                    .bg(rgb(theme.danger))
                    .text_color(rgb(0xFFFFFF))
                    .text_size(px(12.0))
                    .child(error),
            );
        }
        // The status bar's SQL selection drag gets the same window-level treatment as the table
        // view: the pointer may leave the line while the text is being selected, and the release
        // must still end it.
        if self.status_sql_selecting {
            let sql_weak = self.self_weak.clone();
            root = root.child(
                canvas(
                    |_bounds, _window, _cx| {},
                    move |_bounds, _hitbox, window, _cx| {
                        let move_weak = sql_weak.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            let pressed = event.pressed_button == Some(MouseButton::Left);
                            let position = event.position;
                            let _ = move_weak.update(cx, |grid, cx| {
                                grid.status_sql_pointer_moved(position, pressed, cx);
                            });
                        });
                        let up_weak = sql_weak.clone();
                        window.on_mouse_event(move |_event: &MouseUpEvent, phase, _window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            let _ = up_weak.update(cx, |grid, cx| grid.status_sql_end_drag(cx));
                        });
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        // A sort rule drag can leave the sort panel; the window-level listener keeps following
        // the pointer and ends the drag on release.
        if self.sort_drag.is_some() {
            let drag_weak = self.self_weak.clone();
            root = root.child(
                canvas(
                    |_bounds, _window, _cx| {},
                    move |_bounds, _hitbox, window, _cx| {
                        let move_weak = drag_weak.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            let pressed = event.pressed_button == Some(MouseButton::Left);
                            let y = f32::from(event.position.y);
                            let _ = move_weak.update(cx, |grid, cx| {
                                grid.sort_rule_pointer_moved(y, pressed, cx)
                            });
                        });
                        let up_weak = drag_weak.clone();
                        window.on_mouse_event(move |_event: &MouseUpEvent, phase, _window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            let _ = up_weak.update(cx, |grid, cx| grid.sort_rule_drag_end(cx));
                        });
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        // A text selection drag listens at the window level so it keeps extending while the
        // pointer crosses rows (and even leaves the list), and the release always ends it.
        if self.document_view_selecting {
            let select_weak = self.self_weak.clone();
            root = root.child(
                canvas(
                    |_bounds, _window, _cx| {},
                    move |_bounds, _hitbox, window, _cx| {
                        let move_weak = select_weak.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            let pressed = event.pressed_button == Some(MouseButton::Left);
                            let position = event.position;
                            let _ = move_weak.update(cx, |grid, cx| {
                                grid.document_view_selection_moved(position, pressed, cx);
                            });
                        });
                        let up_weak = select_weak.clone();
                        window.on_mouse_event(move |_event: &MouseUpEvent, phase, _window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            let _ = up_weak.update(cx, |grid, cx| {
                                grid.document_view_selection_end(cx);
                            });
                        });
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        root = root.child(self.render_document_view_body(window, cx));
        if self.state.show_toolbar && self.page_size_menu_open {
            root = root.child(self.render_record_limit_panel(cx));
        }
        if self.state.show_footer {
            root = root
                .child(self.render_grid_controls(cx))
                .child(self.render_grid_status(cx));
        }
        root.on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
            this.filter_resize_drag(event, cx);
            this.document_view_vscroll_drag(event, cx);
            this.document_view_hscroll_drag(event, cx);
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _event, _window, cx| {
                let mut changed = this.filter_resize.take().is_some();
                if this.document_view_vscroll_grab.take().is_some() {
                    changed = true;
                }
                if this.document_view_hscroll_grab.take().is_some() {
                    changed = true;
                }
                if this.document_view_selecting {
                    this.document_view_selecting = false;
                    this.document_view_autoscroll.stop();
                    changed = true;
                }
                if changed {
                    cx.notify();
                }
            }),
        )
        .into_any_element()
    }

    /// The JSON view's header strip (count, 格式化, 复制) over the virtualized document stream,
    /// or the loading / error / empty state that stands in for it.
    fn render_document_view_body(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let generation = self.load_epoch;
        let loaded = self.document_view_page == Some(generation);
        let error = self.document_view_error.clone();
        let loading = self.is_busy()
            || (self.document_view_requested == Some(generation) && !loaded && error.is_none());
        let count = if loaded {
            self.document_view_docs.len()
        } else {
            self.state.rows.len()
        };
        let copy_label = if self.document_view_has_selection() {
            t!("grid.json_view.copy_selection").to_string()
        } else {
            t!("grid.json_view.copy_all").to_string()
        };

        let mut body = div()
            .id(SharedString::from(format!(
                "grid-document-view-{}",
                self.state.id
            )))
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0));
        let weak = self.self_weak.clone();
        let formatted = self.document_view_formatted;
        body = body.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .h(px(28.0))
                .flex_none()
                .px_2()
                .bg(rgb(theme.toolbar_bg))
                .border_b_1()
                .border_color(rgb(theme.border))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .min_w(px(0.0))
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_size(px(11.0))
                                .text_color(rgb(theme.text_muted))
                                .child("json"),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(rgb(theme.text_muted))
                                .whitespace_nowrap()
                                .child(t!("grid.json_view.count", count = count).to_string()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .flex_none()
                        .child(
                            Switch::new(SharedString::from(format!(
                                "grid-document-format-{}",
                                self.state.id
                            )))
                            .xsmall()
                            .checked(formatted)
                            .label(t!("info.form.format").to_string())
                            .tooltip(t!("info.form.format_json_hint").to_string())
                            .on_change(
                                move |checked, _window, cx| {
                                    let checked = *checked;
                                    let _ = weak.update(cx, |grid, cx| {
                                        grid.set_document_view_formatted(checked, cx)
                                    });
                                },
                            ),
                        )
                        .child(ui::popup_button(
                            "grid-json-copy",
                            copy_label,
                            false,
                            theme,
                            cx.listener(|this, _event, _window, cx| this.copy_document_view(cx)),
                        )),
                ),
        );

        let mut content = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0));
        if let Some(error) = error {
            content = content.child(self.render_document_view_error(theme, error));
        } else if loaded {
            if self.document_view_docs.is_empty() || self.document_view_lines.is_empty() {
                content = content.child(document_view_empty(theme));
            } else {
                content = content.child(self.render_document_view_lines(window, theme, cx));
            }
        } else {
            content = content.child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .child(t!("common.loading").to_string()),
            );
        }
        if loading {
            content = content.child(ui::busy_overlay(
                format!("grid-document-loading-{}", self.state.id),
                t!("common.loading").to_string(),
                theme,
            ));
        }
        body.child(content).into_any_element()
    }

    /// The virtualized line list: only the visible lines are scanned for colours and shaped into
    /// text runs, so opening and scrolling a page of very large documents stays cheap. Line
    /// numbers stay fixed in the gutter while the text pans horizontally.
    fn render_document_view_lines(
        &mut self,
        window: &mut Window,
        theme: Theme,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let (font, font_size, line_height, fallback_width) = self.document_view_metrics(cx);
        let font_id = window.text_system().resolve_font(&gpui::font(font.clone()));
        let measured = f32::from(
            window
                .text_system()
                .layout_width(font_id, px(font_size), ' '),
        );
        let char_width = if measured > 0.5 {
            measured
        } else {
            fallback_width
        };
        self.document_view_char_width = char_width;
        let selection = self.document_view_ordered_selection();
        let selection_style = HighlightStyle {
            background_color: Some(rgba((theme.grid_selection_bg << 8) | 0x59).into()),
            ..Default::default()
        };
        let find_ranges = if self.find.open {
            self.find.ranges.clone()
        } else {
            Arc::new(BTreeMap::new())
        };
        let find_active = self
            .find
            .active_match()
            .map(|found| (found.row, found.range.start, found.range.end));
        let match_style = HighlightStyle {
            background_color: Some(rgb(theme.find_match_bg).into()),
            color: Some(rgb(0x1c1917).into()),
            ..Default::default()
        };
        let active_match_style = HighlightStyle {
            background_color: Some(rgb(theme.find_active_bg).into()),
            color: Some(rgb(0x1c1917).into()),
            ..Default::default()
        };
        let gutter_width = self.document_view_gutter_width(char_width);
        let base_handle = self
            .document_view_list_scroll
            .0
            .borrow()
            .base_handle
            .clone();
        let viewport = base_handle.bounds();
        let viewport_height = f32::from(viewport.size.height);
        let text_viewport = (f32::from(viewport.size.width) - gutter_width).max(0.0);
        let max_hscroll =
            (self.document_view_max_columns as f32 * char_width - text_viewport).max(0.0);
        let hscroll = self.document_view_hscroll.clamp(0.0, max_hscroll);
        let line_count = self.document_view_lines.len();
        let text = self.document_view_text.clone();
        let lines = self.document_view_lines.clone();
        let styles = JsonSyntaxStyles::from_app(cx);
        let line_number_size = (font_size - 1.0).max(9.0);
        let muted = theme.text_muted;
        let foreground = theme.text;

        let list = uniform_list(
            SharedString::from(format!("grid-document-lines-{}", self.state.id)),
            line_count,
            move |range, _window, _cx| {
                range
                    .map(|row| {
                        let (start, end) = lines.get(row).copied().unwrap_or((0, 0));
                        let line = text.get(start..end).unwrap_or("");
                        let line_chars = line.chars().count();
                        let mut display = line.to_string();
                        let mut selection_range: Option<Range<usize>> = None;
                        if let Some((sel_start, sel_end)) = selection
                            && row >= sel_start.0
                            && row <= sel_end.0
                        {
                            let from = if row == sel_start.0 {
                                sel_start.1.min(line_chars)
                            } else {
                                0
                            };
                            let to = if row == sel_end.0 {
                                sel_end.1.min(line_chars)
                            } else {
                                line_chars
                            };
                            if from < to {
                                selection_range =
                                    Some(char_offset(line, from)..char_offset(line, to));
                            } else if row < sel_end.0 {
                                // A selection that continues past this line covers its newline:
                                // give an empty (or line-end) selection a one-column highlight.
                                display.push(' ');
                                let at = display.len() - 1;
                                selection_range = Some(at..at + 1);
                            }
                        }
                        let mut overlays: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
                        if let Some((active_row, active_start, active_end)) = find_active
                            && active_row == row
                        {
                            overlays.push((active_start..active_end, active_match_style));
                        }
                        if let Some(selection_range) = selection_range {
                            overlays.push((selection_range, selection_style));
                        }
                        if let Some(ranges) = find_ranges.get(&(row, 0)) {
                            for range in ranges {
                                if find_active == Some((row, range.start, range.end)) {
                                    continue;
                                }
                                overlays.push((range.clone(), match_style));
                            }
                        }
                        let highlights = line_render_highlights(&display, &styles, &overlays);
                        let text_element: AnyElement = if highlights.is_empty() {
                            div().child(display).into_any_element()
                        } else {
                            div()
                                .child(StyledText::new(display).with_highlights(highlights))
                                .into_any_element()
                        };
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .h(px(line_height))
                            .w_full()
                            .flex_none()
                            .child(
                                div()
                                    .w(px(gutter_width))
                                    .h_full()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .pr(px(10.0))
                                    .text_size(px(line_number_size))
                                    .text_color(rgb(muted))
                                    .whitespace_nowrap()
                                    .child((row + 1).to_string()),
                            )
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .h_full()
                                    .overflow_hidden()
                                    .flex()
                                    .items_center()
                                    .child(
                                        div()
                                            .flex_none()
                                            .ml(px(-hscroll))
                                            .whitespace_nowrap()
                                            .text_size(px(font_size))
                                            .text_color(rgb(foreground))
                                            .child(text_element),
                                    ),
                            )
                    })
                    .collect::<Vec<_>>()
            },
        )
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::FitList)
        .track_scroll(&self.document_view_list_scroll)
        .flex_1()
        .min_h(px(0.0))
        .min_w(px(0.0));

        let total_height = self.document_view_measured_total_height(line_height);
        let max_vscroll = (total_height - viewport_height).max(0.0);
        let vscrollbar: Option<AnyElement> =
            (viewport_height > 0.0 && max_vscroll > 0.0).then(|| {
                let scroll = -f32::from(base_handle.offset().y);
                let (thumb_top, thumb_len) =
                    scrollbar_fractions(viewport_height, max_vscroll, scroll);
                ui::vscrollbar_track(
                    format!("grid-document-vscrollbar-{}", self.state.id),
                    theme,
                    thumb_top,
                    thumb_len,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                        this.document_view_vscroll_begin(event.position.y, cx);
                        cx.stop_propagation();
                    }),
                )
                .into_any_element()
            });

        let hscrollbar: Option<AnyElement> =
            (f32::from(viewport.size.width) >= gutter_width && max_hscroll > 0.0).then(|| {
                let scroll = hscroll;
                let (thumb_left, thumb_len) =
                    scrollbar_fractions(text_viewport, max_hscroll, scroll);
                let track_bounds = self.document_view_hscroll_track.clone();
                div()
                    .flex()
                    .flex_row()
                    .h(px(14.0))
                    .flex_none()
                    .w_full()
                    .child(div().w(px(gutter_width)).flex_none())
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .h_full()
                            .on_children_prepainted(move |bounds, _window, _cx| {
                                if let Some(bounds) = bounds.first() {
                                    *track_bounds.borrow_mut() = *bounds;
                                }
                            })
                            .child(
                                ui::hscrollbar_track(
                                    format!("grid-document-hscrollbar-{}", self.state.id),
                                    theme,
                                    thumb_left,
                                    thumb_len,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                                        this.document_view_hscroll_begin(event.position.x, cx);
                                        cx.stop_propagation();
                                    }),
                                ),
                            ),
                    )
                    .into_any_element()
            });

        let mut body = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .font_family(font)
            .text_size(px(font_size))
            .cursor_text()
            .key_context(GRID_CONTEXT)
            .on_action(cx.listener(|this, _: &GridFind, _window, cx| this.open_grid_find(cx)))
            .on_action(cx.listener(|this, _: &GridFindNext, _window, cx| this.find_next(cx)))
            .on_action(cx.listener(|this, _: &GridFindPrev, _window, cx| this.find_prev(cx)))
            .track_focus(&self.document_view_focus)
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                this.document_view_key_down(event, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.document_view_mouse_down(event.position, window, cx);
                }),
            );
        let mut reader = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .child(list);
        if let Some(scrollbar) = vscrollbar {
            reader = reader.child(scrollbar);
        }
        body = body.child(reader);
        if let Some(scrollbar) = hscrollbar {
            body = body.child(scrollbar);
        }

        let weak = self.self_weak.clone();
        body.child(
            canvas(
                |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |_bounds, hitbox, window, _cx| {
                    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture || !hitbox.should_handle_scroll(window) {
                            return;
                        }
                        let consumed = weak
                            .update(cx, |grid, cx| {
                                grid.document_view_wheel(event.delta, event.touch_phase, cx)
                            })
                            .unwrap_or(false);
                        if consumed {
                            cx.stop_propagation();
                        }
                    });
                },
            )
            .absolute()
            .inset_0(),
        )
        .into_any_element()
    }

    /// A failed document fetch: the server's message with a retry button that reloads the page
    /// (and therefore the documents) under a new `load_epoch`.
    fn render_document_view_error(&self, theme: Theme, message: String) -> AnyElement {
        let weak = self.self_weak.clone();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .items_center()
            .justify_center()
            .gap_2()
            .p_6()
            .child(
                div()
                    .max_w(px(520.0))
                    .text_size(px(12.0))
                    .text_color(rgb(theme.danger))
                    .child(message),
            )
            .child(ui::popup_button(
                "grid-json-retry",
                t!("grid.refresh").to_string(),
                false,
                theme,
                move |_event, _window, cx| {
                    let _ = weak.update(cx, |grid, cx| grid.refresh(cx));
                },
            ))
            .into_any_element()
    }
}

/// The kit's empty state for a page whose JSON document stream has no records.
fn document_view_empty(_theme: Theme) -> AnyElement {
    div()
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .p_6()
        .child(
            Empty::new().flex_none().w(px(420.0)).header(
                EmptyHeader::new()
                    .media(
                        EmptyMedia::new()
                            .with_variant(EmptyMediaVariant::Icon)
                            .child(Icon::new(IconName::Inbox)),
                    )
                    .title(EmptyTitle::new().child(t!("grid.no_rows").to_string()))
                    .description(
                        EmptyDescription::new().child(t!("grid.no_rows_hint").to_string()),
                    ),
            ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pretty_documents_are_separated_by_a_blank_line() {
        let documents = vec![
            "{\n  \"_id\": 1\n}".to_string(),
            "{\n  \"_id\": 2\n}".to_string(),
        ];
        assert_eq!(
            page_documents_text(&documents, true),
            "{\n  \"_id\": 1\n}\n\n{\n  \"_id\": 2\n}"
        );
    }

    #[test]
    fn compact_documents_are_one_line_each() {
        let documents = vec![
            "{\n  \"_id\": 1,\n  \"name\": \"a\"\n}".to_string(),
            "{\n  \"_id\": 2\n}".to_string(),
        ];
        assert_eq!(
            page_documents_text(&documents, false),
            "{\"_id\":1,\"name\":\"a\"}\n{\"_id\":2}"
        );
    }

    #[test]
    fn unparsable_documents_keep_the_driver_text() {
        let documents = vec!["not json".to_string()];
        assert_eq!(page_documents_text(&documents, true), "not json");
        assert_eq!(page_documents_text(&documents, false), "not json");
    }

    #[test]
    fn no_documents_build_empty_text() {
        assert!(page_documents_text(&[], true).is_empty());
        assert!(page_documents_text(&[], false).is_empty());
    }

    #[test]
    fn document_text_layout_indexes_every_line_and_measures_columns() {
        let layout = document_text_layout("{\n  \"a\": 1\n}\n\n{\"b\": 2}".to_string());
        let lines: Vec<&str> = layout
            .lines
            .iter()
            .map(|&(start, end)| &layout.text[start..end])
            .collect();
        assert_eq!(lines, vec!["{", "  \"a\": 1", "}", "", "{\"b\": 2}"]);
        assert_eq!(layout.max_columns, 8);
    }

    #[test]
    fn json_line_highlights_classify_tokens() {
        let style = |slot: u32| HighlightStyle {
            color: Some(rgb(slot).into()),
            ..Default::default()
        };
        let styles = JsonSyntaxStyles {
            property: Some(style(1)),
            string: Some(style(2)),
            number: Some(style(3)),
            boolean: Some(style(4)),
            null: Some(style(5)),
            punctuation: Some(style(6)),
        };
        let line = "  \"key\": \"a\\\"b\", \"n\": -12.5e3, \"ok\": true, \"nil\": null }";
        let highlights = json_line_highlights(line, &styles);
        let style_at = |needle: &str| {
            let start = line.find(needle).unwrap();
            highlights
                .iter()
                .find(|(range, _)| range.start == start)
                .map(|(_, style)| *style)
                .unwrap_or_default()
        };
        assert_eq!(style_at("\"key\""), style(1));
        assert_eq!(style_at("\"a\\\"b\""), style(2));
        assert_eq!(style_at("-12.5e3"), style(3));
        assert_eq!(style_at("true"), style(4));
        assert_eq!(style_at("null"), style(5));
        assert_eq!(style_at("}"), style(6));
        assert_eq!(style_at("\"n\""), style(1));
        assert_eq!(style_at("\"ok\""), style(1));
    }

    #[test]
    fn char_slicing_counts_columns_by_character() {
        let line = "中a\"b";
        assert_eq!(char_offset(line, 0), 0);
        assert_eq!(char_offset(line, 1), "中".len());
        assert_eq!(char_offset(line, 99), line.len());
        assert_eq!(char_slice(line, 1, 3), "a\"");
        assert_eq!(char_slice(line, 3, 99), "b");
    }

    #[test]
    fn multibyte_json_still_highlights_by_byte_range() {
        let style = HighlightStyle {
            color: Some(rgb(0x123456).into()),
            ..Default::default()
        };
        let styles = JsonSyntaxStyles {
            property: Some(style),
            string: Some(style),
            ..Default::default()
        };
        let line = "  \"键\": \"值\"";
        let highlights = json_line_highlights(line, &styles);
        let key_start = line.find('"').unwrap();
        let value_start = line.rfind('"').unwrap() - "\"值\"".len() + 1;
        assert!(highlights.iter().any(|(range, _)| range.start == key_start));
        assert!(
            highlights
                .iter()
                .any(|(range, _)| range.start == value_start)
        );
        assert!(highlights.iter().all(
            |(range, _)| line.is_char_boundary(range.start) && line.is_char_boundary(range.end)
        ));
    }

    #[gpui_kit::test]
    fn selecting_text_at_the_bottom_of_a_long_stream(cx: &mut gpui::TestAppContext) {
        use gpui::{Modifiers, MouseButton, VisualTestContext, point, size};
        use rustgrid_core::Driver as _;
        let db_path = std::env::temp_dir().join(format!(
            "rustgrid-docview-{}-{}.db",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let _ = std::fs::remove_file(&db_path);
        std::fs::File::create(&db_path).expect("create test database file");
        let config_path = std::env::temp_dir().join(format!(
            "rustgrid-docview-config-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = ConnectionConfig {
            driver: DriverId::new("sqlite"),
            host: String::new(),
            port: 0,
            username: String::new(),
            password: None,
            database: Some(db_path.to_string_lossy().into_owned()),
            options: Default::default(),
            settings: Default::default(),
        };
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let connection: Arc<dyn Connection> = Arc::from(
            tokio
                .block_on(async {
                    rustgrid_sqlite::SqliteDriver::new()
                        .connect(&config)
                        .await
                        .map_err(|error| error.to_string())
                })
                .expect("connect sqlite"),
        );
        let config_store = Arc::new(ConfigStore::with_root(&config_path));
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| {
                AppView::new(
                    Arc::new(DriverRegistry::new()),
                    config_store,
                    Arc::new(Runtime::new()),
                    cx,
                )
            })
        });
        app.update(cx, |app, _| app.editor_font_size = 13);
        let columns = vec![ColumnInfo {
            name: "_id".to_string(),
            data_type: "objectId".to_string(),
            nullable: false,
            primary_key: true,
            auto_increment: false,
            generated: false,
            comment: String::new(),
        }];
        let state = GridState {
            id: 1,
            connection,
            dialect: DriverDialect::Sqlite,
            connection_name: "test".to_string(),
            connection_id: "test".to_string(),
            database: "main".to_string(),
            schema: None,
            table: "events".to_string(),
            is_view: false,
            key_status: None,
            documents: true,
            document_json: None,
            document_key: None,
            document_loading: false,
            document_error: None,
            document_edits: BTreeMap::new(),
            page_index: 0,
            page_size: 1000,
            loading: false,
            error: None,
            columns: columns.clone(),
            all_columns: columns,
            field_layout: GridFieldLayout::default(),
            column_order: vec![0],
            visible_columns: 1,
            frozen_columns: Vec::new(),
            rows: Arc::new(Vec::new()),
            column_widths: vec![100.0],
            manual_column_widths: false,
            total_rows: Some(1000),
            selection: None,
            edits: BTreeMap::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            sql: None,
            show_toolbar: true,
            show_footer: true,
            editable: true,
            sort_rules: Vec::new(),
            sort_open: false,
            sort_draft: Vec::new(),
            filters: Vec::new(),
            filter_open: false,
            filter_draft: Vec::new(),
            elapsed: None,
        };
        let grid = cx.update(|cx| {
            let grid = cx.new(|cx| {
                GridView::new(
                    state,
                    app.downgrade(),
                    Arc::new(Runtime::new()),
                    Theme::light(),
                    Rc::new(RefCell::new(GridClipboard {
                        block: None,
                        text: None,
                    })),
                    cx,
                )
            });
            grid.update(cx, |grid, cx| {
                let docs: Vec<String> = (0..200)
                    .map(|index| {
                        format!(
                            "{{\n  \"_id\": {index},\n  \"name\": \"event-{index}\",\n  \"payload\": {{\n    \"status\": \"ok\",\n    \"count\": {index}\n  }}\n}}"
                        )
                    })
                    .collect();
                grid.document_view_docs = docs;
                grid.document_view = true;
                grid.document_view_page = Some(grid.load_epoch);
                grid.rebuild_document_view_text();
                cx.notify();
            });
            app.update(cx, |app, cx| {
                app.grids.push(grid.clone());
                app.active_grid = Some(0);
                cx.notify();
            });
            grid
        });
        let (handle, _) =
            crate::app::open_test_window(cx, size(px(1000.0), px(700.0)), grid.clone());
        let mut cx = VisualTestContext::from_window(handle, cx);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let metrics = cx.update(|_, cx| {
            grid.update(cx, |grid, cx| {
                let handle = grid
                    .document_view_list_scroll
                    .0
                    .borrow()
                    .base_handle
                    .clone();
                let bounds = handle.bounds();
                let (_, _, line_height, char_width) = grid.document_view_metrics(cx);
                let gutter = grid.document_view_gutter_width(char_width);
                let max = (grid.document_view_measured_total_height(line_height)
                    - f32::from(bounds.size.height))
                .max(0.0);
                handle.set_offset(Point::new(px(0.0), px(-max)));
                cx.notify();
                (bounds, line_height, gutter, max)
            })
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let (bounds, line_height, gutter, _) = metrics;
        let start_y = f32::from(bounds.top()) + 3.0 * line_height;
        let end_y = f32::from(bounds.top()) + 12.0 * line_height;
        let x = f32::from(bounds.left()) + gutter + 30.0;
        cx.simulate_mouse_down(
            point(px(x), px(start_y)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.simulate_mouse_move(
            point(px(x), px(end_y)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.simulate_mouse_up(
            point(px(x), px(end_y)),
            MouseButton::Left,
            Modifiers::default(),
        );
        let (anchor, cursor, selected) = cx.update(|_, cx| {
            grid.update(cx, |grid, _cx| {
                (
                    grid.document_view_anchor,
                    grid.document_view_cursor,
                    grid.document_view_selected_text(),
                )
            })
        });
        assert!(anchor.is_some());
        assert!(cursor.is_some());
        assert_ne!(anchor, cursor);
        assert!(selected.is_some_and(|text| !text.is_empty()));

        // A quick drag whose move arrives before the selecting frame has painted must still
        // extend the selection (body element listeners, not only the window-level fallback).
        cx.update(|_, cx| {
            grid.update(cx, |grid, cx| {
                grid.document_view_anchor = None;
                grid.document_view_cursor = None;
                grid.document_view_selecting = false;
                cx.notify();
            })
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.simulate_mouse_down(
            point(px(x), px(start_y)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.simulate_mouse_move(
            point(px(x), px(end_y)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        let (anchor, cursor) = cx.update(|_, cx| {
            grid.update(cx, |grid, _cx| {
                (grid.document_view_anchor, grid.document_view_cursor)
            })
        });
        assert!(anchor.is_some());
        assert!(anchor != cursor, "quick drag without a frame between moved");

        // Drag the vertical scrollbar to the bottom, then select text: the scrollbar grab must
        // have ended on mouse-up, or the next drag would keep scrolling the list instead.
        cx.update(|_, cx| {
            grid.update(cx, |grid, cx| {
                let handle = grid
                    .document_view_list_scroll
                    .0
                    .borrow()
                    .base_handle
                    .clone();
                handle.set_offset(Point::new(px(0.0), px(0.0)));
                grid.document_view_anchor = None;
                grid.document_view_cursor = None;
                grid.document_view_selecting = false;
                grid.document_view_vscroll_grab = None;
                cx.notify();
            })
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let track_x = f32::from(bounds.left()) + f32::from(bounds.size.width) + 7.0;
        let track_top = f32::from(bounds.top());
        let track_bottom = f32::from(bounds.top() + bounds.size.height) - 4.0;
        cx.simulate_mouse_down(
            point(px(track_x), px(track_top + 4.0)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.simulate_mouse_move(
            point(px(track_x), px(track_bottom)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.simulate_mouse_up(
            point(px(track_x), px(track_bottom)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let grab = cx.update(|_, cx| grid.update(cx, |grid, _| grid.document_view_vscroll_grab));
        assert!(grab.is_none(), "scrollbar drag grab cleared on mouse-up");

        cx.simulate_mouse_down(
            point(px(x), px(start_y)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.simulate_mouse_move(
            point(px(x), px(end_y)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        cx.simulate_mouse_up(
            point(px(x), px(end_y)),
            MouseButton::Left,
            Modifiers::default(),
        );
        let (anchor, cursor) = cx.update(|_, cx| {
            grid.update(cx, |grid, _| {
                (grid.document_view_anchor, grid.document_view_cursor)
            })
        });
        assert!(
            anchor != cursor,
            "selection works after dragging the scrollbar"
        );

        // The shared 查找 bar searches the JSON stream in this view: one match per document's
        // `"status": "ok"` line.
        cx.update(|_, cx| {
            grid.update(cx, |grid, cx| {
                grid.open_grid_find(cx);
                grid.find.query = "status".to_string();
                grid.find.dirty = true;
                cx.notify();
            })
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let (open, match_count, range_rows) = cx.update(|_, cx| {
            grid.update(cx, |grid, _| {
                (
                    grid.find.open,
                    grid.find.matches.len(),
                    grid.find.ranges.len(),
                )
            })
        });
        assert!(open, "the JSON view can open the find bar");
        assert_eq!(match_count, 200, "one match per document status line");
        assert_eq!(range_rows, 200, "every match maps to a line range");

        // Dragging the selection below the viewport auto-scrolls the list while the button is
        // held, and the selection grows into the revealed lines.
        cx.update(|_, cx| {
            grid.update(cx, |grid, cx| {
                let handle = grid
                    .document_view_list_scroll
                    .0
                    .borrow()
                    .base_handle
                    .clone();
                handle.set_offset(Point::new(px(0.0), px(0.0)));
                grid.document_view_anchor = None;
                grid.document_view_cursor = None;
                grid.document_view_selecting = false;
                grid.document_view_autoscroll.stop();
                cx.notify();
            })
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let below = f32::from(bounds.top() + bounds.size.height) + 30.0;
        cx.simulate_mouse_down(
            point(px(x), px(start_y)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.simulate_mouse_move(
            point(px(x), px(below)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        let before = cx.update(|_, cx| {
            grid.update(cx, |grid, cx| {
                let handle = grid
                    .document_view_list_scroll
                    .0
                    .borrow()
                    .base_handle
                    .clone();
                (
                    handle.offset(),
                    grid.document_view_cursor,
                    grid.document_view_measured_line_height(grid.document_view_metrics(cx).2),
                )
            })
        });
        assert!(
            before.1.is_some(),
            "pointer below the viewport targets the last visible row"
        );
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(300));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let after = cx.update(|_, cx| {
            grid.update(cx, |grid, _| {
                let handle = grid
                    .document_view_list_scroll
                    .0
                    .borrow()
                    .base_handle
                    .clone();
                (handle.offset(), grid.document_view_cursor)
            })
        });
        assert!(
            after.0.y < before.0.y,
            "dragging below the edge must auto-scroll downward: {:?} -> {:?}",
            before.0,
            after.0
        );
        assert!(
            after.1.is_some_and(|(row, _)| row > before.1.unwrap().0),
            "cursor must follow the newly revealed rows: {:?} -> {:?}",
            before.1,
            after.1
        );
        cx.simulate_mouse_up(
            point(px(x), px(below)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let (selecting, active) = cx.update(|_, cx| {
            grid.update(cx, |grid, _| {
                (
                    grid.document_view_selecting,
                    grid.document_view_autoscroll.is_active(),
                )
            })
        });
        assert!(!selecting, "releasing below the viewport ends the drag");
        assert!(!active, "releasing stops the edge auto-scroll");

        let _ = std::fs::remove_dir_all(config_path);
        let _ = std::fs::remove_file(db_path);
    }

    #[test]
    fn selection_splits_token_highlights_and_adds_background() {
        let token = HighlightStyle {
            color: Some(rgb(0x111111).into()),
            ..Default::default()
        };
        let styles = JsonSyntaxStyles {
            property: Some(token),
            string: Some(token),
            ..Default::default()
        };
        let line = "\"key\": \"value\"";
        let selection_bg = HighlightStyle {
            background_color: Some(rgb(0x222222).into()),
            ..Default::default()
        };
        let selection = line.find("\"value\"").unwrap() + 2..line.len() - 1;
        let highlights =
            line_render_highlights(line, &styles, &[(selection.clone(), selection_bg)]);
        assert!(highlights.iter().any(|(range, style)| {
            range.start == selection.start
                && range.end == selection.end
                && style.background_color == selection_bg.background_color
                && style.color == token.color
        }));
        let key_start = 0;
        assert!(highlights.iter().any(|(range, style)| {
            range.start == key_start && style.background_color.is_none()
        }));
    }
}
