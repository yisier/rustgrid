//! The table grid's 查找/替换 bar.
//!
//! The matching engine is gpui-kit's own [`SearchMatcher`], the one behind the editor's search
//! panel: the current page's visible cells are flattened into one NUL-separated text, every match
//! is mapped back to its `(data row, display column)` and the bar shows/uses the matcher's ranges.
//! That keeps the query, case handling and match order identical to the kit's editor search while
//! the grid-specific parts — cell navigation, highlighting and staging replacements — stay here.
//!
//! Replacements never write to the database: they land in [`GridState::edits`] exactly like a
//! hand-typed cell, so ✓ / Ctrl+S saves them, Ctrl+Z undoes one operation and a read-only grid
//! simply does not offer the controls.

use std::ops::Range;

use super::*;
use gpui_kit::base::input::{Rope, SearchMatcher};

/// A cell value carried into the find box by Ctrl+F larger than this is not used as the query;
/// whole multi-kilobyte cells would make the single-line field unusable.
const FIND_SEED_MAX_CHARS: usize = 1024;

/// One match, in the coordinates the grid paints and edits: the data row (the page's own row, not
/// the displayed position that interleaves pending inserts), the display column, and the byte range
/// inside that cell's display text.
#[derive(Clone, Debug)]
pub(super) struct FindMatch {
    pub row: usize,
    pub col: usize,
    pub range: Range<usize>,
}

/// A cell's span in the flattened corpus. Spans are sorted by `start` and never overlap (each is
/// followed by a NUL separator), so a match maps back with one binary search.
struct FindSpan {
    start: usize,
    end: usize,
    row: usize,
    col: usize,
}

/// Match ranges grouped by the `(data row, display column)` cell that paints them.
pub(super) type FindRanges = BTreeMap<(usize, usize), Vec<Range<usize>>>;

pub(super) struct GridFindState {
    pub open: bool,
    pub query: String,
    pub replacement: String,
    pub replace_mode: bool,
    /// Matches the kit's search panel default: case-insensitive. The `Aa` button flips it.
    pub case_insensitive: bool,
    /// Require the match to be delimited by non-word characters. The kit's matcher has no such
    /// option, so the ranges it returns are filtered at the cell boundaries instead.
    pub whole_word: bool,
    /// The current page's matches, in corpus order (row-major by display column).
    pub matches: Vec<FindMatch>,
    /// The same matches grouped by the cell that paints them, for the row renderer. An `Arc` so
    /// painting a frame (and scrolling) only clones the handle, not every range.
    pub ranges: Arc<FindRanges>,
    /// Display spans a replacement just inserted, per `(data row, display column)`. A rebuilt match
    /// list skips them until the query changes, so the replacement's own text does not re-match.
    inserted: Vec<(usize, usize, Range<usize>)>,
    /// Set by the replacement paths for their own rebuild only. Every other rebuild (an undo, a
    /// page load, a typed edit) drops `inserted`, so text the user changed back can match again.
    preserve_inserted: bool,
    /// The query `inserted` belongs to. A different query starts a clean match set.
    match_query: String,
    /// The match the bar points at: replaced by the buttons, outlined more strongly in the grid.
    pub active: Option<usize>,
    matcher: SearchMatcher,
    /// Set when the query, page, field layout or any staged edit changed the text being searched.
    /// The next render rebuilds the corpus; typing never scans on the input event's thread.
    pub dirty: bool,
    /// The first next/previous after a rebuild selects the match nearest the grid's current cell
    /// instead of stepping past it, so Enter locates the first match rather than the second.
    pub first_navigation: bool,
    pub focus_search_pending: bool,
    pub focus_replace_pending: bool,
}

impl Default for GridFindState {
    fn default() -> Self {
        Self {
            open: false,
            query: String::new(),
            replacement: String::new(),
            replace_mode: false,
            case_insensitive: true,
            whole_word: false,
            matches: Vec::new(),
            ranges: Arc::new(BTreeMap::new()),
            inserted: Vec::new(),
            preserve_inserted: false,
            match_query: String::new(),
            active: None,
            matcher: SearchMatcher::new(),
            dirty: false,
            first_navigation: true,
            focus_search_pending: false,
            focus_replace_pending: false,
        }
    }
}

/// Whether a fresh match falls inside text a replacement step just introduced. Replacements skip
/// these spans so `ab → abc` replaces each `ab` once instead of re-matching the inserted `ab` and
/// growing the value on every press of 替换 / 全部替换.
fn match_was_inserted(
    inserted: &[(usize, usize, Range<usize>)],
    row: usize,
    col: usize,
    range: &Range<usize>,
) -> bool {
    inserted.iter().any(|(inserted_row, inserted_col, span)| {
        *inserted_row == row
            && *inserted_col == col
            && range.start < span.end
            && range.end > span.start
    })
}

/// The displayed length of replacement text, which flattens CR/LF/TAB to spaces exactly like the
/// cell display does.
fn replacement_display_len(text: &str) -> usize {
    text.replace(['\r', '\n', '\t'], " ").len()
}

impl GridFindState {
    pub(super) fn active_match(&self) -> Option<&FindMatch> {
        self.active.and_then(|index| self.matches.get(index))
    }

