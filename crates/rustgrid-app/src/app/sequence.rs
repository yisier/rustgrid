//! The sequence property page: a single panel showing the sequence's run state, editable
//! parameters, its `CREATE SEQUENCE` DDL and save/refresh actions, carried by a [`QueryTab`].

use std::rc::Rc;

use rustgrid_core::{Error, SequenceInfo, SequenceStartEdit};

use crate::session::{SequenceDraft, SequenceField, SequenceTabState};
use crate::theme::Theme;

use super::*;

/// The numeric inputs of one open sequence property page, keyed by the query tab id in
/// `AppView::sequence_inputs`.
#[derive(Clone)]
pub(super) struct SequenceInputs {
    pub start: Entity<TextInput>,
    pub minimum: Entity<TextInput>,
    pub maximum: Entity<TextInput>,
    pub increment: Entity<TextInput>,
    pub cache: Entity<TextInput>,
}

impl SequenceInputs {
    fn get(&self, field: SequenceField) -> &Entity<TextInput> {
        match field {
            SequenceField::Start => &self.start,
            SequenceField::Minimum => &self.minimum,
            SequenceField::Maximum => &self.maximum,
            SequenceField::Increment => &self.increment,
            SequenceField::Cache => &self.cache,
        }
    }
}

fn make_sequence_input(
    theme: Theme,
    app: WeakEntity<AppView>,
    query_id: u64,
    field: SequenceField,
    cx: &mut Context<'_, AppView>,
) -> Entity<TextInput> {
    let change_app = app.clone();
    let submit_app = app;
    let accepts =
        Rc::new(|character: char| character.is_ascii_digit() || matches!(character, '-' | '+'));
    cx.new(move |cx| {
        TextInput::new(
            theme,
            "",
            TextInputOptions {
                accepts: Some(accepts),
                ..Default::default()
            },
            cx,
        )
        .on_change(Rc::new(move |text, _window, cx| {
            let _ = change_app.update(cx, |app, cx| {
                if let Some(tab) = app.queries.iter_mut().find(|tab| tab.id == query_id)
                    && let Some(sequence) = tab.sequence.as_mut()
                {
                    sequence.draft.set(field, text.to_string());
                    sequence.error = None;
                }
                cx.notify();
            });
        }))
        .on_submit(Rc::new(move |_window, cx| {
            let _ = submit_app.update(cx, |app, cx| app.save_sequence_by_id(query_id, cx));
        }))
    })
}

impl AppView {
    fn make_sequence_inputs(&self, query_id: u64, cx: &mut Context<'_, Self>) -> SequenceInputs {
        let theme = self.theme;
        let app = cx.weak_entity();
        SequenceInputs {
            start: make_sequence_input(theme, app.clone(), query_id, SequenceField::Start, cx),
            minimum: make_sequence_input(theme, app.clone(), query_id, SequenceField::Minimum, cx),
            maximum: make_sequence_input(theme, app.clone(), query_id, SequenceField::Maximum, cx),
            increment: make_sequence_input(
                theme,
                app.clone(),
                query_id,
                SequenceField::Increment,
                cx,
            ),
            cache: make_sequence_input(theme, app, query_id, SequenceField::Cache, cx),
        }
    }

    /// Open (or focus) the property page for an existing sequence.
    pub(super) fn open_sequence_by_name(
        &mut self,
        connection_index: usize,
        database: String,
        name: String,
        cx: &mut Context<'_, Self>,
    ) {
        if self.connection_arc(connection_index).is_none() {
            return;
        }
        if let Some(index) = self.queries.iter().position(|tab| {
            tab.connection_index == Some(connection_index)
                && tab.database.as_deref() == Some(database.as_str())
                && tab
                    .sequence
                    .as_ref()
                    .is_some_and(|sequence| sequence.original_name == name)
        }) {
            self.activate_query(index, cx);
            return;
        }
        let id = self.next_query_id;
        self.next_query_id += 1;
        let mut tab = QueryTab::new(id);
        tab.name = Some(name.clone());
        tab.connection_index = Some(connection_index);
        tab.database = Some(database);
        let mut state = SequenceTabState::new(name);
        state.loading = true;
        tab.sequence = Some(state);
        self.queries.push(tab);
        let index = self.queries.len() - 1;
        self.active_query = Some(index);
        self.active_design = None;
        self.active_grid = None;
        self.main_tab = MainTab::Sequences;
        let inputs = self.make_sequence_inputs(id, cx);
        self.sequence_inputs.insert(id, inputs);
        self.refresh_sequence_details_by_id(id, cx);
        cx.notify();
    }

