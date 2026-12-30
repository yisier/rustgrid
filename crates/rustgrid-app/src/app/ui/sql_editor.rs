//! `SqlEditor`: the app-facing SQL editor, wrapping gpui-kit's `Editor`/`EditorState`.
//!
//! gpui-kit's editor owns the text, selection, undo/redo, multi-cursor and search; this wrapper
//! keeps feature code off `EditorState` directly. SQL is coloured by RustGrid's own lexer
//! ([`crate::app::sql_lex`]) rather than the tree-sitter grammar, so `#`, `//`, `--x` and an
//! unclosed `/*` look commented out exactly when they will not run. Like `ui::TextInput`
//! / `ui::ComboBox`, the inner state needs a `&mut Window`, so it is built on the first render and
//! pending mutations are flushed there.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, RwLock};

use gpui::{
    App, AppContext, Context, CursorStyle, DispatchPhase, Entity, HitboxBehavior,
    InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement,
    Render, ScrollDelta, ScrollEvent, SharedString, Styled, Subscription, Window, canvas, div, px,
    rgb,
};
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::input::{
    CompletionHighlighter, Copy, Cut, Editor, EditorState, Enter, GutterColumn, InputEvent,
    InputHitArea, LineDecoration, LineDecorationCollection, LineDecorationProvider, Paste,
    SelectAll, TextDecoration, TextDecorationCollection, Undo,
};
use gpui_kit::component::native_menu::NativeMenu;

use crate::app::sql_completion::CompletionScope;
use crate::app::sql_lex::TokenKind;
use rustgrid_core::DriverDialect;

/// Options applied when the editor is first built.
#[derive(Clone)]
pub(crate) struct SqlEditorOptions {
    pub language: SharedString,
    pub font_family: SharedString,
    pub font_size: f32,
    pub line_number: bool,
    /// Render a non-editable preview (used by the routine/view SQL 预览 tabs).
    pub readonly: bool,
}

impl Default for SqlEditorOptions {
    fn default() -> Self {
        Self {
            language: "sql".into(),
            font_family: "Consolas".into(),
            font_size: 14.0,
            line_number: true,
            readonly: false,
        }
    }
}

/// Called with the whole new text whenever the editor's content changes.
pub(crate) type SqlEditorChange = Rc<dyn Fn(&str, &mut App)>;

/// Called when the pointer scrolls over the editor with Ctrl/⌘ held, with the wheel's direction
/// (`> 0` zooms in). The app changes the font-size setting and pushes it back through
/// [`SqlEditor::set_font`]; the returned flag says whether the gesture was consumed (the setting
/// can be off, or the size already at its end), so an unconsumed wheel still scrolls the editor.
pub(crate) type SqlEditorZoom = Rc<dyn Fn(f32, &mut App) -> bool>;

/// Called with a statement's starting byte offset when its gutter run button is clicked.
pub(crate) type SqlEditorRunStatement = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Buffer row -> starting byte offset of the first statement that starts on that row.
type RunRows = Rc<RefCell<BTreeMap<usize, usize>>>;

/// The statement start byte offset whose gutter run button is under `position`, if any.
fn run_offset_at(
    state: &EditorState,
    run_rows: &RunRows,
    position: gpui::Point<gpui::Pixels>,
) -> Option<usize> {
    let hit = state.hit_test(position)?;
    if !matches!(
        hit.area,
        InputHitArea::Gutter {
            column: Some(GutterColumn::Icons),
            ..
        }
    ) {
        return None;
    }
    let row = hit.row?;
    run_rows.borrow().get(&row).copied()
}

/// Paints a run icon in the gutter for each row in [`RunRows`]. Clicks are handled by the
/// overlay in [`SqlEditor::render`] using the editor's own gutter hit-test.
struct RunGutterProvider {
    rows: RunRows,
}

impl LineDecorationProvider for RunGutterProvider {
    fn line_decorations(&self, visible: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        if visible.is_empty() {
            return Vec::new();
        }
        let color = gpui_kit::component::Theme::global(cx).success;
        self.rows
            .borrow()
            .range(visible)
            .map(|(&row, _)| {
                LineDecoration::new(row).with_gutter_icon("icons/run_statement.svg", color)
            })
            .collect()
    }

    fn has_gutter_icons(&self) -> bool {
        true
    }
}

pub(crate) struct SqlEditor {
    text: String,
    options: SqlEditorOptions,
    /// 自动换行: applied to the inner state (whose own default is also on).
    word_wrap: bool,
    on_change: Option<SqlEditorChange>,
    /// Ctrl + wheel zoom, when the app wires it up (Options → 编辑器, on by default).
    on_zoom: Option<SqlEditorZoom>,
    /// SQL dialect for per-statement gutter run buttons.
    dialect: DriverDialect,
    /// Show a run button in the gutter at the start of every statement (SQL query editors).
    run_buttons: bool,
    /// Whether the gutter run buttons are currently active. Kept in step with the tab's
    /// connection so an unconnected query does not offer a run action.
    run_enabled: bool,
    /// Buffer row -> statement start offset for the gutter run buttons.
    run_rows: RunRows,
    /// Gutter run-button offset currently under the pointer, for cursor repaint tracking.
    run_hover: Rc<Cell<Option<usize>>>,
    /// Gutter icon collection created with the inner state once `run_buttons` is on.
    run_marks: Option<LineDecorationCollection>,
    /// Called with the statement's starting byte offset for a gutter run-button click.
    on_run_statement: Option<SqlEditorRunStatement>,
    /// The provider, or a factory that builds it with the inner state's context.
    provider: Option<Rc<dyn gpui_kit::component::input::CompletionProvider>>,
    /// The provider's live connection/database/schema scope, so re-scoping does not need to
    /// rebuild the editor.
    scope: Option<Arc<RwLock<CompletionScope>>>,
    state: Option<Entity<EditorState>>,
    /// The SQL colouring (keywords, strings, numbers, comments), from [`crate::app::sql_lex`].
    highlights: Option<TextDecorationCollection>,
    /// MySQL / MariaDB lexing rules (`#` comments, backslash escapes), from the tab's driver.
    mysql: bool,
    /// Caller-provided colouring (the query 信息 log), applied once the inner state exists.
    custom: Option<TextDecorationCollection>,
    pending_custom: Option<Vec<TextDecoration>>,
    /// Take the keyboard focus as soon as the inner editor is built (see `focus_when_ready`).
    focus_on_build: bool,
    /// The theme colours the highlights were painted with, to repaint after a theme change.
    painted_with: Option<[Option<gpui::HighlightStyle>; 5]>,
    subscriptions: Vec<Subscription>,
    /// A `set_text` requested before the state existed (or that still needs applying).
    pending_text: Option<String>,
    /// Whether the queued text is a full replace (rather than just a mirror).
    pending_replace: bool,
}

fn byte_position(text: &str, byte_offset: usize) -> gpui_kit::component::input::Position {
    let offset = byte_offset.min(text.len());
    let mut boundary = offset;
    while !text.is_char_boundary(boundary) {
        boundary -= 1;
    }
    let before = &text[..boundary];
    let row = before.bytes().filter(|byte| *byte == b'\n').count();
    let column = before
        .rsplit_once('\n')
        .map_or(before, |(_, tail)| tail)
        .chars()
        .count();
    gpui_kit::component::input::Position::new(row as u32, column as u32)
}