    /// `3 of 12`, the same shape as the VS Code find widget. An empty result is `0 of 0`.
    pub(super) fn label(&self) -> String {
        let current = match self.active {
            Some(index) if !self.matches.is_empty() => index + 1,
            _ => 0,
        };
        t!(
            "grid.find_count",
            current = current,
            total = self.matches.len()
        )
        .to_string()
    }
}

fn is_binary_column(column: &ColumnInfo) -> bool {
    let kind = column.data_type.to_ascii_lowercase();
    kind.contains("blob")
        || kind.contains("binary")
        || kind.contains("bytea")
        || kind == "image"
        || kind == "raw"
        || kind.ends_with(" raw")
}

/// What a whole-word boundary considers part of a word. Letters and digits cover ASCII words and
/// CJK text alike; `_` is kept with them, matching the usual identifier rule.
fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// Whether `range` is delimited by non-word characters (or the start/end of `text`). The corpus
/// uses NUL separators, so a match at a cell's edge always sees a non-word neighbour and never
/// joins two cells into one word.
fn is_whole_word_boundary(text: &str, range: &Range<usize>) -> bool {
    let before = text[..range.start].chars().next_back();
    let after = text[range.end..].chars().next();
    !before.is_some_and(is_word_char) && !after.is_some_and(is_word_char)
}

/// Byte ranges of a plain-text search in `text`, following the grid find bar's rules: ASCII
/// case-insensitive by default (non-ASCII compares bytewise) and optional whole-word boundaries.
/// Matches are non-overlapping, like the kit `SearchMatcher` used for cell corpora.
fn find_text_ranges(
    text: &str,
    query: &str,
    case_insensitive: bool,
    whole_word: bool,
) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    let needle: Vec<u8> = query
        .bytes()
        .map(|byte| {
            if case_insensitive {
                byte.to_ascii_lowercase()
            } else {
                byte
            }
        })
        .collect();
    let haystack = text.as_bytes();
    let mut ranges = Vec::new();
    let mut index = 0usize;
    while index + needle.len() <= haystack.len() {
        let matches = haystack[index..index + needle.len()]
            .iter()
            .zip(&needle)
            .all(|(&hay, &want)| {
                if case_insensitive {
                    hay.to_ascii_lowercase() == want
                } else {
                    hay == want
                }
            });
        if matches {
            let range = index..index + needle.len();
            if !whole_word || is_whole_word_boundary(text, &range) {
                ranges.push(range);
            }
            index += needle.len();
        } else {
            index += 1;
        }
    }
    ranges
}

/// The raw and displayed text of one page cell. `None` covers a SQL NULL, a binary cell and a
/// staged explicit NULL: none of them carries text a find/replace may act on.
fn cell_value(
    columns: &[ColumnInfo],
    rows: &[Vec<CellValue>],
    column_order: &[usize],
    edits: &BTreeMap<(usize, usize), Option<String>>,
    row: usize,
    col: usize,
) -> Option<(String, String)> {
    let column = columns.get(col)?;
    if is_binary_column(column) {
        return None;
    }
    let cell = rows
        .get(row)?
        .get(column_order.get(col).copied().unwrap_or(col))?;
    let raw = match edits.get(&(row, col)) {
        Some(Some(value)) => value.clone(),
        Some(None) => return None,
        None => match cell {
            CellValue::Null | CellValue::Bytes(_) => return None,
            other => other.as_display(),
        },
    };
    let display = if raw.contains(['\r', '\n', '\t']) {
        single_line(&raw)
    } else {
        raw.clone()
    };
    Some((raw, display))
}

/// Map each byte range in the cell's displayed text back to the raw value. The grid flattens
/// CR/LF/TAB to a space and trims for display only; replacement still edits the original text, so a
/// value with line breaks keeps them.
fn replace_display_text(
    raw: &str,
    display: &str,
    ranges: &[Range<usize>],
    replacement: &str,
) -> Option<String> {
    if ranges.is_empty() {
        return Some(raw.to_string());
    }
    if raw == display {
        let mut value = raw.to_string();
        let mut ranges = ranges.to_vec();
        ranges.sort_by_key(|range| range.start);
        for range in ranges.into_iter().rev() {
            if range.end > value.len() {
                return None;
            }
            value.replace_range(range, replacement);
        }
        return Some(value);
    }

    // Build the same flattened string `single_line` produces, remembering where every displayed
    // character came from in `raw`. The display is trimmed, so its character boundaries are a
    // slice of the flattened one.
    let mut flat_chars: Vec<char> = Vec::new();
    let mut raw_starts: Vec<usize> = Vec::new();
    for (raw_start, ch) in raw.char_indices() {
        flat_chars.push(match ch {
            '\r' | '\n' | '\t' => ' ',
            other => other,
        });
        raw_starts.push(raw_start);
    }
    let first = flat_chars
        .iter()
        .position(|ch| !ch.is_whitespace())
        .unwrap_or(flat_chars.len());
    let end = flat_chars
        .iter()
        .rposition(|ch| !ch.is_whitespace())
        .map_or(first, |index| index + 1);
    let flattened: String = flat_chars[first..end].iter().collect();
    if flattened != display {
        // The renderer and this mapping disagree about the display; refusing the edit is safer
        // than replacing the wrong bytes.
        return None;
    }

    let mut converted = Vec::with_capacity(ranges.len());
    for range in ranges {
        if range.end > display.len()
            || !display.is_char_boundary(range.start)
            || !display.is_char_boundary(range.end)
        {
            return None;
        }
        let start = display[..range.start].chars().count();
        let end = display[..range.end].chars().count();
        let raw_start = *raw_starts.get(first + start)?;
        let raw_end = raw_starts.get(first + end).copied().unwrap_or(raw.len());
        if raw_start > raw_end {
            return None;
        }
        converted.push(raw_start..raw_end);
    }
    converted.sort_by_key(|range| range.start);

    let mut value = raw.to_string();
    for range in converted.into_iter().rev() {
        if range.end > value.len() {
            return None;
        }
        value.replace_range(range, replacement);
    }
    Some(value)
}

