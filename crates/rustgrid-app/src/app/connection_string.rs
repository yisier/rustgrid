//! Filling the connection form from a pasted connection string: the 常规 page's button, its text
//! dialog and the step that moves the parsed values into the form. Parsing itself lives in
//! `rustgrid_config::connection_string`.

use gpui_kit::component::WindowExt;
use gpui_kit::component::dialog::DialogButtonProps;
use rustgrid_config::connection_string::{ConnectionStringError, parse_connection_string};

use super::*;

/// The open connection-string dialog of the connection window.
pub(super) struct ConnectionStringDialog {
    input: Entity<ui::TextArea>,
    error: Option<String>,
    focused: bool,
}

impl AppView {
    /// Open the dialog over the connection window.
    pub(super) fn open_connection_string_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let theme = self.theme;
        let input = cx.new(|cx| {
            ui::TextArea::new(
                theme,
                String::new(),
                ui::TextAreaOptions {
                    placeholder: t!("form.connection_string.placeholder").to_string().into(),
                    ..Default::default()
                },
                cx,
            )
        });
        self.form_connection_string = Some(ConnectionStringDialog {
            input,
            error: None,
            focused: false,
        });

        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _window, cx| {
            let theme = app.read(cx).theme;
            let content_app = app.clone();
            let footer_ok = app.downgrade();
            let ok_app = app.downgrade();
            let on_close = app.downgrade();
            dialog
                .entrance(super::dialogs::DIALOG_ENTRANCE)
                .title(t!("form.connection_string.title").to_string())
                .w(px(500.0))
                .centered()
                .content(move |content, window, cx| {
                    let body = content_app
                        .update(cx, |app, cx| app.connection_string_dialog_body(window, cx));
                    content.child(body)
                })
                .footer(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap_2()
                        .w_full()
                        .child(ui::button(
                            "connection-string-cancel",
                            t!("form.cancel").to_string(),
                            ButtonKind::Normal,
                            theme,
                            |_event, window, cx| window.close_dialog(cx),
                        ))
                        .child(ui::dialog_button(
                            "connection-string-apply",
                            t!("form.connection_string.apply").to_string(),
                            true,
                            theme,
                            move |_event, window, cx| {
                                let filled = footer_ok
                                    .update(cx, |app, cx| app.apply_connection_string(window, cx))
                                    .unwrap_or(true);
                                if filled {
                                    window.close_dialog(cx);
                                }
                            },
                        )),
                )
                .button_props(
                    DialogButtonProps::default()
                        .ok_text(t!("form.connection_string.apply").to_string())
                        .cancel_text(t!("form.cancel").to_string())
                        .show_cancel(true)
                        .on_ok(move |_, window, cx| {
                            ok_app
                                .update(cx, |app, cx| app.apply_connection_string(window, cx))
                                .unwrap_or(true)
                        }),
                )
                .on_close(move |_, _, cx| {
                    // The text holds a password, so it goes away with the dialog.
                    let _ = on_close.update(cx, |app, cx| {
                        app.form_connection_string = None;
                        cx.notify();
                    });
                })
        });
        cx.notify();
    }

    fn connection_string_dialog_body(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let Some(dialog) = self.form_connection_string.as_mut() else {
            return div().into_any_element();
        };
        if super::dialogs::take_dialog_focus(&mut dialog.focused) {
            dialog
                .input
                .update(cx, |input, cx| input.focus_state(window, cx));
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(theme.text_muted))
                    .child(t!("form.connection_string.hint").to_string()),
            )
            .child(
                div()
                    .w_full()
                    .h(px(110.0))
                    .p_1()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(rgb(theme.border))
                    .child(dialog.input.clone()),
            )
            .when_some(dialog.error.clone(), |body, error| {
                body.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(theme.danger))
                        .child(error),
                )
            })
            .into_any_element()
    }

    /// Read the dialog's text into the form. Returns whether the dialog is done; an unreadable
    /// text keeps it open with the reason.
    pub(super) fn apply_connection_string(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let Some(dialog) = self.form_connection_string.as_ref() else {
            return true;
        };
        let text = dialog.input.read(cx).current_text(cx).unwrap_or_default();
        let result = self.fill_form_from_connection_string(&text, window, cx);
        let filled = result.is_ok();
        if let (Err(error), Some(dialog)) = (result, self.form_connection_string.as_mut()) {
            dialog.error = Some(error);
        }
        window.refresh();
        cx.notify();
        filled
    }

    pub(super) fn fill_form_from_connection_string(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Result<(), String> {
        let Some(current) = self.form.clone() else {
            return Ok(());
        };
        let parsed = parse_connection_string(text, current.driver.as_str()).map_err(error_text)?;
        let target = DriverId::new(parsed.driver.clone());
        let driver = self.registry.get(&target).ok_or_else(|| {
            t!(
                "form.connection_string.error.unsupported",
                engine = parsed.driver
            )
            .to_string()
        })?;

        let mut form = if target == current.driver {
            current
        } else if self.editing.is_some() {
            // A saved connection keeps its engine: tabs, queries and backups hang off it.
            return Err(t!(
                "form.connection_string.error.engine",
                engine = driver.display_name()
            )
            .to_string());
        } else {
            let mut form = ConnectionForm::for_driver(
                target,
                driver.default_port(),
                driver.default_username(),
            );
            form.name = current.name;
            form.save_password = current.save_password;
            form.settings.remote = current.settings.remote;
            form.apply_spec(&driver.descriptor().connection_form);
            form
        };
        let ignored = form.apply_connection_string(parsed, driver.default_port());

        // Showing the form again rebuilds every input from it. 重置 still goes back to what the
        // window opened with.
        let initial = self.form_initial.clone();
        self.show_form(form, window, cx);
        self.form_initial = initial;
        self.form_errors.clear();
        self.form_notice = Some(if ignored.is_empty() {
            t!("form.connection_string.applied").to_string()
        } else {
            t!("form.connection_string.ignored", names = ignored.join(", ")).to_string()
        });
        Ok(())
    }
}