impl SqlEditor {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let _ = cx;
        Self {
            text: String::new(),
            options: SqlEditorOptions::default(),
            word_wrap: true,
            on_change: None,
            on_zoom: None,
            dialect: DriverDialect::default(),
            run_buttons: false,
            run_enabled: false,
            run_rows: Rc::new(RefCell::new(BTreeMap::new())),
            run_hover: Rc::new(Cell::new(None)),
            run_marks: None,
            on_run_statement: None,
            provider: None,
            scope: None,
            state: None,
            highlights: None,
            focus_on_build: false,
            custom: None,
            pending_custom: None,
            mysql: false,
            painted_with: None,
            subscriptions: Vec::new(),
            pending_text: None,
            pending_replace: false,
        }
    }

    pub(crate) fn options(mut self, options: SqlEditorOptions) -> Self {
        self.options = options;
        self
    }

    pub(crate) fn on_change(mut self, callback: SqlEditorChange) -> Self {
        self.on_change = Some(callback);
        self
    }

    /// Handle Ctrl + mouse wheel over the editor (resizing the font) with `callback`.
    pub(crate) fn on_zoom(mut self, callback: SqlEditorZoom) -> Self {
        self.on_zoom = Some(callback);
        self
    }

    /// Show a gutter run button at the start of every statement; clicking one calls `on_run` with
    /// the statement's starting byte offset.
    pub(crate) fn run_buttons(
        mut self,
        on_run: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.run_buttons = true;
        self.run_enabled = true;
        self.on_run_statement = Some(Rc::new(on_run));
        self
    }

    /// Show or hide the gutter run buttons without rebuilding the inner editor. Used when the
    /// query's connection goes away or comes back while the tab stays open.
    pub(crate) fn set_run_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if !self.run_buttons || self.run_enabled == enabled {
            return;
        }
        self.run_enabled = enabled;
        self.refresh_run_rows(cx);
    }

    /// Change the font without touching the inner state: the render applies the wrapped options
    /// every frame, so this is enough (and needs no window) — the Ctrl + wheel zoom path.
    pub(crate) fn set_font(
        &mut self,
        font_family: SharedString,
        font_size: f32,
        cx: &mut Context<Self>,
    ) {
        self.options.font_family = font_family;
        self.options.font_size = font_size;
        cx.notify();
    }

    /// Apply the 编辑器 display settings to an already-built editor: the font (per frame) plus the
    /// line-number and word-wrap switches, which live on the inner state and need a window.
    pub(crate) fn set_display_options(
        &mut self,
        font_family: SharedString,
        font_size: f32,
        line_number: bool,
        word_wrap: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.options.line_number = line_number;
        self.word_wrap = word_wrap;
        self.set_font(font_family, font_size, cx);
        if let Some(state) = self.state.clone() {
            state.update(cx, |state, cx| {
                state.set_line_number(line_number, window, cx);
                state.set_soft_wrap(word_wrap, window, cx);
            });
        }
    }

    pub(crate) fn provider(
        mut self,
        provider: Rc<dyn gpui_kit::component::input::CompletionProvider>,
    ) -> Self {
        self.provider = Some(provider);
        self
    }

    /// Share the completion scope with the provider, so [`SqlEditor::set_scope`] can re-scope it.
    pub(crate) fn scope(mut self, scope: Arc<RwLock<CompletionScope>>) -> Self {
        self.scope = Some(scope);
        self
    }

    /// Re-scope the completion provider after the tab's connection/database/schema changes.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn set_scope(
        &mut self,
        connection_index: Option<usize>,
        database: Option<String>,
        schema: Option<String>,
        supports_schemas: bool,
        dialect: DriverDialect,
        key_value: bool,
        documents: bool,
        cx: &mut Context<Self>,
    ) {
        let mysql = dialect == DriverDialect::Mysql;
        let language = if key_value {
            "redis"
        } else if documents {
            "json"
        } else {
            "sql"
        };
        let language_changed = self.options.language.as_ref() != language;
        if language_changed {
            self.options.language = language.into();
        }
        let dialect_changed = self.dialect != dialect;
        if dialect_changed {
            self.dialect = dialect;
        }
        if mysql != self.mysql || language_changed {
            self.mysql = mysql;
            self.refresh_highlights(cx);
        }
        if dialect_changed {
            self.refresh_run_rows(cx);
        }
        if let Some(scope) = &self.scope
            && let Ok(mut scope) = scope.write()
        {
            scope.connection_index = connection_index;
            scope.database = database;
            scope.schema = schema;
            scope.supports_schemas = supports_schemas;
            scope.dialect = dialect;
            scope.key_value = key_value;
        }
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// The editor's text right now (the selection offsets index into exactly this).
    pub(crate) fn live_text(&self, cx: &App) -> String {
        match self.state.as_ref() {
            Some(state) => state.read(cx).value().to_string(),
            None => self.text.clone(),
        }
    }

    /// The active selection as byte offsets (`start == end` when nothing is selected).
    pub(crate) fn selected_range(&self, cx: &App) -> (usize, usize) {
        let Some(state) = self.state.as_ref() else {
            return (0, 0);
        };
        let range = state.read(cx).selected_range();
        (range.start, range.end)
    }

    /// The active caret as a byte offset (independent of the selection's direction).
    pub(crate) fn cursor(&self, cx: &App) -> usize {
        let Some(state) = self.state.as_ref() else {
            return 0;
        };
        state.read(cx).cursor()
    }

    /// Apply a line edit (comment toggle, duplicate, move, swap) computed from the current text and
    /// selection, as one undoable replacement, then restore the edit's selection. `edit` returning
    /// `None` (e.g. moving the first line up) leaves the document alone.
    pub(crate) fn edit_lines(
        &mut self,
        edit: impl FnOnce(&str, Range<usize>) -> Option<crate::app::line_edit::LineEdit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.state.clone() else {
            return;
        };
        let (text, selection) = {
            let state = state.read(cx);
            (state.value().to_string(), state.selected_range())
        };
        let Some(edit) = edit(&text, selection) else {
            return;
        };
        state.update(cx, |state, cx| {
            state.set_selected_range(edit.range.clone(), cx);
            state.replace(edit.text.clone(), window, cx);
            state.set_selected_range(edit.selection.clone(), cx);
            // Keep typing where you were (the caret stays visible).
            state.focus(window, cx);
        });
    }

    /// Colour ranges of the text (replacing the previous ones), e.g. the 信息 log's errors.
    pub(crate) fn set_decorations(
        &mut self,
        decorations: Vec<(Range<usize>, gpui::HighlightStyle)>,
        cx: &mut Context<Self>,
    ) {
        self.pending_custom = Some(
            decorations
                .into_iter()
                .map(|(range, style)| TextDecoration::new(range, style))
                .collect(),
        );
        cx.notify();
    }

    /// Focus the editor now, or the moment its inner state is built (on its first render), so
    /// keys typed right after opening it never reach the view behind it.
    pub(crate) fn focus_when_ready(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.state.clone() {
            state.update(cx, |state, cx| state.focus(window, cx));
        } else {
            self.focus_on_build = true;
            cx.notify();
        }
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(state) = self.state.clone() else {
            return false;
        };
        state.update(cx, |state, cx| state.focus(window, cx));
        true
    }

    /// Put a cursor on every occurrence of the selected text (or of the word at the caret when
    /// nothing is selected), leaving the first occurrence as the active selection.
    ///
    /// This is the programmatic multi-cursor gpui-kit 0.7.3 added: `set_selected_range` replaces
    /// the selection set and `add_selection` appends each further occurrence. Bound to Ctrl+Shift+L.
    pub(crate) fn select_all_occurrences(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.state.clone() else {
            return;
        };
        let (haystack, needle) = {
            let state = state.read(cx);
            let text = state.value().to_string();
            let range = state.selected_range();
            let needle = if range.start == range.end {
                // Nothing selected: use the identifier under the caret. `selected_range` collapses
                // to the caret offset when empty, so `range.end` is the cursor position.
                word_bounds(&text, range.end)
                    .map(|(start, end)| text[start..end].to_string())
                    .unwrap_or_default()
            } else {
                text.get(range).unwrap_or_default().to_string()
            };
            (text, needle)
        };
        if needle.is_empty() {
            return;
        }
        let ranges = find_all_occurrences(&haystack, &needle);
        if ranges.len() < 2 {
            return;
        }
        state.update(cx, |state, cx| {
            state.set_selected_range(ranges[0].clone(), cx);
            for range in ranges.iter().skip(1) {
                state.add_selection(range.clone(), cx);
            }
        });
    }

    /// Confirm the highlighted completion item — exactly what Enter does — so the editor can bind
    /// Tab to it as well. Returns whether the editor consumed the keystroke: `false` means neither
    /// the completion nor the code-action menu was open, so the caller must let it fall through to
    /// the editor's own Tab binding (indent).
    pub(crate) fn accept_completion(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(state) = self.state.clone() else {
            return false;
        };
        state.update(cx, |state, cx| {
            state.route_overlay_action(
                Box::new(Enter {
                    secondary: false,
                    shift: false,
                }),
                window,
                cx,
            )
        })
    }

    /// Replace the whole document. Before the first render (and whenever no window is at hand) the
    /// text is queued and applied on the next `flush`.
    pub(crate) fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = text.into();
        self.text = text.clone();
        self.pending_text = Some(text);
        self.pending_replace = true;
        self.refresh_run_rows(cx);
        cx.notify();
    }

    /// Replace parser diagnostics while preserving the editor's own diagnostic popover and
    /// squiggle rendering. Ranges are byte offsets in the same text snapshot.
    pub(crate) fn set_diagnostics(
        &mut self,
        diagnostics: &[crate::app::sql_diagnostics::SqlDiagnostic],
        cx: &mut Context<Self>,
    ) {
        let Some(state) = &self.state else { return };
        let text = self.text.clone();
        state.update(cx, |state, cx| {
            if let Some(set) = state.diagnostics_mut() {
                set.clear();
                for diagnostic in diagnostics {
                    let start = byte_position(&text, diagnostic.range.start);
                    let end = byte_position(&text, diagnostic.range.end);
                    let (severity, message) = match diagnostic.severity {
                        crate::app::sql_diagnostics::Severity::Error => (
                            lsp_types::DiagnosticSeverity::ERROR,
                            format!("{}: {}", t!("query.diagnostic.syntax"), diagnostic.message),
                        ),
                        crate::app::sql_diagnostics::Severity::Warning => (
                            lsp_types::DiagnosticSeverity::WARNING,
                            diagnostic.message.clone(),
                        ),
                    };
                    set.push(lsp_types::Diagnostic {
                        range: lsp_types::Range::new(start, end),
                        severity: Some(severity),
                        code: None,
                        code_description: None,
                        source: Some("RustGrid SQL".into()),
                        message,
                        related_information: None,
                        tags: None,
                        data: None,
                    });
                }
            }
            cx.notify();
        });
    }

    /// Recompute the gutter run-button rows from the current text and dialect.
    fn refresh_run_rows(&mut self, cx: &mut Context<Self>) {
        if !self.run_buttons {
            return;
        }
        if !self.run_enabled {
            let had_rows = {
                let mut rows = self.run_rows.borrow_mut();
                let had_rows = !rows.is_empty();
                rows.clear();
                had_rows
            };
            self.run_hover.set(None);
            if had_rows {
                if let Some(state) = &self.state {
                    state.update(cx, |_, cx| cx.notify());
                }
                cx.notify();
            }
            return;
        }
        let ranges = crate::sql::run_statement_ranges(&self.text, self.mysql, self.dialect);
        let bytes = self.text.as_bytes();
        let mut rows = BTreeMap::new();
        let mut row = 0usize;
        let mut scanned = 0usize;
        for range in ranges {
            let at = range.start.min(bytes.len());
            row += bytes[scanned..at]
                .iter()
                .filter(|&&byte| byte == b'\n')
                .count();
            scanned = at;
            rows.entry(row).or_insert(range.start);
        }
        *self.run_rows.borrow_mut() = rows;
        if let Some(state) = &self.state {
            state.update(cx, |_, cx| cx.notify());
        }
        cx.notify();
    }

    fn flush(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.is_none() {
            let options = self.options.clone();
            let provider = self.provider.clone();
            let word_wrap = self.word_wrap;
            let state = cx.new(|cx| {
                let language = match options.language.as_ref() {
                    "sql" => plain_sql_language(),
                    // Redis has no tree-sitter grammar in the kit; its colours come from the
                    // app's own scanner below, so keep the parser out of the way.
                    "redis" => "text".into(),
                    _ => options.language.clone(),
                };
                let mut state = EditorState::new(window, cx)
                    .language(language)
                    .line_number(options.line_number)
                    // The fold gutter is only useful beside line numbers; with them off it just
                    // leaves a blank strip before the text (the Redis RAW/JSON views).
                    .folding(options.line_number);
                // The kit's own default is on; the setting is applied explicitly so a wrap choice
                // made in the Options window is what the editor actually uses.
                state.set_soft_wrap(word_wrap, window, cx);
                let lsp = state.lsp_mut();
                if let Some(provider) = provider {
                    lsp.completion_provider = Some(provider);
                }
                // The app puts a field's type, table and comment in the completion detail. The
                // popup fits its content dynamically; 760px is DBX's upper bound for very long
                // rows, after which labels/details ellipsize with hover tooltips.
                lsp.completion_menu.max_width = px(760.);
                // Highlight the characters that matched the typed query (prefix, substring or
                // fuzzy subsequence), not the menu's default first `query.len()` characters.
                let highlighter: Rc<CompletionHighlighter> =
                    Rc::new(crate::app::sql_completion::highlight_completion);
                lsp.set_completion_highlighter(highlighter);
                state
            });
            self.subscriptions.push(cx.subscribe(
                &state,
                |editor: &mut Self, _state, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        editor.on_inner_change(cx);
                    }
                },
            ));
            if matches!(options.language.as_ref(), "sql" | "redis") {
                self.highlights = Some(state.update(cx, |state, cx| {
                    state.create_decorations_collection(Vec::new(), cx)
                }));
            }
            if std::mem::take(&mut self.focus_on_build) {
                state.update(cx, |state, cx| state.focus(window, cx));
            }
            self.state = Some(state);
            self.refresh_highlights(cx);
            if self.run_buttons && self.run_marks.is_none() {
                let provider = Rc::new(RunGutterProvider {
                    rows: self.run_rows.clone(),
                });
                if let Some(state) = self.state.as_ref() {
                    let collection = state.update(cx, |state, cx| {
                        state.create_line_decorations_collection(provider, cx)
                    });
                    self.run_marks = Some(collection);
                }
                self.refresh_run_rows(cx);
            }
        }
        if let Some(pending) = self.pending_text.take() {
            if let Some(state) = self.state.clone()
                && state.read(cx).value().as_ref() != pending
            {
                // The kit's `set_value` sets `emit_events = false` while replacing the text, so a
                // programmatic `set_text` never emits `InputEvent::Change` and `on_change` stays
                // for real edits (do not leave a suppression flag behind: it would swallow the
                // user's next keystroke).
                state.update(cx, |state, cx| state.set_value(pending, window, cx));
            }
            self.pending_replace = false;
            self.refresh_highlights(cx);
        }
        if let (Some(state), Some(decorations)) = (self.state.clone(), self.pending_custom.take()) {
            match self.custom.as_ref() {
                Some(collection) => collection.set(decorations, cx),
                None => {
                    self.custom = Some(state.update(cx, |state, cx| {
                        state.create_decorations_collection(decorations, cx)
                    }));
                }
            }
        }
        // A theme switch changes the colours: repaint.
        if self.highlights.is_some() && self.painted_with != Some(highlight_palette(cx)) {
            self.refresh_highlights(cx);
        }
    }

    /// Recolour the text (after an edit, a dialect change or a theme switch).
    fn refresh_highlights(&mut self, cx: &mut Context<Self>) {
        let (Some(state), Some(collection)) = (self.state.as_ref(), self.highlights.as_ref())
        else {
            return;
        };
        let palette = highlight_palette(cx);
        self.painted_with = Some(palette);
        let [keyword, function, string, number, comment] = palette;
        let text = state.read(cx).value().to_string();
        let decorations = if text.len() > MAX_HIGHLIGHT_BYTES {
            Vec::new()
        } else if self.options.language.as_ref() == "redis" {
            crate::app::redis_lex::tokens(&text)
                .into_iter()
                .filter_map(|(range, kind)| {
                    let style = match kind {
                        TokenKind::Keyword => keyword,
                        TokenKind::Function => function,
                        TokenKind::String => string,
                        TokenKind::Number => number,
                        TokenKind::Comment => comment,
                    }?;
                    Some(TextDecoration::new(range, style))
                })
                .collect()
        } else {
            crate::app::sql_lex::tokens(&text, self.mysql)
                .into_iter()
                .filter_map(|(range, kind)| {
                    let style = match kind {
                        TokenKind::Keyword => keyword,
                        TokenKind::Function => function,
                        TokenKind::String => string,
                        TokenKind::Number => number,
                        TokenKind::Comment => comment,
                    }?;
                    Some(TextDecoration::new(range, style))
                })
                .collect()
        };
        collection.set(decorations, cx);
    }

    fn on_inner_change(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.state.clone() else {
            return;
        };
        let text = state.read(cx).value().to_string();
        let accepted = (self.options.language.as_ref() == "sql")
            .then(|| {
                let caret = state.read(cx).cursor();
                crate::app::sql_snippets::accepted(&self.text, &text, caret, self.dialect)
            })
            .flatten();
        if let Some(part) = accepted {
            state.update(cx, |state, cx| state.set_selected_range(part, cx));
        }
        self.text = text.clone();
        self.refresh_highlights(cx);
        self.refresh_run_rows(cx);
        if let Some(callback) = self.on_change.clone() {
            callback(&text, cx);
        }
        cx.notify();
    }
}

