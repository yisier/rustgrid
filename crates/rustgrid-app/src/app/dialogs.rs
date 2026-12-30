//! The app's modal dialogs, hosted by gpui-kit's `Root` via `window.open_dialog`.
//!
//! AppView's state (`error_dialog`, `delete_confirm`, `password_prompt`, ...) stays the source of
//! truth; [`AppView::sync_dialog`] reconciles it with the Root dialog stack each render, opening
//! or closing as needed.

use super::objects::object_display;
use super::table_transfer::{CopyContent, ExistingConflict};
use super::*;
use gpui_kit::base::SelectableText;
use gpui_kit::component::WindowExt;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::dialog::{DialogButtonProps, DialogEntrance};

/// The entrance animation every app dialog uses.
///
/// A short in-place fade keeps the modal feeling anchored to where it appears — the previous
/// `set_reduce_motion(true)` in `main.rs` made it appear instantly — while still animating, which
/// is what 0.7.3's configurable `DialogEntrance` is for. Use `DialogEntrance::None` to go back to
/// an instant appearance (or `SlideDown` for the kit's legacy slide).
pub(super) const DIALOG_ENTRANCE: DialogEntrance = DialogEntrance::Fade;

/// One-shot guard for a dialog's initial focus.
///
/// `Root` re-invokes a dialog's builder on every frame, so the "focus the first field once" flag
/// must persist across frames (it lives on `AppView`). Returns `true` the first time and `false`
/// afterwards, so a later control (for example a combo box's search field) keeps the focus the
/// user gives it instead of being overridden each frame.
pub(super) fn take_dialog_focus(done: &mut bool) -> bool {
    if *done {
        false
    } else {
        *done = true;
        true
    }
}

/// One radio row of the cross-database paste dialog.
fn paste_choice_row(
    id: String,
    label: String,
    selected: bool,
    theme: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(SharedString::from(id))
        .flex()
        .flex_row()
        .items_center()
        .gap_2()
        .h(px(24.0))
        .cursor_pointer()
        .on_click(on_click)
        .child(ui::radio_box(selected, theme))
        .child(div().text_size(px(12.0)).child(label))
}

/// The right-aligned button row shared by the workspace dialogs.
fn dialog_footer() -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_end()
        .w_full()
        .gap_2()
}

impl AppView {
    /// Reconciles AppView dialog state with the `Root`-owned dialog stack. Called every render.
    pub(super) fn sync_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let desired = if self.db_dialog.is_some() {
            Some(DialogKind::DbDialog)
        } else if self.db_remark_dialog.is_some() {
            Some(DialogKind::DatabaseRemark)
        } else if self.schema_dialog.is_some() {
            Some(DialogKind::Schema)
        } else if self.create_table_dialog.is_some() {
            Some(DialogKind::CreateTable)
        } else if self.copy_table_dialog.is_some() {
            Some(DialogKind::CopyTable)
        } else if self.copy_tables_confirm.is_some() {
            Some(DialogKind::CopyTablesConfirm)
        } else if self.paste_table_dialog.is_some() {
            Some(DialogKind::PasteTable)
        } else if self.paste_tables_progress.is_some() {
            Some(DialogKind::PasteProgress)
        } else if self.collection_dialog.is_some() {
            Some(DialogKind::Collection)
        } else if self.password_prompt.is_some() {
            Some(DialogKind::Password)
        } else if self.save_query_dialog.is_some() {
            Some(DialogKind::SaveQuery)
        } else if self.workspace_dialog.is_some() {
            Some(DialogKind::Workspace)
        } else if self.workspace_manager_open {
            Some(DialogKind::WorkspaceManager)
        } else if self.workspace_delete_confirm.is_some() {
            Some(DialogKind::WorkspaceDelete)
        } else if self.unsaved_confirm.is_some() {
            Some(DialogKind::Unsaved)
        } else if self.export_choice.is_some() {
            Some(DialogKind::ExportChoice)
        } else if self.new_key_dialog.is_some() {
            Some(DialogKind::NewKey)
        } else if self.key_ttl_dialog.is_some() {
            Some(DialogKind::KeyTtl)
        } else if let Some(item) = self.mcp.approval() {
            Some(DialogKind::McpApproval(item.serial))
        } else if self.error_dialog.is_some() {
            Some(DialogKind::Error)
        } else if self.delete_confirm.is_some() {
            Some(DialogKind::Confirm)
        } else {
            None
        };

        if desired == self.opened_dialog {
            return;
        }
        self.opened_dialog = desired;
        // A freshly-opened dialog gives its first field the focus once (see the flags' doc).
        self.dialog_focus_done = false;

        // Drop whatever was showing before switching to the new state.
        window.close_all_dialogs(cx);

