//! The whole-page JSON view for document-store table grids (MongoDB).
//!
//! A document-store grid's columns are only a projection of the fields a sample found. This
//! view asks the driver for the complete documents of the current page
//! (`Connection::page_documents`, same filter/sort/slice as `fetch_page`) and shows them in one
//! read-only, syntax-highlighted JSON stream: one object per document, separated by a blank line.
//! It is presentation only — rows, filtering, sorting, paging and writes stay the table grid's.

use super::*;
use gpui_kit::component::empty::{
    Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Icon, IconName};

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
            if self.find.open {
                self.close_grid_find(window, cx);
            }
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
            self.ensure_document_view_documents(cx);
            let editor = self.sync_document_view_editor(cx);
            editor.update(cx, |editor, cx| editor.focus_when_ready(window, cx));
        } else {
            self.document_view = false;
            // The JSON editor is leaving the tree; hand the keyboard back to the grid.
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
                        grid.document_view_text_dirty = true;
                        grid.document_view_error = None;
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

    /// The JSON view's read-only editor, created on first use with the app's editor font and the
    /// JSON grammar (the same syntax colours the form and value-editor JSON views use).
    fn ensure_document_view_editor(&mut self, cx: &mut Context<'_, Self>) -> Entity<ui::SqlEditor> {
        if let Some(editor) = self.document_view_editor.as_ref() {
            return editor.clone();
        }
        let (font, size) = self
            .app
            .upgrade()
            .map(|app| {
                let app = app.read(cx);
                (app.editor_font(), app.editor_font_size())
            })
            .unwrap_or_else(|| ("Consolas".to_string(), 13.0));
        let options = ui::SqlEditorOptions {
            language: "json".into(),
            font_family: font.into(),
            font_size: size,
            line_number: true,
            readonly: true,
        };
        let editor = cx.new(|cx| ui::SqlEditor::new(cx).options(options));
        self.document_view_editor = Some(editor.clone());
        editor
    }

    /// Push the current page's formatted document text into the editor only when the documents
    /// or the 格式化 switch changed, so renders never reset the editor or its selection and a
    /// large page is not re-joined every frame.
    fn sync_document_view_editor(&mut self, cx: &mut Context<'_, Self>) -> Entity<ui::SqlEditor> {
        let editor = self.ensure_document_view_editor(cx);
        if self.document_view_text_dirty {
            let text = page_documents_text(&self.document_view_docs, self.document_view_formatted);
            self.document_view_text = text.clone();
            self.document_view_text_dirty = false;
            editor.update(cx, |editor, cx| editor.set_text(text, cx));
        }
        editor
    }

    /// The JSON view's 格式化 switch: pretty-print each document (on) or keep one line per
    /// document (off). Presentation only; no data is refetched.
    fn set_document_view_formatted(&mut self, formatted: bool, cx: &mut Context<'_, Self>) {
        if self.document_view_formatted == formatted {
            return;
        }
        self.document_view_formatted = formatted;
        self.document_view_text_dirty = true;
        self.sync_document_view_editor(cx);
        cx.notify();
    }

    /// Copy the JSON view's selected text, or the whole displayed document stream when nothing
    /// is selected, to the clipboard.
    fn copy_document_view(&mut self, cx: &mut Context<'_, Self>) {
        if self.document_view_page != Some(self.load_epoch) || self.document_view_error.is_some() {
            return;
        }
        let text = match self.document_view_editor.as_ref() {
            Some(editor) => {
                let editor = editor.read(cx);
                let live = editor.live_text(cx);
                let (start, end) = editor.selected_range(cx);
                if start < end {
                    live.get(start..end).map(str::to_string).unwrap_or(live)
                } else {
                    live
                }
            }
            None => self.document_view_text.clone(),
        };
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
        _window: &mut Window,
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
        // The filter builder's divider drag is tracked at the window level so a pointer that
        // leaves the panel keeps resizing it and the release always ends the drag.
        if self.filter_resize.is_some() {
            let filter_weak = self.self_weak.clone();
            root = root.child(
                canvas(
                    |_bounds, _window, _cx| {},
                    move |_bounds, _hitbox, window, _cx| {
                        let move_weak = filter_weak.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            let _ = move_weak.update(cx, |grid, cx| {
                                grid.filter_resize_drag(event, cx);
                            });
                        });
                        let up_weak = filter_weak.clone();
                        window.on_mouse_event(move |_event: &MouseUpEvent, phase, _window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            let _ = up_weak.update(cx, |grid, cx| {
                                if grid.filter_resize.take().is_some() {
                                    cx.notify();
                                }
                            });
                        });
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        // The status bar's SQL selection drag gets the same window-level treatment: the pointer
        // may leave the line while the text is being selected, and the release must still end it.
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
        root = root.child(self.render_document_view_body(cx));
        if self.state.show_toolbar && self.page_size_menu_open {
            root = root.child(self.render_record_limit_panel(cx));
        }
        if self.state.show_footer {
            root = root
                .child(self.render_grid_controls(cx))
                .child(self.render_grid_status(cx));
        }
        root.into_any_element()
    }

    /// The JSON view's header strip (count, 格式化, 复制) over the read-only document stream, or
    /// the loading / error / empty state that stands in for it.
    fn render_document_view_body(&mut self, cx: &mut Context<'_, Self>) -> AnyElement {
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
                            t!("grid.json_view.copy_all").to_string(),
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
            if self.document_view_docs.is_empty() {
                content = content.child(document_view_empty(theme));
            } else {
                let editor = self.sync_document_view_editor(cx);
                content = content.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .child(editor),
                );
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
    use super::page_documents_text;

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
}