impl Render for SqlEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.flush(window, cx);
        let font_size = self.options.font_size;
        let family = self.options.font_family.clone();
        let readonly = self.options.readonly;
        let Some(state) = self.state.clone() else {
            return div().into_any_element();
        };
        let editor = Editor::new(&state)
            .font_family(family.clone())
            .text_size(px(font_size))
            .bordered(false)
            .readonly(readonly)
            .context_menu(|menu: NativeMenu, _window, _cx| sql_editor_context_menu(menu))
            // gpui-kit forces multi-line editors to `height: auto` (its `Input::render` applies
            // `h_auto()` after `size_full()`), so an unstyled surface grows with its text and
            // spills over whatever sits below (the query page's result panel), while a measured
            // pin goes stale as soon as the surrounding split changes. The frame is a `flex_col`
            // whose own height comes from the enclosing flex chain, so laying the editor out with
            // basis 0 + grow (and an overridable minimum) gives it exactly the free space: long
            // documents scroll inside the editor instead of overflowing the frame.
            .flex_1()
            .min_h(px(0.0));
        let mut frame = div()
            .id("sql-editor-frame")
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_hidden()
            .child(editor);
        if self.run_marks.is_some()
            && let Some(on_run) = self.on_run_statement.clone()
        {
            let state = state.clone();
            let run_rows = self.run_rows.clone();
            let run_hover = self.run_hover.clone();
            let entity_id = cx.entity_id();
            frame = frame.child(
                canvas(
                    |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |_bounds, hitbox, window, cx| {
                        // The gutter run icons live inside the editor's own gutter; the overlay
                        // only switches the pointer to a hand while it is over one of them.
                        if run_offset_at(state.read(cx), &run_rows, window.mouse_position())
                            .is_some()
                        {
                            window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
                        }
                        let down_state = state.clone();
                        let down_rows = run_rows.clone();
                        let on_run = on_run.clone();
                        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                            if phase != DispatchPhase::Capture || event.button != MouseButton::Left
                            {
                                return;
                            }
                            let Some(offset) =
                                run_offset_at(down_state.read(cx), &down_rows, event.position)
                            else {
                                return;
                            };
                            cx.stop_propagation();
                            on_run(offset, window, cx);
                        });
                        let move_state = state.clone();
                        let move_rows = run_rows.clone();
                        let hover = run_hover.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            let hovered =
                                run_offset_at(move_state.read(cx), &move_rows, event.position);
                            if hover.replace(hovered) != hovered {
                                cx.notify(entity_id);
                            }
                        });
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        if let Some(zoom) = self.on_zoom.clone() {
            // Ctrl/⌘ + wheel resizes the font. A plain wheel must still scroll the editor, and
            // scrollable containers (the editor's own viewport) handle the wheel in the *bubble*
            // phase — so the gesture is claimed here, in the capture phase, over a hitbox that
            // covers the editor, exactly like the table grid's wheel handling.
            frame = frame.child(
                canvas(
                    |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |_bounds, hitbox, window, _cx| {
                        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                            if phase != DispatchPhase::Capture
                                || !hitbox.should_handle_scroll(window)
                            {
                                return;
                            }
                            if !(event.modifiers.control || event.modifiers.platform) {
                                return;
                            }
                            let dy = match event.delta {
                                ScrollDelta::Lines(delta) => delta.y,
                                ScrollDelta::Pixels(delta) => f32::from(delta.y),
                            };
                            if dy == 0.0 {
                                return;
                            }
                            // Scroll up (positive line delta) zooms in, matching the platform
                            // convention; the previous sign made Ctrl+wheel feel reversed.
                            if zoom(if dy > 0.0 { 1.0 } else { -1.0 }, cx) {
                                cx.stop_propagation();
                            }
                        });
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        frame.test_support().into_any_element()
    }
}