impl GridView {
    /// Rebuild the corpus only when something that changes the searched text has happened. Called
    /// once per frame from `prepare_frame`, never per keystroke.
    pub(super) fn refresh_find_if_needed(&mut self) {
        if self.find.open && self.find.dirty {
            self.refresh_find_matches();
        }
    }

    pub(super) fn refresh_find_matches(&mut self) {
        self.find.matches.clear();
        self.find.ranges = Arc::new(BTreeMap::new());
        self.find.active = None;
        self.find.dirty = false;
        self.find.first_navigation = true;
        let preserve_inserted = std::mem::take(&mut self.find.preserve_inserted);
        if !preserve_inserted || self.find.match_query != self.find.query {
            self.find.inserted.clear();
            self.find.match_query = self.find.query.clone();
        }
        if !self.find.open || self.find.query.is_empty() {
            return;
        }
        if self.document_view_active() {
            self.refresh_document_view_find_matches();
            return;
        }
        if self.state.visible_columns == 0 {
            return;
        }

        let mut corpus = String::new();
        let mut spans: Vec<FindSpan> = Vec::new();
        for row in 0..self.state.rows.len() {
            for col in 0..self.state.visible_columns {
                let Some((_, display)) = cell_value(
                    &self.state.columns,
                    &self.state.rows,
                    &self.state.column_order,
                    &self.state.edits,
                    row,
                    col,
                ) else {
                    continue;
                };
                if display.is_empty() {
                    continue;
                }
                let start = corpus.len();
                corpus.push_str(&display);
                let end = corpus.len();
                spans.push(FindSpan {
                    start,
                    end,
                    row,
                    col,
                });
                corpus.push('\0');
            }
        }
        if spans.is_empty() {
            return;
        }

        let rope = Rope::from_str(&corpus);
        self.find.matcher.update(&rope);
        // Same engine and case rule as the editor's search panel: `ascii_case_insensitive`, so
        // non-ASCII letters compare by their own bytes.
        self.find
            .matcher
            .update_query(&self.find.query, self.find.case_insensitive);
        let whole_word = self.find.whole_word;
        let mut ranges: FindRanges = BTreeMap::new();
        for global in self.find.matcher.matched_ranges().iter() {
            if whole_word && !is_whole_word_boundary(&corpus, global) {
                continue;
            }
            let index = spans.partition_point(|span| span.end <= global.start);
            let Some(span) = spans.get(index) else {
                continue;
            };
            if span.start > global.start || global.end > span.end {
                // A query containing the separator cannot be typed; never highlight across cells.
                continue;
            }
            let range = (global.start - span.start)..(global.end - span.start);
            if match_was_inserted(&self.find.inserted, span.row, span.col, &range) {
                continue;
            }
            self.find.matches.push(FindMatch {
                row: span.row,
                col: span.col,
                range: range.clone(),
            });
            ranges.entry((span.row, span.col)).or_default().push(range);
        }
        self.find.ranges = Arc::new(ranges);

        if !self.find.matches.is_empty() {
            let active = self.nearest_find_index();
            self.find.active = Some(active);
        }
    }

    /// Find the whole-page JSON stream's matches. Matches live within single lines (the find
    /// field is single-line), so each one is stored like a cell match with `row` = line index,
    /// `col` = 0 and the byte range inside that line.
    fn refresh_document_view_find_matches(&mut self) {
        let text = self.document_view_text.clone();
        let lines = self.document_view_lines.clone();
        let mut matches = Vec::new();
        let mut ranges: FindRanges = BTreeMap::new();
        for range in find_text_ranges(
            &text,
            &self.find.query,
            self.find.case_insensitive,
            self.find.whole_word,
        ) {
            let row = lines
                .partition_point(|&(line_start, _)| line_start <= range.start)
                .saturating_sub(1);
            let Some(&(line_start, line_end)) = lines.get(row) else {
                continue;
            };
            if range.end > line_end {
                continue;
            }
            let local = (range.start - line_start)..(range.end - line_start);
            matches.push(FindMatch {
                row,
                col: 0,
                range: local.clone(),
            });
            ranges.entry((row, 0)).or_default().push(local);
        }
        self.find.matches = matches;
        self.find.ranges = Arc::new(ranges);
        if !self.find.matches.is_empty() {
            let active = self.nearest_find_index();
            self.find.active = Some(active);
        }
    }