fn error_text(error: ConnectionStringError) -> String {
    match error {
        ConnectionStringError::Empty => t!("form.connection_string.error.empty"),
        ConnectionStringError::Unrecognized => t!("form.connection_string.error.unrecognized"),
        ConnectionStringError::UnsupportedEngine(engine) => {
            t!("form.connection_string.error.unsupported", engine = engine)
        }
        ConnectionStringError::InvalidPort => t!("form.connection_string.error.port"),
        ConnectionStringError::MissingHost => t!("form.connection_string.error.host"),
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;

    use super::*;

    fn open_form(
        cx: &mut gpui::TestAppContext,
        engine: &str,
    ) -> (Entity<AppView>, gpui::AnyWindowHandle) {
        let path = std::env::temp_dir().join(format!(
            "rustgrid-connection-string-{}-{}",
            std::process::id(),
            crate::form::now_nanos()
        ));
        let config = Arc::new(ConfigStore::with_root(&path));
        let mut registry = DriverRegistry::new();
        registry.register(Arc::new(rustgrid_mysql::MysqlDriver::new()));
        registry.register(Arc::new(rustgrid_postgresql::PostgresDriver::new()));
        let app = cx.update(|cx| {
            gpui_kit::init(cx);
            cx.new(|cx| AppView::new(Arc::new(registry), config, Arc::new(Runtime::new()), cx))
        });
        let host = cx.add_window(|_, _| gpui::Empty);
        let engine = DriverId::new(engine);
        cx.update_window(host.into(), |_, window, cx| {
            app.update(cx, |app, cx| app.open_new_form(engine, window, cx));
        })
        .unwrap();
        cx.run_until_parked();
        let handle = app.read_with(cx, |app, _| app.connection_window.expect("form window"));
        (app, handle.into())
    }

    /// Open the dialog, put `text` in it and press its button.
    fn paste(
        cx: &mut gpui::TestAppContext,
        app: &Entity<AppView>,
        handle: gpui::AnyWindowHandle,
        text: &str,
    ) -> bool {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            app.update(cx, |app, cx| app.open_connection_string_dialog(window, cx));
            window.render_frame(cx);
            app.update(cx, |app, cx| {
                let dialog = app.form_connection_string.as_ref().expect("dialog");
                assert!(dialog.focused, "the dialog body was rendered");
                dialog
                    .input
                    .update(cx, |input, cx| input.set_text(text, cx));
            });
            window.render_frame(cx);
            let filled = app.update(cx, |app, cx| app.apply_connection_string(window, cx));
            window.render_frame(cx);
            filled
        })
        .unwrap()
    }

    #[gpui_kit::test]
    fn a_string_for_another_engine_switches_a_new_form(cx: &mut gpui::TestAppContext) {
        let (app, handle) = open_form(cx, "mysql");
        assert!(paste(
            cx,
            &app,
            handle,
            "postgres://ana:secret@db:6000/sales"
        ));
        cx.run_until_parked();
        app.read_with(cx, |app, cx| {
            let form = app.form.as_ref().unwrap();
            assert_eq!(form.driver, DriverId::new("postgresql"));
            assert_eq!(form.host, "db");
            // The inputs on screen follow the form.
            let inputs = app.form_inputs.as_ref().unwrap();
            assert_eq!(
                inputs
                    .get(FormField::Port)
                    .read(cx)
                    .current_text(cx)
                    .as_deref(),
                Some("6000")
            );
            assert_eq!(
                inputs
                    .get(FormField::Password)
                    .read(cx)
                    .current_text(cx)
                    .as_deref(),
                Some("secret")
            );
            assert!(app.form_notice.is_some());
        });
    }

    #[gpui_kit::test]
    fn an_unreadable_string_keeps_the_form_and_explains(cx: &mut gpui::TestAppContext) {
        let (app, handle) = open_form(cx, "mysql");
        assert!(!paste(cx, &app, handle, "db2://ana:secret@db/sales"));
        app.read_with(cx, |app, _| {
            assert_eq!(app.form.as_ref().unwrap().host, "127.0.0.1");
            let error = app.form_connection_string.as_ref().unwrap().error.clone();
            assert!(error.is_some_and(|error| !error.contains("secret")));
        });
    }

    /// A saved connection's tabs and queries belong to its engine, so it is never switched.
    #[gpui_kit::test]
    fn a_saved_connection_keeps_its_engine(cx: &mut gpui::TestAppContext) {
        let (app, handle) = open_form(cx, "mysql");
        app.update(cx, |app, _| app.editing = Some(0));
        assert!(!paste(cx, &app, handle, "postgres://ana:secret@db/sales"));
        app.read_with(cx, |app, _| {
            assert_eq!(app.form.as_ref().unwrap().driver, DriverId::new("mysql"));
        });
    }
}