/// Above this size the text is left uncoloured (lexing runs on every edit).
const MAX_HIGHLIGHT_BYTES: usize = 4 << 20;

/// The editor language SQL editors use: the SQL grammar (for bracket and string awareness) with
/// its highlight queries removed, since [`crate::app::sql_lex`] colours the text. Registered once.
fn plain_sql_language() -> SharedString {
    const NAME: &str = "rustgrid-sql";
    static REGISTER: std::sync::Once = std::sync::Once::new();
    REGISTER.call_once(|| {
        let registry = gpui_kit::component::highlighter::LanguageRegistry::singleton();
        if let Some(mut config) = registry.language("sql") {
            config.name = NAME.into();
            config.highlights = SharedString::default();
            config.injections = SharedString::default();
            config.locals = SharedString::default();
            config.injection_languages = Vec::new();
            registry.register(NAME, &config);
        }
    });
    NAME.into()
}

/// The app's own SQL/Redis syntax style for one token kind (`keyword`, `function`, `string`,
/// `number`, `comment`).
///
/// SQL and Redis are coloured by the app's scanners, not by gpui-kit's tree-sitter theme. The kit
/// theme now carries VS Code's JSON palette, so the SQL palette is kept here to avoid recolouring
/// the query editor and the DDL/log views along with JSON. These are the kit's former defaults.
pub(crate) fn syntax_style(cx: &App, name: &str) -> Option<gpui::HighlightStyle> {
    let dark = gpui_kit::component::Theme::global(cx).is_dark();
    let color = match (dark, name) {
        (true, "keyword") => 0x87B1F6,
        (true, "function") => 0xB3C5F3,
        (true, "string") => 0xA3E09F,
        (true, "number") => 0xCC9E00,
        (true, "comment") => 0x9D9D9D,
        (false, "keyword") => 0x0433FF,
        (false, "function") => 0x0000A2,
        (false, "string") => 0x036A07,
        (false, "number") => 0x0433FF,
        (false, "comment") => 0x007FFF,
        _ => return None,
    };
    Some(gpui::HighlightStyle {
        color: Some(rgb(color).into()),
        ..Default::default()
    })
}

/// The theme's keyword, function, string, number and comment styles.
fn highlight_palette(cx: &App) -> [Option<gpui::HighlightStyle>; 5] {
    ["keyword", "function", "string", "number", "comment"].map(|name| syntax_style(cx, name))
}

/// The SQL editor's right-click menu: the app's 运行已选择的 first, then the standard edit items.
/// 运行 and 重做 are deliberately left out — the full run is the toolbar's/`Ctrl+R`'s job and redo
/// is available from the keyboard (its menu entry only cluttered the short menu).
///
/// `Editor::context_menu` replaces the built-in menu, so the standard items are rebuilt here from
/// the same input actions the built-in menu uses.
fn sql_editor_context_menu(menu: NativeMenu) -> NativeMenu {
    menu.menu(
        t!("query.run_selected").to_string(),
        Box::new(crate::app::RunSelectedQuery),
    )
    .separator()
    .menu(t!("query.undo").to_string(), Box::new(Undo))
    .separator()
    .menu(t!("query.cut").to_string(), Box::new(Cut))
    .menu(t!("query.copy").to_string(), Box::new(Copy))
    .menu(t!("query.paste").to_string(), Box::new(Paste))
    .separator()
    .menu(t!("query.select_all").to_string(), Box::new(SelectAll))
}