        match desired {
            Some(DialogKind::DbDialog) => self.open_db_dialog(window, cx),
            Some(DialogKind::DatabaseRemark) => self.open_db_remark_dialog(window, cx),
            Some(DialogKind::Schema) => self.open_schema_dialog(window, cx),
            Some(DialogKind::CreateTable) => self.open_create_table_modal(window, cx),
            Some(DialogKind::CopyTable) => self.open_copy_table_modal(window, cx),
            Some(DialogKind::CopyTablesConfirm) => self.open_copy_tables_confirm_dialog(window, cx),
            Some(DialogKind::PasteTable) => self.open_paste_table_dialog(window, cx),
            Some(DialogKind::PasteProgress) => self.open_paste_progress_dialog(window, cx),
            Some(DialogKind::Collection) => self.open_collection_modal(window, cx),
            Some(DialogKind::Password) => self.open_password_prompt(window, cx),
            Some(DialogKind::SaveQuery) => self.open_save_query_dialog(window, cx),
            Some(DialogKind::Workspace) => self.open_workspace_dialog(window, cx),
            Some(DialogKind::WorkspaceManager) => self.open_workspace_manager_dialog(window, cx),
            Some(DialogKind::WorkspaceDelete) => self.open_workspace_delete_dialog(window, cx),
            Some(DialogKind::Error) => self.open_error_dialog(window, cx),
            Some(DialogKind::Confirm) => self.open_confirm_dialog(window, cx),
            Some(DialogKind::Unsaved) => self.open_unsaved_dialog(window, cx),
            Some(DialogKind::ExportChoice) => self.open_export_choice_dialog(window, cx),
            Some(DialogKind::NewKey) => self.open_new_key_dialog(window, cx),
            Some(DialogKind::KeyTtl) => self.open_key_ttl_dialog(window, cx),
            Some(DialogKind::McpApproval(_)) => self.open_mcp_approval_dialog(window, cx),
            None => {}
        }
    }

    fn open_mcp_approval_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some((id, snapshot)) = self
            .mcp
            .approval()
            .map(|item| (item.run_id.clone(), item.snapshot.clone()))
        else {
            return;
        };
        let connection_name = self
            .connections
            .iter()
            .find(|node| node.profile.id == snapshot.connection_id)
            .map(|node| node.profile.name.clone())
            .unwrap_or_default();
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let theme = app.read(cx).theme;
            let approve = app.downgrade();
            let reject = app.downgrade();
            let close = app.downgrade();
            let connection_name = connection_name.clone();
            let database = snapshot.database.clone().unwrap_or_default();
            let schema = snapshot.schema.clone().unwrap_or_default();
            let sql = snapshot.sql.clone();
            let (reject_id, approve_id, close_id) = (id.clone(), id.clone(), id.clone());
            let lines = sql.lines().count();
            dialog
                .entrance(DIALOG_ENTRANCE)
                // It opens on its own: a click meant for the page behind must not reject it.
                .overlay_closable(false)
                .title(t!("mcp.approval.title").to_string())
                .centered()
                .content(move |content, _window, _cx| {
                    content.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .text_size(px(12.5))
                            .max_h(px(460.0))
                            .child(format!(
                                "{}: {}",
                                t!("mcp.approval.connection"),
                                connection_name.clone()
                            ))
                            .child(format!(
                                "{}: {}",
                                t!("mcp.approval.database"),
                                database.clone()
                            ))
                            .when(!schema.is_empty(), |content| {
                                content.child(format!("{}: {schema}", t!("mcp.approval.schema")))
                            })
                            // A long script scrolls: say so before it is approved unread.
                            .child(format!("{}: {lines}", t!("mcp.approval.lines")))
                            .child(
                                div()
                                    .id("mcp-approval-sql")
                                    .font_family("Consolas")
                                    .max_h(px(340.0))
                                    .overflow_y_scroll()
                                    .child(SelectableText::new(
                                        "mcp-approval-sql-text",
                                        sql.clone(),
                                    )),
                            ),
                    )
                })
                .footer(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(ui::button(
                            "mcp-reject",
                            t!("mcp.approval.reject").to_string(),
                            ButtonKind::Normal,
                            theme,
                            move |_, _, cx| {
                                let _ = reject.update(cx, |app, cx| {
                                    app.answer_agent_approval(&reject_id, false, cx);
                                });
                            },
                        ))
                        .child(ui::button(
                            "mcp-approve",
                            t!("mcp.approval.approve").to_string(),
                            ButtonKind::Normal,
                            theme,
                            move |_, _, cx| {
                                let _ = approve.update(cx, |app, cx| {
                                    app.answer_agent_approval(&approve_id, true, cx);
                                });
                            },
                        )),
                )
                // Enter must never approve: the dialog can open while the user is typing.
                .button_props(
                    DialogButtonProps::default()
                        .show_cancel(false)
                        .on_ok(|_, _, _| false),
                )
                .on_close(move |_, _, cx| {
                    let _ = close.update(cx, |app, cx| {
                        app.answer_agent_approval(&close_id, false, cx);
                    });
                })
        });
    }

    fn open_error_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let message = app.update(cx, |app, _| app.error_dialog.clone().unwrap_or_default());
            let copy_message = message.clone();
            let theme = app.read(cx).theme;
            let on_ok = app.downgrade();
            let on_close = app.downgrade();
            let footer_ok = app.downgrade();
            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(t!("error.title").to_string())
                .centered()
                .content(move |content, _window, _cx| {
                    content.child(
                        div()
                            .id("error-scroll")
                            .max_h(px(320.0))
                            .overflow_y_scroll()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap_3()
                            .child(
                                svg()
                                    .path("icons/circle-x.svg")
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .flex_none()
                                    .text_color(rgb(theme.danger)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_size(px(12.0))
                                    .cursor_text()
                                    // A SelectableText participates in the dialog's window
                                    // selection: the message can be dragged over and copied, not
                                    // only sent to the clipboard through 复制.
                                    .child(SelectableText::new("error-message", message.clone())),
                            ),
                    )
                })
                .footer(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap_2()
                        .w_full()
                        .child(ui::button(
                            "error-copy",
                            t!("error.copy").to_string(),
                            ButtonKind::Normal,
                            theme,
                            move |_event, _window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    copy_message.clone(),
                                ));
                            },
                        ))
                        .child(ui::button(
                            "error-ok",
                            t!("form.ok").to_string(),
                            ButtonKind::Default,
                            theme,
                            move |_event, _window, cx| {
                                let _ = footer_ok.update(cx, |app, cx| {
                                    app.error_dialog = None;
                                    cx.notify();
                                });
                            },
                        )),
                )
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t!("form.ok").to_string())
                        .show_cancel(false)
                        .on_ok(move |_, _, cx| {
                            let _ = on_ok.update(cx, |app, cx| {
                                app.error_dialog = None;
                                cx.notify();
                            });
                            true
                        }),
                )
                .on_close(move |_, _, cx| {
                    let _ = on_close.update(cx, |app, cx| {
                        app.error_dialog = None;
                        cx.notify();
                    });
                })
        });
    }

    fn open_confirm_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let (title, message, confirm_label, deleting) = app.update(cx, |app, _| {
                let (title, message, confirm_label) = app.confirm_texts();
                (title, message, confirm_label, app.confirm_deleting())
            });
            let theme = app.read(cx).theme;
            let on_ok = app.downgrade();
            let on_cancel = app.downgrade();
            let on_close = app.downgrade();
            let footer_ok = app.downgrade();
            let footer_cancel = app.downgrade();
            let ok_label = confirm_label.clone();
            let busy_label = confirm_label.clone();

            let dialog = dialog
                .entrance(DIALOG_ENTRANCE)
                .title(title)
                .centered()
                .content(move |content, _window, _cx| content.child(message.clone()));
            // A database drop in flight keeps this dialog open with a busy footer: no close
            // button, backdrop dismiss, Esc, Cancel, or repeat Confirm until the request ends.
            let dialog = if deleting {
                dialog
                    .close_button(false)
                    .overlay_closable(false)
                    .keyboard(false)
            } else {
                dialog
            };
            let footer = if deleting {
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .w_full()
                    .child(ui::button(
                        "confirm-deleting",
                        ok_label,
                        ButtonKind::Disabled,
                        theme,
                        |_event, _window, _cx| {},
                    ))
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap_2()
                    .w_full()
                    .child(ui::button(
                        "confirm-cancel",
                        t!("form.cancel").to_string(),
                        ButtonKind::Normal,
                        theme,
                        move |_event, _window, cx| {
                            let _ = footer_cancel.update(cx, |app, cx| app.cancel_delete(cx));
                        },
                    ))
                    .child(ui::button(
                        "confirm-ok",
                        ok_label,
                        ButtonKind::Danger,
                        theme,
                        move |_event, _window, cx| {
                            let _ = footer_ok.update(cx, |app, cx| app.confirm_delete(cx));
                        },
                    ))
                    .into_any_element()
            };
            let dialog = dialog.footer(footer);
            let dialog = if deleting {
                dialog.button_props(
                    DialogButtonProps::default()
                        .ok_text(busy_label)
                        .show_cancel(false)
                        .on_ok(|_, _, _| false)
                        .on_cancel(|_, _, _| false),
                )
            } else {
                dialog.button_props(
                    DialogButtonProps::default()
                        .ok_text(confirm_label)
                        .ok_variant(ButtonVariant::Danger)
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let _ = on_ok.update(cx, |app, cx| app.confirm_delete(cx));
                            true
                        })
                        .on_cancel(move |_, _, cx| {
                            let _ = on_cancel.update(cx, |app, cx| app.cancel_delete(cx));
                            true
                        }),
                )
            };
            dialog.on_close(move |_, _, cx| {
                let _ = on_close.update(cx, |app, cx| app.cancel_delete(cx));
            })
        });
    }

    /// Confirm a multi-table Ctrl+V paste before copying every selected table.
    fn open_copy_tables_confirm_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let count = app
                .read(cx)
                .copy_tables_confirm
                .as_ref()
                .map(|confirm| confirm.names.len())
                .unwrap_or(0);
            let theme = app.read(cx).theme;
            let message = t!("object.copy_tables_confirm", count = count).to_string();
            let confirm_label = t!("object.copy_tables_button", count = count).to_string();
            let on_ok = app.downgrade();
            let on_cancel = app.downgrade();
            let on_close = app.downgrade();
            let footer_ok = app.downgrade();
            let footer_cancel = app.downgrade();
            let footer_label = confirm_label.clone();

            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(t!("object.copy_table_title").to_string())
                .centered()
                .content(move |content, _window, _cx| content.child(message.clone()))
                .footer(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap_2()
                        .w_full()
                        .child(ui::button(
                            "copy-tables-cancel",
                            t!("form.cancel").to_string(),
                            ButtonKind::Normal,
                            theme,
                            move |_event, _window, cx| {
                                let _ =
                                    footer_cancel.update(cx, |app, cx| app.cancel_copy_tables(cx));
                            },
                        ))
                        .child(ui::button(
                            "copy-tables-ok",
                            footer_label,
                            ButtonKind::Default,
                            theme,
                            move |_event, _window, cx| {
                                let _ = footer_ok.update(cx, |app, cx| app.confirm_copy_tables(cx));
                            },
                        )),
                )
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(confirm_label)
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let _ = on_ok.update(cx, |app, cx| app.confirm_copy_tables(cx));
                            true
                        })
                        .on_cancel(move |_, _, cx| {
                            let _ = on_cancel.update(cx, |app, cx| app.cancel_copy_tables(cx));
                            true
                        }),
                )
                .on_close(move |_, _, cx| {
                    let _ = on_close.update(cx, |app, cx| app.cancel_copy_tables(cx));
                })
        });
    }

    /// The 导出 scope prompt: a radio list for the table scope, or a multi-select dropdown for
    /// query results, plus 取消 / 确定. It sits in front of the Export Wizard, so the user decides
    /// which rows or result sets to export before a file path is chosen.
    fn open_export_choice_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let theme = app.read(cx).theme;
            let on_ok = app.downgrade();
            let on_cancel = app.downgrade();
            let on_close = app.downgrade();
            let footer_ok = app.downgrade();
            let footer_cancel = app.downgrade();
            let content_app = app.clone();

            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(t!("export.confirm_title").to_string())
                .centered()
                .content(move |content, _window, cx| {
                    let (message, options, selected, multiple, combo) =
                        content_app.update(cx, |app, _cx| {
                            let (message, options, selected, multiple) =
                                match app.export_choice.as_ref() {
                                    Some(choice) => (
                                        choice.message.clone(),
                                        choice.options.clone(),
                                        choice.selected.clone(),
                                        choice.multiple,
                                    ),
                                    None => (String::new(), Vec::new(), Vec::new(), false),
                                };
                            (
                                message,
                                options,
                                selected,
                                multiple,
                                app.export_choice_combo.clone(),
                            )
                        });
                    let all_selected =
                        !selected.is_empty() && selected.iter().all(|selected| *selected);
                    let mut body = div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().text_size(px(12.0)).child(message));
                    if multiple {
                        // A hundred result tabs must not stretch the dialog: the dropdown keeps
                        // one row of chrome and scrolls its own list.
                        if let Some(combo) = combo {
                            body = body.child(div().h(px(24.0)).w_full().child(combo));
                        }
                        let select_all = content_app.clone();
                        body = body.child(
                            div()
                                .id("export-choice-select-all")
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .h(px(22.0))
                                .cursor_pointer()
                                .on_click(move |_event, _window, cx| {
                                    select_all.update(cx, |app, cx| {
                                        app.export_choice_select_all(!all_selected, cx);
                                    });
                                })
                                .child(ui::checkbox_box(all_selected, theme))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .child(t!("export.select_all").to_string()),
                                ),
                        );
                    } else {
                        let select = content_app.clone();
                        let mut list = div()
                            .id("export-choice-list")
                            .flex()
                            .flex_col()
                            .gap_1()
                            .max_h(px(300.0))
                            .overflow_y_scroll();
                        for (index, label) in options.iter().enumerate() {
                            let label = label.clone();
                            let select = select.clone();
                            list = list.child(
                                div()
                                    .id(SharedString::from(format!("export-choice-{index}")))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .h(px(22.0))
                                    .cursor_pointer()
                                    .on_click(move |_event, _window, cx| {
                                        select.update(cx, |app, cx| {
                                            app.export_choice_select(index, cx);
                                        });
                                    })
                                    .child(ui::radio_box(selected.get(index) == Some(&true), theme))
                                    .child(div().text_size(px(12.0)).child(label)),
                            );
                        }
                        body = body.child(list);
                    }
                    content.child(body)
                })
                .footer({
                    let can_ok = app
                        .read(cx)
                        .export_choice
                        .as_ref()
                        .is_some_and(|choice| choice.selected.iter().any(|selected| *selected));
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap_2()
                        .w_full()
                        .child(ui::button(
                            "export-choice-cancel",
                            t!("form.cancel").to_string(),
                            ButtonKind::Normal,
                            theme,
                            move |_event, _window, cx| {
                                let _ = footer_cancel
                                    .update(cx, |app, cx| app.cancel_export_choice(cx));
                            },
                        ))
                        .child(ui::button(
                            "export-choice-ok",
                            t!("form.ok").to_string(),
                            if can_ok {
                                ButtonKind::Default
                            } else {
                                ButtonKind::Disabled
                            },
                            theme,
                            move |_event, _window, cx| {
                                let _ =
                                    footer_ok.update(cx, |app, cx| app.confirm_export_choice(cx));
                            },
                        ))
                })
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t!("form.ok").to_string())
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let _ = on_ok.update(cx, |app, cx| app.confirm_export_choice(cx));
                            true
                        })
                        .on_cancel(move |_, _, cx| {
                            let _ = on_cancel.update(cx, |app, cx| app.cancel_export_choice(cx));
                            true
                        }),
                )
                .on_close(move |_, _, cx| {
                    let _ = on_close.update(cx, |app, cx| app.cancel_export_choice(cx));
                })
        });
    }

    /// Opens the "discard unsaved changes?" confirmation.
    fn open_unsaved_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let theme = app.read(cx).theme;
            let on_ok = app.downgrade();
            let on_cancel = app.downgrade();
            let on_close = app.downgrade();
            let footer_ok = app.downgrade();
            let footer_cancel = app.downgrade();
            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(t!("unsaved.title").to_string())
                .centered()
                .content(|content, _window, _cx| content.child(t!("unsaved.message").to_string()))
                .footer(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap_2()
                        .w_full()
                        .child(ui::button(
                            "unsaved-cancel",
                            t!("form.cancel").to_string(),
                            ButtonKind::Normal,
                            theme,
                            move |_event, _window, cx| {
                                let _ = footer_cancel.update(cx, |app, cx| app.cancel_unsaved(cx));
                            },
                        ))
                        .child(ui::button(
                            "unsaved-ok",
                            t!("unsaved.discard").to_string(),
                            ButtonKind::Danger,
                            theme,
                            move |_event, window, cx| {
                                let _ =
                                    footer_ok.update(cx, |app, cx| app.confirm_unsaved(window, cx));
                            },
                        )),
                )
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t!("unsaved.discard").to_string())
                        .ok_variant(ButtonVariant::Danger)
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, window, cx| {
                            let _ = on_ok.update(cx, |app, cx| app.confirm_unsaved(window, cx));
                            true
                        })
                        .on_cancel(move |_, _, cx| {
                            let _ = on_cancel.update(cx, |app, cx| app.cancel_unsaved(cx));
                            true
                        }),
                )
                .on_close(move |_, _, cx| {
                    let _ = on_close.update(cx, |app, cx| app.cancel_unsaved(cx));
                })
        });
    }

    /// Cancel the pending "discard unsaved changes?" confirmation.
    pub(super) fn cancel_unsaved(&mut self, cx: &mut Context<'_, Self>) {
        self.unsaved_confirm = None;
        cx.notify();
    }

    /// The user confirmed discarding unsaved changes: run the deferred action.
    pub(super) fn confirm_unsaved(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(action) = self.unsaved_confirm.take() else {
            return;
        };
        self.run_pending_action(action, window, cx);
        cx.notify();
    }

    /// Whether any open tab has unsaved work (query/design edits or grid pending rows).
    pub(super) fn has_unsaved_changes(&self, cx: &App) -> bool {
        self.queries.iter().any(|tab| tab.is_dirty())
            || self.designs.iter().any(|design| design.read(cx).dirty)
            || self.grids.iter().any(|grid| {
                let grid = grid.read(cx);
                !grid.state.edits.is_empty() || !grid.inserts.is_empty()
            })
    }

    /// Whether one connection has unsaved work (its grids/designers or bound query tabs).
    pub(super) fn connection_has_unsaved(&self, index: usize, cx: &App) -> bool {
        let Some(connection) = self.connection_arc(index) else {
            return false;
        };
        self.grids.iter().any(|grid| {
            let grid = grid.read(cx);
            Arc::ptr_eq(&grid.state.connection, &connection)
                && (!grid.state.edits.is_empty() || !grid.inserts.is_empty())
        }) || self.designs.iter().any(|design| {
            let design = design.read(cx);
            Arc::ptr_eq(&design.connection, &connection) && design.dirty
        }) || self
            .queries
            .iter()
            .any(|tab| tab.connection_index == Some(index) && tab.is_dirty())
    }

    /// The main window's close guard, shared by the OS close path (`WM_CLOSE` / the macOS close
    /// button) and the Linux title-bar button. Returns whether the window may close; unsaved work
    /// raises the confirmation and keeps the window open.
    pub(crate) fn should_close_main_window(&mut self, cx: &mut Context<'_, Self>) -> bool {
        if self.has_unsaved_changes(cx) {
            self.unsaved_confirm = Some(PendingAction::Quit);
            cx.notify();
            return false;
        }
        true
    }

    /// Ask before closing the main window when there is unsaved work.
    pub(super) fn request_quit(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.should_close_main_window(cx) {
            self.persist_main_window_close(Some(window));
            window.remove_window();
        }
    }

    /// The main window, once its first frame has recorded `main_window_id`.
    fn main_window_handle(&self, cx: &App) -> Option<gpui::AnyWindowHandle> {
        let id = self.main_window_id?;
        cx.windows()
            .into_iter()
            .find(|handle| handle.window_id() == id)
    }

    /// ⌘Q, and ⌘W with no tab open: close the main window through the same unsaved-work guard as
    /// the close button. The window is removed after this update, because closing it re-enters
    /// `AppView` from the window-closed observer.
    pub(super) fn request_quit_shortcut(&mut self, cx: &mut Context<'_, Self>) {
        let Some(handle) = self.main_window_handle(cx) else {
            return;
        };
        if !self.should_close_main_window(cx) {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.activate_window());
            });
            return;
        }
        self.persist_main_window_close(None);
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        });
    }

    /// ⌘W while a child window is in front: close that window. The transfer window keeps its
    /// unsaved-configuration confirmation; every other child window closes the way its OS close
    /// button does.
    #[cfg(target_os = "macos")]
    pub(super) fn close_front_child_window(
        &mut self,
        handle: gpui::AnyWindowHandle,
        cx: &mut Context<'_, Self>,
    ) {
        let sync_front = self
            .sync_window
            .as_ref()
            .is_some_and(|window| window.window_id() == handle.window_id());
        if sync_front && !self.sync_close_allowed(cx) {
            return;
        }
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        });
    }

    /// Run the action a pending confirmation was guarding.
    fn run_pending_action(
        &mut self,
        action: PendingAction,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        match action {
            PendingAction::Quit => {
                self.persist_main_window_close(Some(window));
                window.remove_window();
            }
            PendingAction::Disconnect { index } => self.disconnect(index, cx),
            PendingAction::DisconnectMany { indexes } => self.disconnect_many(indexes, cx),
            PendingAction::CloseQuery { index } => self.close_query_now(index, cx),
            PendingAction::CloseDesign { index } => self.close_design_now(index, cx),
            PendingAction::CloseAllTabs => self.close_all_tabs_now(cx),
            PendingAction::CloseOtherTabs { keep } => self.close_other_tabs_now(keep, cx),
            PendingAction::CloseRightTabs { keep } => self.close_tabs_to_right_now(keep, cx),
            PendingAction::GridDiscard { grid_id, nav } => {
                let target = self
                    .grids
                    .iter()
                    .find(|grid| grid.read(cx).state.id == grid_id)
                    .cloned();
                if let Some(grid) = target {
                    grid.update(cx, |grid, cx| grid.run_grid_nav(nav, cx));
                }
            }
        }
    }

    /// Hand queued notifications to `Root`. Called every render, which owns the window.
    pub(super) fn flush_toasts(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.pending_toasts.is_empty() && self.refresh_toasts.is_empty() {
            return;
        }
        let mut notes: Vec<(ToastKind, String, bool)> = self
            .pending_toasts
            .drain(..)
            .map(|(kind, message)| (kind, message, false))
            .chain(
                self.refresh_toasts
                    .drain(..)
                    .map(|(kind, message)| (kind, message, true)),
            )
            .collect();
        for (kind, message, refresh) in notes.drain(..) {
            let mut notification = match kind {
                ToastKind::Success => {
                    gpui_kit::component::notification::Notification::success(message)
                }
                ToastKind::Info => gpui_kit::component::notification::Notification::info(message),
                ToastKind::Error => gpui_kit::component::notification::Notification::error(message),
            };
            if refresh {
                notification = notification.id::<RefreshToast>();
            }
            window.push_notification(notification, cx);
        }
    }

    /// Queue a transient notification and schedule a frame to deliver it.
    pub(super) fn toast(
        &mut self,
        kind: ToastKind,
        message: impl Into<String>,
        cx: &mut Context<'_, Self>,
    ) {
        self.pending_toasts.push((kind, message.into()));
        cx.notify();
    }

    /// Cover the content pane with a blocking loading card while a long operation runs. Callers
    /// must pair it with [`Self::end_busy`] on every completion path.
    pub(super) fn begin_busy(&mut self, message: impl Into<String>, cx: &mut Context<'_, Self>) {
        self.busy = Some(message.into());
        cx.notify();
    }

    /// Drop the content pane's busy card. A later operation's card is never cleared early
    /// because callers keep a long operation in flight to completion before starting another.
    pub(super) fn end_busy(&mut self, cx: &mut Context<'_, Self>) {
        if self.busy.take().is_some() {
            cx.notify();
        }
    }

    /// Queue refresh feedback. Unlike [`Self::toast`], these notifications share one id, so the
    /// latest refresh state replaces the one before it instead of stacking.
    pub(super) fn refresh_toast(
        &mut self,
        kind: ToastKind,
        message: impl Into<String>,
        cx: &mut Context<'_, Self>,
    ) {
        self.refresh_toasts.push((kind, message.into()));
        cx.notify();
    }

    /// Record a failed persistence, so it is not silently dropped.
    pub(super) fn warn_persist(
        &mut self,
        what: &str,
        error: impl std::fmt::Display,
        cx: &mut Context<'_, Self>,
    ) {
        let message = t!(
            "toast.persist_failed",
            what = what,
            error = error.to_string()
        )
        .to_string();
        self.toast(ToastKind::Error, message, cx);
    }

    fn open_password_prompt(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let Some((title, input)) = app.update(cx, |app, _| {
                app.password_prompt.as_ref().map(|prompt| {
                    let name = app
                        .connections
                        .get(prompt.index)
                        .map(|node| node.profile.name.clone())
                        .unwrap_or_default();
                    (
                        format!("{}: {}", t!("password.title"), name),
                        prompt.input.clone(),
                    )
                })
            }) else {
                return dialog.title(String::new());
            };
            let theme = app.read(cx).theme;
            let toggle = app.downgrade();
            let on_ok = app.downgrade();
            let on_cancel = app.downgrade();
            let on_close = app.downgrade();
            let footer_ok = app.downgrade();
            let footer_cancel = app.downgrade();
            let content_app = app.clone();

            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(title)
                .centered()
                .footer(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap_2()
                        .w_full()
                        .child(ui::button(
                            "password-cancel",
                            t!("form.cancel").to_string(),
                            ButtonKind::Normal,
                            theme,
                            move |_event, _window, cx| {
                                let _ = footer_cancel.update(cx, |app, cx| {
                                    app.password_prompt = None;
                                    cx.notify();
                                });
                            },
                        ))
                        .child(ui::button(
                            "password-ok",
                            t!("form.ok").to_string(),
                            ButtonKind::Default,
                            theme,
                            move |_event, _window, cx| {
                                let _ = footer_ok.update(cx, |app, cx| app.submit_password(cx));
                            },
                        )),
                )
                .content(move |content, window, cx| {
                    let (save_password, theme) = content_app.update(cx, |app, _| {
                        let save = app
                            .password_prompt
                            .as_ref()
                            .map(|prompt| prompt.save_password)
                            .unwrap_or(false);
                        (save, app.theme)
                    });
                    let focus_now = content_app
                        .update(cx, |app, _cx| take_dialog_focus(&mut app.dialog_focus_done));
                    if focus_now {
                        let handle = input.read(cx).focus_handle();
                        window.focus(&handle, cx);
                    }
                    let toggle = toggle.clone();
                    content.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(div().h(px(28.0)).child(input.clone()))
                            .child(
                                div()
                                    .id("password-save")
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .cursor_pointer()
                                    .on_click(move |_event, _window, cx| {
                                        let _ = toggle.update(cx, |app, cx| {
                                            if let Some(prompt) = app.password_prompt.as_mut() {
                                                prompt.save_password = !prompt.save_password;
                                            }
                                            cx.notify();
                                        });
                                    })
                                    .child(checkbox_box(save_password, theme))
                                    .child(t!("form.save_password").to_string()),
                            ),
                    )
                })
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t!("form.ok").to_string())
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let _ = on_ok.update(cx, |app, cx| app.submit_password(cx));
                            true
                        })
                        .on_cancel(move |_, _, cx| {
                            let _ = on_cancel.update(cx, |app, cx| {
                                app.password_prompt = None;
                                cx.notify();
                            });
                            true
                        }),
                )
                .on_close(move |_, _, cx| {
                    let _ = on_close.update(cx, |app, cx| {
                        app.password_prompt = None;
                        cx.notify();
                    });
                })
        });
    }

    /// Opens the "save query" dialog as a `Root`-managed modal. The dialog body reads its state
    /// back from `AppView` each frame, so the name field and location picker stay live.
    fn open_save_query_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let (title, footer) = app.update(cx, |app, cx| {
                (
                    t!("query.save_title").to_string(),
                    app.save_query_dialog_footer(cx).into_any_element(),
                )
            });
            let on_close = app.downgrade();
            let ok_app = app.downgrade();
            let cancel_app = app.downgrade();
            let content_app = app.clone();
            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(title)
                .w(px(460.0))
                .centered()
                .content(move |content, window, cx| {
                    let body = content_app.update(cx, |app, cx| {
                        app.save_query_dialog_body(cx).into_any_element()
                    });
                    if content_app
                        .update(cx, |app, _cx| take_dialog_focus(&mut app.dialog_focus_done))
                        && let Some(input) = content_app.read(cx).query_name_input.clone()
                    {
                        input.update(cx, |input, cx| input.focus_state(window, cx));
                    }
                    content.child(body)
                })
                .footer(footer)
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t!("form.ok").to_string())
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let _ = ok_app.update(cx, |app, cx| app.submit_save_query(cx));
                            false
                        })
                        .on_cancel(move |_, _, cx| {
                            let _ = cancel_app.update(cx, |app, cx| app.cancel_save_query(cx));
                            true
                        }),
                )
                .on_close(move |_, _, cx| {
                    let _ = on_close.update(cx, |app, cx| app.cancel_save_query(cx));
                })
        });
    }

    fn open_workspace_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let (title, theme) = {
                let app = app.read(cx);
                let editing = app
                    .workspace_dialog
                    .as_ref()
                    .is_some_and(|state| state.edit_id.is_some());
                let title = if editing {
                    t!("workspace.edit_title").to_string()
                } else {
                    t!("workspace.new_title").to_string()
                };
                (title, app.theme)
            };
            let footer_ok = app.downgrade();
            let footer_cancel = app.downgrade();
            let close_app = app.downgrade();
            let cancel_app = app.downgrade();
            let ok_app = app.downgrade();
            let body_app = app.clone();
            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(title)
                .w(px(460.0))
                .centered()
                .content(move |content, window, cx| {
                    let body = body_app.update(cx, |app, cx| {
                        app.workspace_dialog_body(cx).into_any_element()
                    });
                    if body_app.update(cx, |app, _cx| take_dialog_focus(&mut app.dialog_focus_done))
                        && let Some(input) = body_app.read(cx).workspace_name_input.clone()
                    {
                        input.update(cx, |input, cx| input.focus_state(window, cx));
                    }
                    // The SSH fields make it taller than a small window.
                    let height = (window.viewport_size().height - px(180.0)).max(px(200.0));
                    content.child(
                        div()
                            .id("workspace-dialog-body")
                            .max_h(height)
                            .overflow_y_scroll()
                            .child(body),
                    )
                })
                .footer(
                    dialog_footer()
                        .child(ui::dialog_button(
                            "workspace-cancel",
                            t!("form.cancel").to_string(),
                            false,
                            theme,
                            move |_, _, cx| {
                                let _ = footer_cancel
                                    .update(cx, |app, cx| app.cancel_workspace_dialog(cx));
                            },
                        ))
                        .child(ui::dialog_button(
                            "workspace-ok",
                            t!("form.ok").to_string(),
                            true,
                            theme,
                            move |_, _, cx| {
                                let _ =
                                    footer_ok.update(cx, |app, cx| app.save_workspace_dialog(cx));
                            },
                        )),
                )
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t!("form.ok").to_string())
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let _ = ok_app.update(cx, |app, cx| app.save_workspace_dialog(cx));
                            false
                        })
                        .on_cancel(move |_, _, cx| {
                            let _ =
                                cancel_app.update(cx, |app, cx| app.cancel_workspace_dialog(cx));
                            true
                        }),
                )
                .on_close(move |_, _, cx| {
                    let _ = close_app.update(cx, |app, cx| app.cancel_workspace_dialog(cx));
                })
        });
    }

    fn open_workspace_manager_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let theme = app.read(cx).theme;
            let body_app = app.clone();
            let new_app = app.downgrade();
            let cancel_app = app.downgrade();
            let close_app = app.downgrade();
            let footer_new = app.downgrade();
            let footer_close = app.downgrade();
            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(t!("workspace.manage_title").to_string())
                .w(px(460.0))
                .centered()
                .content(move |content, _window, cx| {
                    let rows = body_app.update(cx, |app, cx| {
                        let mut list = div()
                            .id("workspace-manager-list")
                            .flex()
                            .flex_col()
                            .gap_1()
                            .p_3()
                            .max_h(px(320.0))
                            .overflow_y_scroll();
                        if app.workspaces.workspaces.is_empty() {
                            list = list.child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(theme.text_muted))
                                    .child(t!("workspace.none").to_string()),
                            );
                        }
                        let items = app
                            .workspaces
                            .workspaces
                            .iter()
                            .map(|workspace| {
                                (
                                    workspace.id.clone(),
                                    workspace.name.clone(),
                                    workspace.connection_ids.len(),
                                )
                            })
                            .collect::<Vec<_>>();
                        for (id, name, count) in items {
                            let edit_id = id.clone();
                            list = list.child(
                                div()
                                    .id(SharedString::from(format!("workspace-manager-{id}")))
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .w_full()
                                    .px_2()
                                    .py_2()
                                    .rounded(px(4.0))
                                    .hover(|style| style.bg(rgb(theme.tree_hover_bg)))
                                    .child(
                                        div()
                                            .flex_1()
                                            .flex()
                                            .flex_col()
                                            .child(div().text_size(px(12.0)).child(name))
                                            .child(
                                                div()
                                                    .text_size(px(10.0))
                                                    .text_color(rgb(theme.text_muted))
                                                    .child(
                                                        t!(
                                                            "workspace.connection_count",
                                                            count = count
                                                        )
                                                        .to_string(),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("workspace-edit-{id}")))
                                            .px_2()
                                            .py_1()
                                            .cursor_pointer()
                                            .text_size(px(11.0))
                                            .child(t!("workspace.edit").to_string())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.begin_workspace_edit(&edit_id, cx)
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "workspace-delete-{id}"
                                            )))
                                            .px_2()
                                            .py_1()
                                            .cursor_pointer()
                                            .text_size(px(11.0))
                                            .text_color(rgb(theme.danger))
                                            .child(t!("workspace.delete").to_string())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.request_workspace_delete(&id, cx)
                                            })),
                                    ),
                            );
                        }
                        list.into_any_element()
                    });
                    content.child(rows)
                })
                .on_close(move |_, _, cx| {
                    let _ = close_app.update(cx, |app, cx| app.close_workspace_manager(cx));
                })
                .footer(
                    dialog_footer()
                        .child(ui::dialog_button(
                            "workspace-manager-close",
                            t!("common.close").to_string(),
                            false,
                            theme,
                            move |_, _, cx| {
                                let _ = footer_close
                                    .update(cx, |app, cx| app.close_workspace_manager(cx));
                            },
                        ))
                        .child(ui::dialog_button(
                            "workspace-manager-new",
                            t!("workspace.new").to_string(),
                            true,
                            theme,
                            move |_, _, cx| {
                                let _ =
                                    footer_new.update(cx, |app, cx| app.begin_workspace_create(cx));
                            },
                        )),
                )
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t!("workspace.new").to_string())
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let _ = new_app.update(cx, |app, cx| app.begin_workspace_create(cx));
                            false
                        })
                        .on_cancel(move |_, _, cx| {
                            let _ =
                                cancel_app.update(cx, |app, cx| app.close_workspace_manager(cx));
                            true
                        }),
                )
        });
    }

    fn open_workspace_delete_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let (name, theme) = app.update(cx, |app, _cx| {
                (
                    app.workspace_delete_confirm
                        .as_ref()
                        .map(|confirm| confirm.name.clone())
                        .unwrap_or_default(),
                    app.theme,
                )
            });
            let confirm_app = app.downgrade();
            let cancel_app = app.downgrade();
            let close_app = app.downgrade();
            let content_app = app.clone();
            let footer_ok = app.downgrade();
            let footer_cancel = app.downgrade();
            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(t!("workspace.delete_title").to_string())
                .w(px(440.0))
                .centered()
                .content(move |content, _window, cx| {
                    let mut body = div().flex().flex_col().gap_3().p_4().child(
                        div().text_size(px(12.0)).child(
                            t!("workspace.delete_keep_connections", name = name.clone())
                                .to_string(),
                        ),
                    );
                    if let Some(confirm) = content_app.read(cx).workspace_delete_confirm.as_ref() {
                        let enabled = confirm.delete_scripts;
                        let click_app = content_app.downgrade();
                        body = body.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .cursor_pointer()
                                .child(ui::checkbox_box(enabled, theme))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .child(t!("workspace.delete_scripts").to_string()),
                                )
                                .on_mouse_down(MouseButton::Left, move |_event, _window, cx| {
                                    let _ = click_app.update(cx, |app, cx| {
                                        app.toggle_workspace_delete_scripts(cx)
                                    });
                                }),
                        );
                    }
                    content.child(body)
                })
                .footer(
                    dialog_footer()
                        .child(ui::dialog_button(
                            "workspace-delete-cancel",
                            t!("form.cancel").to_string(),
                            false,
                            theme,
                            move |_, _, cx| {
                                let _ = footer_cancel
                                    .update(cx, |app, cx| app.cancel_workspace_delete(cx));
                            },
                        ))
                        .child(ui::dialog_button(
                            "workspace-delete-ok",
                            t!("workspace.delete").to_string(),
                            true,
                            theme,
                            move |_, _, cx| {
                                let _ = footer_ok
                                    .update(cx, |app, cx| app.confirm_workspace_delete(cx));
                            },
                        )),
                )
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t!("workspace.delete").to_string())
                        .ok_variant(ButtonVariant::Danger)
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let _ =
                                confirm_app.update(cx, |app, cx| app.confirm_workspace_delete(cx));
                            true
                        })
                        .on_cancel(move |_, _, cx| {
                            let _ =
                                cancel_app.update(cx, |app, cx| app.cancel_workspace_delete(cx));
                            true
                        }),
                )
                .on_close(move |_, _, cx| {
                    let _ = close_app.update(cx, |app, cx| app.cancel_workspace_delete(cx));
                })
        });
    }

    fn workspace_dialog_body(&mut self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        if self.workspace_name_input.is_none() {
            let weak = cx.weak_entity();
            let initial = self
                .workspace_dialog
                .as_ref()
                .map(|state| state.name.clone())
                .unwrap_or_default();
            self.workspace_name_input = Some(cx.new(move |cx| {
                TextInput::new(
                    theme,
                    initial,
                    TextInputOptions {
                        placeholder: t!("workspace.name_placeholder").to_string().into(),
                        clearable: true,
                        ..Default::default()
                    },
                    cx,
                )
                .on_change(Rc::new(move |value, _window, cx| {
                    let _ =
                        weak.update(cx, |app, cx| app.set_workspace_name(value.to_string(), cx));
                }))
            }));
        }
        if self.workspace_search_input.is_none() {
            let weak = cx.weak_entity();
            self.workspace_search_input = Some(cx.new(|cx| {
                TextInput::new(
                    theme,
                    "",
                    TextInputOptions {
                        placeholder: t!("workspace.search_connections").to_string().into(),
                        icon: Some("icons/search.svg"),
                        clearable: true,
                        ..Default::default()
                    },
                    cx,
                )
                .on_change(Rc::new(move |value, _window, cx| {
                    let _ = weak.update(cx, |app, cx| {
                        app.set_workspace_search(value.to_string(), cx)
                    });
                }))
            }));
        }
        if self.workspace_ssh_inputs.is_none()
            && let Some(ssh) = self
                .workspace_dialog
                .as_ref()
                .map(|state| state.ssh.clone())
        {
            self.workspace_ssh_inputs =
                Some(self.remote_inputs(connection_form::RemoteOwner::Workspace, ssh, cx));
        }
        let Some(state) = self.workspace_dialog.as_ref() else {
            return div().into_any_element();
        };
        let ssh_on = state.ssh.enabled;
        let mut ssh = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .id("workspace-ssh")
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .child(ui::checkbox_box(ssh_on, theme))
                    .child(t!("workspace.ssh_enable").to_string())
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_workspace_ssh(cx))),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(theme.text_muted))
                    .child(t!("workspace.ssh_hint").to_string()),
            );
        if ssh_on && let Some(inputs) = self.workspace_ssh_inputs.as_ref() {
            ssh = ssh.child(self.remote_fields(
                connection_form::RemoteOwner::Workspace,
                inputs,
                state.ssh_host_missing,
                None,
                cx,
            ));
        }
        let search = state.search.to_lowercase();
        let selected = state.connection_ids.clone();
        let connections = self
            .connections
            .iter()
            .filter(|connection| {
                search.is_empty() || connection.profile.name.to_lowercase().contains(&search)
            })
            .map(|connection| {
                (
                    connection.profile.id.clone(),
                    connection.profile.name.clone(),
                )
            })
            .collect::<Vec<_>>();
        let mut list = div()
            .id("workspace-connections")
            .flex()
            .flex_col()
            .gap_1()
            .max_h(px(if ssh_on { 140.0 } else { 260.0 }))
            .overflow_y_scroll();
        for (id, name) in connections {
            let checked = selected.contains(&id);
            let click_id = id.clone();
            list = list.child(
                div()
                    .id(SharedString::from(format!("workspace-connection-{id}")))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded(px(4.0))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.tree_hover_bg)))
                    .child(ui::checkbox_box(checked, theme))
                    .child(div().flex_1().text_size(px(12.0)).child(name))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_workspace_connection(&click_id, cx)
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .child(t!("workspace.name_label").to_string()),
                    )
                    .child(
                        div().w_full().h(px(28.0)).child(
                            self.workspace_name_input
                                .clone()
                                .expect("workspace name input"),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .child(t!("workspace.connections_label").to_string()),
                    )
                    .child(
                        div().w_full().h(px(28.0)).child(
                            self.workspace_search_input
                                .clone()
                                .expect("workspace search input"),
                        ),
                    )
                    .child(list)
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(theme.text_muted))
                            .child(t!("workspace.connection_help").to_string()),
                    ),
            )
            .child(ssh)
            .into_any_element()
    }

    fn save_query_dialog_body(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let Some(dialog) = self.save_query_dialog.as_ref() else {
            return div().into_any_element();
        };

        let mut name_row = div().flex().flex_col().gap_1().child(
            div()
                .text_size(px(12.0))
                .child(t!("query.enter_name").to_string()),
        );
        if let Some(input) = self.query_name_input.as_ref() {
            name_row = name_row.child(div().w_full().h(px(26.0)).child(input.clone()));
        }

        let mut body = div().flex().flex_col().gap_3().p_4().child(name_row);
        if let Some(group_id) = dialog.group_id {
            let group_name = groups::find_group(&self.tree_layout, group_id)
                .map(|group| group.name.clone())
                .unwrap_or_default();
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .child(t!("query.batch.group").to_string()),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(26.0))
                            .px_2()
                            .flex()
                            .items_center()
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(rgb(theme.border))
                            .bg(rgb(theme.input_bg))
                            .text_size(px(12.0))
                            .text_color(rgb(theme.text))
                            .child(div().min_w(px(0.0)).truncate().child(group_name)),
                    ),
            );
        } else {
            if let Some(workspace_id) = dialog.workspace_id.as_deref() {
                let workspace_name = self
                    .workspaces
                    .workspaces
                    .iter()
                    .find(|workspace| workspace.id == workspace_id)
                    .map(|workspace| workspace.name.clone())
                    .unwrap_or_default();
                let regular = cx.listener(|this, _event, _window, cx| {
                    this.set_save_query_workspace(None, cx);
                });
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_size(px(12.0)).child(format!(
                            "{}: {workspace_name}",
                            t!("workspace.save_location")
                        )))
                        .child(
                            div()
                                .id("query-save-regular-location")
                                .cursor_pointer()
                                .text_size(px(12.0))
                                .text_color(rgb(theme.brand))
                                .child(t!("workspace.save_regular").to_string())
                                .on_click(regular),
                        ),
                );
            } else if let Some(workspace) = self.active_workspace() {
                let workspace_id = workspace.id.clone();
                let workspace_name = workspace.name.clone();
                let choose = cx.listener(move |this, _event, _window, cx| {
                    this.set_save_query_workspace(Some(workspace_id.clone()), cx);
                });
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.0))
                                .child(t!("workspace.save_location").to_string()),
                        )
                        .child(
                            div()
                                .id("query-save-workspace-location")
                                .cursor_pointer()
                                .text_size(px(12.0))
                                .text_color(rgb(theme.brand))
                                .child(
                                    t!("workspace.save_workspace", name = workspace_name)
                                        .to_string(),
                                )
                                .on_click(choose),
                        ),
                );
            }
            let mut connection = div().flex().flex_col().gap_1().child(
                div()
                    .text_size(px(12.0))
                    .child(t!("info.connection").to_string()),
            );
            if dialog.workspace_id.is_none()
                && let Some(combo) = self.save_connection_combo.as_ref()
            {
                connection = connection.child(div().w_full().child(combo.clone()));
            }
            let mut schema = div().flex().flex_col().gap_1().child(
                div()
                    .text_size(px(12.0))
                    .child(t!("query.schema").to_string()),
            );
            if dialog.workspace_id.is_none()
                && let Some(combo) = self.save_database_combo.as_ref()
            {
                schema = schema.child(div().w_full().child(combo.clone()));
            }
            if dialog.workspace_id.is_none() {
                body = body.child(connection).child(schema);
            }
            if dialog.workspace_id.is_none()
                && dialog
                    .connection_index
                    .is_some_and(|index| self.driver_supports(index, DriverCapability::Schemas))
                && let Some(combo) = self.save_schema_combo.as_ref()
            {
                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(12.0))
                                .child(t!("query.column.schema").to_string()),
                        )
                        .child(div().w_full().child(combo.clone())),
                );
            }
        }
        let destination = if let Some(group_id) = dialog.group_id {
            self.config.group_query_file_path(group_id, &dialog.name)
        } else if let Some(workspace_id) = dialog.workspace_id.as_deref() {
            self.config
                .workspace_query_file_path(workspace_id, &dialog.name)
        } else if let Some(connection_index) = dialog.connection_index
            && let Some(connection) = self.connections.get(connection_index)
        {
            self.config.query_file_path(
                &connection.profile.id,
                &dialog.database,
                dialog.schema.as_deref(),
                &dialog.name,
            )
        } else {
            self.config.queries_dir()
        };
        body = body.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .text_size(px(11.0))
                        .text_color(rgb(theme.text_muted))
                        .child(destination.display().to_string()),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(rgb(theme.brand))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.choose_queries_dir(cx)),
                        )
                        .child(t!("query.folder.change").to_string()),
                ),
        );
        if let Some(error) = dialog.error.as_ref() {
            body = body.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.danger))
                    .child(error.clone()),
            );
        }
        body.into_any_element()
    }

    fn save_query_dialog_footer(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .w_full()
            .gap_2()
            .h(px(46.0))
            .child(self.dialog_button(
                "save-query-cancel",
                t!("form.cancel").to_string(),
                false,
                cx.listener(|this, _event, _window, cx| this.cancel_save_query(cx)),
            ))
            .child(self.dialog_button(
                "save-query-ok",
                t!("form.ok").to_string(),
                true,
                cx.listener(|this, _event, _window, cx| this.submit_save_query(cx)),
            ))
    }

    /// Opens the "new table" name prompt for a designer. `initial` pre-fills the field (e.g. after
    /// a failed create so the retry keeps the name).
    pub(super) fn open_create_table_dialog(
        &mut self,
        design_id: u64,
        initial: String,
        cx: &mut Context<'_, Self>,
    ) {
        let weak = cx.weak_entity();
        let input = make_create_table_input(self.theme, initial.clone(), &weak, cx);
        self.create_table_input = Some(input);
        self.create_table_dialog = Some(CreateTableDialog {
            design_id,
            name: initial,
            error: None,
        });
        cx.notify();
    }

    /// Set up the Redis 新建键 modal and build its fields. `group` pre-fills the name field when
    /// the dialog was opened from a namespace folder.
    pub(super) fn start_new_key_dialog(
        &mut self,
        connection_index: usize,
        database_index: usize,
        group: Option<String>,
        cx: &mut Context<'_, Self>,
    ) {
        let theme = self.theme;
        let weak = cx.weak_entity();
        let name = group.unwrap_or_default();
        self.new_key_dialog = Some(NewKeyDialog {
            connection_index,
            database_index,
            name: name.clone(),
            kind: "string".to_string(),
            ttl: String::new(),
            value: String::new(),
            field: String::new(),
            score: String::new(),
            error: None,
            saving: false,
        });

        let name_weak = weak.clone();
        let submit_weak = weak.clone();
        let cancel_weak = weak.clone();
        self.new_key_name_input = Some(cx.new(|cx| {
            TextInput::new(theme, name, TextInputOptions::default(), cx)
                .on_change(Rc::new(move |text, _window, cx| {
                    let _ = name_weak.update(cx, |app, cx| {
                        if let Some(dialog) = app.new_key_dialog.as_mut() {
                            dialog.name = text.to_string();
                            dialog.error = None;
                        }
                        cx.notify();
                    });
                }))
                .on_submit(Rc::new(move |_window, cx| {
                    let _ = submit_weak.update(cx, |app, cx| app.submit_new_key(cx));
                }))
                .on_cancel(Rc::new(move |_window, cx| {
                    let _ = cancel_weak.update(cx, |app, cx| app.cancel_new_key(cx));
                }))
        }));

        let ttl_weak = weak.clone();
        self.new_key_ttl_input = Some(cx.new(|cx| {
            TextInput::new(
                theme,
                "",
                TextInputOptions {
                    placeholder: "-1".into(),
                    accepts: Some(Rc::new(|ch: char| ch.is_ascii_digit() || ch == '-')),
                    ..Default::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = ttl_weak.update(cx, |app, cx| {
                    if let Some(dialog) = app.new_key_dialog.as_mut() {
                        dialog.ttl = text.to_string();
                        dialog.error = None;
                    }
                    cx.notify();
                });
            }))
        }));

        let kinds = ["string", "hash", "list", "set", "zset", "stream"];
        let options: Vec<ComboOption> =
            kinds.iter().map(|kind| ComboOption::plain(*kind)).collect();
        let type_weak = weak.clone();
        self.new_key_type_combo = Some(cx.new(|cx| {
            ComboBox::new(theme, options, "string".to_string(), 180.0, cx)
                .field_width(180.0)
                .on_select(Rc::new(move |value, _window, cx| {
                    let _ = type_weak.update(cx, |app, cx| {
                        if let Some(dialog) = app.new_key_dialog.as_mut() {
                            dialog.kind = value.to_string();
                            dialog.error = None;
                        }
                        cx.notify();
                    });
                }))
        }));

        let value_weak = weak.clone();
        let value_submit = weak.clone();
        let value_cancel = weak.clone();
        self.new_key_value_input = Some(cx.new(|cx| {
            TextInput::new(theme, "", TextInputOptions::default(), cx)
                .on_change(Rc::new(move |text, _window, cx| {
                    let _ = value_weak.update(cx, |app, cx| {
                        if let Some(dialog) = app.new_key_dialog.as_mut() {
                            dialog.value = text.to_string();
                            dialog.error = None;
                        }
                        cx.notify();
                    });
                }))
                .on_submit(Rc::new(move |_window, cx| {
                    let _ = value_submit.update(cx, |app, cx| app.submit_new_key(cx));
                }))
                .on_cancel(Rc::new(move |_window, cx| {
                    let _ = value_cancel.update(cx, |app, cx| app.cancel_new_key(cx));
                }))
        }));

        let field_weak = weak.clone();
        self.new_key_field_input = Some(cx.new(|cx| {
            TextInput::new(theme, "", TextInputOptions::default(), cx).on_change(Rc::new(
                move |text, _window, cx| {
                    let _ = field_weak.update(cx, |app, cx| {
                        if let Some(dialog) = app.new_key_dialog.as_mut() {
                            dialog.field = text.to_string();
                            dialog.error = None;
                        }
                        cx.notify();
                    });
                },
            ))
        }));

        let score_weak = weak.clone();
        let score_submit = weak.clone();
        self.new_key_score_input = Some(cx.new(|cx| {
            TextInput::new(
                theme,
                "",
                TextInputOptions {
                    placeholder: "1".into(),
                    accepts: Some(Rc::new(|ch: char| {
                        ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.')
                    })),
                    ..Default::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = score_weak.update(cx, |app, cx| {
                    if let Some(dialog) = app.new_key_dialog.as_mut() {
                        dialog.score = text.to_string();
                        dialog.error = None;
                    }
                    cx.notify();
                });
            }))
            .on_submit(Rc::new(move |_window, cx| {
                let _ = score_submit.update(cx, |app, cx| app.submit_new_key(cx));
            }))
        }));
        cx.notify();
    }

    fn open_new_key_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let (title, footer) = app.update(cx, |app, cx| {
                (
                    t!("redis.key.new").to_string(),
                    app.new_key_dialog_footer(cx).into_any_element(),
                )
            });
            let content_app = app.clone();
            let ok_app = app.downgrade();
            let cancel_app = app.downgrade();
            let on_close = app.downgrade();
            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(title)
                .w(px(460.0))
                .centered()
                .content(move |content, window, cx| {
                    let body = content_app
                        .update(cx, |app, cx| app.new_key_dialog_body(cx).into_any_element());
                    if content_app
                        .update(cx, |app, _cx| take_dialog_focus(&mut app.dialog_focus_done))
                        && let Some(input) = content_app.read(cx).new_key_name_input.clone()
                    {
                        input.update(cx, |input, cx| input.focus_state(window, cx));
                    }
                    content.child(body)
                })
                .footer(footer)
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t!("redis.key.dialog.create").to_string())
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let _ = ok_app.update(cx, |app, cx| app.submit_new_key(cx));
                            false
                        })
                        .on_cancel(move |_, _, cx| {
                            let _ = cancel_app.update(cx, |app, cx| app.cancel_new_key(cx));
                            true
                        }),
                )
                .on_close(move |_, _, cx| {
                    let _ = on_close.update(cx, |app, cx| app.cancel_new_key(cx));
                })
        });
    }

    fn new_key_dialog_body(&self, _cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let Some(dialog) = self.new_key_dialog.as_ref() else {
            return div().into_any_element();
        };
        let field = |label: String, control: AnyElement| -> AnyElement {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(theme.text_muted))
                        .child(label),
                )
                .child(control)
                .into_any_element()
        };
        let mut body = div().flex().flex_col().gap_3().p_4();
        body = body.child(field(
            t!("redis.key.dialog.name").to_string(),
            self.new_key_name_input
                .clone()
                .map(|input| div().h(px(26.0)).child(input).into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
        ));
        body = body.child(
            div()
                .flex()
                .flex_row()
                .gap_3()
                .child(
                    div().flex_1().min_w(px(0.0)).child(field(
                        t!("redis.key.dialog.type").to_string(),
                        self.new_key_type_combo
                            .clone()
                            .map(|combo| combo.into_any_element())
                            .unwrap_or_else(|| div().into_any_element()),
                    )),
                )
                .child(
                    div().flex_1().min_w(px(0.0)).child(field(
                        t!("redis.key.dialog.ttl").to_string(),
                        self.new_key_ttl_input
                            .clone()
                            .map(|input| div().h(px(26.0)).child(input).into_any_element())
                            .unwrap_or_else(|| div().into_any_element()),
                    )),
                ),
        );
        // Which initial-entry fields a type takes: a hash/stream entry is a field plus a value, a
        // sorted set's entry is a member plus a score, a set gets one member and every other type
        // one value. All are plain single-line fields (Redis values are arbitrary text, so nothing
        // is pre-formatted).
        let text_input = |input: Option<Entity<TextInput>>| {
            input
                .map(|input| div().h(px(26.0)).child(input).into_any_element())
                .unwrap_or_else(|| div().into_any_element())
        };
        let pair =
            |left_label: String, left: AnyElement, right_label: String, right: AnyElement| {
                div()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .child(div().flex_1().min_w(px(0.0)).child(field(left_label, left)))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(field(right_label, right)),
                    )
                    .into_any_element()
            };
        body = body.child(match dialog.kind.as_str() {
            "hash" | "stream" => pair(
                t!("redis.key.field").to_string(),
                text_input(self.new_key_field_input.clone()),
                t!("redis.key.value").to_string(),
                text_input(self.new_key_value_input.clone()),
            ),
            "zset" => pair(
                t!("redis.key.member").to_string(),
                text_input(self.new_key_field_input.clone()),
                t!("redis.key.score").to_string(),
                text_input(self.new_key_score_input.clone()),
            ),
            "set" => field(
                t!("redis.key.member").to_string(),
                text_input(self.new_key_value_input.clone()),
            ),
            _ => field(
                t!("redis.key.dialog.value").to_string(),
                text_input(self.new_key_value_input.clone()),
            ),
        });
        if let Some(error) = dialog.error.as_ref() {
            body = body.child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(theme.danger))
                    .child(error.clone()),
            );
        }
        body.into_any_element()
    }

    fn new_key_dialog_footer(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .w_full()
            .gap_2()
            .h(px(46.0))
            .child(self.dialog_button(
                "new-key-cancel",
                t!("form.cancel").to_string(),
                false,
                cx.listener(|this, _event, _window, cx| this.cancel_new_key(cx)),
            ))
            .child(self.dialog_button(
                "new-key-create",
                t!("redis.key.dialog.create").to_string(),
                true,
                cx.listener(|this, _event, _window, cx| this.submit_new_key(cx)),
            ))
    }

    pub(super) fn cancel_new_key(&mut self, cx: &mut Context<'_, Self>) {
        self.new_key_dialog = None;
        self.new_key_name_input = None;
        self.new_key_ttl_input = None;
        self.new_key_type_combo = None;
        self.new_key_value_input = None;
        self.new_key_field_input = None;
        self.new_key_score_input = None;
        cx.notify();
    }

    pub(super) fn submit_new_key(&mut self, cx: &mut Context<'_, Self>) {
        let Some(dialog) = self.new_key_dialog.as_ref() else {
            return;
        };
        if dialog.saving {
            return;
        }
        let Some(connection) = self.connection_arc(dialog.connection_index) else {
            return;
        };
        let Some(database) = self.database_name(dialog.connection_index, dialog.database_index)
        else {
            return;
        };
        let name = dialog.name.trim().to_string();
        if name.is_empty() {
            self.new_key_dialog.as_mut().unwrap().error =
                Some(t!("redis.key.name_required").to_string());
            cx.notify();
            return;
        }
        let ttl = match parse_redis_ttl(&dialog.ttl) {
            Ok(ttl) => ttl,
            Err(error) => {
                self.new_key_dialog.as_mut().unwrap().error = Some(error);
                cx.notify();
                return;
            }
        };
        let kind = dialog.kind.clone();
        let value = dialog.value.clone();
        let field = dialog.field.trim().to_string();
        let score = dialog.score.trim().to_string();
        let values = match kind.as_str() {
            "string" => vec![("value".to_string(), Some(value))],
            "hash" => vec![
                ("field".to_string(), Some(non_empty(field, "field"))),
                ("value".to_string(), Some(value)),
            ],
            "list" | "set" => vec![("value".to_string(), Some(value))],
            "zset" => vec![
                ("member".to_string(), Some(non_empty(field, "item"))),
                ("score".to_string(), Some(non_empty(score, "1"))),
            ],
            "stream" => vec![
                ("field".to_string(), Some(non_empty(field, "field"))),
                ("value".to_string(), Some(value)),
            ],
            _ => Vec::new(),
        };
        let spec = rustgrid_core::ObjectCreate { kind, ttl, values };
        if let Some(dialog) = self.new_key_dialog.as_mut() {
            dialog.saving = true;
            dialog.error = None;
        }
        cx.notify();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move { connection.create_object(&database, &name, &spec).await })
                .await;
            let _ = this.update(cx, |app, cx| {
                let Some(dialog) = app.new_key_dialog.as_mut() else {
                    return;
                };
                dialog.saving = false;
                match result {
                    Ok(Ok(())) => {
                        let connection_index = dialog.connection_index;
                        let database_index = dialog.database_index;
                        app.new_key_dialog = None;
                        app.new_key_name_input = None;
                        app.new_key_ttl_input = None;
                        app.new_key_type_combo = None;
                        app.new_key_value_input = None;
                        app.new_key_field_input = None;
                        app.new_key_score_input = None;
                        app.reload_tables(connection_index, database_index, cx);
                        app.toast(ToastKind::Success, t!("redis.key.created").to_string(), cx);
                    }
                    Ok(Err(error)) => dialog.error = Some(error.to_string()),
                    Err(error) => dialog.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Set up the Redis 设置 TTL modal for `key`.
    pub(super) fn start_key_ttl_dialog(
        &mut self,
        connection_index: usize,
        database_index: usize,
        key: String,
        cx: &mut Context<'_, Self>,
    ) {
        let theme = self.theme;
        let current = self
            .connections
            .get(connection_index)
            .and_then(|node| match &node.databases {
                Loadable::Loaded(databases) => databases.get(database_index),
                _ => None,
            })
            .and_then(|database| match &database.table_statuses {
                Loadable::Loaded(statuses) => statuses
                    .iter()
                    .find(|(name, _)| name == &key)
                    .and_then(|(_, status)| status.ttl),
                _ => None,
            })
            .unwrap_or(-1);
        let initial = current.to_string();
        self.key_ttl_dialog = Some(KeyTtlDialog {
            connection_index,
            database_index,
            key,
            ttl: initial.clone(),
            error: None,
            saving: false,
        });
        let weak = cx.weak_entity();
        let change = weak.clone();
        let submit = weak.clone();
        let cancel = weak.clone();
        self.key_ttl_input = Some(cx.new(|cx| {
            TextInput::new(
                theme,
                initial,
                TextInputOptions {
                    accepts: Some(Rc::new(|ch: char| ch.is_ascii_digit() || ch == '-')),
                    ..Default::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = change.update(cx, |app, cx| {
                    if let Some(dialog) = app.key_ttl_dialog.as_mut() {
                        dialog.ttl = text.to_string();
                        dialog.error = None;
                    }
                    cx.notify();
                });
            }))
            .on_submit(Rc::new(move |_window, cx| {
                let _ = submit.update(cx, |app, cx| app.submit_key_ttl(cx));
            }))
            .on_cancel(Rc::new(move |_window, cx| {
                let _ = cancel.update(cx, |app, cx| app.cancel_key_ttl(cx));
            }))
        }));
        cx.notify();
    }

    fn open_key_ttl_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let (title, footer) = app.update(cx, |app, cx| {
                (
                    t!("redis.key.dialog.ttl_title").to_string(),
                    app.key_ttl_dialog_footer(cx).into_any_element(),
                )
            });
            let content_app = app.clone();
            let ok_app = app.downgrade();
            let cancel_app = app.downgrade();
            let on_close = app.downgrade();
            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(title)
                .w(px(340.0))
                .centered()
                .content(move |content, window, cx| {
                    let body = content_app
                        .update(cx, |app, cx| app.key_ttl_dialog_body(cx).into_any_element());
                    if content_app
                        .update(cx, |app, _cx| take_dialog_focus(&mut app.dialog_focus_done))
                        && let Some(input) = content_app.read(cx).key_ttl_input.clone()
                    {
                        input.update(cx, |input, cx| input.focus_state(window, cx));
                    }
                    content.child(body)
                })
                .footer(footer)
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t!("redis.key.dialog.apply").to_string())
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let _ = ok_app.update(cx, |app, cx| app.submit_key_ttl(cx));
                            false
                        })
                        .on_cancel(move |_, _, cx| {
                            let _ = cancel_app.update(cx, |app, cx| app.cancel_key_ttl(cx));
                            true
                        }),
                )
                .on_close(move |_, _, cx| {
                    let _ = on_close.update(cx, |app, cx| app.cancel_key_ttl(cx));
                })
        });
    }

    fn key_ttl_dialog_body(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let Some(dialog) = self.key_ttl_dialog.as_ref() else {
            return div().into_any_element();
        };
        let mut body = div().flex().flex_col().gap_3().p_4();
        body = body.child(
            div()
                .text_size(px(12.0))
                .font_family("Consolas")
                .text_color(rgb(theme.text_muted))
                .child(dialog.key.clone()),
        );
        if let Some(input) = self.key_ttl_input.as_ref() {
            body = body.child(div().w_full().h(px(26.0)).child(input.clone()));
        }
        let quick = |label: String, value: &'static str| {
            let weak = cx.weak_entity();
            div()
                .id(SharedString::from(format!("key-ttl-quick-{value}")))
                .px_2()
                .py_0p5()
                .rounded_sm()
                .cursor_pointer()
                .text_size(px(11.5))
                .bg(rgb(theme.button_bg))
                .border_1()
                .border_color(rgb(theme.button_border))
                .hover(move |style| style.bg(rgb(theme.button_hover_bg)))
                .on_click(move |_event, _window, cx| {
                    let _ = weak.update(cx, |app, cx| {
                        if let Some(dialog) = app.key_ttl_dialog.as_mut() {
                            dialog.ttl = value.to_string();
                        }
                        if let Some(input) = app.key_ttl_input.clone() {
                            input.update(cx, |input, cx| input.set_text(value, cx));
                        }
                        cx.notify();
                    });
                })
                .child(label)
        };
        body = body.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(quick(t!("redis.key.dialog.forever").to_string(), "-1"))
                .child(quick(t!("redis.key.dialog.minute").to_string(), "60"))
                .child(quick(t!("redis.key.dialog.hour").to_string(), "3600")),
        );
        if let Some(error) = dialog.error.as_ref() {
            body = body.child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(theme.danger))
                    .child(error.clone()),
            );
        }
        body.into_any_element()
    }

    fn key_ttl_dialog_footer(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .w_full()
            .gap_2()
            .h(px(46.0))
            .child(self.dialog_button(
                "key-ttl-cancel",
                t!("form.cancel").to_string(),
                false,
                cx.listener(|this, _event, _window, cx| this.cancel_key_ttl(cx)),
            ))
            .child(self.dialog_button(
                "key-ttl-apply",
                t!("redis.key.dialog.apply").to_string(),
                true,
                cx.listener(|this, _event, _window, cx| this.submit_key_ttl(cx)),
            ))
    }

    pub(super) fn cancel_key_ttl(&mut self, cx: &mut Context<'_, Self>) {
        self.key_ttl_dialog = None;
        self.key_ttl_input = None;
        cx.notify();
    }

    pub(super) fn submit_key_ttl(&mut self, cx: &mut Context<'_, Self>) {
        let Some(dialog) = self.key_ttl_dialog.as_ref() else {
            return;
        };
        if dialog.saving {
            return;
        }
        let Some(connection) = self.connection_arc(dialog.connection_index) else {
            return;
        };
        let Some(database) = self.database_name(dialog.connection_index, dialog.database_index)
        else {
            return;
        };
        let ttl = match parse_redis_ttl(&dialog.ttl) {
            Ok(ttl) => ttl,
            Err(error) => {
                self.key_ttl_dialog.as_mut().unwrap().error = Some(error);
                cx.notify();
                return;
            }
        };
        let key = dialog.key.clone();
        let connection_index = dialog.connection_index;
        let database_index = dialog.database_index;
        let status_database = database.clone();
        if let Some(dialog) = self.key_ttl_dialog.as_mut() {
            dialog.saving = true;
            dialog.error = None;
        }
        cx.notify();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move { connection.set_object_ttl(&database, &key, ttl).await })
                .await;
            let _ = this.update(cx, |app, cx| {
                let Some(dialog) = app.key_ttl_dialog.as_mut() else {
                    return;
                };
                dialog.saving = false;
                match result {
                    Ok(Ok(())) => {
                        let key = dialog.key.clone();
                        app.key_ttl_dialog = None;
                        app.key_ttl_input = None;
                        app.reload_tables(connection_index, database_index, cx);
                        // Keep an open key page's header in step with the new expiry.
                        for grid in &app.grids {
                            let matches = {
                                let grid = grid.read(cx);
                                grid.state.database == status_database && grid.state.table == key
                            };
                            if matches {
                                grid.update(cx, |grid, cx| {
                                    if let Some(status) = grid.state.key_status.as_mut() {
                                        status.ttl = Some(ttl.unwrap_or(-1));
                                    }
                                    cx.notify();
                                });
                            }
                        }
                        app.toast(
                            ToastKind::Success,
                            t!("redis.key.ttl_updated").to_string(),
                            cx,
                        );
                    }
                    Ok(Err(error)) => dialog.error = Some(error.to_string()),
                    Err(error) => dialog.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_create_table_modal(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let (title, footer) = app.update(cx, |app, cx| {
                (
                    t!("object.new_table").to_string(),
                    app.create_table_dialog_footer(cx).into_any_element(),
                )
            });
            let on_close = app.downgrade();
            let ok_app = app.downgrade();
            let cancel_app = app.downgrade();
            let content_app = app.clone();
            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(title)
                .w(px(420.0))
                .centered()
                .content(move |content, window, cx| {
                    let body = content_app.update(cx, |app, cx| {
                        app.create_table_dialog_body(cx).into_any_element()
                    });
                    if content_app
                        .update(cx, |app, _cx| take_dialog_focus(&mut app.dialog_focus_done))
                        && let Some(input) = content_app.read(cx).create_table_input.clone()
                    {
                        input.update(cx, |input, cx| input.focus_state(window, cx));
                    }
                    content.child(body)
                })
                .footer(footer)
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t!("form.ok").to_string())
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let _ = ok_app.update(cx, |app, cx| app.submit_create_table(cx));
                            false
                        })
                        .on_cancel(move |_, _, cx| {
                            let _ = cancel_app.update(cx, |app, cx| app.cancel_create_table(cx));
                            true
                        }),
                )
                .on_close(move |_, _, cx| {
                    let _ = on_close.update(cx, |app, cx| app.cancel_create_table(cx));
                })
        });
    }

    fn create_table_dialog_body(&self, _cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let Some(dialog) = self.create_table_dialog.as_ref() else {
            return div().into_any_element();
        };
        let mut body = div().flex().flex_col().gap_2().p_4().child(
            div()
                .text_size(px(12.0))
                .child(t!("design.enter_table_name").to_string()),
        );
        if let Some(input) = self.create_table_input.as_ref() {
            body = body.child(div().w_full().h(px(26.0)).child(input.clone()));
        }
        if let Some(error) = dialog.error.as_ref() {
            body = body.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.danger))
                    .child(error.clone()),
            );
        }
        body.into_any_element()
    }

    fn create_table_dialog_footer(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .w_full()
            .gap_2()
            .h(px(46.0))
            .child(self.dialog_button(
                "create-table-cancel",
                t!("form.cancel").to_string(),
                false,
                cx.listener(|this, _event, _window, cx| this.cancel_create_table(cx)),
            ))
            .child(self.dialog_button(
                "create-table-ok",
                t!("form.ok").to_string(),
                true,
                cx.listener(|this, _event, _window, cx| this.submit_create_table(cx)),
            ))
    }

    pub(super) fn cancel_create_table(&mut self, cx: &mut Context<'_, Self>) {
        self.create_table_dialog = None;
        self.create_table_input = None;
        cx.notify();
    }

    /// Open the cross-database table paste dialog.
    fn open_paste_table_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let footer = app.update(cx, |app, cx| {
                app.paste_table_dialog_footer(cx).into_any_element()
            });
            let on_ok = app.downgrade();
            let on_cancel = app.downgrade();
            let on_close = app.downgrade();
            let content_app = app.clone();
            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(t!("object.paste_table_title").to_string())
                .w(px(480.0))
                .centered()
                .content(move |content, _window, cx| {
                    let body = content_app.update(cx, |app, cx| {
                        app.paste_table_dialog_body(cx).into_any_element()
                    });
                    content.child(body)
                })
                .footer(footer)
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t!("object.paste_table_confirm").to_string())
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let _ = on_ok.update(cx, |app, cx| app.confirm_paste_table_dialog(cx));
                            false
                        })
                        .on_cancel(move |_, _, cx| {
                            let _ =
                                on_cancel.update(cx, |app, cx| app.cancel_paste_table_dialog(cx));
                            true
                        }),
                )
                .on_close(move |_, _, cx| {
                    let _ = on_close.update(cx, |app, cx| app.cancel_paste_table_dialog(cx));
                })
        });
    }

    fn paste_table_dialog_body(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let Some(dialog) = self.paste_table_dialog.as_ref() else {
            return div().into_any_element();
        };
        let mut source_scope = format!(
            "{} / {}",
            dialog.source_connection_name, dialog.source_database
        );
        if !dialog.source_schema.is_empty() {
            source_scope.push_str(" / ");
            source_scope.push_str(&dialog.source_schema);
        }
        let source_scope = if dialog.source_engine.is_empty() {
            source_scope
        } else {
            format!("{} · {source_scope}", dialog.source_engine)
        };
        let mut target_scope = format!(
            "{} / {}",
            dialog.target_connection_name, dialog.target_database
        );
        if !dialog.target_schema.is_empty() {
            target_scope.push_str(" / ");
            target_scope.push_str(&dialog.target_schema);
        }
        let target_scope = if dialog.target_engine.is_empty() {
            target_scope
        } else {
            format!("{} · {target_scope}", dialog.target_engine)
        };
        let names_preview = if dialog.names.len() <= 4 {
            dialog
                .names
                .iter()
                .map(|name| object_display(name))
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            let head = dialog
                .names
                .iter()
                .take(4)
                .map(|name| object_display(name))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{head}, …")
        };
        let content = dialog.content;
        let conflict = dialog.conflict;
        let same_engine = dialog.same_engine;
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .text_size(px(12.0))
            .child(
                div()
                    .text_color(rgb(theme.text_muted))
                    .child(t!("object.paste_source_line", scope = source_scope).to_string()),
            )
            .child(
                div()
                    .text_color(rgb(theme.text_muted))
                    .child(t!("object.paste_target_line", scope = target_scope).to_string()),
            )
            .child(
                div().child(
                    t!(
                        "object.paste_tables_line",
                        count = dialog.names.len(),
                        names = names_preview
                    )
                    .to_string(),
                ),
            )
            .child(div().h(px(1.0)).w_full().bg(rgb(theme.border)))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t!("object.paste_content_label").to_string()),
            );
        body = body.child(paste_choice_row(
            "paste-content-structure-and-data".to_string(),
            t!("object.copy_structure_and_data").to_string(),
            content == CopyContent::StructureAndData,
            theme,
            cx.listener(|this, _event, _window, cx| {
                this.paste_dialog_set_content(CopyContent::StructureAndData, cx)
            }),
        ));
        body = body.child(paste_choice_row(
            "paste-content-structure-only".to_string(),
            t!("object.copy_structure_only").to_string(),
            content == CopyContent::StructureOnly,
            theme,
            cx.listener(|this, _event, _window, cx| {
                this.paste_dialog_set_content(CopyContent::StructureOnly, cx)
            }),
        ));
        body = body
            .child(div().h(px(1.0)).w_full().bg(rgb(theme.border)))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t!("object.paste_conflict_label").to_string()),
            );
        for (value, label, id) in [
            (
                ExistingConflict::Rename,
                t!("object.paste_conflict_rename").to_string(),
                "paste-conflict-rename",
            ),
            (
                ExistingConflict::Skip,
                t!("object.paste_conflict_skip").to_string(),
                "paste-conflict-skip",
            ),
            (
                ExistingConflict::Overwrite,
                t!("object.paste_conflict_overwrite").to_string(),
                "paste-conflict-overwrite",
            ),
        ] {
            body = body.child(paste_choice_row(
                id.to_string(),
                label,
                conflict == value,
                theme,
                cx.listener(move |this, _event, _window, cx| {
                    this.paste_dialog_set_conflict(value, cx)
                }),
            ));
        }
        if conflict == ExistingConflict::Overwrite {
            let hint = if same_engine {
                t!("object.paste_overwrite_hint_same").to_string()
            } else {
                t!("object.paste_overwrite_hint_cross").to_string()
            };
            body = body.child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(theme.text_muted))
                    .child(hint),
            );
        }
        if !same_engine {
            body = body.child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(theme.warning))
                    .child(t!("object.paste_cross_hint").to_string()),
            );
        }
        body.into_any_element()
    }

    fn paste_table_dialog_footer(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.theme;
        let cancel = cx.weak_entity();
        let confirm = cx.weak_entity();
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .w_full()
            .gap_2()
            .h(px(46.0))
            .child(ui::button(
                "paste-table-cancel",
                t!("form.cancel").to_string(),
                ButtonKind::Normal,
                theme,
                move |_event, _window, cx| {
                    let _ = cancel.update(cx, |app, cx| app.cancel_paste_table_dialog(cx));
                },
            ))
            .child(ui::button(
                "paste-table-ok",
                t!("object.paste_table_confirm").to_string(),
                ButtonKind::Default,
                theme,
                move |_event, _window, cx| {
                    let _ = confirm.update(cx, |app, cx| app.confirm_paste_table_dialog(cx));
                },
            ))
    }

    /// Open the cancelable progress dialog shown while a cross-database paste runs.
    fn open_paste_progress_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let theme = app.read(cx).theme;
            let (done, total, current, cancelling) = app
                .read(cx)
                .paste_tables_progress
                .as_ref()
                .map(|progress| {
                    (
                        progress.done,
                        progress.total,
                        progress.current.clone(),
                        progress.cancelling,
                    )
                })
                .unwrap_or((0, 0, String::new(), false));
            let message = if current.is_empty() {
                t!("object.paste_progress_preparing").to_string()
            } else {
                t!(
                    "object.paste_progress_table",
                    table = object_display(&current),
                    done = done,
                    total = total
                )
                .to_string()
            };
            let cancel_label = if cancelling {
                t!("object.paste_progress_cancelling").to_string()
            } else {
                t!("form.cancel").to_string()
            };
            let fraction = if total > 0 {
                done as f32 / total as f32
            } else {
                0.0
            };
            let cancel = app.downgrade();
            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(t!("object.paste_progress_title").to_string())
                .w(px(420.0))
                .centered()
                .overlay_closable(false)
                .keyboard(false)
                .close_button(false)
                .content(move |content, _window, _cx| {
                    content.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .p_4()
                            .text_size(px(12.0))
                            .child(message.clone())
                            .child(
                                div()
                                    .h(px(6.0))
                                    .w_full()
                                    .rounded(px(3.0))
                                    .bg(rgb(theme.header_bg))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(fraction.clamp(0.0, 1.0)))
                                            .rounded(px(3.0))
                                            .bg(rgb(theme.brand)),
                                    ),
                            ),
                    )
                })
                .footer(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .w_full()
                        .child(ui::button(
                            "paste-progress-cancel",
                            cancel_label,
                            if cancelling {
                                ButtonKind::Disabled
                            } else {
                                ButtonKind::Normal
                            },
                            theme,
                            move |_event, _window, cx| {
                                let _ = cancel.update(cx, |app, cx| app.cancel_paste_tables(cx));
                            },
                        )),
                )
        });
    }

    fn open_copy_table_modal(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let (title, footer) = app.update(cx, |app, cx| {
                (
                    t!("object.copy_table_title").to_string(),
                    app.copy_table_dialog_footer(cx).into_any_element(),
                )
            });
            let on_close = app.downgrade();
            let ok_app = app.downgrade();
            let cancel_app = app.downgrade();
            let content_app = app.clone();
            dialog
                .entrance(DIALOG_ENTRANCE)
                .title(title)
                .w(px(420.0))
                .centered()
                .content(move |content, window, cx| {
                    let body = content_app.update(cx, |app, cx| {
                        app.copy_table_dialog_body(cx).into_any_element()
                    });
                    if content_app
                        .update(cx, |app, _cx| take_dialog_focus(&mut app.dialog_focus_done))
                        && let Some(input) = content_app.read(cx).copy_table_input.clone()
                    {
                        input.update(cx, |input, cx| input.focus_state(window, cx));
                    }
                    content.child(body)
                })
                .footer(footer)
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t!("form.ok").to_string())
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, _, cx| {
                            let _ = ok_app.update(cx, |app, cx| app.submit_copy_table(cx));
                            false
                        })
                        .on_cancel(move |_, _, cx| {
                            let _ = cancel_app.update(cx, |app, cx| app.cancel_copy_table(cx));
                            true
                        }),
                )
                .on_close(move |_, _, cx| {
                    let _ = on_close.update(cx, |app, cx| app.cancel_copy_table(cx));
                })
        });
    }

    fn copy_table_dialog_body(&self, _cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = self.theme;
        let Some(dialog) = self.copy_table_dialog.as_ref() else {
            return div().into_any_element();
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .child(
                        t!(
                            "object.copy_table_source",
                            name = object_display(&dialog.source)
                        )
                        .to_string(),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .child(t!("object.copy_table_name_prompt").to_string()),
            );
        if let Some(input) = self.copy_table_input.as_ref() {
            body = body.child(div().w_full().h(px(26.0)).child(input.clone()));
        }
        if let Some(error) = dialog.error.as_ref() {
            body = body.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.danger))
                    .child(error.clone()),
            );
        }
        body.into_any_element()
    }

    fn copy_table_dialog_footer(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_row()
            .items_center()
            .justify_end()
            .w_full()
            .gap_2()
            .h(px(46.0))
            .child(self.dialog_button(
                "copy-table-cancel",
                t!("form.cancel").to_string(),
                false,
                cx.listener(|this, _event, _window, cx| this.cancel_copy_table(cx)),
            ))
            .child(self.dialog_button(
                "copy-table-ok",
                t!("form.ok").to_string(),
                true,
                cx.listener(|this, _event, _window, cx| this.submit_copy_table(cx)),
            ))
    }

    pub(super) fn cancel_copy_table(&mut self, cx: &mut Context<'_, Self>) {
        self.copy_table_dialog = None;
        self.copy_table_input = None;
        cx.notify();
    }

    /// Validate the entered destination name and start the copy.
    pub(super) fn submit_copy_table(&mut self, cx: &mut Context<'_, Self>) {
        let Some(dialog) = self.copy_table_dialog.take() else {
            return;
        };
        let new_name = object_display(dialog.name.trim());
        if new_name.is_empty() {
            self.copy_table_dialog = Some(CopyTableDialog {
                connection_index: dialog.connection_index,
                database_index: dialog.database_index,
                source: dialog.source,
                include_data: dialog.include_data,
                name: dialog.name,
                error: Some(t!("object.copy_table_name_required").to_string()),
            });
            cx.notify();
            return;
        }
        self.copy_table_input = None;
        self.copy_table(
            dialog.connection_index,
            dialog.database_index,
            dialog.source,
            new_name,
            dialog.include_data,
            cx,
        );
        cx.notify();
    }

    /// Validate the entered name and hand it to the requesting designer to actually create it.
    pub(super) fn submit_create_table(&mut self, cx: &mut Context<'_, Self>) {
        let Some(dialog) = self.create_table_dialog.take() else {
            return;
        };
        let name = dialog.name.trim().to_string();
        if !is_valid_identifier(&name) {
            self.create_table_dialog = Some(CreateTableDialog {
                design_id: dialog.design_id,
                name,
                error: Some(t!("database.invalid_name").to_string()),
            });
            cx.notify();
            return;
        }

        self.create_table_input = None;
        if let Some(design) = self
            .designs
            .iter()
            .find(|design| design.read(cx).id == dialog.design_id)
            .cloned()
        {
            design.update(cx, |design, cx| design.save_new(name, cx));
        }
        cx.notify();
    }

    /// Start the in-place "rename table" editor for one row, pre-filled with its current name and
    /// focused. The row itself is drawn by the pane named in `pane`, which the caller notifies.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn begin_rename_table(
        &mut self,
        pane: RowPane,
        connection_index: usize,
        database_index: usize,
        old_name: String,
        _is_view: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.rename_edit.is_some()
            || !self.table_exists(connection_index, database_index, &old_name)
        {
            return;
        }
        let theme = self.theme;
        let weak = cx.weak_entity();
        let change = weak.clone();
        let submit = weak.clone();
        let cancel = weak.clone();
        // The list shows `dbo.users` as `users`, so the editor must start from that same bare
        // name; the internal qualified identity stays in `old_name` to find the row and the table.
        let initial = object_display(&old_name);
        let input_initial = initial.clone();
        let input = cx.new(move |cx| {
            TextInput::new(
                theme,
                input_initial,
                TextInputOptions {
                    bare: true,
                    text_size: Some(12.0),
                    // 20px, matching the object row so the framed editor never outgrows it.
                    size: Some(gpui_kit::component::Size::XSmall),
                    ..Default::default()
                },
                cx,
            )
            .on_change(Rc::new(move |text, _window, cx| {
                let _ = change.update(cx, |app, cx| {
                    if let Some(edit) = app.rename_edit.as_mut() {
                        edit.new_name = text.to_string();
                    }
                    cx.notify();
                });
            }))
            .on_submit(Rc::new(move |window, cx| {
                let _ = submit.update(cx, |app, cx| {
                    let owner = app.rename_owner_focus(cx);
                    app.submit_rename(cx);
                    if let Some(owner) = owner {
                        window.focus(&owner, cx);
                    }
                });
            }))
            .on_cancel(Rc::new(move |window, cx| {
                let _ = cancel.update(cx, |app, cx| {
                    let owner = app.rename_owner_focus(cx);
                    app.rename_edit = None;
                    app.rename_blur = None;
                    if let Some(owner) = owner {
                        window.focus(&owner, cx);
                    }
                    cx.notify();
                });
            }))
        });
        let focus = input.read(cx).focus_handle();
        self.rename_edit = Some(RenameEdit {
            pane,
            connection_index,
            database_index,
            old_name: old_name.clone(),
            new_name: initial,
            input,
        });
        // Clicking away is a commit, like the grid's in-place cell editor.
        self.rename_blur = Some(cx.on_blur(&focus, window, |app, _window, cx| {
            if app.rename_edit.is_some() {
                app.submit_rename(cx);
            }
        }));
        self.rename_focus_pending = true;
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Whether the loaded object list still holds a table with this name — F2 on a stale
    /// selection (after a rename/drop) must not open an editor for a row that is gone.
    fn table_exists(&self, connection_index: usize, database_index: usize, name: &str) -> bool {
        self.connections
            .get(connection_index)
            .and_then(|node| match &node.databases {
                Loadable::Loaded(databases) => databases.get(database_index),
                _ => None,
            })
            .is_some_and(|database| {
                matches!(&database.tables, Loadable::Loaded(tables)
                    if tables.iter().any(|table| table.name == name))
            })
    }

    /// Commit the in-place rename: reject an empty or unchanged name, otherwise run the rename.
    pub(super) fn submit_rename(&mut self, cx: &mut Context<'_, Self>) {
        let Some(edit) = self.rename_edit.take() else {
            return;
        };
        self.rename_blur = None;
        self.notify_rename_pane(edit.pane, cx);
        // The editor edits the bare name (the schema is implied by the selected schema node), so
        // the comparison and the driver call both use that form; a pasted `schema.name` is reduced
        // to its bare part too, exactly as the list displays it.
        let new_name = object_display(edit.new_name.trim());
        if new_name.is_empty() || new_name == object_display(&edit.old_name) {
            cx.notify();
            return;
        }
        self.rename_table(
            edit.connection_index,
            edit.database_index,
            edit.old_name,
            new_name,
            cx,
        );
        cx.notify();
    }

    /// Whether the pending destructive action is a database drop still in flight.
    fn confirm_deleting(&self) -> bool {
        matches!(
            self.delete_confirm,
            Some(DeleteConfirm::Database { deleting: true, .. })
        )
    }

    /// The title/message/confirm label for the pending destructive action.
    fn confirm_texts(&self) -> (String, String, String) {
        match self.delete_confirm.as_ref() {
            Some(DeleteConfirm::Rows { rows, .. }) => {
                let count = rows.len();
                (
                    t!("grid.delete_title").to_string(),
                    t!("grid.delete_confirm", count = count).to_string(),
                    t!("grid.delete_button", count = count).to_string(),
                )
            }
            Some(DeleteConfirm::Connection { index }) => {
                let name = self
                    .connections
                    .get(*index)
                    .map(|node| node.profile.name.clone())
                    .unwrap_or_default();
                (
                    t!("connection.delete_title").to_string(),
                    t!("connection.delete_confirm", name = name).to_string(),
                    t!("connection.delete_button").to_string(),
                )
            }
            Some(DeleteConfirm::Group { id }) => {
                let name = self
                    .group(*id)
                    .map(|group| group.name.clone())
                    .unwrap_or_default();
                (
                    t!("group.delete_title").to_string(),
                    t!("group.delete_confirm", name = name).to_string(),
                    t!("group.delete_button").to_string(),
                )
            }
            Some(DeleteConfirm::TreeSelection {
                connections,
                groups,
            }) => {
                // A group is removed with everything inside it, so the count includes its
                // connections on top of the ones directly selected.
                let mut count = connections.len() + groups.len();
                for id in groups {
                    let mut ids = BTreeSet::new();
                    groups::collect_subtree_connection_ids(&self.tree_layout, *id, &mut ids);
                    count += ids.len();
                }
                (
                    t!("connection.delete_title").to_string(),
                    t!("connection.delete_multi_confirm", count = count).to_string(),
                    t!("connection.delete_multi_button", count = count).to_string(),
                )
            }
            Some(DeleteConfirm::Table {
                connection_index,
                name,
                operation,
                ..
            }) => {
                let documents =
                    self.driver_supports(*connection_index, DriverCapability::Documents);
                let (title_key, message_key, button_key) = match (operation, documents) {
                    (TableOperation::Empty, true) => (
                        "object.empty_collection",
                        "object.empty_collection_confirm",
                        "object.empty_collection_button",
                    ),
                    (TableOperation::Truncate, true) => (
                        "object.truncate_collection",
                        "object.truncate_collection_confirm",
                        "object.truncate_collection_button",
                    ),
                    (TableOperation::Empty, false) => (
                        "object.empty_table",
                        "object.empty_confirm",
                        "object.empty_button",
                    ),
                    (TableOperation::Truncate, false) => (
                        "object.truncate_table",
                        "object.truncate_confirm",
                        "object.truncate_button",
                    ),
                };
                (
                    t!(title_key).to_string(),
                    t!(message_key, name = name.clone()).to_string(),
                    t!(button_key).to_string(),
                )
            }
            Some(DeleteConfirm::Tables {
                names,
                connection_index,
                ..
            }) => {
                let count = names.len();
                if self.driver_supports(*connection_index, DriverCapability::KeyValue) {
                    (
                        t!("redis.key.delete_title").to_string(),
                        t!("redis.key.delete_confirm", count = count).to_string(),
                        t!("redis.key.delete_button", count = count).to_string(),
                    )
                } else if self.driver_supports(*connection_index, DriverCapability::Documents) {
                    (
                        t!("object.delete_tables_title").to_string(),
                        t!("object.drop_collections_confirm", count = count).to_string(),
                        t!("object.drop_collections_button", count = count).to_string(),
                    )
                } else {
                    (
                        t!("object.delete_tables_title").to_string(),
                        t!("object.drop_tables_confirm", count = count).to_string(),
                        t!("object.drop_tables_button", count = count).to_string(),
                    )
                }
            }
            Some(DeleteConfirm::TablesOperation {
                connection_index,
                names,
                operation,
                ..
            }) => {
                let count = names.len();
                let documents =
                    self.driver_supports(*connection_index, DriverCapability::Documents);
                let (title, message, button) = match (operation, documents) {
                    (TableOperation::Empty, true) => (
                        "object.empty_collection",
                        "object.empty_collections_confirm",
                        "object.empty_collections_button",
                    ),
                    (TableOperation::Truncate, true) => (
                        "object.truncate_collection",
                        "object.truncate_collections_confirm",
                        "object.truncate_collections_button",
                    ),
                    (TableOperation::Empty, false) => (
                        "object.empty_table",
                        "object.empty_tables_confirm",
                        "object.empty_tables_button",
                    ),
                    (TableOperation::Truncate, false) => (
                        "object.truncate_table",
                        "object.truncate_tables_confirm",
                        "object.truncate_tables_button",
                    ),
                };
                (
                    t!(title).to_string(),
                    t!(message, count = count).to_string(),
                    t!(button, count = count).to_string(),
                )
            }
            Some(DeleteConfirm::SavedQuery { index }) => {
                let name = self
                    .query_files
                    .get(*index)
                    .map(|file| file.name.clone())
                    .unwrap_or_default();
                (
                    t!("query.delete_title").to_string(),
                    t!("query.delete_confirm", name = name).to_string(),
                    t!("query.delete_button").to_string(),
                )
            }
            Some(DeleteConfirm::SavedQueries { indices }) => {
                let count = indices.len();
                (
                    t!("query.delete_title").to_string(),
                    t!("query.delete_multi_confirm", count = count).to_string(),
                    t!("query.delete_multi_button", count = count).to_string(),
                )
            }
            Some(DeleteConfirm::BackupEntries { files, configs }) => {
                let count = files.len() + configs.len();
                (
                    t!("backup.delete_title").to_string(),
                    t!("backup.delete_multi_confirm", count = count).to_string(),
                    t!("backup.delete_multi_button", count = count).to_string(),
                )
            }
            Some(DeleteConfirm::BackupFile { index }) => {
                let name = self
                    .backup_files
                    .get(*index)
                    .map(|file| file.name.clone())
                    .unwrap_or_default();
                (
                    t!("backup.delete_title").to_string(),
                    t!("backup.delete_file_confirm", name = name).to_string(),
                    t!("backup.delete_button").to_string(),
                )
            }
            Some(DeleteConfirm::BackupConfig { index }) => {
                let name = self
                    .backup_configs
                    .get(*index)
                    .map(|config| config.name.clone())
                    .unwrap_or_default();
                (
                    t!("backup.delete_title").to_string(),
                    t!("backup.delete_config_confirm", name = name).to_string(),
                    t!("backup.delete_button").to_string(),
                )
            }
            Some(DeleteConfirm::TransferConfigs { indices }) => {
                if indices.len() == 1 {
                    let name = self
                        .transfer_configs
                        .get(indices[0])
                        .map(|config| config.name.clone())
                        .unwrap_or_default();
                    (
                        t!("sync.config.delete_title").to_string(),
                        t!("sync.config.delete_confirm", name = name).to_string(),
                        t!("sync.config.delete_button").to_string(),
                    )
                } else {
                    let count = indices.len();
                    (
                        t!("sync.config.delete_title").to_string(),
                        t!("sync.config.delete_multi_confirm", count = count).to_string(),
                        t!("sync.config.delete_button").to_string(),
                    )
                }
            }
            Some(DeleteConfirm::DesignRows { kind, .. }) => {
                let (message_key, button_key) = match kind {
                    DesignDeleteKind::Fields => {
                        ("design.confirm_delete_field", "design.delete_field")
                    }
                    DesignDeleteKind::Indexes => {
                        ("design.confirm_delete_index", "design.delete_index")
                    }
                    DesignDeleteKind::ForeignKeys => (
                        "design.confirm_delete_foreign_key",
                        "design.delete_foreign_key",
                    ),
                    DesignDeleteKind::UniqueKeys => (
                        "design.confirm_delete_unique_key",
                        "design.delete_unique_key",
                    ),
                    DesignDeleteKind::Checks => {
                        ("design.confirm_delete_check", "design.delete_check")
                    }
                    DesignDeleteKind::Triggers => {
                        ("design.confirm_delete_trigger", "design.trigger.delete")
                    }
                };
                (
                    t!("design.delete_title").to_string(),
                    t!(message_key).to_string(),
                    t!(button_key).to_string(),
                )
            }
            Some(DeleteConfirm::User { label, role, .. }) => (
                t!("user.delete_title").to_string(),
                if *role {
                    t!("user.delete_role_confirm", name = label.clone()).to_string()
                } else {
                    t!("user.delete_confirm", name = label.clone()).to_string()
                },
                if *role {
                    t!("user.delete_role_button").to_string()
                } else {
                    t!("user.delete_button").to_string()
                },
            ),
            Some(DeleteConfirm::Routine { label, .. }) => (
                t!("routine.delete_title").to_string(),
                t!("routine.delete_confirm", name = label.clone()).to_string(),
                t!("routine.delete_button").to_string(),
            ),
            Some(DeleteConfirm::View { label, .. }) => (
                t!("view.delete_title").to_string(),
                t!("view.delete_confirm", name = label.clone()).to_string(),
                t!("view.delete_button").to_string(),
            ),
            Some(DeleteConfirm::Schema { schema, .. }) => (
                t!("database.schema_delete_title").to_string(),
                t!("database.schema_delete_confirm", name = schema.clone()).to_string(),
                t!("database.schema_delete_button").to_string(),
            ),
            Some(DeleteConfirm::Database { name, deleting, .. }) => (
                t!("database.delete").to_string(),
                if *deleting {
                    t!("database.deleting", name = name.clone()).to_string()
                } else {
                    t!("database.delete_message", name = name.clone()).to_string()
                },
                if *deleting {
                    t!("database.deleting_button").to_string()
                } else {
                    t!("database.delete").to_string()
                },
            ),
            None => (String::new(), String::new(), t!("form.ok").to_string()),
        }
    }
}