    /// Load (or reload) one sequence page's properties from the server.
    pub(super) fn refresh_sequence_details_by_id(
        &mut self,
        query_id: u64,
        cx: &mut Context<'_, Self>,
    ) {
        let Some((connection_index, database, name)) = ({
            let Some(tab) = self.queries.iter_mut().find(|tab| tab.id == query_id) else {
                return;
            };
            let Some(sequence) = tab.sequence.as_mut() else {
                return;
            };
            let Some(connection_index) = tab.connection_index else {
                return;
            };
            let Some(database) = tab.database.clone() else {
                return;
            };
            sequence.loading = true;
            sequence.error = None;
            Some((connection_index, database, sequence.original_name.clone()))
        }) else {
            return;
        };
        let Some(connection) = self.connection_arc(connection_index) else {
            if let Some(sequence) = self
                .queries
                .iter_mut()
                .find(|tab| tab.id == query_id)
                .and_then(|tab| tab.sequence.as_mut())
            {
                sequence.loading = false;
                sequence.error = Some(t!("connection.disconnected").to_string());
            }
            cx.notify();
            return;
        };
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = match runtime
                .spawn(async move { connection.sequence_details(&database, &name).await })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };
            let _ = this.update(cx, |app, cx| {
                let Some(index) = app.queries.iter().position(|tab| tab.id == query_id) else {
                    return;
                };
                let Some(sequence) = app.queries[index].sequence.as_mut() else {
                    return;
                };
                sequence.loading = false;
                match result {
                    Ok(details) => {
                        sequence.draft = SequenceDraft::from_info(&details);
                        sequence.details = Some(details);
                        sequence.error = None;
                    }
                    Err(error) => {
                        sequence.error = Some(super::widgets::error_text(&error));
                    }
                }
                app.sync_sequence_inputs(query_id, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Write the page's current draft into its input fields and enable/disable the start field
    /// according to what the engine allows.
    pub(super) fn sync_sequence_inputs(&mut self, query_id: u64, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.queries.iter().find(|tab| tab.id == query_id) else {
            return;
        };
        let Some(sequence) = tab.sequence.as_ref() else {
            return;
        };
        let draft = sequence.draft.clone();
        let start_enabled = sequence
            .details
            .as_ref()
            .is_some_and(|details| details.start_edit != SequenceStartEdit::Unsupported);
        let details_loaded = sequence.details.is_some();
        let Some(inputs) = self.sequence_inputs.get(&query_id).cloned() else {
            return;
        };
        let values = [
            (SequenceField::Start, draft.start.clone()),
            (SequenceField::Minimum, draft.minimum.clone()),
            (SequenceField::Maximum, draft.maximum.clone()),
            (SequenceField::Increment, draft.increment.clone()),
            (SequenceField::Cache, draft.cache.clone()),
        ];
        for (field, value) in values {
            let input = inputs.get(field).clone();
            let enabled = details_loaded && (field != SequenceField::Start || start_enabled);
            input.update(cx, |input, cx| {
                input.set_text(value, cx);
                input.set_enabled(enabled, cx);
            });
        }
    }

    /// Validate the draft and apply it to the server.
    pub(super) fn save_sequence_by_id(&mut self, query_id: u64, cx: &mut Context<'_, Self>) {
        let Some(index) = self.queries.iter().position(|tab| tab.id == query_id) else {
            return;
        };
        let Some((original, draft)) = ({
            let Some(sequence) = self.queries[index].sequence.as_ref() else {
                return;
            };
            if sequence.saving || sequence.loading {
                return;
            }
            let Some(original) = sequence.details.clone() else {
                return;
            };
            Some((original, sequence.draft.clone()))
        }) else {
            return;
        };
        let start_editable = original.start_edit != SequenceStartEdit::Unsupported;
        let parse = |value: &str, field: &str| -> std::result::Result<i128, String> {
            value
                .trim()
                .parse::<i128>()
                .map_err(|_| t!("sequence.error.number", field = field).to_string())
        };
        let mut modified = original.clone();
        let parsed = (|| -> std::result::Result<(), String> {
            if start_editable {
                modified.start = Some(parse(&draft.start, &t!("sequence.field.start"))?);
            }
            modified.minimum = Some(parse(&draft.minimum, &t!("sequence.field.min"))?);
            modified.maximum = Some(parse(&draft.maximum, &t!("sequence.field.max"))?);
            modified.increment = Some(parse(&draft.increment, &t!("sequence.field.increment"))?);
            modified.cache = Some(parse(&draft.cache, &t!("sequence.field.cache"))?);
            modified.cycle = draft.cycle;
            Ok(())
        })();
        if let Err(message) = parsed {
            if let Some(sequence) = self.queries[index].sequence.as_mut() {
                sequence.error = Some(message);
            }
            cx.notify();
            return;
        }
        if !modified.parameters_differ(&original) {
            return;
        }
        let Some(connection_index) = self.queries[index].connection_index else {
            return;
        };
        let Some(database) = self.queries[index].database.clone() else {
            return;
        };
        let Some(connection) = self.connection_arc(connection_index) else {
            if let Some(sequence) = self.queries[index].sequence.as_mut() {
                sequence.error = Some(t!("connection.disconnected").to_string());
            }
            cx.notify();
            return;
        };
        if let Some(sequence) = self.queries[index].sequence.as_mut() {
            sequence.saving = true;
            sequence.error = None;
        }
        let runtime = self.runtime.clone();
        let list_connection = connection.clone();
        let list_database = database.clone();
        cx.spawn(async move |this, cx| {
            let result = match runtime
                .spawn(async move {
                    connection
                        .save_sequence(&database, &original, &modified, false)
                        .await
                })
                .await
            {
                Ok(inner) => inner,
                Err(error) => Err(Error::other(error)),
            };
            let _ = this.update(cx, |app, cx| {
                let Some(index) = app.queries.iter().position(|tab| tab.id == query_id) else {
                    return;
                };
                if let Some(sequence) = app.queries[index].sequence.as_mut() {
                    sequence.saving = false;
                    if let Err(error) = &result {
                        sequence.error = Some(super::widgets::error_text(error));
                    }
                }
                if result.is_ok() {
                    app.reload_sequences_after_change(&list_connection, &list_database, cx);
                    app.refresh_sequence_details_by_id(query_id, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Refresh the current sequence page (the 刷新 footer button).
    pub(super) fn refresh_sequence_by_id(&mut self, query_id: u64, cx: &mut Context<'_, Self>) {
        self.refresh_sequence_details_by_id(query_id, cx);
        cx.notify();
    }

    /// Close a sequence tab (the panel's 关闭 / X buttons), asking when the draft is dirty.
    pub(super) fn close_sequence_by_id(&mut self, query_id: u64, cx: &mut Context<'_, Self>) {
        let Some(index) = self.queries.iter().position(|tab| tab.id == query_id) else {
            return;
        };
        self.close_query(index, cx);
    }

    pub(super) fn toggle_sequence_cycle(&mut self, query_id: u64, cx: &mut Context<'_, Self>) {
        if let Some(tab) = self.queries.iter_mut().find(|tab| tab.id == query_id)
            && let Some(sequence) = tab.sequence.as_mut()
        {
            sequence.draft.cycle = !sequence.draft.cycle;
            sequence.error = None;
        }
        cx.notify();
    }

    /// Switch the sequence page between its 属性 and DDL tabs.
    pub(super) fn select_sequence_tab(
        &mut self,
        query_id: u64,
        ddl: bool,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(tab) = self.queries.iter_mut().find(|tab| tab.id == query_id)
            && let Some(sequence) = tab.sequence.as_mut()
        {
            sequence.ddl_open = ddl;
        }
        cx.notify();
    }

    fn sequence_tab_button(
        &self,
        query_id: u64,
        key: &'static str,
        label: String,
        active: bool,
        ddl: bool,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        div()
            .id(SharedString::from(format!("sequence-tab-{key}-{query_id}")))
            .flex()
            .items_center()
            .justify_center()
            .px_3()
            .h(px(22.0))
            .rounded_sm()
            .text_size(px(12.0))
            .cursor_pointer()
            .when(active, move |style| {
                style
                    .bg(rgb(theme.brand_muted))
                    .text_color(rgb(theme.brand))
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, move |style| {
                style
                    .text_color(rgb(theme.text_muted))
                    .hover(move |style| style.bg(rgb(theme.tree_hover_bg)))
            })
            .on_click(cx.listener(move |this, _event, _window, cx| {
                this.select_sequence_tab(query_id, ddl, cx)
            }))
            .child(label)
    }

    /// The sequence property page: one panel with the run state, parameter form, DDL viewer and
    /// footer actions (刷新 / 关闭 / 保存).
    pub(super) fn render_sequence_view(
        &mut self,
        query_index: usize,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let Some((id, loading, saving, details, draft, error, ddl_open)) = ({
            let Some(tab) = self.queries.get(query_index) else {
                return div().into_any_element();
            };
            let Some(sequence) = tab.sequence.as_ref() else {
                return div().into_any_element();
            };
            Some((
                tab.id,
                sequence.loading,
                sequence.saving,
                sequence.details.clone(),
                sequence.draft.clone(),
                sequence.error.clone(),
                sequence.ddl_open,
            ))
        }) else {
            return div().into_any_element();
        };

        if !self.sequence_inputs.contains_key(&id) {
            let inputs = self.make_sequence_inputs(id, cx);
            self.sequence_inputs.insert(id, inputs);
            self.sync_sequence_inputs(id, cx);
        }
        let inputs = self
            .sequence_inputs
            .get(&id)
            .cloned()
            .expect("sequence inputs");
        for input in [
            &inputs.start,
            &inputs.minimum,
            &inputs.maximum,
            &inputs.increment,
            &inputs.cache,
        ] {
            input.update(cx, |input, cx| input.set_theme(theme, cx));
        }

        let dirty = details
            .as_ref()
            .is_some_and(|details| draft.changed(details));
        let can_save = dirty && !saving && !loading && details.is_some();

        // Minimal header: the properties / DDL tabs on the left, close on the right.
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .flex_none()
            .h(px(36.0))
            .px_3()
            .border_b_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.editor_bg))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .child(self.sequence_tab_button(
                        id,
                        "properties",
                        t!("sequence.tab.properties").to_string(),
                        !ddl_open,
                        false,
                        cx,
                    ))
                    .child(self.sequence_tab_button(
                        id,
                        "ddl",
                        t!("sequence.tab.ddl").to_string(),
                        ddl_open,
                        true,
                        cx,
                    )),
            )
            .child(
                div()
                    .id(SharedString::from(format!("sequence-close-{id}")))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded_sm()
                    .cursor_pointer()
                    .text_size(px(13.0))
                    .text_color(rgb(theme.text_muted))
                    .hover(move |style| style.bg(rgb(theme.button_hover_bg)))
                    .on_click(cx.listener(move |this, _event, _window, cx| {
                        this.close_sequence_by_id(id, cx)
                    }))
                    .child("✕"),
            );

        let info_row = |label: String, value: String| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .h(px(30.0))
                .child(
                    div()
                        .w(px(0.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(rgb(theme.text_muted))
                        .child(label),
                )
                .child(
                    div()
                        .w(px(0.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(rgb(theme.text))
                        .child(value),
                )
        };

        let field = |key: &'static str,
                     label: String,
                     input: Entity<TextInput>,
                     hint: Option<String>|
         -> AnyElement {
            let mut column = div()
                .id(SharedString::from(format!("sequence-field-{key}-{id}")))
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap_1();
            if let Some(hint) = hint {
                column = column.tooltip(ui::text_tooltip(hint));
            }
            column
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(rgb(theme.text))
                        .child(label),
                )
                .child(div().w_full().h(px(24.0)).child(input))
                .into_any_element()
        };

        let has_error = error.is_some();
        let error_line = |message: String| {
            div()
                .mb_2()
                .text_size(px(12.0))
                .text_color(rgb(theme.danger))
                .child(message)
        };

        let body: AnyElement = if let Some(details) = details.as_ref() {
            if ddl_open {
                let key = format!("sequence-ddl-{id}");
                let ddl = details.ddl.clone();
                let mut panel = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .p_3()
                    .bg(rgb(theme.editor_bg));
                if let Some(message) = error {
                    panel = panel.child(error_line(message));
                }
                panel
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h(px(0.0))
                            .w_full()
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(rgb(theme.border))
                            .bg(rgb(theme.input_bg))
                            .overflow_hidden()
                            .child(self.render_sql_preview(&key, &ddl, cx)),
                    )
                    .into_any_element()
            } else {
                let mut body = div()
                    .id(SharedString::from(format!("sequence-body-{id}")))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .px_3()
                    .py_3()
                    .bg(rgb(theme.editor_bg));
                if let Some(message) = error {
                    body = body.child(error_line(message));
                }
                if loading {
                    body = body.child(
                        div()
                            .mb_2()
                            .text_size(px(11.5))
                            .text_color(rgb(theme.text_muted))
                            .child(t!("common.loading").to_string()),
                    );
                }
                let optional_text = |value: Option<i128>| {
                    value
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| "—".to_string())
                };
                let called_text = match details.is_called {
                    Some(true) => t!("common.yes").to_string(),
                    Some(false) => t!("common.no").to_string(),
                    None => "—".to_string(),
                };
                let info_card = div()
                    .id(SharedString::from(format!("sequence-info-{id}")))
                    .flex()
                    .flex_col()
                    .w_full()
                    .rounded(px(8.0))
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.header_bg))
                    .px_3()
                    .py_2()
                    .tooltip(ui::text_tooltip(t!("sequence.hint.view").to_string()))
                    .child(info_row(
                        t!("sequence.field.data_type").to_string(),
                        if details.data_type.trim().is_empty() {
                            "—".to_string()
                        } else {
                            details.data_type.clone()
                        },
                    ))
                    .child(info_row(
                        t!("sequence.field.last_value").to_string(),
                        optional_text(details.last_value),
                    ))
                    .child(info_row(
                        t!("sequence.field.called").to_string(),
                        called_text,
                    ));

                let start_hint = match details.start_edit {
                    SequenceStartEdit::Independent => t!("sequence.hint.start"),
                    SequenceStartEdit::Restarts => t!("sequence.hint.start_restart"),
                    SequenceStartEdit::Unsupported => t!("sequence.hint.start_fixed"),
                };
                let cycle_id = id;
                let row = |left: AnyElement, right: AnyElement| {
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap_4()
                        .w_full()
                        .child(left)
                        .child(right)
                };
                body.child(info_card)
                    .child(div().mt_3())
                    .child(row(
                        field(
                            "start",
                            t!("sequence.field.start").to_string(),
                            inputs.start.clone(),
                            Some(start_hint.to_string()),
                        ),
                        field(
                            "min",
                            t!("sequence.field.min").to_string(),
                            inputs.minimum.clone(),
                            None,
                        ),
                    ))
                    .child(div().mt_3())
                    .child(row(
                        field(
                            "max",
                            t!("sequence.field.max").to_string(),
                            inputs.maximum.clone(),
                            None,
                        ),
                        field(
                            "increment",
                            t!("sequence.field.increment").to_string(),
                            inputs.increment.clone(),
                            None,
                        ),
                    ))
                    .child(div().mt_3())
                    .child(row(
                        field(
                            "cache",
                            t!("sequence.field.cache").to_string(),
                            inputs.cache.clone(),
                            None,
                        ),
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().h(px(18.0)))
                            .child(
                                div()
                                    .id(SharedString::from(format!("sequence-cycle-{cycle_id}")))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .h(px(24.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _event, _window, cx| {
                                        this.toggle_sequence_cycle(cycle_id, cx)
                                    }))
                                    .child(checkbox_box(draft.cycle, theme))
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .text_color(rgb(theme.text))
                                            .child(t!("sequence.field.cycle").to_string()),
                                    ),
                            )
                            .into_any_element(),
                    ))
                    .into_any_element()
            }
        } else {
            let mut body = div()
                .id(SharedString::from(format!("sequence-body-{id}")))
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.0))
                .overflow_y_scroll()
                .px_4()
                .py_3()
                .bg(rgb(theme.editor_bg));
            if let Some(message) = error {
                body = body.child(error_line(message));
            }
            body.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .py_6()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .when(loading, |this| this.child(t!("common.loading").to_string()))
                    .when(!loading && !has_error, |this| {
                        this.child(t!("sequence.not_loaded").to_string())
                    }),
            )
            .into_any_element()
        };
        let save_kind = if can_save {
            ButtonKind::Default
        } else {
            ButtonKind::Disabled
        };
        let footer = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .gap_2()
            .flex_none()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.editor_bg))
            .child(ui::button(
                SharedString::from(format!("sequence-refresh-{id}")),
                t!("common.refresh").to_string(),
                ButtonKind::Normal,
                theme,
                cx.listener(move |this, _event, _window, cx| this.refresh_sequence_by_id(id, cx)),
            ))
            .child(ui::button(
                SharedString::from(format!("sequence-close-footer-{id}")),
                t!("common.close").to_string(),
                ButtonKind::Normal,
                theme,
                cx.listener(move |this, _event, _window, cx| this.close_sequence_by_id(id, cx)),
            ))
            .child(ui::button(
                SharedString::from(format!("sequence-save-{id}")),
                t!("common.save").to_string(),
                save_kind,
                theme,
                cx.listener(move |this, _event, _window, cx| this.save_sequence_by_id(id, cx)),
            ));

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.0))
            .min_w(px(0.0))
            .bg(rgb(theme.editor_bg))
            .child(header)
            .child(body)
            .child(footer)
            .into_any_element()
    }
}

/// `SequenceInfo` is re-exported for the shared helper functions above.
#[allow(dead_code)]
fn _sequence_info_type_check(_: &SequenceInfo) {}