/// The ASCII identifier-ish run around `cursor` (letters, digits and `_`), as a byte range, or
/// `None` when the caret is not on or immediately after such a character. Used to pick the word for
/// [`SqlEditor::select_all_occurrences`] when nothing is selected.
fn word_bounds(text: &str, cursor: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let cursor = cursor.min(bytes.len());
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    // Accept the character under the caret, or the one just before it (the common "caret sits at
    // the end of the word just typed" case).
    let anchor = if cursor < bytes.len() && is_word(bytes[cursor]) {
        cursor
    } else if cursor > 0 && is_word(bytes[cursor - 1]) {
        cursor - 1
    } else {
        return None;
    };
    let mut start = anchor;
    while start > 0 && is_word(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = anchor + 1;
    while end < bytes.len() && is_word(bytes[end]) {
        end += 1;
    }
    Some((start, end))
}

/// Every non-overlapping occurrence of `needle` in `haystack`, in document order.
fn find_all_occurrences(haystack: &str, needle: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    if needle.is_empty() {
        return ranges;
    }
    let mut from = 0;
    while let Some(offset) = haystack[from..].find(needle) {
        let start = from + offset;
        let end = start + needle.len();
        ranges.push(start..end);
        from = end;
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_json_view_uses_the_compiled_json_grammar() {
        struct Resolver;
        impl gpui_kit::base::input::HighlightStyleResolver for Resolver {
            fn style(&self, _: &str) -> Option<gpui::HighlightStyle> {
                Some(gpui::HighlightStyle::default())
            }
        }

        let mut highlighter = gpui_kit::component::highlighter::SyntaxHighlighter::new("json");
        assert_eq!(highlighter.language().as_ref(), "json");
        let text = ropey::Rope::from_str("{\"key\": 1}");
        highlighter.update(None, &text, Some(std::time::Duration::from_secs(2)));
        assert!(
            !highlighter.styles(&(0..text.len()), &Resolver).is_empty(),
            "the key page's JSON view should have syntax colours"
        );
    }

    #[test]
    fn find_all_occurrences_is_non_overlapping_and_ordered() {
        assert_eq!(find_all_occurrences("a_a_a", "a"), vec![0..1, 2..3, 4..5]);
        assert_eq!(find_all_occurrences("aaaa", "aa"), vec![0..2, 2..4]);
        assert!(find_all_occurrences("abc", "").is_empty());
    }

    #[test]
    fn word_bounds_reads_the_identifier_under_or_before_the_caret() {
        let text = "SELECT user_id FROM t";
        assert_eq!(word_bounds(text, 10), Some((7, 14)));
        assert_eq!(word_bounds(text, 3), Some((0, 6)));
        // Caret in the run of spaces between the keywords selects nothing.
        assert_eq!(word_bounds("SELECT  user_id", 7), None);
        // End of a word includes the character before the caret.
        assert_eq!(word_bounds(text, 6), Some((0, 6)));
    }

    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point, size};
    use gpui_kit::test::TestWindowExt as _;

    /// The query page's shape: a fixed toolbar strip, the editor filling the rest, and — once a
    /// query has run — a fixed-height result panel at the bottom.
    struct QueryPageHarness {
        editor: Entity<SqlEditor>,
        result_panel: bool,
    }

    impl Render for QueryPageHarness {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let mut page = div()
                .flex()
                .flex_col()
                .size_full()
                .overflow_hidden()
                .child(div().h(px(52.0)).flex_none());
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_hidden()
                    .child(self.editor.clone()),
            );
            if self.result_panel {
                page = page.child(div().h(px(280.0)).flex_none());
            }
            page
        }
    }

    /// The rendered height of the editor's frame (the element that must not overflow its slot).
    fn editor_frame_height(handle: gpui::AnyWindowHandle, cx: &mut TestAppContext) -> Option<f32> {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            Some(f32::from(
                window.find("sql-editor-frame").bounds().size.height,
            ))
        })
        .unwrap()
    }

    /// The app's read-only SQL 预览 panes (the table designer's, the user window's, the privilege
    /// manager's) are this editor: a mouse drag must select the script and Ctrl+C must copy it. A
    /// plain text run (`SelectableText`) selects but never copies, because the window's Ctrl+C is
    /// dispatched along the focused element's path and nothing inside the run holds focus.
    struct PreviewHarness {
        editor: Entity<SqlEditor>,
    }

    impl Render for PreviewHarness {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().p_2().child(self.editor.clone())
        }
    }

    #[gpui_kit::test]
    fn readonly_preview_selects_and_copies(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let sql = "CREATE TABLE `db`.`t` (\n  id bigint NOT NULL\n);";
        let harness = cx.update(|cx| {
            let harness = cx.new(|cx| PreviewHarness {
                editor: cx.new(|cx| {
                    SqlEditor::new(cx).options(SqlEditorOptions {
                        language: "sql".into(),
                        font_family: "Consolas".into(),
                        font_size: 12.0,
                        line_number: false,
                        readonly: true,
                    })
                }),
            });
            harness.update(cx, |harness, cx| {
                harness
                    .editor
                    .update(cx, |editor, cx| editor.set_text(sql, cx));
            });
            harness
        });
        let (handle, harness) =
            crate::app::open_test_window(cx, size(px(800.0), px(600.0)), harness);

        let mut cx = VisualTestContext::from_window(handle, cx);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.simulate_mouse_down(
            point(px(10.), px(24.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.simulate_mouse_move(
            point(px(260.), px(24.)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        cx.simulate_mouse_up(
            point(px(260.), px(24.)),
            MouseButton::Left,
            Modifiers::default(),
        );
        let selected = cx.update(|window, cx| {
            let _ = window.draw(cx);
            let editor = harness.read(cx).editor.clone();
            let editor = editor.read(cx);
            let (start, end) = editor.selected_range(cx);
            editor.text()[start..end].to_string()
        });
        assert!(
            selected.contains("CREATE TABLE"),
            "a drag over the preview should select the script, selected {selected:?}"
        );
        cx.simulate_keystrokes("ctrl-c");
        let copied = cx
            .update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
            .unwrap_or_default();
        assert_eq!(copied, selected, "Ctrl+C should copy the selected script");
    }

    /// Issue #152: double-clicking Chinese text in the SQL editor must select the whole run of
    /// characters, not just the single character under the pointer.
    #[gpui_kit::test]
    fn double_click_selects_the_whole_chinese_phrase(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let sql = "SELECT '用户登录失败' FROM t";
        let harness = cx.update(|cx| {
            let harness = cx.new(|cx| PreviewHarness {
                editor: cx.new(|cx| {
                    SqlEditor::new(cx).options(SqlEditorOptions {
                        language: "sql".into(),
                        font_family: "Consolas".into(),
                        font_size: 12.0,
                        line_number: false,
                        readonly: false,
                    })
                }),
            });
            harness.update(cx, |harness, cx| {
                harness
                    .editor
                    .update(cx, |editor, cx| editor.set_text(sql, cx));
            });
            harness
        });
        let (handle, harness) =
            crate::app::open_test_window(cx, size(px(800.0), px(600.0)), harness);
        let mut cx = VisualTestContext::from_window(handle, cx);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        // Anywhere inside the string literal's Chinese run; each character is ~12px wide after
        // the ASCII prefix and padding.
        let position = point(px(90.), px(24.));
        let modifiers = Modifiers::default();
        cx.simulate_event(MouseDownEvent {
            position,
            modifiers,
            button: MouseButton::Left,
            click_count: 2,
            first_mouse: false,
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position,
            modifiers,
            button: MouseButton::Left,
            click_count: 2,
        });
        let selected = cx.update(|window, cx| {
            let _ = window.draw(cx);
            let editor = harness.read(cx).editor.clone();
            let editor = editor.read(cx);
            let (start, end) = editor.selected_range(cx);
            editor.live_text(cx)[start..end].to_string()
        });
        assert_eq!(selected, "用户登录失败");
    }

    #[gpui_kit::test]
    fn on_change_fires_for_the_first_edit_after_set_text(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = seen.clone();
        let harness = cx.update(|cx| {
            let harness = cx.new(|cx| PreviewHarness {
                editor: cx.new(|cx| {
                    SqlEditor::new(cx)
                        .options(SqlEditorOptions {
                            language: "text".into(),
                            line_number: false,
                            ..Default::default()
                        })
                        .on_change(Rc::new(move |text, _cx| {
                            sink.borrow_mut().push(text.to_string());
                        }))
                }),
            });
            harness.update(cx, |harness, cx| {
                harness
                    .editor
                    .update(cx, |editor, cx| editor.set_text("abc", cx));
            });
            harness
        });
        let (handle, harness) =
            crate::app::open_test_window(cx, size(px(800.0), px(600.0)), harness);
        let mut cx = VisualTestContext::from_window(handle, cx);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let editor = harness.read(cx).editor.clone();
            let focused = editor.update(cx, |editor, cx| editor.focus(window, cx));
            assert!(focused);
            let _ = window.draw(cx);
        });
        cx.simulate_keystrokes("x");
        let text = cx.update(|window, cx| {
            let _ = window.draw(cx);
            let editor = harness.read(cx).editor.clone();
            editor.read(cx).text().to_string()
        });
        assert_ne!(text, "abc");
        assert_eq!(
            seen.borrow().as_slice(),
            [text.as_str()],
            "the first edit after a programmatic set_text must reach on_change"
        );
    }

    #[gpui_kit::test]
    fn typing_space_after_a_clause_keyword_opens_field_completion(cx: &mut TestAppContext) {
        use crate::app::sql_completion::{
            CompletionCatalog, CompletionSource, SqlCompletionProvider,
        };

        cx.update(gpui_kit::init);
        let mut catalog = CompletionCatalog::default();
        catalog
            .tables
            .insert((0, "appdb".to_string()), vec!["orders".to_string()]);
        catalog.columns.insert(
            (0, "appdb".to_string(), "orders".to_string()),
            vec![
                ("order_no".to_string(), "int".to_string(), String::new()),
                ("status".to_string(), "varchar".to_string(), String::new()),
            ],
        );
        let source = CompletionSource::new(Arc::new(RwLock::new(catalog))).with_scope(
            Some(0),
            Some("appdb".to_string()),
            None,
            false,
            DriverDialect::Mysql,
            false,
        );
        let provider: Rc<dyn gpui_kit::component::input::CompletionProvider> =
            Rc::new(SqlCompletionProvider::new(source));
        let harness = cx.update(|cx| {
            cx.new(|cx| QueryPageHarness {
                editor: cx.new(|cx| {
                    SqlEditor::new(cx)
                        .options(SqlEditorOptions {
                            language: "sql".into(),
                            line_number: false,
                            ..Default::default()
                        })
                        .provider(provider)
                }),
                result_panel: false,
            })
        });
        let (handle, harness) =
            crate::app::open_test_window(cx, size(px(800.0), px(600.0)), harness);
        let mut cx = VisualTestContext::from_window(handle, cx);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let editor = harness.read(cx).editor.clone();
            editor.update(cx, |editor, cx| {
                editor.set_text("SELECT * FROM orders WHERE", cx);
                assert!(editor.focus(window, cx));
            });
            let _ = window.draw(cx);
            let inner = editor.read(cx).state.clone().expect("editor state");
            inner.update(cx, |state, cx| {
                let end = state.value().len();
                state.set_selected_range(end..end, cx);
            });
        });
        cx.simulate_keystrokes("space");
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let editor = harness.read(cx).editor.clone();
            let editor = editor.read(cx);
            assert_eq!(editor.live_text(cx), "SELECT * FROM orders WHERE ");
            let state = editor.state.as_ref().expect("editor state").read(cx);
            let menu = state.completion_menu_state();
            assert!(menu.open, "space after WHERE should open completion");
            assert_eq!(
                menu.items.first().map(|item| item.label.as_str()),
                Some("order_no"),
                "{:?}",
                menu.items
                    .iter()
                    .map(|item| &item.label)
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                menu.items.get(1).map(|item| item.label.as_str()),
                Some("status")
            );
            let column = menu
                .items
                .iter()
                .position(|item| item.label == "order_no")
                .unwrap();
            let keyword = menu
                .items
                .iter()
                .position(|item| item.label == "SELECT")
                .unwrap();
            assert!(column < keyword, "fields must lead keywords");
            assert_eq!(
                menu.items
                    .get(column)
                    .and_then(|item| item.detail.as_deref()),
                Some("[int] orders")
            );
            assert_eq!(
                menu.items.get(1).and_then(|item| item.detail.as_deref()),
                Some("[varchar] orders")
            );
        });
        cx.update_window(handle, |_, window, cx| window.press("enter", cx))
            .unwrap();
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let editor = harness.read(cx).editor.clone();
            let editor = editor.read(cx);
            assert_eq!(editor.live_text(cx), "SELECT * FROM orders WHERE order_no");
        });
    }

    #[gpui_kit::test]
    fn snippets_select_their_first_part_and_undo_in_one_step(cx: &mut TestAppContext) {
        use crate::app::sql_completion::{
            CompletionCatalog, CompletionSource, SqlCompletionProvider,
        };
        use crate::app::sql_snippets::{SnippetLanguage, snippets};

        cx.update(gpui_kit::init);
        let dialect = DriverDialect::SqlServer;
        let source = CompletionSource::new(Arc::new(RwLock::new(CompletionCatalog::default())))
            .with_scope(None, None, None, false, dialect, false);
        let provider: Rc<dyn gpui_kit::component::input::CompletionProvider> =
            Rc::new(SqlCompletionProvider::new(source));
        let harness = cx.update(|cx| {
            cx.new(|cx| QueryPageHarness {
                editor: cx.new(|cx| {
                    let mut editor = SqlEditor::new(cx)
                        .options(SqlEditorOptions {
                            language: "sql".into(),
                            line_number: false,
                            ..Default::default()
                        })
                        .provider(provider);
                    editor.set_scope(None, None, None, false, dialect, false, false, cx);
                    editor
                }),
                result_panel: false,
            })
        });
        let (handle, harness) =
            crate::app::open_test_window(cx, size(px(800.0), px(600.0)), harness);
        let mut cx = VisualTestContext::from_window(handle, cx);
        let editor = cx.update(|window, cx| {
            let _ = window.draw(cx);
            let editor = harness.read(cx).editor.clone();
            editor.update(cx, |editor, cx| {
                editor.set_text("SELECT 1;\n", cx);
                assert!(editor.focus(window, cx));
            });
            let _ = window.draw(cx);
            let inner = editor.read(cx).state.clone().expect("editor state");
            inner.update(cx, |state, cx| state.set_selected_range(10..10, cx));
            editor
        });

        // Accepted from the completion popup.
        cx.simulate_input("selw");
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.update_window(handle, |_, window, cx| window.press("enter", cx))
            .unwrap();
        cx.run_until_parked();
        cx.update(|_, cx| {
            let editor = editor.read(cx);
            let text = editor.live_text(cx);
            assert_eq!(
                text,
                "SELECT 1;\nSELECT column_name\nFROM schema_name.table_name\nWHERE column_name = value;"
            );
            let (start, end) = editor.selected_range(cx);
            assert_eq!(&text[start..end], "schema_name.table_name");
        });

        // Chosen from the toolbar menu, over a selection.
        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                editor.set_text("SELECT 1;\nXX", cx);
                editor.flush(window, cx);
                let inner = editor.state.clone().expect("editor state");
                inner.update(cx, |state, cx| state.set_selected_range(10..12, cx));
                let language = SnippetLanguage::Sql(dialect);
                let first = snippets(language)[0];
                editor.edit_lines(
                    move |text, selection| Some(first.insertion(language, text, selection)),
                    window,
                    cx,
                );
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let editor = editor.read(cx);
            let text = editor.live_text(cx);
            assert_eq!(
                text,
                "SELECT 1;\nSELECT TOP (10) *\nFROM schema_name.table_name;"
            );
            let (start, end) = editor.selected_range(cx);
            assert_eq!(&text[start..end], "schema_name.table_name");
        });
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-z"
        } else {
            "ctrl-z"
        });
        cx.run_until_parked();
        cx.update(|_, cx| assert_eq!(editor.read(cx).live_text(cx), "SELECT 1;\nXX"));
    }

    #[gpui_kit::test]
    fn typing_space_after_from_opens_table_and_view_completion(cx: &mut TestAppContext) {
        use crate::app::sql_completion::{
            CompletionCatalog, CompletionSource, SqlCompletionProvider,
        };

        cx.update(gpui_kit::init);
        let mut catalog = CompletionCatalog::default();
        catalog.tables.insert(
            (0, "appdb".to_string()),
            vec!["orders".to_string(), "v_orders".to_string()],
        );
        catalog
            .tables
            .insert((0, "archive".to_string()), vec!["orders_2020".to_string()]);
        catalog
            .view_tables
            .insert((0, "appdb".to_string(), "v_orders".to_string()));
        let source = CompletionSource::new(Arc::new(RwLock::new(catalog))).with_scope(
            Some(0),
            Some("appdb".to_string()),
            None,
            false,
            DriverDialect::Mysql,
            false,
        );
        let provider: Rc<dyn gpui_kit::component::input::CompletionProvider> =
            Rc::new(SqlCompletionProvider::new(source));
        let harness = cx.update(|cx| {
            cx.new(|cx| QueryPageHarness {
                editor: cx.new(|cx| {
                    SqlEditor::new(cx)
                        .options(SqlEditorOptions {
                            language: "sql".into(),
                            line_number: false,
                            ..Default::default()
                        })
                        .provider(provider)
                }),
                result_panel: false,
            })
        });
        let (handle, harness) =
            crate::app::open_test_window(cx, size(px(800.0), px(600.0)), harness);
        let mut cx = VisualTestContext::from_window(handle, cx);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let editor = harness.read(cx).editor.clone();
            editor.update(cx, |editor, cx| {
                editor.set_text("SELECT * FROM", cx);
                assert!(editor.focus(window, cx));
            });
            let _ = window.draw(cx);
            let inner = editor.read(cx).state.clone().expect("editor state");
            inner.update(cx, |state, cx| {
                let end = state.value().len();
                state.set_selected_range(end..end, cx);
            });
        });
        cx.simulate_keystrokes("space");
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let editor = harness.read(cx).editor.clone();
            let editor = editor.read(cx);
            assert_eq!(editor.live_text(cx), "SELECT * FROM ");
            let state = editor.state.as_ref().expect("editor state").read(cx);
            let menu = state.completion_menu_state();
            assert!(menu.open, "space after FROM should open completion");
            let labels: Vec<&str> = menu.items.iter().map(|item| item.label.as_str()).collect();
            assert_eq!(labels, vec!["orders", "v_orders"], "{labels:?}");
        });
    }

    #[gpui_kit::test]
    fn hovering_a_truncated_completion_shows_its_full_comment_tooltip(cx: &mut TestAppContext) {
        use crate::app::sql_completion::{
            CompletionCatalog, CompletionSource, SqlCompletionProvider,
        };
        use gpui::{Background, MouseDownEvent, MouseUpEvent, point};
        use gpui_kit::component::ActiveTheme as _;
        use gpui_kit::test::TestQueryExt as _;
        use std::time::Duration;

        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let full_comment =
            "客户订单编号，用于仓库每日对账和财务结算的完整说明文本，包含批次号、入库时间、供应商名称与备注信息，供查询与导出使用。"
                .repeat(3);
        let mut catalog = CompletionCatalog::default();
        catalog
            .tables
            .insert((0, "appdb".to_string()), vec!["orders".to_string()]);
        catalog.columns.insert(
            (0, "appdb".to_string(), "orders".to_string()),
            vec![(
                "order_no".to_string(),
                "int".to_string(),
                full_comment.clone(),
            )],
        );
        let source = CompletionSource::new(Arc::new(RwLock::new(catalog))).with_scope(
            Some(0),
            Some("appdb".to_string()),
            None,
            false,
            DriverDialect::Mysql,
            false,
        );
        let provider: Rc<dyn gpui_kit::component::input::CompletionProvider> =
            Rc::new(SqlCompletionProvider::new(source));
        let harness = cx.update(|cx| {
            cx.new(|cx| QueryPageHarness {
                editor: cx.new(|cx| {
                    SqlEditor::new(cx)
                        .options(SqlEditorOptions {
                            language: "sql".into(),
                            line_number: false,
                            ..Default::default()
                        })
                        .provider(provider)
                }),
                result_panel: false,
            })
        });
        let (handle, harness) =
            crate::app::open_test_window(cx, size(px(1000.0), px(600.0)), harness);
        let mut cx = VisualTestContext::from_window(handle, cx);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let editor = harness.read(cx).editor.clone();
            editor.update(cx, |editor, cx| {
                editor.set_text("SELECT * FROM orders WHERE", cx);
                assert!(editor.focus(window, cx));
            });
            let _ = window.draw(cx);
            let inner = editor.read(cx).state.clone().expect("editor state");
            inner.update(cx, |state, cx| {
                let end = state.value().len();
                state.set_selected_range(end..end, cx);
            });
        });
        cx.simulate_keystrokes("space");
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let editor = harness.read(cx).editor.clone();
            let editor = editor.read(cx);
            let state = editor.state.as_ref().expect("editor state").read(cx);
            let menu = state.completion_menu_state();
            assert!(menu.open, "space after WHERE should open completion");
            let item = &menu.items[0];
            let detail = item.detail.as_deref().expect("column detail");
            assert_eq!(
                detail,
                format!("[int] orders #{full_comment}"),
                "the full comment must reach the row so widening the popup reveals more of it"
            );
            assert_eq!(
                item.documentation,
                Some(lsp_types::Documentation::String(full_comment.clone())),
                "the full comment must be carried for the hover tooltip"
            );
        });

        let row = cx.update(|window, _| window.find_by_label("order_no").bounds());
        assert!(row.size.width > px(0.) && row.size.height > px(0.));
        assert!(
            row.size.width < px(760.) && row.size.width > px(600.),
            "the default width should fit content up to the 760px cap: {}",
            row.size.width
        );
        let popover: Background = cx.update(|_, cx| cx.theme().tokens.popover.into());
        let count_popover_quads = |cx: &mut VisualTestContext| {
            cx.update(|window, _| {
                window
                    .painted_quads()
                    .iter()
                    .filter(|quad| quad.background == popover)
                    .count()
            })
        };
        let baseline = count_popover_quads(&mut cx);

        cx.simulate_mouse_move(row.center(), None, Modifiers::default());
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let _ = window.draw(cx);
        });
        let shown = count_popover_quads(&mut cx);
        assert!(
            shown > baseline,
            "hovering a truncated completion row must paint its tooltip \
             (popover quads {baseline} -> {shown})"
        );

        cx.simulate_mouse_move(point(px(900.), px(520.)), None, Modifiers::default());
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let _ = window.draw(cx);
        });
        assert_eq!(
            count_popover_quads(&mut cx),
            baseline,
            "moving off the completion row hides its tooltip"
        );

        let draw = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        };
        let handle = cx
            .debug_bounds("completion-menu-resize")
            .expect("completion resize handle");
        let handle_center = handle.center();
        cx.simulate_mouse_move(handle_center, None, Modifiers::default());
        cx.simulate_mouse_down(handle_center, MouseButton::Left, Modifiers::default());
        let drag_to = |dx| point(handle_center.x + dx, handle_center.y);
        cx.simulate_mouse_move(
            drag_to(px(20.)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        cx.simulate_mouse_move(
            drag_to(px(80.)),
            Some(MouseButton::Left),
            Modifiers::default(),
        );
        cx.simulate_mouse_up(drag_to(px(80.)), MouseButton::Left, Modifiers::default());
        draw(&mut cx);
        let widened_row = cx.update(|window, _| window.find_by_label("order_no").bounds());
        let delta = f32::from(widened_row.size.width) - f32::from(row.size.width);
        assert!(
            (delta - 80.0).abs() <= 2.0,
            "dragging the right edge 80px should widen the popup by 80px, changed {delta}"
        );

        // The manual width is shared by later completions in the app until reset.
        cx.simulate_keystrokes("escape o");
        cx.run_until_parked();
        draw(&mut cx);
        let reopened = cx.update(|window, _| window.find_by_label("order_no").bounds());
        assert!(
            (f32::from(reopened.size.width) - f32::from(widened_row.size.width)).abs() <= 1.0,
            "reopening completion should keep the dragged width: {} vs {}",
            reopened.size.width,
            widened_row.size.width
        );

        // Double-clicking the edge returns to the content-fitted width.
        let handle = cx
            .debug_bounds("completion-menu-resize")
            .expect("completion resize handle");
        let reset_at = handle.center();
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: reset_at,
            modifiers: Modifiers::default(),
            click_count: 2,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position: reset_at,
            modifiers: Modifiers::default(),
            click_count: 2,
        });
        draw(&mut cx);
        let reset_row = cx.update(|window, _| window.find_by_label("order_no").bounds());
        let reset_delta = f32::from(widened_row.size.width) - f32::from(reset_row.size.width);
        assert!(
            reset_delta >= 60.0,
            "double-clicking the resize handle should restore the auto width: {} vs widened {}",
            reset_row.size.width,
            widened_row.size.width
        );
        assert!(
            (f32::from(reset_row.size.width) - f32::from(row.size.width)).abs() <= 16.0,
            "restored auto width should fit the content again: {} vs {}",
            reset_row.size.width,
            row.size.width
        );
    }

    #[gpui_kit::test]
    fn a_long_field_name_is_ellipsized_and_shows_its_full_name_on_hover(cx: &mut TestAppContext) {
        use crate::app::sql_completion::{
            CompletionCatalog, CompletionSource, SqlCompletionProvider,
        };
        use gpui::{Background, point};
        use gpui_kit::component::ActiveTheme as _;
        use gpui_kit::test::TestQueryExt as _;
        use std::time::Duration;

        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let long_name = "this_is_a_very_long_column_name_that_is_definitely_wider_than_the_completion_popup_maximum_width_and_must_be_ellipsized_inside_the_popup_with_the_full_name_shown_on_hover";
        let mut catalog = CompletionCatalog::default();
        catalog
            .tables
            .insert((0, "appdb".to_string()), vec!["orders".to_string()]);
        catalog.columns.insert(
            (0, "appdb".to_string(), "orders".to_string()),
            vec![(long_name.to_string(), "varchar".to_string(), String::new())],
        );
        let source = CompletionSource::new(Arc::new(RwLock::new(catalog))).with_scope(
            Some(0),
            Some("appdb".to_string()),
            None,
            false,
            DriverDialect::Mysql,
            false,
        );
        let provider: Rc<dyn gpui_kit::component::input::CompletionProvider> =
            Rc::new(SqlCompletionProvider::new(source));
        let harness = cx.update(|cx| {
            cx.new(|cx| QueryPageHarness {
                editor: cx.new(|cx| {
                    SqlEditor::new(cx)
                        .options(SqlEditorOptions {
                            language: "sql".into(),
                            line_number: false,
                            ..Default::default()
                        })
                        .provider(provider)
                }),
                result_panel: false,
            })
        });
        let (handle, harness) =
            crate::app::open_test_window(cx, size(px(1000.0), px(600.0)), harness);
        let mut cx = VisualTestContext::from_window(handle, cx);
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let editor = harness.read(cx).editor.clone();
            editor.update(cx, |editor, cx| {
                editor.set_text("SELECT * FROM orders WHERE", cx);
                assert!(editor.focus(window, cx));
            });
            let _ = window.draw(cx);
            let inner = editor.read(cx).state.clone().expect("editor state");
            inner.update(cx, |state, cx| {
                let end = state.value().len();
                state.set_selected_range(end..end, cx);
            });
        });
        cx.simulate_keystrokes("space");
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let editor = harness.read(cx).editor.clone();
            let editor = editor.read(cx);
            let state = editor.state.as_ref().expect("editor state").read(cx);
            let menu = state.completion_menu_state();
            assert!(menu.open, "completion should open");
            let item = menu
                .items
                .iter()
                .find(|item| item.label == long_name)
                .expect("the long field is offered");
            assert_eq!(item.documentation, None, "there is no comment to show");
        });

        let row = cx.update(|window, _| window.find_by_label(long_name).bounds());
        assert!(
            row.size.width > px(600.) && row.size.width <= px(760.),
            "a too-long field caps the popup at 760px before ellipsizing: {}",
            row.size.width
        );
        let popover: Background = cx.update(|_, cx| cx.theme().tokens.popover.into());
        let count_popover_quads = |cx: &mut VisualTestContext| {
            cx.update(|window, _| {
                window
                    .painted_quads()
                    .iter()
                    .filter(|quad| quad.background == popover)
                    .count()
            })
        };
        let baseline = count_popover_quads(&mut cx);
        cx.simulate_mouse_move(row.center(), None, Modifiers::default());
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let _ = window.draw(cx);
        });
        assert!(
            count_popover_quads(&mut cx) > baseline,
            "hovering an ellipsized field name must paint its full-name tooltip"
        );
        cx.simulate_mouse_move(point(px(900.), px(520.)), None, Modifiers::default());
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            let _ = window.draw(cx);
        });
        assert_eq!(
            count_popover_quads(&mut cx),
            baseline,
            "moving off the field hides its tooltip"
        );
    }

    #[gpui_kit::test]
    fn editor_fills_its_slot_and_shrinks_when_the_result_panel_opens(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let harness = cx.update(|cx| {
            cx.new(|cx| QueryPageHarness {
                editor: cx.new(SqlEditor::new),
                result_panel: false,
            })
        });
        let (handle, harness) =
            crate::app::open_test_window(cx, size(px(800.0), px(600.0)), harness);

        // A long document, so a content-sized surface would overflow the slot many times over.
        let sql = "SELECT *\nFROM some_table\n".repeat(40);
        harness.update(cx, |harness, cx| {
            harness
                .editor
                .update(cx, |editor, cx| editor.set_text(sql, cx));
        });

        // Without the result panel the editor owns everything below the toolbar strip.
        let full = editor_frame_height(handle, cx).expect("editor frame measured");
        assert!(
            (full - 548.0).abs() < 2.0,
            "editor should fill the pane below the 52px strip, measured {full}"
        );

        // Opening the result panel must shrink the editor to the remaining space — the old
        // measured-pin kept the stale full height and the editor spilled over the panel.
        harness.update(cx, |harness, _| harness.result_panel = true);
        let split = editor_frame_height(handle, cx).expect("editor frame measured");
        assert!(
            (split - 268.0).abs() < 2.0,
            "editor should shrink above the 280px result panel, measured {split}"
        );
    }

    /// The sync window's 生成迁移 SQL overlay: an anchored, full-window scrim holding a panel of
    /// definite height, with the script area taking what the title and footer leave.
    struct OverlayHarness {
        editor: Entity<SqlEditor>,
    }

    impl Render for OverlayHarness {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().relative().flex().flex_col().size_full().child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .w(px(760.0))
                            .h_full()
                            .max_h(px(560.0))
                            .p_4()
                            .child(div().h(px(20.0)).flex_none())
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_h(px(0.0))
                                    .w_full()
                                    .overflow_hidden()
                                    .child(self.editor.clone()),
                            )
                            .child(div().h(px(28.0)).flex_none()),
                    ),
            )
        }
    }

    struct RunButtonsHarness {
        editor: Entity<SqlEditor>,
    }

    impl Render for RunButtonsHarness {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .flex_col()
                .size_full()
                .child(self.editor.clone())
        }
    }

    #[gpui_kit::test]
    fn gutter_run_buttons_click_the_statement_start(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let clicked = Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = clicked.clone();
        let harness = cx.update(|cx| {
            cx.new(|cx| RunButtonsHarness {
                editor: cx.new(|cx| {
                    SqlEditor::new(cx)
                        .options(SqlEditorOptions {
                            language: "sql".into(),
                            line_number: true,
                            ..Default::default()
                        })
                        .run_buttons(move |offset, _window, _cx| sink.borrow_mut().push(offset))
                }),
            })
        });
        let (handle, harness) =
            crate::app::open_test_window(cx, size(px(800.0), px(600.0)), harness);
        let mut cx = VisualTestContext::from_window(handle, cx);
        let sql = "SELECT 1;\n\nSELECT\n  2;";
        cx.update(|window, cx| {
            let editor = harness.read(cx).editor.clone();
            editor.update(cx, |editor, cx| editor.set_text(sql, cx));
            let _ = window.draw(cx);
            let _ = window.draw(cx);
        });
        let icon_point = |cx: &mut VisualTestContext, row: usize| {
            cx.update(|_window, cx| {
                let editor = harness.read(cx).editor.clone();
                let editor = editor.read(cx);
                let state = editor.state.as_ref()?.read(cx);
                let bounds = state.row_bounds(row)?;
                let y = bounds.origin.y + bounds.size.height * 0.5;
                let max_x = bounds.origin.x + state.line_number_width() + px(48.0);
                let mut x = bounds.origin.x;
                while x <= max_x {
                    if let Some(hit) = state.hit_test(point(x, y))
                        && hit.row == Some(row)
                        && matches!(
                            hit.area,
                            InputHitArea::Gutter {
                                column: Some(GutterColumn::Icons),
                                ..
                            }
                        )
                    {
                        return Some(point(x, y));
                    }
                    x += px(1.0);
                }
                None
            })
        };
        let first = icon_point(&mut cx, 0).expect("row 0 gutter icon column");
        let blank = icon_point(&mut cx, 1).expect("row 1 gutter icon column");
        let third = icon_point(&mut cx, 2).expect("row 2 gutter icon column");
        cx.simulate_mouse_move(first, None, Modifiers::default());
        let hovered = cx.update(|_window, cx| harness.read(cx).editor.read(cx).run_hover.get());
        assert_eq!(hovered, Some(0), "pointer over a run icon must be tracked");
        cx.simulate_mouse_move(
            point(first.x + px(160.0), first.y),
            None,
            Modifiers::default(),
        );
        let hovered = cx.update(|_window, cx| harness.read(cx).editor.read(cx).run_hover.get());
        assert_eq!(
            hovered, None,
            "moving off the icon clears the pointer state"
        );
        cx.simulate_mouse_down(first, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_down(blank, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_down(third, MouseButton::Left, Modifiers::default());
        let ran = [0, sql.find("SELECT\n  2").unwrap()];
        assert_eq!(
            clicked.borrow().as_slice(),
            ran,
            "row buttons run their own statement; a blank row does nothing"
        );
        // An unconnected tab hides the run buttons and ignores clicks on their old spot.
        cx.update(|_window, cx| {
            let editor = harness.read(cx).editor.clone();
            editor.update(cx, |editor, cx| editor.set_run_enabled(false, cx));
        });
        assert!(
            cx.update(|_window, cx| {
                let editor = harness.read(cx).editor.clone();
                editor.read(cx).run_rows.borrow().is_empty()
            }),
            "disabling run buttons removes the gutter icons"
        );
        cx.simulate_mouse_down(first, MouseButton::Left, Modifiers::default());
        assert_eq!(
            clicked.borrow().as_slice(),
            ran,
            "a disabled gutter run button does nothing"
        );
        // Once the tab can run again the buttons come back.
        cx.update(|window, cx| {
            let editor = harness.read(cx).editor.clone();
            editor.update(cx, |editor, cx| editor.set_run_enabled(true, cx));
            let _ = window.draw(cx);
            let _ = window.draw(cx);
        });
        cx.simulate_mouse_down(third, MouseButton::Left, Modifiers::default());
        assert_eq!(
            clicked.borrow().as_slice(),
            [ran[0], ran[1], ran[1]],
            "re-enabling restores the gutter run buttons"
        );
    }

    #[gpui_kit::test]
    fn overlay_script_area_takes_the_panel_height(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let sql = concat!(
            "-- RustGrid sync script\n",
            "-- mode: all\n",
            "-- source: db · t\n",
            "-- target: db2\n\n",
            "-- table: t\n",
            "UPDATE `t` SET `a` = 1;\n",
        )
        .repeat(30);
        let harness = cx.update(|cx| {
            let harness = cx.new(|cx| OverlayHarness {
                editor: cx.new(|cx| {
                    SqlEditor::new(cx).options(SqlEditorOptions {
                        language: "sql".into(),
                        font_family: "Consolas".into(),
                        font_size: 12.0,
                        line_number: false,
                        readonly: true,
                    })
                }),
            });
            harness.update(cx, |harness, cx| {
                harness
                    .editor
                    .update(cx, |editor, cx| editor.set_text(sql.clone(), cx));
            });
            harness
        });
        let (handle, _) = crate::app::open_test_window(cx, size(px(954.0), px(724.0)), harness);

        // The script area must be a `flex_col` host: in a row it only grows horizontally, the
        // editor keeps its content height (~two lines) and the rest of the script is clipped.
        let height = editor_frame_height(handle, cx).expect("editor frame measured");
        assert!(
            (height - 464.0).abs() < 2.0,
            "the script area should take the panel's remaining height, measured {height}"
        );
    }
}