    /// The first match at or after the selected cell (the page row it belongs to, not the
    /// displayed position that may hold 复制行 clones above it). With no data-row selection the
    /// first match wins.
    fn nearest_find_index(&self) -> usize {
        if self.document_view_active() {
            let count = self.document_view_lines.len().max(1) as f32;
            let top_row = {
                let state = self.document_view_list_scroll.0.borrow();
                let scroll = -f32::from(state.base_handle.offset().y);
                state
                    .last_item_size
                    .map(|size| f32::from(size.contents.height) / count)
                    .filter(|height| *height > 0.5)
                    .map(|line_height| (scroll / line_height).floor().max(0.0) as usize)
                    .unwrap_or(0)
            };
            return self
                .find
                .matches
                .iter()
                .position(|found| found.row >= top_row)
                .unwrap_or(0);
        }
        if let Some(selection) = self.state.selection.as_ref() {
            let (display_row, display_col) = selection.active_cursor();
            if let Some(GridRow::Data(row)) = self.row_at(display_row)
                && let Some(index) = self
                    .find
                    .matches
                    .iter()
                    .position(|found| (found.row, found.col) >= (row, display_col))
            {
                return index;
            }
        }
        0
    }

    pub(super) fn open_grid_find(&mut self, cx: &mut Context<'_, Self>) {
        if self.is_key_page() {
            return;
        }
        if self.document_view_active() {
            // Carry a single-line JSON selection into the box, like a selected cell in the table.
            if let Some(text) = self.document_view_selected_text()
                && !text.contains(['\n', '\r'])
                && let Some(text) = Self::seed_text(text)
            {
                self.seed_find_query(text, cx);
            }
            self.find.inserted.clear();
            self.find.open = true;
            self.find.focus_search_pending = true;
            self.find.dirty = true;
            cx.notify();
            return;
        }
        // VS Code carries the selected text into the find box. Prefer the live selection inside a
        // cell editor (including the read-only viewer); otherwise use the selected cell's value.
        if let Some(text) = self.selected_find_text(cx) {
            self.seed_find_query(text, cx);
        }
        self.find.inserted.clear();
        self.find.open = true;
        self.find.focus_search_pending = true;
        self.find.dirty = true;
        cx.notify();
    }

    /// Ctrl+F while the find box itself already has focus: keep its query selected so another
    /// value can be typed straight away.
    pub(super) fn focus_grid_find(&mut self, cx: &mut Context<'_, Self>) {
        if self.is_key_page() {
            return;
        }
        self.find.open = true;
        self.find.focus_search_pending = true;
        cx.notify();
    }

    fn selected_find_text(&self, cx: &Context<'_, Self>) -> Option<String> {
        // Text selected inside a cell editor (or the read-only viewer) is the most explicit seed.
        if let Some(editor) = self.cell_editor.as_ref()
            && let Some(text) = editor.input.read(cx).selected_text(cx)
        {
            return Self::seed_text(text);
        }
        // A selected cell carries its value too, but only after the user actually picked it: a
        // freshly loaded page selects its first record automatically, and carrying that would
        // always seed the first cell's value (e.g. "1").
        if !self.selection_user_set {
            return None;
        }
        let (display_row, display_col) = self.state.selection.as_ref()?.active_cursor();
        let Some(GridRow::Data(row)) = self.row_at(display_row) else {
            return None;
        };
        let (_, display) = cell_value(
            &self.state.columns,
            &self.state.rows,
            &self.state.column_order,
            &self.state.edits,
            row,
            display_col,
        )?;
        Self::seed_text(display)
    }

    fn seed_text(text: String) -> Option<String> {
        let chars = text.chars().count();
        (chars > 0 && chars <= FIND_SEED_MAX_CHARS).then_some(text)
    }

    fn seed_find_query(&mut self, text: String, cx: &mut Context<'_, Self>) {
        self.find.query = text.clone();
        self.find.dirty = true;
        self.find_search_input
            .update(cx, |input, cx| input.set_text(text, cx));
    }

    /// Re-translate the find widget's baked-in placeholders after a language change. Both fields
    /// are built once with the grid (like the other shared search boxes), so the new text has to be
    /// pushed into them or they keep the language they were created with.
    pub(super) fn sync_find_placeholders(&mut self, cx: &mut Context<'_, Self>) {
        self.find_search_input.update(cx, |input, cx| {
            input.set_placeholder(t!("grid.find_placeholder").to_string(), cx);
        });
        self.find_replace_input.update(cx, |input, cx| {
            input.set_placeholder(t!("grid.replace_with").to_string(), cx);
        });
    }