/// Parse a Redis TTL field. Blank, `-1` and non-positive values mean "no expiry"; a positive
/// value is seconds; anything else is an error.
fn parse_redis_ttl(text: &str) -> Result<Option<i64>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse::<i64>() {
        Ok(ttl) if ttl > 0 => Ok(Some(ttl)),
        Ok(_) => Ok(None),
        Err(_) => Err(t!("redis.key.ttl_invalid").to_string()),
    }
}

/// A Redis key's entry field/member, falling back to `fallback` when the field was left blank
/// (a hash field or stream field cannot be empty, and a sorted set member needs a name).
fn non_empty(value: String, fallback: &str) -> String {
    if value.is_empty() {
        fallback.to_string()
    } else {
        value
    }
}

#[cfg(test)]
mod focus_tests {
    use super::take_dialog_focus;

    #[test]
    fn dialog_initial_focus_is_taken_once() {
        let mut done = false;
        assert!(
            take_dialog_focus(&mut done),
            "first frame focuses the field"
        );
        assert!(
            !take_dialog_focus(&mut done),
            "later frames leave focus alone"
        );
        assert!(!take_dialog_focus(&mut done));
        // A newly-opened dialog resets the flag, so its field is focused again.
        done = false;
        assert!(take_dialog_focus(&mut done));
    }
}