    pub(super) fn close_grid_find(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.find.open = false;
        // Closing is a reset: the next open starts with an empty field instead of the previous
        // query and replacement text.
        self.find.query.clear();
        self.find.replacement.clear();
        self.find_search_input
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        self.find_replace_input
            .update(cx, |input, cx| input.set_text(String::new(), cx));
        self.find.matches.clear();
        self.find.ranges = Arc::new(BTreeMap::new());
        self.find.inserted.clear();
        self.find.active = None;
        self.find.dirty = false;
        self.find.first_navigation = true;
        self.find.focus_search_pending = false;
        self.find.focus_replace_pending = false;
        if self.document_view_active() {
            window.focus(&self.document_view_focus, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_grid_find(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.find.open {
            self.close_grid_find(window, cx);
        } else {
            self.open_grid_find(cx);
        }
    }

    pub(super) fn find_next(&mut self, cx: &mut Context<'_, Self>) {
        if !self.find.open {
            self.open_grid_find(cx);
        }
        self.refresh_find_if_needed();
        let len = self.find.matches.len();
        if len == 0 {
            return;
        }
        if self.find.first_navigation {
            self.find.first_navigation = false;
            let index = self.nearest_find_index();
            self.find.active = Some(index);
            self.select_find_match(index, cx);
            return;
        }
        let next = self.find.active.map_or(0, |index| (index + 1) % len);
        self.find.active = Some(next);
        self.select_find_match(next, cx);
    }

    pub(super) fn find_prev(&mut self, cx: &mut Context<'_, Self>) {
        if !self.find.open {
            self.open_grid_find(cx);
        }
        self.refresh_find_if_needed();
        let len = self.find.matches.len();
        if len == 0 {
            return;
        }
        if self.find.first_navigation {
            self.find.first_navigation = false;
            let index = self.nearest_find_index();
            self.find.active = Some(index);
            self.select_find_match(index, cx);
            return;
        }
        let previous = self
            .find
            .active
            .map_or(len - 1, |index| (index + len - 1) % len);
        self.find.active = Some(previous);
        self.select_find_match(previous, cx);
    }

    fn select_find_match(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        let Some(found) = self.find.matches.get(index).cloned() else {
            return;
        };
        if self.document_view_active() {
            self.document_view_reveal_row(found.row, cx);
            cx.notify();
            return;
        }
        let display_row = self.display_of_data(found.row);
        self.grid_select_cell((display_row, found.col), None, cx);
    }

    /// Whether the grid can stage replacements at all: a read-only engine, a Redis key page and a
    /// document store's row form all have their own edit paths.
    pub(super) fn find_replaceable(&self) -> bool {
        self.state.editable
            && !self.state.documents
            && self.state.key_status.is_none()
            && !self.state.loading
            && self.busy.is_none()
    }

    /// Replace the current match (the one the bar's counter points at) and move to the next one.
    /// The value is only staged: Save still owns the database write.
    pub(super) fn replace_find_current(&mut self, cx: &mut Context<'_, Self>) {
        if !self.find_replaceable() {
            return;
        }
        self.refresh_find_if_needed();
        let Some(index) = self
            .find
            .active
            .or_else(|| (!self.find.matches.is_empty()).then_some(0))
        else {
            return;
        };
        let Some(found) = self.find.matches.get(index).cloned() else {
            return;
        };
        let Some((raw, display)) = cell_value(
            &self.state.columns,
            &self.state.rows,
            &self.state.column_order,
            &self.state.edits,
            found.row,
            found.col,
        ) else {
            return;
        };
        let Some(value) = replace_display_text(
            &raw,
            &display,
            std::slice::from_ref(&found.range),
            &self.find.replacement,
        ) else {
            return;
        };
        if value == raw {
            return;
        }

        let mut action: EditAction = Vec::new();
        self.stage_find_replacement(found.row, found.col, &value, &mut action);
        // Treat the freshly inserted text as already handled: a replacement that contains the
        // query (ab → abc) must not become the next match and get replaced again on every press.
        let inserted_len = replacement_display_len(&self.find.replacement);
        self.find.inserted.push((
            found.row,
            found.col,
            found.range.start..found.range.start + inserted_len,
        ));
        self.finish_find_action(action);
        self.find.preserve_inserted = true;
        self.refresh_find_matches();

        // Continue just after the replaced range. If the replacement itself contains the query,
        // this skips the text just inserted instead of replacing it forever.
        let next = self.find.matches.iter().position(|candidate| {
            (candidate.row, candidate.col) > (found.row, found.col)
                || ((candidate.row, candidate.col) == (found.row, found.col)
                    && candidate.range.start >= found.range.end)
        });
        self.find.active = next.or_else(|| (!self.find.matches.is_empty()).then_some(0));
        self.find.first_navigation = false;
        if let Some(next) = self.find.active {
            self.select_find_match(next, cx);
        }
        cx.notify();
    }

    /// Replace every match on the current page. All cells are staged in one undo step.
    pub(super) fn replace_find_all(&mut self, cx: &mut Context<'_, Self>) {
        if !self.find_replaceable() {
            return;
        }
        self.refresh_find_if_needed();
        if self.find.matches.is_empty() {
            return;
        }

        let mut by_cell: BTreeMap<(usize, usize), Vec<Range<usize>>> = BTreeMap::new();
        for found in &self.find.matches {
            by_cell
                .entry((found.row, found.col))
                .or_default()
                .push(found.range.clone());
        }
        let mut action: EditAction = Vec::new();
        let mut replaced = 0usize;
        for ((row, col), ranges) in by_cell {
            let Some((raw, display)) = cell_value(
                &self.state.columns,
                &self.state.rows,
                &self.state.column_order,
                &self.state.edits,
                row,
                col,
            ) else {
                continue;
            };
            let Some(value) = replace_display_text(&raw, &display, &ranges, &self.find.replacement)
            else {
                continue;
            };
            if value == raw {
                continue;
            }
            replaced += ranges.len();
            self.stage_find_replacement(row, col, &value, &mut action);
            // Every match in this cell was replaced, so nothing there should match again: skip the
            // whole cell until the query changes (the replacement may re-introduce the query).
            self.find.inserted.push((row, col, 0..usize::MAX));
        }
        if action.is_empty() {
            return;
        }

        self.finish_find_action(action);
        self.find.preserve_inserted = true;
        self.refresh_find_matches();
        self.find.active = (!self.find.matches.is_empty()).then_some(0);
        self.find.first_navigation = true;
        self.show_toast(
            ToastKind::Success,
            t!("grid.replaced", count = replaced).to_string(),
            cx,
        );
        cx.notify();
    }

    fn stage_find_replacement(
        &mut self,
        row: usize,
        col: usize,
        value: &str,
        action: &mut EditAction,
    ) {
        let previous = self.state.edits.get(&(row, col)).cloned();
        if previous.as_ref() == Some(&Some(value.to_string())) {
            return;
        }
        action.push(((row, col), previous));
        self.state.edits.insert((row, col), Some(value.to_string()));
    }

    fn finish_find_action(&mut self, action: EditAction) {
        if action.is_empty() {
            return;
        }
        self.state.redo.clear();
        self.state.undo.push(action);
        if self.state.undo.len() > 256 {
            self.state.undo.remove(0);
        }
        self.find.dirty = true;
    }

    pub(super) fn render_grid_find_bar(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let can_replace = self.find_replaceable();
        let has_matches = !self.find.matches.is_empty();

        let toggles: Vec<AnyElement> = vec![
            ui::find_bar_box_toggle(
                "grid-find-case",
                "icons/case-sensitive.svg",
                !self.find.case_insensitive,
                t!("grid.find_match_case").to_string(),
                theme,
                cx.listener(|this, _event, _window, cx| {
                    this.find.case_insensitive = !this.find.case_insensitive;
                    this.find.dirty = true;
                    cx.notify();
                }),
            )
            .into_any_element(),
            ui::find_bar_box_toggle(
                "grid-find-whole-word",
                "icons/whole-word.svg",
                self.find.whole_word,
                t!("grid.find_whole_word").to_string(),
                theme,
                cx.listener(|this, _event, _window, cx| {
                    this.find.whole_word = !this.find.whole_word;
                    this.find.dirty = true;
                    cx.notify();
                }),
            )
            .into_any_element(),
        ];

        // VS Code's find row: the field, the match counter, previous/next, the replace-mode
        // toggle and close, all in one left-aligned run of flat icon actions.
        let mut search_row = div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .child(ui::find_bar_search_box(
                theme,
                self.find_search_input.clone(),
                toggles,
            ))
            .child(ui::find_bar_count(theme, self.find.label()))
            .child(ui::find_bar_action(
                "grid-find-prev",
                "icons/arrow-up.svg",
                has_matches,
                t!("grid.find_prev").to_string(),
                Some(&GridFindPrev),
                Some(GRID_CONTEXT),
                theme,
                cx.listener(|this, _event, _window, cx| this.find_prev(cx)),
            ))
            .child(ui::find_bar_action(
                "grid-find-next",
                "icons/arrow-down.svg",
                has_matches,
                t!("grid.find_next").to_string(),
                Some(&GridFindNext),
                Some(GRID_CONTEXT),
                theme,
                cx.listener(|this, _event, _window, cx| this.find_next(cx)),
            ));
        if can_replace {
            search_row = search_row.child(ui::find_bar_toggle(
                "grid-find-replace-mode",
                "icons/replace.svg",
                self.find.replace_mode,
                t!("grid.replace").to_string(),
                theme,
                cx.listener(|this, _event, _window, cx| {
                    this.find.replace_mode = !this.find.replace_mode;
                    if this.find.replace_mode {
                        this.find.focus_replace_pending = true;
                    } else {
                        this.find.focus_search_pending = true;
                    }
                    cx.notify();
                }),
            ));
        }
        search_row = search_row.child(ui::find_bar_action(
            "grid-find-close",
            "icons/cross.svg",
            true,
            t!("grid.find_close").to_string(),
            None,
            None,
            theme,
            cx.listener(|this, _event, window, cx| this.close_grid_find(window, cx)),
        ));

        let mut panel = ui::find_bar_panel(theme).child(search_row);
        if can_replace && self.find.replace_mode {
            // The replacement row mirrors VS Code: the field is the same width as the search
            // field and the replace / replace-all actions follow it as flat icon buttons.
            panel = panel.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(ui::find_bar_search_box(
                        theme,
                        self.find_replace_input.clone(),
                        Vec::new(),
                    ))
                    .child(ui::find_bar_action(
                        "grid-find-replace-one",
                        "icons/replace.svg",
                        has_matches,
                        t!("grid.replace_one").to_string(),
                        None,
                        None,
                        theme,
                        cx.listener(|this, _event, _window, cx| this.replace_find_current(cx)),
                    ))
                    .child(ui::find_bar_action(
                        "grid-find-replace-all",
                        "icons/replace-all.svg",
                        has_matches,
                        t!("grid.replace_all").to_string(),
                        None,
                        None,
                        theme,
                        cx.listener(|this, _event, _window, cx| this.replace_find_all(cx)),
                    )),
            );
        }

        div()
            .flex()
            .flex_col()
            .flex_none()
            .bg(rgb(theme.header_bg))
            .border_b_1()
            .border_color(rgb(theme.border))
            .key_context(GRID_CONTEXT)
            .on_action(cx.listener(|this, _: &GridFind, _window, cx| this.focus_grid_find(cx)))
            .on_action(cx.listener(|this, _: &GridFindNext, _window, cx| this.find_next(cx)))
            .on_action(cx.listener(|this, _: &GridFindPrev, _window, cx| this.find_prev(cx)))
            .child(ui::find_bar_list().child(panel))
            .into_any_element()
    }
}

/// The find bar's search field. It starts hidden, so the callbacks only fire while the bar is on
/// screen; the state lives on the grid rather than in the input.
pub(super) fn make_find_search_input(
    theme: Theme,
    weak: WeakEntity<GridView>,
    cx: &mut Context<'_, GridView>,
) -> Entity<TextInput> {
    let options = TextInputOptions {
        placeholder: t!("grid.find_placeholder").to_string().into(),
        bare: true,
        text_size: Some(12.0),
        size: Some(gpui_kit::component::Size::XSmall),
        ..Default::default()
    };
    let change = weak.clone();
    let submit = weak.clone();
    let cancel = weak;
    cx.new(move |cx| {
        TextInput::new(theme, "", options, cx)
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = change.update(cx, |grid, cx| {
                    grid.find.query = text.to_string();
                    grid.find.dirty = true;
                    cx.notify();
                });
            }))
            .on_submit(Rc::new(move |_window, cx| {
                let _ = submit.update(cx, |grid, cx| grid.find_next(cx));
            }))
            .on_cancel(Rc::new(move |window, cx| {
                let _ = cancel.update(cx, |grid, cx| grid.close_grid_find(window, cx));
            }))
    })
}

pub(super) fn make_find_replace_input(
    theme: Theme,
    weak: WeakEntity<GridView>,
    cx: &mut Context<'_, GridView>,
) -> Entity<TextInput> {
    let options = TextInputOptions {
        placeholder: t!("grid.replace_with").to_string().into(),
        bare: true,
        text_size: Some(12.0),
        size: Some(gpui_kit::component::Size::XSmall),
        ..Default::default()
    };
    let change = weak.clone();
    let submit = weak.clone();
    let cancel = weak;
    cx.new(move |cx| {
        TextInput::new(theme, "", options, cx)
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = change.update(cx, |grid, cx| {
                    grid.find.replacement = text.to_string();
                    cx.notify();
                });
            }))
            .on_submit(Rc::new(move |_window, cx| {
                let _ = submit.update(cx, |grid, cx| grid.replace_find_current(cx));
            }))
            .on_cancel(Rc::new(move |window, cx| {
                let _ = cancel.update(cx, |grid, cx| grid.close_grid_find(window, cx));
            }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, data_type: &str) -> ColumnInfo {
        ColumnInfo {
            name: name.to_string(),
            data_type: data_type.to_string(),
            nullable: true,
            primary_key: false,
            auto_increment: false,
            generated: false,
            comment: String::new(),
        }
    }

    #[test]
    fn replacement_keeps_line_breaks_when_the_display_flattens_them() {
        let raw = "first\r\nsecond\tthird";
        let display = single_line(raw);
        assert_eq!(display, "first  second third");
        let range = display.find("second").unwrap()..display.find("second").unwrap() + 6;
        let value =
            replace_display_text(raw, &display, &[range], "second").expect("replacement maps back");
        assert_eq!(value, raw);
    }

    #[test]
    fn replacement_maps_a_substring_across_a_flattened_newline() {
        let raw = "alpha\nbeta";
        let display = single_line(raw);
        let range = 0..display.len();
        let value =
            replace_display_text(raw, &display, &[range], "done").expect("replacement maps back");
        assert_eq!(value, "done");
    }

    #[test]
    fn replacement_keeps_whitespace_outside_the_matched_display_range() {
        let raw = "  alpha\nbeta  ";
        let display = single_line(raw);
        assert_eq!(display, "alpha beta");
        let start = display.find("beta").expect("beta is displayed");
        let range = start..start + 4;
        let value = replace_display_text(raw, &display, std::slice::from_ref(&range), "B")
            .expect("replacement maps back");
        assert_eq!(value, "  alpha\nB  ");
    }

    #[test]
    fn replacement_applies_multiple_ranges_in_one_cell() {
        let raw = "one two one";
        let display = raw.to_string();
        let ranges = vec![0..3, 8..11];
        let value =
            replace_display_text(raw, &display, &ranges, "x").expect("replacement maps back");
        assert_eq!(value, "x two x");
    }

    #[test]
    fn replacement_declines_when_the_display_does_not_match_the_raw_value() {
        let raw = "a\nb";
        let range = std::ops::Range { start: 0, end: 1 };
        assert!(replace_display_text(raw, "something else", &[range], "x").is_none());
    }

    #[test]
    fn binary_columns_are_never_searched() {
        assert!(is_binary_column(&column("payload", "longblob")));
        assert!(is_binary_column(&column("payload", "varbinary(20)")));
        assert!(!is_binary_column(&column("name", "varchar(20)")));
        assert!(!is_binary_column(&column("document", "json")));
    }

    #[test]
    fn whole_word_requires_non_word_neighbours() {
        let text = "cat catalog cat_ cat cat2 \0cat\0";
        let starts: Vec<usize> = text
            .match_indices("cat")
            .map(|(start, matched)| start..start + matched.len())
            .filter(|range| is_whole_word_boundary(text, range))
            .map(|range| range.start)
            .collect();
        assert_eq!(starts, vec![0, 17, 27]);

        let cjk = "我爱北京";
        let start = cjk.find("北京").expect("CJK substring");
        assert!(!is_whole_word_boundary(cjk, &(start..start + 6)));
        let spaced = "我 北京";
        let start = spaced.find("北京").expect("CJK substring");
        assert!(is_whole_word_boundary(spaced, &(start..start + 6)));
    }

    #[test]
    fn a_selection_seed_skips_empty_and_oversized_text() {
        assert_eq!(
            GridView::seed_text("customer_id".to_string()),
            Some("customer_id".to_string())
        );
        assert_eq!(GridView::seed_text(String::new()), None);
        assert_eq!(
            GridView::seed_text("x".repeat(FIND_SEED_MAX_CHARS + 1)),
            None
        );
    }

    #[test]
    fn inserted_replacement_spans_hide_their_own_text() {
        let inserted = vec![(4usize, 1usize, 0..7)];
        assert!(match_was_inserted(&inserted, 4, 1, &(0..6)));
        assert!(match_was_inserted(&inserted, 4, 1, &(5..8)));
        assert!(!match_was_inserted(&inserted, 4, 1, &(7..9)));
        assert!(!match_was_inserted(&inserted, 4, 1, &(10..12)));
        assert!(!match_was_inserted(&inserted, 5, 1, &(0..6)));
        assert!(!match_was_inserted(&inserted, 4, 2, &(0..6)));

        let whole_cell = vec![(4usize, 1usize, 0..usize::MAX)];
        assert!(match_was_inserted(&whole_cell, 4, 1, &(100..102)));
    }

    #[test]
    fn replacement_display_length_flattens_line_breaks() {
        assert_eq!(replacement_display_len("abc"), 3);
        assert_eq!(replacement_display_len("a\nb\tc"), 5);
    }

    #[test]
    fn cell_value_prefers_edits_and_skips_null_and_binary_cells() {
        let columns = vec![
            column("name", "varchar(20)"),
            column("payload", "blob"),
            column("note", "text"),
        ];
        let rows = vec![vec![
            CellValue::Text("old".to_string()),
            CellValue::Bytes(vec![1, 2, 3]),
            CellValue::Null,
        ]];
        let mut edits = BTreeMap::new();
        edits.insert((0, 0), Some("new\nvalue".to_string()));
        let (raw, display) =
            cell_value(&columns, &rows, &[0, 1, 2], &edits, 0, 0).expect("text cell");
        assert_eq!(raw, "new\nvalue");
        assert_eq!(display, "new value");
        assert!(cell_value(&columns, &rows, &[0, 1, 2], &edits, 0, 1).is_none());
        assert!(cell_value(&columns, &rows, &[0, 1, 2], &edits, 0, 2).is_none());

        edits.insert((0, 0), None);
        assert!(cell_value(&columns, &rows, &[0, 1, 2], &edits, 0, 0).is_none());
    }

    #[test]
    fn the_kit_matcher_finds_matches_across_the_cell_corpus() {
        let mut corpus = String::new();
        let mut spans = Vec::new();
        for (text, row, col) in [("alpha", 0usize, 0usize), ("beta alpha", 1, 0)] {
            let start = corpus.len();
            corpus.push_str(text);
            let end = corpus.len();
            spans.push(FindSpan {
                start,
                end,
                row,
                col,
            });
            corpus.push('\0');
        }

        let mut matcher = SearchMatcher::new();
        matcher.update(&Rope::from(corpus));
        matcher.update_query("alpha", true);
        let ranges = matcher.matched_ranges();
        assert_eq!(ranges.len(), 2);

        let first = &ranges[0];
        let span = &spans[spans.partition_point(|span| span.end <= first.start)];
        assert_eq!((span.row, span.col), (0, 0));
        assert_eq!((first.start - span.start)..(first.end - span.start), 0..5);

        // The kit's matcher follows its editor: case-insensitive search is ASCII-only.
        matcher.update_query("ALPHA", true);
        assert_eq!(matcher.matched_ranges().len(), 2);
        matcher.update_query("ALPHA", false);
        assert_eq!(matcher.matched_ranges().len(), 0);
    }

    #[test]
    fn plain_text_find_ranges_follow_case_and_word_rules() {
        let text = "alpha ALPHA alphabet 中文 Alpha";
        let found = |query, case_insensitive, whole_word| {
            find_text_ranges(text, query, case_insensitive, whole_word)
                .into_iter()
                .map(|range| text[range].to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            found("alpha", true, false),
            vec!["alpha", "ALPHA", "alpha", "Alpha"]
        );
        assert_eq!(found("alpha", false, false), vec!["alpha", "alpha"]);
        assert_eq!(found("alpha", true, true), vec!["alpha", "ALPHA", "Alpha"]);
        assert_eq!(found("中文", false, true), vec!["中文"]);
    }
}
